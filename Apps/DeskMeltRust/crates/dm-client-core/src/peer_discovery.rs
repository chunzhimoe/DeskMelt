//! Multi-provider peer discovery (`PeerDiscovery` / `TailscaleStatus.serverPeers` / EasyTier peers).
//!
//! Supports EasyTier, Tailscale, and LAN peers in a single unified catalog, measures live TCP connect RTT during
//! probing, and merges providers without failing when Tailscale (or EasyTier) is absent. A TCP listener is only a
//! connection candidate: pairing and server identity still belong to the normal connection protocol.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use dm_protocol::ServerPlatform;
use serde::Deserialize;

pub const DEFAULT_PORT: u16 = 47800;
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const PROBE_WORKERS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerState { Checking, Available, Unavailable, Offline }

/// Which network provider discovered a peer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NetworkSource {
    EasyTier,
    #[default]
    Tailscale,
    Lan,
}

impl NetworkSource {
    pub const fn label(self) -> &'static str {
        match self {
            Self::EasyTier => "EasyTier",
            Self::Tailscale => "Tailscale",
            Self::Lan => "LAN",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Peer {
    pub host: String,
    pub name: String,
    pub addresses: Vec<IpAddr>,
    pub platform: ServerPlatform,
    pub state: ServerState,
    pub source: NetworkSource,
    /// Measured or provider-reported round-trip latency in milliseconds.
    pub latency_ms: Option<f64>,
    /// Link mode reported by the provider (e.g. `"P2P"`, `"Relay"`, `"Relay (2)"`, `"Ring"`).
    pub connection_kind: Option<String>,
}

impl Peer {
    /// Saved DNS/IP endpoints are omitted from the discovery sidebar, without changing the saved records.
    pub fn matches_host(&self, host: &str) -> bool {
        let host = host.trim().trim_end_matches('.');
        self.host.eq_ignore_ascii_case(host)
            || host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok_and(|ip| self.addresses.contains(&ip))
    }

    /// True if two peers refer to the same host or share any IP address.
    pub fn overlaps(&self, other: &Peer) -> bool {
        self.host.eq_ignore_ascii_case(&other.host)
            || self.addresses.iter().any(|ip| other.addresses.contains(ip))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiscoveryError { NotInstalled, NotRunning, UnexpectedOutput, TimedOut, Empty }

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub peers: Vec<Peer>,
    pub message: Option<DiscoveryError>,
    pub is_refreshing: bool,
}

impl Snapshot {
    /// Unsaved peers, listening candidates first, then online/offline/source/name order.
    pub fn sidebar<'a>(&'a self, saved_hosts: &[&str]) -> Vec<&'a Peer> {
        let mut peers: Vec<_> = self.peers.iter().filter(|peer| !saved_hosts.iter().any(|host| peer.matches_host(host))).collect();
        let rank = |state| match state { ServerState::Available => 0, ServerState::Checking => 1, ServerState::Unavailable => 2, ServerState::Offline => 3 };
        peers.sort_by_key(|peer| (rank(peer.state), peer.source, peer.name.to_lowercase(), peer.host.clone()));
        peers
    }
}

#[derive(Deserialize)]
struct Status {
    #[serde(rename = "BackendState")]
    backend: Option<String>,
    #[serde(rename = "Peer")]
    peers: Option<HashMap<String, Node>>,
    #[serde(rename = "Self")]
    this: Option<Node>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Node {
    #[serde(rename = "DNSName")]
    host: String,
    #[serde(rename = "OS")]
    os: String,
    #[serde(rename = "Online")]
    online: bool,
    #[serde(rename = "TailscaleIPs")]
    addresses: Option<Vec<String>>,
}

/// Parse Tailscale's `tailscale status --json` output. Unsupported OSes, nameless nodes and this computer are excluded.
pub fn parse_status(bytes: &[u8]) -> Result<Vec<Peer>, DiscoveryError> {
    let status: Status = serde_json::from_slice(bytes).map_err(|_| DiscoveryError::UnexpectedOutput)?;
    if status.backend.as_deref().is_some_and(|state| state != "Running") { return Err(DiscoveryError::NotRunning); }
    let own_host = status.this.map(|node| node.host.trim_end_matches('.').to_lowercase());
    let mut seen = HashSet::new();
    let mut peers: Vec<_> = status.peers.unwrap_or_default().into_values().filter_map(|node| {
        let platform = match node.os.as_str() { "macOS" => ServerPlatform::MacOs, "windows" => ServerPlatform::Windows, _ => return None };
        let host = node.host.trim().trim_end_matches('.').to_lowercase();
        if host.is_empty() || own_host.as_ref() == Some(&host) { return None; }
        let name = host.split('.').next()?.to_string();
        Some(Peer {
            host,
            name,
            platform,
            state: if node.online { ServerState::Checking } else { ServerState::Offline },
            addresses: node.addresses.unwrap_or_default().iter().filter_map(|ip| ip.parse().ok()).collect(),
            source: NetworkSource::Tailscale,
            latency_ms: None,
            connection_kind: None,
        })
    }).collect();
    peers.sort_by_key(|peer| (peer.state == ServerState::Offline, peer.name.clone(), peer.host.clone(),
        matches!(peer.platform, ServerPlatform::Windows), peer.addresses.clone()));
    // Deterministic even if a malformed catalog has duplicate names under different public keys.
    peers.retain(|peer| seen.insert(peer.host.clone()));
    Ok(peers)
}

/// Parse EasyTier's `easytier-cli -o json peer` output into discovery peers.
pub fn parse_easytier_peers(bytes: &[u8]) -> Result<Vec<Peer>, DiscoveryError> {
    let status = dm_core::easytier::parse_peers_json(bytes).map_err(|_| DiscoveryError::UnexpectedOutput)?;
    let mut peers: Vec<Peer> = status
        .peers
        .into_iter()
        .filter_map(|peer| {
            let ip: IpAddr = peer.ipv4.parse().ok()?;
            let name = if peer.hostname.is_empty() { peer.ipv4.clone() } else { peer.hostname };
            Some(Peer {
                host: peer.ipv4,
                name,
                addresses: vec![ip],
                platform: ServerPlatform::Windows,
                state: ServerState::Checking,
                source: NetworkSource::EasyTier,
                latency_ms: peer.latency_ms,
                connection_kind: Some(peer.connection_kind.label()),
            })
        })
        .collect();
    peers.sort_by_key(|peer| (peer.name.to_lowercase(), peer.host.clone()));
    Ok(peers)
}

/// Merges peer lists from multiple network providers (e.g. EasyTier + Tailscale + LAN) cleanly.
/// Earlier groups take precedence when peers overlap by host or IP address; missing metadata is filled in from
/// overlapping entries.
pub fn merge_peers(groups: Vec<Vec<Peer>>) -> Vec<Peer> {
    let mut merged: Vec<Peer> = Vec::new();
    for group in groups {
        for peer in group {
            if let Some(existing) = merged.iter_mut().find(|existing| existing.overlaps(&peer)) {
                for addr in &peer.addresses {
                    if !existing.addresses.contains(addr) {
                        existing.addresses.push(*addr);
                    }
                }
                if existing.latency_ms.is_none() {
                    existing.latency_ms = peer.latency_ms;
                }
                if existing.connection_kind.is_none() {
                    existing.connection_kind = peer.connection_kind;
                }
                if existing.state == ServerState::Offline && peer.state != ServerState::Offline {
                    existing.state = peer.state;
                }
            } else {
                merged.push(peer);
            }
        }
    }
    merged.sort_by_key(|peer| (peer.state == ServerState::Offline, peer.source, peer.name.to_lowercase(), peer.host.clone()));
    merged
}

/// Combines results from multiple providers (e.g. EasyTier and Tailscale).
/// Succeeds if at least one provider succeeds; only returns an error when every provider fails.
pub fn combine_provider_results(results: Vec<Result<Vec<Peer>, DiscoveryError>>) -> Result<Vec<Peer>, DiscoveryError> {
    let mut groups = Vec::new();
    let mut best_error: Option<DiscoveryError> = None;
    let mut any_ok = false;

    for result in results {
        match result {
            Ok(peers) => {
                any_ok = true;
                groups.push(peers);
            }
            Err(error) => {
                best_error = Some(match best_error {
                    None => error,
                    Some(prev) => prioritize_error(prev, error),
                });
            }
        }
    }

    if any_ok {
        Ok(merge_peers(groups))
    } else {
        Err(best_error.unwrap_or(DiscoveryError::NotInstalled))
    }
}

fn prioritize_error(a: DiscoveryError, b: DiscoveryError) -> DiscoveryError {
    let rank = |error| match error {
        DiscoveryError::TimedOut => 0,
        DiscoveryError::UnexpectedOutput => 1,
        DiscoveryError::NotRunning => 2,
        DiscoveryError::Empty => 3,
        DiscoveryError::NotInstalled => 4,
    };
    if rank(a) <= rank(b) { a } else { b }
}

#[derive(Debug)]
pub enum Event {
    Catalog(u64, Vec<Peer>),
    Probed { generation: u64, host: String, available: bool, latency_ms: Option<f64> },
    Finished(u64, Option<DiscoveryError>),
}

#[derive(Default)]
pub struct Provider {
    pub snapshot: Snapshot,
    generation: u64,
}

impl Provider {
    /// Start one refresh. A second request while it is running does not create another worker.
    pub fn begin(&mut self) -> Option<u64> {
        if self.snapshot.is_refreshing { return None; }
        self.generation = self.generation.wrapping_add(1).max(1);
        self.snapshot.is_refreshing = true;
        self.snapshot.message = None;
        for peer in &mut self.snapshot.peers {
            if peer.state != ServerState::Offline { peer.state = ServerState::Checking; }
        }
        Some(self.generation)
    }

    /// Apply only this refresh's results. Late packets and results for a missing/offline peer cannot change the UI.
    pub fn apply(&mut self, event: Event) -> bool {
        let generation = match &event {
            Event::Catalog(g, _) | Event::Probed { generation: g, .. } | Event::Finished(g, _) => *g,
        };
        if generation != self.generation || !self.snapshot.is_refreshing { return false; }
        match event {
            Event::Catalog(_, peers) => self.snapshot.peers = peers,
            Event::Probed { host, available, latency_ms, .. } => {
                let Some(peer) = self.snapshot.peers.iter_mut().find(|peer| peer.host == host && peer.state == ServerState::Checking) else { return false };
                peer.state = if available { ServerState::Available } else { ServerState::Unavailable };
                if available && let Some(rtt) = latency_ms {
                    peer.latency_ms = Some(rtt);
                }
            }
            Event::Finished(_, error) => {
                self.snapshot.is_refreshing = false;
                if let Some(error) = error {
                    self.snapshot.peers.clear();
                    self.snapshot.message = Some(error);
                } else if self.snapshot.peers.is_empty() {
                    self.snapshot.message = Some(DiscoveryError::Empty);
                }
            }
        }
        true
    }

    /// Whether an initial refresh has been requested (opening another view must not repeatedly scan).
    pub fn has_started(&self) -> bool { self.generation != 0 }
}

/// Probes every literal address of `peer` within `timeout`, returning the measured TCP connect RTT in milliseconds
/// on success, or `None` if unreachable/cancelled.
pub fn probe_peer_rtt(peer: &Peer, port: u16, timeout: Duration, cancelled: &AtomicBool) -> Option<f64> {
    let start = Instant::now();
    for (index, ip) in peer.addresses.iter().enumerate() {
        if cancelled.load(Ordering::Relaxed) { return None; }
        let remaining = timeout.checked_sub(start.elapsed()).filter(|remaining| !remaining.is_zero())?;
        // Reserve a chance for later addresses: an unreachable first address must not consume the whole deadline.
        let attempt = remaining.div_f64((peer.addresses.len() - index) as f64);
        if attempt.is_zero() { return None; }
        let connect_start = Instant::now();
        if TcpStream::connect_timeout(&SocketAddr::new(*ip, port), attempt).is_ok() {
            return Some(connect_start.elapsed().as_secs_f64() * 1000.0);
        }
    }
    None
}

/// A deadline shared by every literal address of one peer; no unbounded DNS resolution runs on the UI thread.
pub fn probe_peer(peer: &Peer, port: u16, timeout: Duration, cancelled: &AtomicBool) -> bool {
    probe_peer_rtt(peer, port, timeout, cancelled).is_some()
}

/// One bounded group of workers. The platform supplies its CLI runner(s) and a nonblocking UI wake-up callback.
pub struct Job {
    pub events: mpsc::Receiver<Event>,
    cancelled: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Job {
    /// Run a single Tailscale CLI adapter and the default two-second listener probes on background threads.
    pub fn start(
        generation: u64,
        runner: impl FnOnce(&AtomicBool) -> Result<Vec<u8>, DiscoveryError> + Send + 'static,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        Self::start_multi(
            generation,
            move |cancel| runner(cancel).and_then(|bytes| parse_status(&bytes)),
            notify,
        )
    }

    /// Run a composite multi-provider catalog fetcher (e.g. EasyTier + Tailscale) and probe all online peers for
    /// reachability and live TCP RTT.
    pub fn start_multi(
        generation: u64,
        fetcher: impl FnOnce(&AtomicBool) -> Result<Vec<Peer>, DiscoveryError> + Send + 'static,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        Self::start_multi_with(
            generation,
            fetcher,
            |peer, cancelled| probe_peer_rtt(peer, DEFAULT_PORT, PROBE_TIMEOUT, cancelled),
            notify,
        )
    }

    fn start_multi_with(
        generation: u64,
        fetcher: impl FnOnce(&AtomicBool) -> Result<Vec<Peer>, DiscoveryError> + Send + 'static,
        probe: impl Fn(&Peer, &AtomicBool) -> Option<f64> + Send + Sync + 'static,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let (sender, events) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancel = cancelled.clone();
        let thread = thread::Builder::new().name("peer-discovery".into()).spawn(move || {
            let emit = |event| { let _ = sender.send(event); notify(); };
            let peers = match fetcher(&cancel) {
                Ok(peers) => peers,
                Err(error) => { emit(Event::Finished(generation, Some(error))); return; }
            };
            if cancel.load(Ordering::Relaxed) { return; }
            emit(Event::Catalog(generation, peers.clone()));
            let cursor = AtomicUsize::new(0);
            thread::scope(|scope| {
                for _ in 0..PROBE_WORKERS.min(peers.len()) {
                    let (peers, probe, cursor, cancel, emit) = (&peers, &probe, &cursor, &cancel, &emit);
                    scope.spawn(move || loop {
                        if cancel.load(Ordering::Relaxed) { break; }
                        let Some(peer) = peers.get(cursor.fetch_add(1, Ordering::Relaxed)) else { break };
                        if peer.state == ServerState::Offline { continue; }
                        let latency_ms = probe(peer, cancel);
                        let available = latency_ms.is_some();
                        if !cancel.load(Ordering::Relaxed) {
                            emit(Event::Probed {
                                generation,
                                host: peer.host.clone(),
                                available,
                                latency_ms,
                            });
                        }
                    });
                }
            });
            if !cancel.load(Ordering::Relaxed) { emit(Event::Finished(generation, None)); }
        })?;
        Ok(Self { events, cancelled, thread: Some(thread) })
    }

    /// Called during app shutdown, outside UI/provider borrows, so no CLI process is abandoned on exit.
    pub fn stop(mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() { let _ = thread.join(); }
    }
}

impl Drop for Job {
    fn drop(&mut self) { self.cancelled.store(true, Ordering::Relaxed); }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CATALOG: &[u8] = br#"{"BackendState":"Running","Self":{"DNSName":"self.test."},"Peer":{
      "a":{"DNSName":"Zeta.test.","OS":"windows","Online":true,"TailscaleIPs":["100.64.0.2","fd7a::2","bad"]},
      "b":{"DNSName":"alpha.test.","OS":"macOS","Online":false},
      "c":{"DNSName":"phone.test.","OS":"iOS","Online":true},"d":{"DNSName":"self.test.","OS":"windows","Online":true},
      "e":{"DNSName":"","OS":"macOS","Online":true},"f":{"DNSName":"linux.test.","OS":"linux","Online":true}}}"#;

    const EASYTIER_CATALOG: &[u8] = br#"[
      {"cidr":"10.126.126.1/24","ipv4":"10.126.126.1","hostname":"self-box","cost":"Local","lat_ms":"-","loss_rate":"-"},
      {"cidr":"10.126.126.2/24","ipv4":"10.126.126.2","hostname":"work-pc","cost":"p2p","lat_ms":"8.5","loss_rate":"0.0%"},
      {"cidr":"10.126.126.3/24","ipv4":"10.126.126.3","hostname":"relay-pc","cost":"relay(1)","lat_ms":"42.0","loss_rate":"0.5%"},
      {"cidr":"","ipv4":"","hostname":"PublicServer_sg","cost":"p2p","lat_ms":"15.0","loss_rate":"0.0%"}
    ]"#;

    #[test]
    fn reads_only_other_supported_computers_and_normalizes_names_and_addresses() {
        let peers = parse_status(CATALOG).unwrap();
        assert_eq!(peers.iter().map(|peer| peer.host.as_str()).collect::<Vec<_>>(), ["zeta.test", "alpha.test"]);
        assert_eq!(peers[0].state, ServerState::Checking);
        assert_eq!(peers[0].source, NetworkSource::Tailscale);
        assert_eq!(peers[0].addresses.len(), 2);
        assert_eq!(peers[1].state, ServerState::Offline);
        assert_eq!(peers[1].platform, ServerPlatform::MacOs);
        assert!(parse_status(br#"{"Peer":null}"#).unwrap().is_empty());
        assert_eq!(parse_status(br#"{"BackendState":"NeedsLogin","Peer":null}"#), Err(DiscoveryError::NotRunning));
        assert_eq!(parse_status(b"not json"), Err(DiscoveryError::UnexpectedOutput));
    }

    #[test]
    fn parses_easytier_peers_with_source_latency_and_connection_kind() {
        let peers = parse_easytier_peers(EASYTIER_CATALOG).unwrap();
        assert_eq!(peers.len(), 2);
        assert_eq!(peers[0].name, "relay-pc");
        assert_eq!(peers[0].host, "10.126.126.3");
        assert_eq!(peers[0].source, NetworkSource::EasyTier);
        assert_eq!(peers[0].connection_kind.as_deref(), Some("Relay"));
        assert_eq!(peers[0].latency_ms, Some(42.0));

        assert_eq!(peers[1].name, "work-pc");
        assert_eq!(peers[1].host, "10.126.126.2");
        assert_eq!(peers[1].connection_kind.as_deref(), Some("P2P"));
        assert_eq!(peers[1].latency_ms, Some(8.5));
    }

    #[test]
    fn composite_discovery_merges_easytier_and_tailscale_and_survives_missing_tailscale() {
        let easytier = parse_easytier_peers(EASYTIER_CATALOG);
        let tailscale = parse_status(CATALOG);
        let combined = combine_provider_results(vec![easytier.clone(), tailscale]).unwrap();
        assert_eq!(combined.len(), 4);
        assert_eq!(combined[0].source, NetworkSource::EasyTier);
        assert_eq!(combined[2].source, NetworkSource::Tailscale);

        // Tailscale absent does not fail discovery when EasyTier succeeds.
        let easytier_only = combine_provider_results(vec![easytier, Err(DiscoveryError::NotInstalled)]).unwrap();
        assert_eq!(easytier_only.len(), 2);

        // Both absent returns error, prioritizing NotRunning over NotInstalled.
        assert_eq!(
            combine_provider_results(vec![Err(DiscoveryError::NotInstalled), Err(DiscoveryError::NotRunning)]),
            Err(DiscoveryError::NotRunning)
        );
    }

    #[test]
    fn sidebar_omits_saved_dns_or_ip_aliases_and_puts_available_first() {
        let mut snapshot = Snapshot { peers: parse_status(CATALOG).unwrap(), ..Default::default() };
        snapshot.peers[1].state = ServerState::Available;
        assert_eq!(snapshot.sidebar(&[])[0].host, "alpha.test");
        assert_eq!(snapshot.sidebar(&["ZETA.TEST."])[0].host, "alpha.test");
        assert_eq!(snapshot.sidebar(&["100.64.0.2", "alpha.test"]).len(), 0);
        assert!(snapshot.peers[0].matches_host("[fd7a::2]"));
        assert!(!snapshot.peers[0].matches_host("other.test"));
    }

    #[test]
    fn duplicate_dns_entries_are_deterministic_and_unknown_fields_are_tolerated() {
        let json = br#"{"BackendState":"Running","Version":"future","Peer":{
          "z":{"DNSName":"PC.test.","OS":"windows","Online":false},
          "a":{"DNSName":"pc.test.","OS":"windows","Online":true,"Future":true,"TailscaleIPs":null}}}"#;
        let peers = parse_status(json).unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].state, ServerState::Checking);
        assert!(peers[0].addresses.is_empty());
        assert_eq!(parse_status(br#"{"Peer":{"x":{"Online":"invalid"}}}"#), Err(DiscoveryError::UnexpectedOutput));
    }

    #[test]
    fn refresh_coalesces_and_rejects_old_generations_missing_peers_and_late_results() {
        let mut provider = Provider::default();
        let first = provider.begin().unwrap();
        assert_eq!(provider.begin(), None);
        assert!(provider.apply(Event::Catalog(first, parse_status(CATALOG).unwrap())));
        assert!(!provider.apply(Event::Probed { generation: first, host: "alpha.test".into(), available: true, latency_ms: Some(2.0) }));
        assert!(!provider.apply(Event::Probed { generation: first, host: "missing.test".into(), available: true, latency_ms: Some(2.0) }));
        assert!(provider.apply(Event::Probed { generation: first, host: "zeta.test".into(), available: true, latency_ms: Some(3.5) }));
        assert_eq!(provider.snapshot.peers[0].latency_ms, Some(3.5));
        assert!(provider.apply(Event::Finished(first, None)));
        assert!(!provider.apply(Event::Probed { generation: first, host: "zeta.test".into(), available: false, latency_ms: None }));
        let second = provider.begin().unwrap();
        assert_eq!(provider.snapshot.peers[0].state, ServerState::Checking);
        assert!(!provider.apply(Event::Finished(first, Some(DiscoveryError::NotRunning))));
        assert!(provider.apply(Event::Finished(second, Some(DiscoveryError::TimedOut))));
        assert!(provider.snapshot.peers.is_empty());
        assert!(!provider.snapshot.is_refreshing);
        assert_eq!(provider.snapshot.message, Some(DiscoveryError::TimedOut));
    }

    #[test]
    fn empty_catalog_and_worker_failure_always_finish_refreshing() {
        let mut provider = Provider::default();
        let generation = provider.begin().unwrap();
        provider.apply(Event::Finished(generation, None));
        assert_eq!(provider.snapshot.message, Some(DiscoveryError::Empty));
        let job = Job::start(generation, |_| Err(DiscoveryError::NotInstalled), || {}).unwrap();
        let event = job.events.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(event, Event::Finished(_, Some(DiscoveryError::NotInstalled))));
        job.stop();
    }

    #[test]
    fn worker_emits_catalog_then_online_probes_and_completion_without_probing_offline_nodes() {
        let count = Arc::new(AtomicUsize::new(0));
        let counted = count.clone();
        let job = Job::start_multi_with(
            5,
            |_| parse_status(CATALOG),
            move |peer, _| {
                counted.fetch_add(1, Ordering::Relaxed);
                assert_eq!(peer.host, "zeta.test");
                Some(4.2)
            },
            || {},
        )
        .unwrap();
        assert!(matches!(job.events.recv_timeout(Duration::from_secs(2)).unwrap(), Event::Catalog(5, _)));
        assert!(matches!(
            job.events.recv_timeout(Duration::from_secs(2)).unwrap(),
            Event::Probed { generation: 5, available: true, latency_ms: Some(_), .. }
        ));
        assert!(matches!(job.events.recv_timeout(Duration::from_secs(2)).unwrap(), Event::Finished(5, None)));
        assert_eq!(count.load(Ordering::Relaxed), 1);
        job.stop();
    }

    #[test]
    fn tcp_probe_measures_rtt_and_honors_cancellation() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut peer = parse_status(CATALOG).unwrap().remove(0);
        peer.addresses = vec!["127.0.0.2".parse().unwrap(), "127.0.0.1".parse().unwrap()];
        let cancel = AtomicBool::new(false);
        let rtt = probe_peer_rtt(&peer, listener.local_addr().unwrap().port(), Duration::from_millis(500), &cancel);
        assert!(rtt.is_some_and(|ms| ms >= 0.0 && ms < 500.0));
        assert!(probe_peer(&peer, listener.local_addr().unwrap().port(), Duration::from_millis(500), &cancel));
        cancel.store(true, Ordering::Relaxed);
        assert!(!probe_peer(&peer, listener.local_addr().unwrap().port(), Duration::from_millis(500), &cancel));
        assert!(!probe_peer(&peer, 1, Duration::ZERO, &AtomicBool::new(false)));
    }
}
