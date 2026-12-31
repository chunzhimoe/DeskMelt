//! EasyTier CLI JSON output parser (`easytier-cli -o json peer` and `easytier-cli -o json node`).
//!
//! Handles EasyTier v2.3–v2.6 (where `ipv4` carries CIDR like `"10.126.126.2/24"` and `cidr` is absent),
//! v2.7+ (where `cidr` carries CIDR and `ipv4` carries bare IP), and the v2.7+ multi-instance array wrapper
//! `[{"instance_id": ..., "instance_name": ..., "result": ...}]`.

use std::collections::HashSet;
use std::fmt;
use std::net::IpAddr;

use serde::Deserialize;
use serde_json::Value;

use crate::network_policy::Cidr;

/// Error returned when parsing EasyTier CLI JSON output fails.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EasyTierParseError {
    InvalidJson(String),
    UnexpectedShape(String),
}

impl fmt::Display for EasyTierParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidJson(detail) => write!(f, "invalid EasyTier JSON: {detail}"),
            Self::UnexpectedShape(detail) => write!(f, "unexpected EasyTier JSON shape: {detail}"),
        }
    }
}

impl std::error::Error for EasyTierParseError {}

/// Normalized EasyTier routing cost / link mode parsed from the `cost` string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EasyTierConnectionKind {
    Local,
    P2p,
    Relay(u32),
    Ring,
    Unknown(String),
}

impl EasyTierConnectionKind {
    pub fn parse(cost: &str) -> Self {
        let trimmed = cost.trim();
        if trimmed.eq_ignore_ascii_case("local") {
            Self::Local
        } else if trimmed.eq_ignore_ascii_case("p2p") {
            Self::P2p
        } else if trimmed.eq_ignore_ascii_case("ring") {
            Self::Ring
        } else if let Some(inner) = trimmed
            .strip_prefix("relay(")
            .or_else(|| trimmed.strip_prefix("Relay("))
            .and_then(|s| s.strip_suffix(')'))
        {
            let hops = inner.trim().parse::<u32>().unwrap_or(1);
            Self::Relay(hops)
        } else if trimmed.to_ascii_lowercase().starts_with("relay") {
            Self::Relay(1)
        } else {
            Self::Unknown(trimmed.to_string())
        }
    }

    pub fn is_local(&self) -> bool {
        matches!(self, Self::Local)
    }

    /// Concise human-facing connection label for UI badges and tooltips.
    pub fn label(&self) -> String {
        match self {
            Self::Local => "Local".into(),
            Self::P2p => "P2P".into(),
            Self::Relay(hops) if *hops > 1 => format!("Relay ({hops})"),
            Self::Relay(_) => "Relay".into(),
            Self::Ring => "Ring".into(),
            Self::Unknown(raw) if !raw.is_empty() => raw.clone(),
            Self::Unknown(_) => "Unknown".into(),
        }
    }
}

/// One parsed entry from `easytier-cli -o json peer`.
#[derive(Clone, Debug, PartialEq)]
pub struct EasyTierPeer {
    /// Bare IPv4 address with any `/prefix` stripped (empty for no-TUN / foreign relay nodes).
    pub ipv4: String,
    /// Full CIDR string when present (e.g. `"10.126.126.2/24"`).
    pub cidr: Option<String>,
    pub hostname: String,
    /// Raw cost string (`"Local"`, `"p2p"`, `"relay(1)"`, `"ring"`, ...).
    pub cost: String,
    pub connection_kind: EasyTierConnectionKind,
    pub latency_ms: Option<f64>,
    /// Packet loss percentage (e.g. `"0.0%"` -> `Some(0.0)`).
    pub loss_rate: Option<f64>,
    pub tunnel_proto: Option<String>,
    pub nat_type: Option<String>,
    pub id: Option<String>,
    pub version: Option<String>,
}

impl EasyTierPeer {
    pub fn is_local(&self) -> bool {
        self.connection_kind.is_local()
    }

    pub fn is_public_server(&self) -> bool {
        self.hostname.starts_with("PublicServer_")
    }

    /// Parsed network CIDR (e.g. `10.126.126.0/24`), when `cidr` (or bare `ipv4`) is valid.
    pub fn network_cidr(&self) -> Option<Cidr> {
        self.cidr
            .as_deref()
            .and_then(|raw| Cidr::parse(raw).ok())
            .or_else(|| (!self.ipv4.is_empty()).then(|| Cidr::parse(&self.ipv4).ok()).flatten())
    }
}

/// Parsed snapshot of `easytier-cli -o json peer`.
// parity: P-easytier-status
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EasyTierStatus {
    /// The local EasyTier node (`cost == "Local"`), if present.
    pub local_node: Option<EasyTierPeer>,
    /// Connectable remote peers (excludes `Local`, empty/invalid IP, and `PublicServer_*`).
    pub peers: Vec<EasyTierPeer>,
    /// Network CIDRs advertised by local node(s) across all running instances.
    pub local_cidrs: Vec<Cidr>,
}

impl EasyTierStatus {
    /// Bare local IPv4 address if the local node has a TUN IP assigned.
    pub fn local_ipv4(&self) -> Option<&str> {
        self.local_node.as_ref().map(|node| node.ipv4.as_str()).filter(|ip| !ip.is_empty())
    }
}

/// Parsed output of `easytier-cli -o json node`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EasyTierNodeInfo {
    pub peer_id: Option<u32>,
    /// Bare IPv4 address with `/prefix` stripped.
    pub ipv4: Option<String>,
    /// Full CIDR string (e.g. `"10.126.126.1/24"`).
    pub cidr: Option<String>,
    pub proxy_cidrs: Vec<String>,
    pub hostname: String,
    pub instance_id: Option<String>,
    pub version: Option<String>,
}

impl EasyTierNodeInfo {
    /// Parsed network CIDR for the node's own virtual IPv4 subnet.
    pub fn network_cidr(&self) -> Option<Cidr> {
        self.cidr
            .as_deref()
            .and_then(|raw| Cidr::parse(raw).ok())
            .or_else(|| self.ipv4.as_deref().and_then(|raw| Cidr::parse(raw).ok()))
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawPeerItem {
    cidr: Option<String>,
    ipv4: Option<String>,
    hostname: Option<String>,
    cost: Option<String>,
    lat_ms: Option<Value>,
    loss_rate: Option<Value>,
    tunnel_proto: Option<String>,
    nat_type: Option<String>,
    id: Option<Value>,
    version: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawNodeInfo {
    peer_id: Option<Value>,
    ipv4_addr: Option<String>,
    proxy_cidrs: Option<Vec<String>>,
    hostname: Option<String>,
    inst_id: Option<String>,
    version: Option<String>,
}

fn clean_opt(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s != "-")
}

fn value_as_string(value: Option<Value>) -> Option<String> {
    match value? {
        Value::String(s) => clean_opt(Some(s)),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn parse_latency_ms(value: Option<Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64().filter(|v| v.is_finite() && *v >= 0.0),
        Value::String(s) => {
            let trimmed = s.trim().trim_end_matches("ms").trim();
            if trimmed.is_empty() || trimmed == "-" {
                return None;
            }
            trimmed.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)
        }
        _ => None,
    }
}

fn parse_loss_rate(value: Option<Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64().filter(|v| v.is_finite() && *v >= 0.0),
        Value::String(s) => {
            let trimmed = s.trim().trim_end_matches('%').trim();
            if trimmed.is_empty() || trimmed == "-" {
                return None;
            }
            trimmed.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)
        }
        _ => None,
    }
}

fn split_ip_and_cidr(raw_ipv4: Option<&str>, raw_cidr: Option<&str>) -> (String, Option<String>) {
    let raw_ipv4 = raw_ipv4.map(str::trim).filter(|s| !s.is_empty() && *s != "-");
    let raw_cidr = raw_cidr.map(str::trim).filter(|s| !s.is_empty() && *s != "-");

    let bare_ip = raw_ipv4
        .or(raw_cidr)
        .and_then(|s| s.split('/').next())
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "-")
        .unwrap_or("")
        .to_string();

    let cidr = if let Some(c) = raw_cidr {
        Some(c.to_string())
    } else if let Some(v) = raw_ipv4.filter(|s| s.contains('/')) {
        Some(v.to_string())
    } else {
        None
    };

    (bare_ip, cidr)
}

fn convert_raw_peer(raw: RawPeerItem) -> EasyTierPeer {
    let (ipv4, cidr) = split_ip_and_cidr(raw.ipv4.as_deref(), raw.cidr.as_deref());
    let cost = raw.cost.unwrap_or_default().trim().to_string();
    let connection_kind = EasyTierConnectionKind::parse(&cost);
    EasyTierPeer {
        ipv4,
        cidr,
        hostname: raw.hostname.unwrap_or_default().trim().to_string(),
        cost,
        connection_kind,
        latency_ms: parse_latency_ms(raw.lat_ms),
        loss_rate: parse_loss_rate(raw.loss_rate),
        tunnel_proto: clean_opt(raw.tunnel_proto),
        nat_type: clean_opt(raw.nat_type),
        id: value_as_string(raw.id),
        version: clean_opt(raw.version),
    }
}

fn is_multi_instance_wrapper(items: &[Value]) -> bool {
    !items.is_empty()
        && items.iter().all(|item| {
            item.as_object()
                .is_some_and(|obj| obj.contains_key("result") && (obj.contains_key("instance_id") || obj.contains_key("instance_name")))
        })
}

/// Parses `easytier-cli -o json peer` output, unwrapping optional v2.7+ multi-instance arrays.
pub fn parse_peers_json(bytes: &[u8]) -> Result<EasyTierStatus, EasyTierParseError> {
    let root: Value = serde_json::from_slice(bytes).map_err(|e| EasyTierParseError::InvalidJson(e.to_string()))?;
    let Value::Array(items) = root else {
        return Err(EasyTierParseError::UnexpectedShape("expected top-level JSON array".into()));
    };

    let raw_items: Vec<Value> = if is_multi_instance_wrapper(&items) {
        let mut flattened = Vec::new();
        for wrapper in items {
            let Some(result) = wrapper.get("result") else { continue };
            match result {
                Value::Array(inner) => flattened.extend(inner.iter().cloned()),
                Value::Null => {}
                _ => {
                    return Err(EasyTierParseError::UnexpectedShape(
                        "multi-instance peer wrapper 'result' is not an array".into(),
                    ));
                }
            }
        }
        flattened
    } else {
        items
    };

    let mut status = EasyTierStatus::default();
    let mut seen_remote_ips = HashSet::new();

    for value in raw_items {
        if !value.is_object() {
            return Err(EasyTierParseError::UnexpectedShape("expected peer object in array".into()));
        }
        let raw: RawPeerItem =
            serde_json::from_value(value).map_err(|e| EasyTierParseError::UnexpectedShape(e.to_string()))?;
        let peer = convert_raw_peer(raw);
        if peer.is_local() {
            if let Some(net) = peer.network_cidr()
                && !status.local_cidrs.contains(&net)
            {
                status.local_cidrs.push(net);
            }
            let replace_local = status.local_node.as_ref().is_none_or(|existing| existing.ipv4.is_empty() && !peer.ipv4.is_empty());
            if replace_local {
                status.local_node = Some(peer);
            }
            continue;
        }
        if peer.ipv4.is_empty() || peer.is_public_server() || peer.ipv4.parse::<IpAddr>().is_err() {
            continue;
        }
        if seen_remote_ips.insert(peer.ipv4.clone()) {
            status.peers.push(peer);
        }
    }

    Ok(status)
}

/// Parses `easytier-cli -o json node` output, unwrapping optional v2.7+ multi-instance arrays.
pub fn parse_node_json(bytes: &[u8]) -> Result<EasyTierNodeInfo, EasyTierParseError> {
    let root: Value = serde_json::from_slice(bytes).map_err(|e| EasyTierParseError::InvalidJson(e.to_string()))?;
    let node_value = match root {
        Value::Object(_) => root,
        Value::Array(items) => {
            if items.is_empty() {
                return Err(EasyTierParseError::UnexpectedShape("empty multi-instance node array".into()));
            }
            if !is_multi_instance_wrapper(&items) {
                return Err(EasyTierParseError::UnexpectedShape("expected node object or multi-instance wrapper array".into()));
            }
            // Prefer the first instance whose `result` carries a non-empty `ipv4_addr`.
            let picked = items
                .iter()
                .filter_map(|w| w.get("result"))
                .find(|res| {
                    res.get("ipv4_addr")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.trim().is_empty())
                })
                .or_else(|| items.first().and_then(|w| w.get("result")))
                .cloned()
                .ok_or_else(|| EasyTierParseError::UnexpectedShape("missing 'result' in multi-instance node wrapper".into()))?;
            if !picked.is_object() {
                return Err(EasyTierParseError::UnexpectedShape("multi-instance node 'result' is not an object".into()));
            }
            picked
        }
        _ => return Err(EasyTierParseError::UnexpectedShape("expected JSON object or array for node info".into())),
    };

    let raw: RawNodeInfo =
        serde_json::from_value(node_value).map_err(|e| EasyTierParseError::UnexpectedShape(e.to_string()))?;
    let (bare, cidr) = split_ip_and_cidr(raw.ipv4_addr.as_deref(), None);
    let peer_id = match raw.peer_id {
        Some(Value::Number(n)) => n.as_u64().and_then(|v| u32::try_from(v).ok()),
        Some(Value::String(s)) => s.trim().parse::<u32>().ok(),
        _ => None,
    };
    Ok(EasyTierNodeInfo {
        peer_id,
        ipv4: (!bare.is_empty()).then_some(bare),
        cidr: cidr.or_else(|| clean_opt(raw.ipv4_addr)),
        proxy_cidrs: raw.proxy_cidrs.unwrap_or_default(),
        hostname: raw.hostname.unwrap_or_default().trim().to_string(),
        instance_id: clean_opt(raw.inst_id),
        version: clean_opt(raw.version),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PEERS_V27: &[u8] = br#"[
      {
        "cidr": "10.126.126.1/24",
        "ipv4": "10.126.126.1",
        "hostname": "my-mac",
        "cost": "Local",
        "lat_ms": "-",
        "loss_rate": "-",
        "rx_bytes": "-",
        "tx_bytes": "-",
        "tunnel_proto": "-",
        "nat_type": "PortRestricted",
        "id": "2258486380",
        "version": "2.7.2"
      },
      {
        "cidr": "10.126.126.2/24",
        "ipv4": "10.126.126.2",
        "hostname": "win-desktop",
        "cost": "p2p",
        "lat_ms": "12.34",
        "loss_rate": "0.0%",
        "rx_bytes": "4.12 kB",
        "tx_bytes": "4.57 kB",
        "tunnel_proto": "udp,tcp",
        "nat_type": "Restricted",
        "id": "456798304",
        "version": "2.7.2"
      },
      {
        "cidr": "10.126.126.3/24",
        "ipv4": "10.126.126.3",
        "hostname": "office-pc",
        "cost": "relay(2)",
        "lat_ms": "48.5",
        "loss_rate": "1.25%",
        "rx_bytes": "1.0 kB",
        "tx_bytes": "2.0 kB",
        "tunnel_proto": "tcp",
        "nat_type": "Symmetric",
        "id": "999999",
        "version": "2.7.2"
      },
      {
        "cidr": "",
        "ipv4": "",
        "hostname": "PublicServer_hk.easytier.top",
        "cost": "p2p",
        "lat_ms": "22.1",
        "loss_rate": "0.0%",
        "tunnel_proto": "tcp",
        "nat_type": "NoPAT",
        "id": "111",
        "version": "2.7.2"
      },
      {
        "cidr": "10.126.126.99/24",
        "ipv4": "10.126.126.99",
        "hostname": "PublicServer_relay",
        "cost": "p2p",
        "lat_ms": "15.0",
        "loss_rate": "0.0%",
        "tunnel_proto": "tcp",
        "nat_type": "NoPAT",
        "id": "112",
        "version": "2.7.2"
      }
    ]"#;

    const PEERS_V25: &[u8] = br#"[
      {
        "ipv4": "10.144.144.1/24",
        "hostname": "macbook",
        "cost": "Local",
        "lat_ms": "-",
        "loss_rate": "-",
        "tunnel_proto": "-",
        "nat_type": "FullCone",
        "id": "100",
        "version": "2.5.0"
      },
      {
        "ipv4": "10.144.144.2/24",
        "hostname": "gaming-pc",
        "cost": "ring",
        "lat_ms": "0.45",
        "loss_rate": "0.0%",
        "tunnel_proto": "ring",
        "nat_type": "FullCone",
        "id": "200",
        "version": "2.5.0"
      },
      {
        "ipv4": "",
        "hostname": "no-tun-node",
        "cost": "p2p",
        "lat_ms": "5.0",
        "loss_rate": "0.0%"
      }
    ]"#;

    #[test]
    fn parses_v27_peers_and_filters_local_and_public_servers() {
        let status = parse_peers_json(PEERS_V27).unwrap();
        let local = status.local_node.as_ref().unwrap();
        assert_eq!(local.ipv4, "10.126.126.1");
        assert_eq!(local.cidr.as_deref(), Some("10.126.126.1/24"));
        assert_eq!(local.hostname, "my-mac");
        assert!(local.is_local());
        assert_eq!(local.latency_ms, None);
        assert_eq!(local.loss_rate, None);
        assert_eq!(local.tunnel_proto, None);
        assert_eq!(local.nat_type.as_deref(), Some("PortRestricted"));
        assert_eq!(status.local_ipv4(), Some("10.126.126.1"));
        assert_eq!(status.local_cidrs, vec![Cidr::parse("10.126.126.0/24").unwrap()]);

        assert_eq!(status.peers.len(), 2);
        let p0 = &status.peers[0];
        assert_eq!(p0.ipv4, "10.126.126.2");
        assert_eq!(p0.hostname, "win-desktop");
        assert_eq!(p0.connection_kind, EasyTierConnectionKind::P2p);
        assert_eq!(p0.connection_kind.label(), "P2P");
        assert_eq!(p0.latency_ms, Some(12.34));
        assert_eq!(p0.loss_rate, Some(0.0));
        assert_eq!(p0.tunnel_proto.as_deref(), Some("udp,tcp"));

        let p1 = &status.peers[1];
        assert_eq!(p1.ipv4, "10.126.126.3");
        assert_eq!(p1.connection_kind, EasyTierConnectionKind::Relay(2));
        assert_eq!(p1.connection_kind.label(), "Relay (2)");
        assert_eq!(p1.latency_ms, Some(48.5));
        assert_eq!(p1.loss_rate, Some(1.25));
    }

    #[test]
    fn parses_v23_to_v26_cidr_in_ipv4_field() {
        let status = parse_peers_json(PEERS_V25).unwrap();
        assert_eq!(status.local_ipv4(), Some("10.144.144.1"));
        assert_eq!(status.local_cidrs, vec![Cidr::parse("10.144.144.0/24").unwrap()]);
        assert_eq!(status.peers.len(), 1);
        assert_eq!(status.peers[0].ipv4, "10.144.144.2");
        assert_eq!(status.peers[0].cidr.as_deref(), Some("10.144.144.2/24"));
        assert_eq!(status.peers[0].connection_kind, EasyTierConnectionKind::Ring);
        assert_eq!(status.peers[0].latency_ms, Some(0.45));
    }

    #[test]
    fn unwraps_v27_multi_instance_peer_array() {
        let wrapped = br#"[
          {
            "instance_id": "inst-1",
            "instance_name": "home",
            "result": [
              {"cidr": "10.126.126.1/24", "ipv4": "10.126.126.1", "hostname": "me", "cost": "Local", "lat_ms": "-", "loss_rate": "-"},
              {"cidr": "10.126.126.2/24", "ipv4": "10.126.126.2", "hostname": "box-a", "cost": "p2p", "lat_ms": "4.2", "loss_rate": "0.0%"}
            ]
          },
          {
            "instance_id": "inst-2",
            "instance_name": "work",
            "result": [
              {"cidr": "10.144.144.1/24", "ipv4": "10.144.144.1", "hostname": "me-work", "cost": "Local", "lat_ms": "-", "loss_rate": "-"},
              {"cidr": "10.144.144.5/24", "ipv4": "10.144.144.5", "hostname": "box-b", "cost": "relay(1)", "lat_ms": "33.0", "loss_rate": "-"}
            ]
          }
        ]"#;
        let status = parse_peers_json(wrapped).unwrap();
        assert_eq!(status.local_ipv4(), Some("10.126.126.1"));
        assert_eq!(
            status.local_cidrs,
            vec![Cidr::parse("10.126.126.0/24").unwrap(), Cidr::parse("10.144.144.0/24").unwrap()]
        );
        assert_eq!(status.peers.len(), 2);
        assert_eq!(status.peers[0].hostname, "box-a");
        assert_eq!(status.peers[1].hostname, "box-b");
        assert_eq!(status.peers[1].connection_kind, EasyTierConnectionKind::Relay(1));
        assert_eq!(status.peers[1].loss_rate, None);
    }

    #[test]
    fn parses_single_and_multi_instance_node_json() {
        let single = br#"{
          "peer_id": 2258486380,
          "ipv4_addr": "10.126.126.1/24",
          "proxy_cidrs": ["192.168.10.0/24"],
          "hostname": "my-mac",
          "inst_id": "b61c94ff-2a48-4295-a407-aa757e6595c0",
          "version": "2.7.2"
        }"#;
        let node = parse_node_json(single).unwrap();
        assert_eq!(node.peer_id, Some(2258486380));
        assert_eq!(node.ipv4.as_deref(), Some("10.126.126.1"));
        assert_eq!(node.cidr.as_deref(), Some("10.126.126.1/24"));
        assert_eq!(node.network_cidr(), Some(Cidr::parse("10.126.126.0/24").unwrap()));
        assert_eq!(node.proxy_cidrs, vec!["192.168.10.0/24"]);
        assert_eq!(node.hostname, "my-mac");
        assert_eq!(node.instance_id.as_deref(), Some("b61c94ff-2a48-4295-a407-aa757e6595c0"));
        assert_eq!(node.version.as_deref(), Some("2.7.2"));

        let wrapped = br#"[
          {"instance_id": "a", "instance_name": "empty", "result": {"peer_id": 1, "ipv4_addr": "", "hostname": "no-tun"}},
          {"instance_id": "b", "instance_name": "main", "result": {"peer_id": 2, "ipv4_addr": "10.144.144.8/24", "hostname": "win-pc"}}
        ]"#;
        let picked = parse_node_json(wrapped).unwrap();
        assert_eq!(picked.peer_id, Some(2));
        assert_eq!(picked.ipv4.as_deref(), Some("10.144.144.8"));
        assert_eq!(picked.hostname, "win-pc");
    }

    #[test]
    fn handles_empty_and_invalid_json_gracefully() {
        let empty = parse_peers_json(b"[]").unwrap();
        assert!(empty.local_node.is_none());
        assert!(empty.peers.is_empty());

        assert!(matches!(parse_peers_json(b"not json"), Err(EasyTierParseError::InvalidJson(_))));
        assert!(matches!(parse_peers_json(b"{}"), Err(EasyTierParseError::UnexpectedShape(_))));
        assert!(matches!(parse_node_json(b"not json"), Err(EasyTierParseError::InvalidJson(_))));
        assert!(matches!(parse_node_json(b"[]"), Err(EasyTierParseError::UnexpectedShape(_))));
        assert!(matches!(parse_node_json(b"123"), Err(EasyTierParseError::UnexpectedShape(_))));
    }
}
