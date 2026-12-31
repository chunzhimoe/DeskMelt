//! Composite network authorizer wrapping `NetworkPolicy`, EasyTier subnet probing, and `win::tailscale::Authorizer`.
//!
//! Works without Tailscale installed in `EasyTier`, `Lan`, and `Custom` modes while preserving full Tailscale user
//! verification in `Tailscale` mode.

use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dm_core::network_policy::{Cidr, NetworkAccessMode, NetworkPolicy, default_easytier_cidrs};

use crate::config::Settings;
use crate::localization::text;
use crate::log;
use crate::win::tailscale;

const EASYTIER_CACHE_LIFETIME: Duration = Duration::from_secs(60);
const EASYTIER_FAILURE_LIFETIME: Duration = Duration::from_secs(15);

#[derive(Clone, Default)]
struct CachedEasyTier {
    cidrs: Vec<Cidr>,
    local_ipv4: Option<String>,
    fetched_at: Option<Instant>,
    succeeded: bool,
}

impl CachedEasyTier {
    fn is_fresh(&self, now: Instant) -> bool {
        let Some(at) = self.fetched_at else { return false };
        let ttl = if self.succeeded { EASYTIER_CACHE_LIFETIME } else { EASYTIER_FAILURE_LIFETIME };
        now.saturating_duration_since(at) < ttl
    }
}

pub struct NetworkAuthorizer {
    tailscale: tailscale::Authorizer,
    easytier_cache: Arc<Mutex<CachedEasyTier>>,
    /// Single-flight mutex so concurrent connections trigger at most one `easytier-cli` refresh at a time.
    refresh_lock: Arc<Mutex<()>>,
}

impl Default for NetworkAuthorizer {
    fn default() -> Self {
        Self {
            tailscale: tailscale::Authorizer::default(),
            easytier_cache: Arc::new(Mutex::new(CachedEasyTier::default())),
            refresh_lock: Arc::new(Mutex::new(())),
        }
    }
}

impl NetworkAuthorizer {
    /// Starts a non-blocking background refresh of the local EasyTier subnets when running in `EasyTier` mode.
    pub fn warm_easytier_async(&self, settings: &Settings) {
        if settings.network_access_mode != NetworkAccessMode::EasyTier {
            return;
        }
        let cli = settings.easytier_cli_path.clone();
        let portal = settings.easytier_rpc_portal.clone();
        let cache = self.easytier_cache.clone();
        let lock = self.refresh_lock.clone();
        let _ = std::thread::Builder::new().name("easytier-warm".into()).spawn(move || {
            refresh_easytier_cache(&cache, &lock, cli.as_deref(), portal.as_deref());
        });
    }

    /// Returns the currently cached dynamic EasyTier CIDRs without blocking.
    pub fn cached_easytier_cidrs(&self) -> Vec<Cidr> {
        self.easytier_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .cidrs
            .clone()
    }

    /// Builds the active `NetworkPolicy` from `settings`, cached `easytier-cli` CIDRs, and (in `EasyTier` mode)
    /// fast in-process active private interface CIDRs so `easytier-gui` Normal Mode (no `easytier-cli` / Ring RPC)
    /// works seamlessly without opening public internet IPs. `Tailscale` and `Custom` modes remain strictly gated.
    pub fn policy_for(&self, settings: &Settings) -> NetworkPolicy {
        let mut dynamic = self.cached_easytier_cidrs();
        if settings.network_access_mode == NetworkAccessMode::EasyTier {
            for cidr in default_easytier_cidrs() {
                if !dynamic.contains(&cidr) {
                    dynamic.push(cidr);
                }
            }
            for cidr in dm_win::easytier::active_private_interface_cidrs() {
                if !dynamic.contains(&cidr) {
                    dynamic.push(cidr);
                }
            }
        }
        settings.network_policy(dynamic)
    }

    /// Accept-time IP gate called by `server/listener.rs`.
    ///
    /// Fast path never spawns external processes. In `EasyTier` mode, if a peer would be refused and the EasyTier
    /// subnet cache is stale (e.g. custom DHCP subnet on cold start), refreshes once with single-flight dedup.
    pub fn is_address_allowed(&self, peer: IpAddr, settings: &Settings) -> bool {
        if self.policy_for(settings).is_allowed(peer) {
            return true;
        }
        if settings.network_access_mode == NetworkAccessMode::EasyTier {
            let stale = !self
                .easytier_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .is_fresh(Instant::now());
            if stale {
                refresh_easytier_cache(
                    &self.easytier_cache,
                    &self.refresh_lock,
                    settings.easytier_cli_path.as_deref(),
                    settings.easytier_rpc_portal.as_deref(),
                );
                return self.policy_for(settings).is_allowed(peer);
            }
        }
        false
    }

    /// Hello-time authorization check called by `server/session.rs`.
    ///
    /// - Always permits loopback.
    /// - Enforces `NetworkPolicy` for the active `NetworkAccessMode`.
    /// - In `Tailscale` mode, delegates to `win::tailscale::Authorizer::check` (preserving user-level verification).
    /// - In `EasyTier`, `Lan`, and `Custom` modes, authorizes via `NetworkPolicy` + pairing code without requiring
    ///   Tailscale to be installed or running.
    pub fn check_peer(&self, peer: IpAddr, settings: &Settings) -> Result<(), String> {
        if dm_core::address::is_loopback(peer) {
            return Ok(());
        }
        if !self.is_address_allowed(peer, settings) {
            let mode = settings.network_access_mode.as_str();
            log!("{peer}: refused by network policy (mode={mode})");
            return Err(text("error.network_policy_refused", &[("mode", mode.to_string())]));
        }
        match settings.network_access_mode {
            NetworkAccessMode::Tailscale => self.tailscale.check(peer, settings.allows_other_tailscale_users),
            NetworkAccessMode::EasyTier | NetworkAccessMode::Lan | NetworkAccessMode::Custom => Ok(()),
        }
    }

    /// Resolves the best reachable host address for the pairing QR code / link:
    /// 1. Explicit non-wildcard, non-loopback `bind_address` (manual override).
    /// 2. In `Tailscale` mode: Tailscale self address -> EasyTier local IP -> local private NIC IP.
    /// 3. In `EasyTier`/`Lan`/`Custom` modes: EasyTier local IP -> Tailscale self address -> local private NIC IP.
    pub fn resolve_pairing_host(&self, settings: &Settings) -> Result<String, String> {
        if let Ok(Some(bind_ip)) = settings.parsed_bind_address()
            && !bind_ip.is_unspecified()
            && !bind_ip.is_loopback()
        {
            return Ok(bind_ip.to_string());
        }

        let try_easytier = || -> Option<String> {
            refresh_easytier_cache(
                &self.easytier_cache,
                &self.refresh_lock,
                settings.easytier_cli_path.as_deref(),
                settings.easytier_rpc_portal.as_deref(),
            );
            self.easytier_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .local_ipv4
                .clone()
        };

        let try_tailscale = || -> Result<Option<String>, String> { tailscale::self_address() };

        if settings.network_access_mode == NetworkAccessMode::Tailscale {
            match try_tailscale() {
                Ok(Some(host)) => return Ok(host),
                Ok(None) => {
                    if let Some(ip) = try_easytier() {
                        return Ok(ip);
                    }
                    if let Some(ip) = dm_win::easytier::local_private_ipv4() {
                        return Ok(ip.to_string());
                    }
                    return Err(text("pairing_qr.no_tailscale", &[]));
                }
                Err(error) => {
                    if let Some(ip) = try_easytier() {
                        return Ok(ip);
                    }
                    if let Some(ip) = dm_win::easytier::local_private_ipv4() {
                        return Ok(ip.to_string());
                    }
                    return Err(text("pairing_qr.tailscale_error", &[("error", error)]));
                }
            }
        }

        if let Some(ip) = try_easytier() {
            return Ok(ip);
        }
        if let Ok(Some(host)) = try_tailscale() {
            return Ok(host);
        }
        if let Some(ip) = dm_win::easytier::local_private_ipv4() {
            return Ok(ip.to_string());
        }
        Err(text("pairing_qr.no_network_address", &[]))
    }
}

fn refresh_easytier_cache(
    cache: &Mutex<CachedEasyTier>,
    refresh_lock: &Mutex<()>,
    configured_cli: Option<&str>,
    configured_portal: Option<&str>,
) {
    let _guard = refresh_lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    {
        let current = cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if current.is_fresh(Instant::now()) {
            return;
        }
    }

    let mut cidrs = Vec::new();
    let mut local_ipv4 = None;
    let mut succeeded = false;

    if let Ok(status) = dm_win::easytier::peers(configured_cli, configured_portal, None) {
        succeeded = true;
        cidrs = status.local_cidrs.clone();
        local_ipv4 = status.local_ipv4().map(str::to_string);
    }

    if local_ipv4.is_none() || cidrs.is_empty() {
        if let Ok(info) = dm_win::easytier::node(configured_cli, configured_portal, None) {
            succeeded = true;
            if local_ipv4.is_none() {
                local_ipv4 = info.ipv4.clone();
            }
            if let Some(net) = info.network_cidr()
                && !cidrs.contains(&net)
            {
                cidrs.push(net);
            }
        }
    }

    let mut current = cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    current.fetched_at = Some(Instant::now());
    current.succeeded = succeeded;
    if succeeded {
        current.cidrs = cidrs;
        current.local_ipv4 = local_ipv4;
    }
}
