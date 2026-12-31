//! Network access policy and CIDR matching (`DMTransport/NetworkAccessPolicy.swift` on Apple).
//!
//! Replaces the Tailscale-only remote address gate with four explicit modes (`Tailscale`, `EasyTier`, `Lan`, `Custom`)
//! while keeping `dm_core::address::is_allowed` (`P-remote-address`) intact for backward compatibility.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::address;

/// Default EasyTier virtual subnets used when neither dynamic EasyTier CIDRs nor user-configured `allowed_cidrs`
/// are present: EasyTier's own DHCP bootstrap subnet (`10.126.126.0/24`) and the common documented convention
/// (`10.144.144.0/24`).
pub const DEFAULT_EASYTIER_CIDR_STRS: [&str; 2] = ["10.126.126.0/24", "10.144.144.0/24"];

/// Controls which remote IP ranges the server accepts connections from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkAccessMode {
    /// Loopback + Tailscale CGNAT (`100.64.0.0/10`) + Tailscale ULA (`fd7a:115c:a1e0::/48`).
    Tailscale,
    /// Loopback + active EasyTier subnets + `allowed_cidrs` (falling back to default EasyTier subnets when both
    /// are empty), plus optional Tailscale ranges when `allow_tailscale_alongside` is true.
    #[default]
    #[serde(rename = "easytier")]
    EasyTier,
    /// Loopback + RFC1918 + CGNAT + IPv6 ULA/link-local + `allowed_cidrs` (never public internet IPs by default).
    Lan,
    /// Loopback + strictly `allowed_cidrs`.
    Custom,
}

impl NetworkAccessMode {
    /// All modes in UI dropdown order.
    pub const ALL: [Self; 4] = [Self::EasyTier, Self::Tailscale, Self::Lan, Self::Custom];

    /// Stable serialized identifier matching Swift (`easytier`, `tailscale`, `lan`, `custom`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tailscale => "tailscale",
            Self::EasyTier => "easytier",
            Self::Lan => "lan",
            Self::Custom => "custom",
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&mode| mode == self).unwrap_or(0)
    }

    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }
}

impl FromStr for NetworkAccessMode {
    type Err = String;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        match input.trim().to_ascii_lowercase().as_str() {
            "tailscale" => Ok(Self::Tailscale),
            "easytier" | "easy_tier" => Ok(Self::EasyTier),
            "lan" => Ok(Self::Lan),
            "custom" => Ok(Self::Custom),
            other => Err(format!("unknown network access mode: {other}")),
        }
    }
}

impl fmt::Display for NetworkAccessMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned when parsing a CIDR string fails.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CidrParseError {
    Empty,
    InvalidFormat,
    InvalidAddress,
    InvalidPrefix,
    PrefixOutOfRange { prefix: u8, max: u8 },
}

impl fmt::Display for CidrParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("empty CIDR"),
            Self::InvalidFormat => f.write_str("invalid CIDR format"),
            Self::InvalidAddress => f.write_str("invalid IP address in CIDR"),
            Self::InvalidPrefix => f.write_str("invalid prefix length in CIDR"),
            Self::PrefixOutOfRange { prefix, max } => write!(f, "prefix length {prefix} exceeds maximum {max}"),
        }
    }
}

impl std::error::Error for CidrParseError {}

/// An IPv4 or IPv6 CIDR block (e.g. `10.144.144.0/24` or `fd6b:8c2d:91e4::/64`).
///
/// Bare IP addresses are accepted as `/32` (IPv4) or `/128` (IPv6). IPv4-mapped IPv6 addresses
/// (`::ffff:a.b.c.d` bare or with prefix `96..=128`) are normalized to IPv4 so dual-stack sockets match consistently.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cidr {
    V4 { network: u32, prefix_len: u8 },
    V6 { network: u128, prefix_len: u8 },
}

impl Cidr {
    /// Parses `"10.144.144.0/24"`, bare IPv4/IPv6 (`"10.144.144.1"`, `"::1"`), or IPv4-mapped IPv6.
    pub fn parse(input: &str) -> Result<Self, CidrParseError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(CidrParseError::Empty);
        }
        let mut parts = trimmed.split('/');
        let addr_part = parts.next().ok_or(CidrParseError::InvalidFormat)?;
        let prefix_part = parts.next();
        if parts.next().is_some() {
            return Err(CidrParseError::InvalidFormat);
        }
        let parsed_ip: IpAddr = addr_part.parse().map_err(|_| CidrParseError::InvalidAddress)?;
        match prefix_part {
            None => match address::unmapped(parsed_ip) {
                IpAddr::V4(v4) => Ok(Self::v4(v4, 32).expect("32 <= 32")),
                IpAddr::V6(v6) => Ok(Self::v6(v6, 128).expect("128 <= 128")),
            },
            Some(prefix_str) => {
                if prefix_str.is_empty() || !prefix_str.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(CidrParseError::InvalidPrefix);
                }
                let prefix_u16: u16 = prefix_str.parse().map_err(|_| CidrParseError::InvalidPrefix)?;
                match parsed_ip {
                    IpAddr::V4(v4) => {
                        if prefix_u16 > 32 {
                            return Err(CidrParseError::PrefixOutOfRange {
                                prefix: prefix_u16.min(u16::from(u8::MAX)) as u8,
                                max: 32,
                            });
                        }
                        Ok(Self::v4(v4, prefix_u16 as u8).expect("validated <= 32"))
                    }
                    IpAddr::V6(v6) => {
                        if prefix_u16 > 128 {
                            return Err(CidrParseError::PrefixOutOfRange {
                                prefix: prefix_u16.min(u16::from(u8::MAX)) as u8,
                                max: 128,
                            });
                        }
                        let prefix = prefix_u16 as u8;
                        if let Some(mapped_v4) = v6.to_ipv4_mapped()
                            && prefix >= 96
                        {
                            return Ok(Self::v4(mapped_v4, prefix - 96).expect("validated <= 32"));
                        }
                        Ok(Self::v6(v6, prefix).expect("validated <= 128"))
                    }
                }
            }
        }
    }

    pub const fn v4(addr: Ipv4Addr, prefix_len: u8) -> Option<Self> {
        if prefix_len > 32 {
            return None;
        }
        let mask = v4_mask(prefix_len);
        Some(Self::V4 { network: u32::from_be_bytes(addr.octets()) & mask, prefix_len })
    }

    pub const fn v6(addr: Ipv6Addr, prefix_len: u8) -> Option<Self> {
        if prefix_len > 128 {
            return None;
        }
        let mask = v6_mask(prefix_len);
        Some(Self::V6 { network: u128::from_be_bytes(addr.octets()) & mask, prefix_len })
    }

    pub fn network_ip(&self) -> IpAddr {
        match *self {
            Self::V4 { network, .. } => IpAddr::V4(Ipv4Addr::from(network)),
            Self::V6 { network, .. } => IpAddr::V6(Ipv6Addr::from(network)),
        }
    }

    pub const fn prefix_len(&self) -> u8 {
        match *self {
            Self::V4 { prefix_len, .. } | Self::V6 { prefix_len, .. } => prefix_len,
        }
    }

    /// Returns whether `ip` (after normalizing IPv4-mapped IPv6 via `address::unmapped`) lies within this CIDR.
    pub fn contains(&self, ip: IpAddr) -> bool {
        let normalized = address::unmapped(ip);
        match (*self, normalized) {
            (Self::V4 { network, prefix_len }, IpAddr::V4(v4)) => {
                (u32::from_be_bytes(v4.octets()) & v4_mask(prefix_len)) == network
            }
            (Self::V6 { network, prefix_len }, IpAddr::V6(v6)) => {
                (u128::from_be_bytes(v6.octets()) & v6_mask(prefix_len)) == network
            }
            _ => false,
        }
    }
}

const fn v4_mask(prefix_len: u8) -> u32 {
    if prefix_len == 0 { 0 } else { u32::MAX << (32 - prefix_len) }
}

const fn v6_mask(prefix_len: u8) -> u128 {
    if prefix_len == 0 { 0 } else { u128::MAX << (128 - prefix_len) }
}

impl FromStr for Cidr {
    type Err = CidrParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl fmt::Display for Cidr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.network_ip(), self.prefix_len())
    }
}

/// Default EasyTier CIDRs (`10.126.126.0/24`, `10.144.144.0/24`).
pub fn default_easytier_cidrs() -> [Cidr; 2] {
    [
        Cidr::v4(Ipv4Addr::new(10, 126, 126, 0), 24).expect("valid"),
        Cidr::v4(Ipv4Addr::new(10, 144, 144, 0), 24).expect("valid"),
    ]
}

/// Validates a local interface IPv4 address + prefix length and returns a clamped private CIDR (`/16`..=`/32`).
///
/// Accepts strictly RFC1918 (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`) and CGNAT (`100.64.0.0/10`);
/// rejects loopback (`127.0.0.0/8`), link-local (`169.254.0.0/16`), benchmark (`198.18.0.0/15`), unspecified,
/// multicast, broadcast, and all public internet IPs.
pub fn private_interface_cidr(ip: Ipv4Addr, prefix_len: u8) -> Option<Cidr> {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_link_local() || ip.is_multicast() || ip.is_broadcast() {
        return None;
    }
    let [a, b, ..] = ip.octets();
    let is_rfc1918_or_cgnat = a == 10
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 100 && (b & 0xC0) == 64);
    if !is_rfc1918_or_cgnat {
        return None;
    }
    Cidr::v4(ip, prefix_len.clamp(16, 32))
}

/// Returns whether `ip` (already unmapped) is in RFC1918, CGNAT (`100.64.0.0/10`), IPv6 ULA (`fc00::/7`),
/// or IPv6 link-local (`fe80::/10`). Public internet IPs always return `false`.
pub fn is_private_lan_ip(ip: IpAddr) -> bool {
    match address::unmapped(ip) {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            // 10.0.0.0/8
            a == 10
                // 172.16.0.0/12
                || (a == 172 && (16..=31).contains(&b))
                // 192.168.0.0/16
                || (a == 192 && b == 168)
                // 100.64.0.0/10 (CGNAT / Tailscale / EasyTier carrier-grade private)
                || (a == 100 && (b & 0xC0) == 64)
        }
        IpAddr::V6(v6) => {
            let [a, b, ..] = v6.octets();
            // fc00::/7 (Unique Local Addresses, includes Tailscale fd7a:... and EasyTier fd6b:...)
            (a & 0xFE) == 0xFC
                // fe80::/10 (Link-Local)
                || (a == 0xFE && (b & 0xC0) == 0x80)
        }
    }
}

/// Policy deciding whether a remote IP address is allowed to connect to the server.
// parity: P-network-policy
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkPolicy {
    pub mode: NetworkAccessMode,
    pub allowed_cidrs: Vec<Cidr>,
    pub dynamic_easytier_cidrs: Vec<Cidr>,
    pub allow_tailscale_alongside: bool,
}

impl Default for NetworkPolicy {
    fn default() -> Self {
        Self {
            mode: NetworkAccessMode::EasyTier,
            allowed_cidrs: Vec::new(),
            dynamic_easytier_cidrs: Vec::new(),
            allow_tailscale_alongside: false,
        }
    }
}

impl NetworkPolicy {
    pub fn tailscale() -> Self {
        Self { mode: NetworkAccessMode::Tailscale, ..Default::default() }
    }

    pub fn easytier(dynamic_easytier_cidrs: Vec<Cidr>, allowed_cidrs: Vec<Cidr>, allow_tailscale_alongside: bool) -> Self {
        Self {
            mode: NetworkAccessMode::EasyTier,
            allowed_cidrs,
            dynamic_easytier_cidrs,
            allow_tailscale_alongside,
        }
    }

    pub fn lan(allowed_cidrs: Vec<Cidr>) -> Self {
        Self { mode: NetworkAccessMode::Lan, allowed_cidrs, ..Default::default() }
    }

    pub fn custom(allowed_cidrs: Vec<Cidr>) -> Self {
        Self { mode: NetworkAccessMode::Custom, allowed_cidrs, ..Default::default() }
    }

    /// Parses valid CIDR strings (skipping any malformed entries so a single bad line never panics the listener).
    pub fn from_strings(
        mode: NetworkAccessMode,
        allowed_cidrs: &[String],
        dynamic_easytier_cidrs: Vec<Cidr>,
        allow_tailscale_alongside: bool,
    ) -> Self {
        let parsed = allowed_cidrs.iter().filter_map(|raw| Cidr::parse(raw).ok()).collect();
        Self { mode, allowed_cidrs: parsed, dynamic_easytier_cidrs, allow_tailscale_alongside }
    }

    /// Whether `ip` is permitted by this policy. Loopback is always permitted; IPv4-mapped IPv6 addresses are
    /// normalized via `address::unmapped` before evaluation.
    pub fn is_allowed(&self, ip: IpAddr) -> bool {
        let normalized = address::unmapped(ip);
        if address::is_loopback(normalized) {
            return true;
        }
        match self.mode {
            NetworkAccessMode::Tailscale => address::is_allowed(normalized),
            NetworkAccessMode::EasyTier => {
                if self.allow_tailscale_alongside && address::is_allowed(normalized) {
                    return true;
                }
                if self.dynamic_easytier_cidrs.is_empty() && self.allowed_cidrs.is_empty() {
                    default_easytier_cidrs().iter().any(|cidr| cidr.contains(normalized))
                } else {
                    self.dynamic_easytier_cidrs.iter().any(|cidr| cidr.contains(normalized))
                        || self.allowed_cidrs.iter().any(|cidr| cidr.contains(normalized))
                }
            }
            NetworkAccessMode::Lan => {
                is_private_lan_ip(normalized) || self.allowed_cidrs.iter().any(|cidr| cidr.contains(normalized))
            }
            NetworkAccessMode::Custom => self.allowed_cidrs.iter().any(|cidr| cidr.contains(normalized)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn mode_serde_uses_exact_canonical_names() {
        for (mode, expected) in [
            (NetworkAccessMode::Tailscale, "\"tailscale\""),
            (NetworkAccessMode::EasyTier, "\"easytier\""),
            (NetworkAccessMode::Lan, "\"lan\""),
            (NetworkAccessMode::Custom, "\"custom\""),
        ] {
            let json = serde_json::to_string(&mode).unwrap();
            assert_eq!(json, expected);
            let parsed: NetworkAccessMode = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, mode);
            assert_eq!(NetworkAccessMode::from_str(mode.as_str()).unwrap(), mode);
        }
        assert_eq!(NetworkAccessMode::default(), NetworkAccessMode::EasyTier);
    }

    #[test]
    fn cidr_parses_prefixes_bare_ips_and_ipv4_mapped_v6() {
        let net = Cidr::parse("10.144.144.5/24").unwrap();
        assert_eq!(net.to_string(), "10.144.144.0/24");
        assert!(net.contains(ip("10.144.144.1")));
        assert!(net.contains(ip("10.144.144.254")));
        assert!(net.contains(ip("::ffff:10.144.144.42")));
        assert!(!net.contains(ip("10.144.145.1")));
        assert!(!net.contains(ip("::1")));

        // Bare IPv4 /32 and bare IPv6 /128
        let host_v4 = Cidr::parse("10.126.126.7").unwrap();
        assert_eq!(host_v4.to_string(), "10.126.126.7/32");
        assert!(host_v4.contains(ip("10.126.126.7")));
        assert!(host_v4.contains(ip("::ffff:10.126.126.7")));
        assert!(!host_v4.contains(ip("10.126.126.8")));

        let host_v6 = Cidr::parse("fd6b:8c2d:91e4::1").unwrap();
        assert_eq!(host_v6.to_string(), "fd6b:8c2d:91e4::1/128");
        assert!(host_v6.contains(ip("fd6b:8c2d:91e4::1")));
        assert!(!host_v6.contains(ip("fd6b:8c2d:91e4::2")));

        // IPv6 subnet
        let net_v6 = Cidr::parse("fd6b:8c2d:91e4::abcd/64").unwrap();
        assert_eq!(net_v6.to_string(), "fd6b:8c2d:91e4::/64");
        assert!(net_v6.contains(ip("fd6b:8c2d:91e4::1")));
        assert!(!net_v6.contains(ip("fd6b:8c2d:91e5::1")));

        // IPv4-mapped IPv6 CIDR normalized to IPv4
        let mapped = Cidr::parse("::ffff:10.144.144.0/120").unwrap();
        assert_eq!(mapped.to_string(), "10.144.144.0/24");
        assert!(mapped.contains(ip("10.144.144.99")));

        // Prefix 0 matches everything of that family
        let all_v4 = Cidr::parse("0.0.0.0/0").unwrap();
        assert!(all_v4.contains(ip("8.8.8.8")));
        assert!(!all_v4.contains(ip("2001:db8::1")));

        let all_v6 = Cidr::parse("::/0").unwrap();
        assert!(all_v6.contains(ip("2001:db8::1")));
        assert!(!all_v6.contains(ip("8.8.8.8")));
    }

    #[test]
    fn cidr_rejects_invalid_inputs() {
        for bad in [
            "",
            "   ",
            "not-an-ip",
            "10.0.0.1/33",
            "10.0.0.1/128",
            "10.0.0.1/-1",
            "10.0.0.1/+24",
            "10.0.0.1/",
            "10.0.0.1/abc",
            "10.0.0.1/24/8",
            "::1/129",
            "fd00::1/200",
            "10.0.0.999/24",
        ] {
            assert!(Cidr::parse(bad).is_err(), "expected error for {bad:?}");
        }
    }

    #[test]
    fn tailscale_mode_matches_legacy_remote_address_policy() {
        let policy = NetworkPolicy::tailscale();
        for addr in [
            "127.0.0.1",
            "127.0.0.9",
            "::1",
            "::ffff:127.0.0.1",
            "100.64.0.1",
            "100.127.255.255",
            "::ffff:100.100.1.1",
            "fd7a:115c:a1e0::1",
        ] {
            assert!(policy.is_allowed(ip(addr)), "tailscale should allow {addr}");
        }
        for addr in [
            "10.126.126.2",
            "10.144.144.2",
            "192.168.1.10",
            "100.63.255.255",
            "100.128.0.1",
            "8.8.8.8",
            "fe80::1",
            "2001:db8::1",
        ] {
            assert!(!policy.is_allowed(ip(addr)), "tailscale should reject {addr}");
        }
    }

    #[test]
    fn easytier_mode_defaults_dynamic_custom_and_alongside_tailscale() {
        // Default fallback when both dynamic and allowed CIDRs are empty
        let default_et = NetworkPolicy::default();
        assert!(default_et.is_allowed(ip("127.0.0.1")));
        assert!(default_et.is_allowed(ip("::1")));
        assert!(default_et.is_allowed(ip("10.126.126.2")));
        assert!(default_et.is_allowed(ip("::ffff:10.126.126.2")));
        assert!(default_et.is_allowed(ip("10.144.144.9")));
        assert!(!default_et.is_allowed(ip("10.0.0.5")));
        assert!(!default_et.is_allowed(ip("192.168.1.5")));
        assert!(!default_et.is_allowed(ip("100.64.0.5")));
        assert!(!default_et.is_allowed(ip("8.8.8.8")));

        // Dynamic EasyTier CIDR overrides defaults
        let dynamic = NetworkPolicy::easytier(vec![Cidr::parse("10.42.0.0/24").unwrap()], vec![], false);
        assert!(dynamic.is_allowed(ip("10.42.0.94")));
        assert!(!dynamic.is_allowed(ip("10.126.126.2")));
        assert!(!dynamic.is_allowed(ip("100.64.0.2")));

        // Alongside Tailscale enabled
        let dual = NetworkPolicy::easytier(
            vec![Cidr::parse("10.42.0.0/24").unwrap()],
            vec![Cidr::parse("192.168.50.0/24").unwrap()],
            true,
        );
        assert!(dual.is_allowed(ip("10.42.0.94")));
        assert!(dual.is_allowed(ip("192.168.50.10")));
        assert!(dual.is_allowed(ip("100.64.0.2")));
        assert!(dual.is_allowed(ip("fd7a:115c:a1e0::5")));
        assert!(!dual.is_allowed(ip("8.8.8.8")));
        assert!(!dual.is_allowed(ip("1.1.1.1")));
    }

    #[test]
    fn lan_mode_allows_private_ranges_and_rejects_public_internet() {
        let lan = NetworkPolicy::lan(vec![]);
        for addr in [
            "127.0.0.1",
            "::1",
            "::ffff:127.0.0.1",
            "10.0.0.1",
            "10.126.126.2",
            "10.255.255.254",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.0.1",
            "192.168.255.254",
            "::ffff:192.168.1.50",
            "100.64.0.1",
            "100.127.255.254",
            "fc00::1",
            "fd6b:8c2d:91e4::1",
            "fd7a:115c:a1e0::1",
            "fe80::1",
            "febf::1",
        ] {
            assert!(lan.is_allowed(ip(addr)), "lan should allow {addr}");
        }
        for public in [
            "8.8.8.8",
            "1.1.1.1",
            "9.255.255.255",
            "11.0.0.1",
            "172.15.255.255",
            "172.32.0.1",
            "192.167.1.1",
            "192.169.1.1",
            "100.63.255.255",
            "100.128.0.1",
            "203.0.113.10",
            "::ffff:8.8.8.8",
            "2001:db8::1",
            "2606:4700:4700::1111",
            "fec0::1",
        ] {
            assert!(!lan.is_allowed(ip(public)), "lan must reject public IP {public}");
        }
    }

    #[test]
    fn custom_mode_allows_only_loopback_and_explicit_cidrs() {
        let empty = NetworkPolicy::custom(vec![]);
        assert!(empty.is_allowed(ip("127.0.0.1")));
        assert!(empty.is_allowed(ip("::1")));
        assert!(!empty.is_allowed(ip("10.126.126.2")));
        assert!(!empty.is_allowed(ip("100.64.0.2")));
        assert!(!empty.is_allowed(ip("192.168.1.2")));

        let strict = NetworkPolicy::custom(vec![Cidr::parse("10.200.0.0/24").unwrap(), Cidr::parse("192.168.99.5").unwrap()]);
        assert!(strict.is_allowed(ip("127.0.0.1")));
        assert!(strict.is_allowed(ip("10.200.0.42")));
        assert!(strict.is_allowed(ip("::ffff:10.200.0.42")));
        assert!(strict.is_allowed(ip("192.168.99.5")));
        assert!(!strict.is_allowed(ip("192.168.99.6")));
        assert!(!strict.is_allowed(ip("10.126.126.2")));
        assert!(!strict.is_allowed(ip("8.8.8.8")));
    }

    #[test]
    fn private_interface_cidr_accepts_private_subnets_and_rejects_public_and_special() {
        assert_eq!(
            private_interface_cidr(Ipv4Addr::new(10, 42, 0, 94), 24),
            Some(Cidr::parse("10.42.0.0/24").unwrap())
        );
        assert_eq!(
            private_interface_cidr(Ipv4Addr::new(192, 168, 66, 2), 24),
            Some(Cidr::parse("192.168.66.0/24").unwrap())
        );
        assert_eq!(
            private_interface_cidr(Ipv4Addr::new(192, 168, 100, 1), 24),
            Some(Cidr::parse("192.168.100.0/24").unwrap())
        );
        assert_eq!(
            private_interface_cidr(Ipv4Addr::new(172, 20, 10, 5), 24),
            Some(Cidr::parse("172.20.10.0/24").unwrap())
        );
        // Prefix shorter than /16 is clamped to /16 so a broad mask never over-exposes.
        assert_eq!(
            private_interface_cidr(Ipv4Addr::new(100, 64, 5, 9), 10),
            Some(Cidr::parse("100.64.0.0/16").unwrap())
        );
        assert_eq!(
            private_interface_cidr(Ipv4Addr::new(10, 144, 144, 7), 32),
            Some(Cidr::parse("10.144.144.7/32").unwrap())
        );
        for (addr, prefix) in [
            (Ipv4Addr::new(8, 8, 8, 8), 24),
            (Ipv4Addr::new(1, 1, 1, 1), 24),
            (Ipv4Addr::new(127, 0, 0, 1), 8),
            (Ipv4Addr::new(169, 254, 1, 2), 16),
            (Ipv4Addr::new(198, 18, 0, 1), 15),
            (Ipv4Addr::new(0, 0, 0, 0), 0),
            (Ipv4Addr::new(224, 0, 0, 1), 24),
        ] {
            assert_eq!(private_interface_cidr(addr, prefix), None, "must reject {addr}/{prefix}");
        }
    }
}
