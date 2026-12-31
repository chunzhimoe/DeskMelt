//! Running the EasyTier command-line interface (`easytier-cli.exe`), shared by the Windows server (subnet discovery,
//! pairing QR resolution, System Information probe) and the Windows client (peer discovery).
//!
//! Every run is bounded by `TIMEOUT` (5 s) and `MAX_OUTPUT` (4 MiB), matching `dm_win::tailscale`.

use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use dm_core::easytier::{EasyTierNodeInfo, EasyTierStatus};
use dm_core::network_policy::{Cidr, is_private_lan_ip, private_interface_cidr};

use crate::tailscale;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Total timeout budget for an EasyTier CLI call (matching `dm_win::tailscale::TIMEOUT`).
pub const TIMEOUT: Duration = tailscale::TIMEOUT;
/// Maximum standard output kept (4 MiB, matching `dm_win::tailscale::MAX_OUTPUT`).
pub const MAX_OUTPUT: u64 = tailscale::MAX_OUTPUT;
/// Default RPC portals probed when none is configured: `easytier-core` daemon (15888) and `easytier-gui` (15999).
pub const DEFAULT_RPC_PORTALS: [&str; 2] = ["127.0.0.1:15888", "127.0.0.1:15999"];

/// Why an EasyTier CLI query produced no usable result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError {
    /// `easytier-cli.exe` was not found in the configured path, `PATH`, or standard install directories.
    NotInstalled,
    /// `easytier-cli.exe` ran, but no EasyTier RPC portal answered.
    NotRunning,
    /// It ran and failed with a detail message, or output could not be parsed.
    Failed(String),
    /// It did not finish within the time limit and was stopped.
    TimedOut,
    /// It wrote more than `MAX_OUTPUT`.
    Oversized,
    /// The caller cancelled it.
    Cancelled,
}

impl std::fmt::Display for RunError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotInstalled => formatter.write_str("EasyTier CLI is not installed"),
            Self::NotRunning => formatter.write_str("EasyTier is not running or RPC portal is unreachable"),
            Self::Failed(message) => write!(formatter, "easytier-cli failed: {message}"),
            Self::TimedOut => formatter.write_str("easytier-cli did not answer in time"),
            Self::Oversized => formatter.write_str("easytier-cli wrote more than expected"),
            Self::Cancelled => formatter.write_str("cancelled"),
        }
    }
}

/// Candidate installation paths for `easytier-cli.exe` on Windows, in search order.
pub fn candidate_paths(configured_path: Option<&str>) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(raw) = configured_path.map(str::trim).filter(|p| !p.is_empty()) {
        candidates.push(PathBuf::from(raw));
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if !dir.as_os_str().is_empty() {
                candidates.push(dir.join("easytier-cli.exe"));
            }
        }
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        candidates.push(PathBuf::from(profile).join("scoop").join("shims").join("easytier-cli.exe"));
    }
    let program_files = std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into());
    candidates.push(PathBuf::from(program_files).join("EasyTier").join("easytier-cli.exe"));
    candidates.push(PathBuf::from(r"C:\easytier\easytier-cli.exe"));
    candidates
}

/// Locates `easytier-cli.exe` using the configured path, `PATH`, Scoop shims, `%ProgramFiles%\EasyTier`, and `C:\easytier`.
pub fn executable(configured_path: Option<&str>) -> Option<PathBuf> {
    candidate_paths(configured_path).into_iter().find(|path| path.is_file())
}

/// Returns the RPC portals to probe: the user-configured portal if non-empty, else `DEFAULT_RPC_PORTALS`.
pub fn portals_to_probe(configured_portal: Option<&str>) -> Vec<String> {
    if let Some(portal) = configured_portal.map(str::trim).filter(|p| !p.is_empty()) {
        vec![portal.to_string()]
    } else {
        DEFAULT_RPC_PORTALS.iter().map(|p| (*p).to_string()).collect()
    }
}

fn map_run_error(error: tailscale::RunError) -> RunError {
    match error {
        tailscale::RunError::NotInstalled => RunError::NotInstalled,
        tailscale::RunError::TimedOut => RunError::TimedOut,
        tailscale::RunError::Oversized => RunError::Oversized,
        tailscale::RunError::Cancelled => RunError::Cancelled,
        tailscale::RunError::Failed(message) => RunError::Failed(message),
    }
}

/// Runs `easytier-cli -p <portal> -o json <subcommand>` across the configured or default RPC portals within `timeout`.
pub fn run_json(
    subcommand: &str,
    configured_cli: Option<&str>,
    configured_portal: Option<&str>,
    timeout: Duration,
    cancelled: Option<&AtomicBool>,
) -> Result<Vec<u8>, RunError> {
    let Some(cli) = executable(configured_cli) else {
        return Err(RunError::NotInstalled);
    };
    run_json_with_executable(&cli, subcommand, configured_portal, timeout, cancelled)
}

/// Runs a specific `easytier-cli` executable against the candidate RPC portals, bounded by `timeout`.
pub fn run_json_with_executable(
    cli: &Path,
    subcommand: &str,
    configured_portal: Option<&str>,
    timeout: Duration,
    cancelled: Option<&AtomicBool>,
) -> Result<Vec<u8>, RunError> {
    let portals = portals_to_probe(configured_portal);
    let started = Instant::now();
    let mut last_error = RunError::NotRunning;

    for (index, portal) in portals.iter().enumerate() {
        if cancelled.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(RunError::Cancelled);
        }
        let Some(remaining) = timeout.checked_sub(started.elapsed()).filter(|d| !d.is_zero()) else {
            return Err(RunError::TimedOut);
        };
        let portals_left = (portals.len() - index) as f64;
        let attempt_timeout = remaining.div_f64(portals_left).max(Duration::from_millis(250)).min(remaining);

        let mut command = Command::new(cli);
        command
            .args(["-p", portal.as_str(), "-o", "json", subcommand])
            .creation_flags(CREATE_NO_WINDOW);

        match tailscale::run_command(command, attempt_timeout, cancelled).map_err(map_run_error) {
            Ok(bytes) => return Ok(bytes),
            Err(RunError::Cancelled) => return Err(RunError::Cancelled),
            Err(RunError::NotInstalled) => return Err(RunError::NotInstalled),
            Err(RunError::Oversized) => return Err(RunError::Oversized),
            Err(RunError::TimedOut) => {
                last_error = RunError::TimedOut;
            }
            Err(RunError::Failed(_)) | Err(RunError::NotRunning) => {
                last_error = RunError::NotRunning;
            }
        }
    }
    Err(last_error)
}

/// Queries `easytier-cli -o json peer` and parses the result.
pub fn peers(
    configured_cli: Option<&str>,
    configured_portal: Option<&str>,
    cancelled: Option<&AtomicBool>,
) -> Result<EasyTierStatus, RunError> {
    let bytes = run_json("peer", configured_cli, configured_portal, TIMEOUT, cancelled)?;
    dm_core::easytier::parse_peers_json(&bytes).map_err(|error| RunError::Failed(error.to_string()))
}

/// Queries `easytier-cli -o json node` and parses the result.
pub fn node(
    configured_cli: Option<&str>,
    configured_portal: Option<&str>,
    cancelled: Option<&AtomicBool>,
) -> Result<EasyTierNodeInfo, RunError> {
    let bytes = run_json("node", configured_cli, configured_portal, TIMEOUT, cancelled)?;
    dm_core::easytier::parse_node_json(&bytes).map_err(|error| RunError::Failed(error.to_string()))
}

/// Summary status shown in Settings › About › System Information.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeStatus {
    Connected { address: String, peer_count: usize },
    NotRunning,
    NotInstalled,
}

/// Probes EasyTier once off the UI thread, degrading gracefully when absent or stopped.
pub fn probe_status(configured_cli: Option<&str>, configured_portal: Option<&str>) -> ProbeStatus {
    match peers(configured_cli, configured_portal, None) {
        Ok(status) => {
            if let Some(ip) = status.local_ipv4() {
                ProbeStatus::Connected { address: ip.to_string(), peer_count: status.peers.len() }
            } else if let Ok(info) = node(configured_cli, configured_portal, None)
                && let Some(ip) = info.ipv4
            {
                ProbeStatus::Connected { address: ip, peer_count: status.peers.len() }
            } else {
                ProbeStatus::NotRunning
            }
        }
        Err(RunError::NotInstalled) => ProbeStatus::NotInstalled,
        Err(_) => ProbeStatus::NotRunning,
    }
}

/// Fast, in-process enumeration of active non-loopback private IPv4 interface CIDRs via Win32 `GetAdaptersAddresses`.
///
/// Used as a fallback in `EasyTier` mode when `easytier-cli.exe` is unavailable (e.g. `easytier-gui` Normal Mode
/// running with in-process Ring RPC) or when EasyTier starts after `deskmelt-server.exe`. Public internet IPs,
/// loopback, link-local (`169.254.0.0/16`), and benchmark (`198.18.0.0/15`) ranges are strictly rejected.
pub fn active_private_interface_cidrs() -> Vec<Cidr> {
    use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
    use windows::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses,
        IP_ADAPTER_ADDRESSES_LH,
    };
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 16 * 1024;
    let mut buf = vec![0u8; size as usize];

    for _ in 0..2 {
        let status = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_INET.0),
                flags,
                None,
                Some(buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>()),
                &mut size,
            )
        };
        if status == ERROR_BUFFER_OVERFLOW.0 {
            buf.resize(size as usize, 0);
            continue;
        }
        if status != NO_ERROR.0 {
            return Vec::new();
        }

        let mut cidrs = Vec::new();
        let mut adapter_ptr = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while !adapter_ptr.is_null() {
            let adapter = unsafe { &*adapter_ptr };
            if adapter.OperStatus == IfOperStatusUp {
                let mut unicast_ptr = adapter.FirstUnicastAddress;
                while !unicast_ptr.is_null() {
                    let unicast = unsafe { &*unicast_ptr };
                    let sockaddr = unicast.Address.lpSockaddr;
                    if !sockaddr.is_null() && unsafe { (*sockaddr).sa_family } == AF_INET {
                        let sin = unsafe { &*sockaddr.cast::<SOCKADDR_IN>() };
                        let b = unsafe { sin.sin_addr.S_un.S_un_b };
                        let ip = Ipv4Addr::new(b.s_b1, b.s_b2, b.s_b3, b.s_b4);
                        if let Some(cidr) = private_interface_cidr(ip, unicast.OnLinkPrefixLength)
                            && !cidrs.contains(&cidr)
                        {
                            cidrs.push(cidr);
                        }
                    }
                    unicast_ptr = unicast.Next;
                }
            }
            adapter_ptr = adapter.Next;
        }
        return cidrs;
    }

    Vec::new()
}

/// Best-effort local private IPv4 address fallback via OS routing table (sends zero packets).
/// Useful when `easytier-gui` runs in Normal Mode without an open TCP RPC portal or in LAN mode.
pub fn local_private_ipv4() -> Option<Ipv4Addr> {
    // Try common EasyTier virtual subnets first, then general private/default route targets.
    const TARGETS: [&str; 4] = ["10.126.126.1:80", "10.144.144.1:80", "192.168.1.1:80", "198.51.100.1:80"];
    for target in TARGETS {
        let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else { continue };
        if socket.connect(target).is_err() {
            continue;
        }
        if let Ok(local) = socket.local_addr()
            && let IpAddr::V4(v4) = local.ip()
            && !v4.is_loopback()
            && !v4.is_unspecified()
            && is_private_lan_ip(IpAddr::V4(v4))
        {
            return Some(v4);
        }
    }
    None
}
