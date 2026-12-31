import Darwin
import Foundation
import Network

/// Controls which remote IP ranges the server accepts connections from.
public enum NetworkAccessMode: String, Codable, Sendable, Equatable, Hashable, CaseIterable {
    /// Loopback and Tailscale (`100.64.0.0/10`, `fd7a:115c:a1e0::/48`) only.
    case tailscale
    /// Loopback, active EasyTier virtual subnet(s) / allowed CIDRs (with fallback defaults), and optional Tailscale.
    case easytier
    /// Loopback and private LAN / CGNAT / ULA / link-local ranges (+ allowed CIDRs), never public internet IPs by default.
    case lan
    /// Loopback and strictly the configured `allowedCidrs`.
    case custom
}

/// An IPv4 or IPv6 CIDR prefix (e.g. `10.144.144.0/24`, `fd6b:8c2d:91e4::/64`, or bare IP as `/32` or `/128`).
public struct CIDRPrefix: Sendable, Equatable, Hashable, CustomStringConvertible, Codable {
    public enum Family: Sendable, Equatable, Hashable {
        case ipv4
        case ipv6
    }

    public let family: Family
    /// Canonical network address bytes (4 for IPv4, 16 for IPv6), with host bits zeroed.
    public let networkBytes: [UInt8]
    public let prefixLength: UInt8

    public init?(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        // Reject zone IDs inside CIDR definitions.
        guard !trimmed.contains("%") else { return nil }

        let parts = trimmed.split(separator: "/", omittingEmptySubsequences: false)
        guard parts.count == 1 || parts.count == 2 else { return nil }

        let ipPart = String(parts[0])
        guard !ipPart.isEmpty else { return nil }

        let explicitPrefix: UInt8?
        if parts.count == 2 {
            let prefixPart = String(parts[1])
            guard !prefixPart.isEmpty,
                  prefixPart.allSatisfy({ $0.isASCII && $0.isNumber }),
                  let parsed = UInt8(prefixPart)
            else {
                return nil
            }
            explicitPrefix = parsed
        } else {
            explicitPrefix = nil
        }

        if let v4 = Self.parseIPv4Bytes(ipPart) {
            let length = explicitPrefix ?? 32
            guard length <= 32 else { return nil }
            self.family = .ipv4
            self.networkBytes = Self.mask(bytes: v4, prefixLength: length)
            self.prefixLength = length
            return
        }

        if let v6 = Self.parseIPv6Bytes(ipPart) {
            let length = explicitPrefix ?? 128
            guard length <= 128 else { return nil }
            // Normalize IPv4-mapped IPv6 prefixes (::ffff:a.b.c.d/96..128) to IPv4.
            if Self.isIPv4Mapped(v6), length >= 96 {
                let v4Length = length - 96
                self.family = .ipv4
                self.networkBytes = Self.mask(bytes: Array(v6.suffix(4)), prefixLength: v4Length)
                self.prefixLength = v4Length
                return
            }
            self.family = .ipv6
            self.networkBytes = Self.mask(bytes: v6, prefixLength: length)
            self.prefixLength = length
            return
        }

        return nil
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        let raw = try container.decode(String.self)
        guard let parsed = CIDRPrefix(raw) else {
            throw DecodingError.dataCorruptedError(in: container, debugDescription: "Invalid CIDR prefix: \(raw)")
        }
        self = parsed
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(description)
    }

    public var description: String {
        switch family {
        case .ipv4:
            let ip = networkBytes.map(String.init).joined(separator: ".")
            return "\(ip)/\(prefixLength)"
        case .ipv6:
            var addr = in6_addr()
            withUnsafeMutableBytes(of: &addr) { raw in
                raw.copyBytes(from: networkBytes)
            }
            var buffer = [CChar](repeating: 0, count: Int(INET6_ADDRSTRLEN))
            let formatted = inet_ntop(AF_INET6, &addr, &buffer, socklen_t(INET6_ADDRSTRLEN))
                .map { String(cString: $0) } ?? "::"
            return "\(formatted)/\(prefixLength)"
        }
    }

    /// Whether the IP string (with IPv4-mapped IPv6 normalized to IPv4) falls inside this CIDR.
    public func contains(_ ip: String) -> Bool {
        guard let parsed = Self.parseNormalizedIP(ip) else { return false }
        return contains(parsed)
    }

    func contains(_ address: NormalizedIP) -> Bool {
        switch (family, address) {
        case (.ipv4, .ipv4(let bytes)):
            return Self.matches(address: bytes, network: networkBytes, prefixLength: prefixLength)
        case (.ipv6, .ipv6(let bytes)):
            return Self.matches(address: bytes, network: networkBytes, prefixLength: prefixLength)
        default:
            return false
        }
    }

    enum NormalizedIP: Equatable, Sendable {
        case ipv4([UInt8])
        case ipv6([UInt8])
    }

    static func parseNormalizedIP(_ ip: String) -> NormalizedIP? {
        let trimmed = ip.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        // Strip optional IPv6 zone identifier (e.g. fe80::1%en0).
        let bare = trimmed.split(separator: "%", maxSplits: 1, omittingEmptySubsequences: false).first.map(String.init) ?? trimmed
        if let v4 = parseIPv4Bytes(bare) {
            return .ipv4(v4)
        }
        if let v6 = parseIPv6Bytes(bare) {
            if isIPv4Mapped(v6) {
                return .ipv4(Array(v6.suffix(4)))
            }
            return .ipv6(v6)
        }
        return nil
    }

    static func normalizedIP(of endpoint: NWEndpoint) -> NormalizedIP? {
        guard case .hostPort(let host, _) = endpoint else { return nil }
        switch host {
        case .ipv4(let address):
            let bytes = [UInt8](address.rawValue)
            return bytes.count == 4 ? .ipv4(bytes) : nil
        case .ipv6(let address):
            let bytes = [UInt8](address.rawValue)
            guard bytes.count == 16 else { return nil }
            if isIPv4Mapped(bytes) {
                return .ipv4(Array(bytes.suffix(4)))
            }
            return .ipv6(bytes)
        default:
            return nil
        }
    }

    static func isIPv4Mapped(_ v6: [UInt8]) -> Bool {
        v6.count == 16 && v6.prefix(10).allSatisfy({ $0 == 0 }) && v6[10] == 0xFF && v6[11] == 0xFF
    }

    private static func parseIPv4Bytes(_ text: String) -> [UInt8]? {
        guard text.utf8.allSatisfy({ ($0 >= 48 && $0 <= 57) || $0 == 46 }) else { return nil }
        var addr = in_addr()
        guard text.withCString({ inet_pton(AF_INET, $0, &addr) }) == 1 else { return nil }
        return withUnsafeBytes(of: &addr) { Array($0) }
    }

    private static func parseIPv6Bytes(_ text: String) -> [UInt8]? {
        guard text.contains(":") else { return nil }
        var addr = in6_addr()
        guard text.withCString({ inet_pton(AF_INET6, $0, &addr) }) == 1 else { return nil }
        return withUnsafeBytes(of: &addr) { Array($0) }
    }

    private static func mask(bytes: [UInt8], prefixLength: UInt8) -> [UInt8] {
        var masked = [UInt8](repeating: 0, count: bytes.count)
        let fullBytes = Int(prefixLength / 8)
        let remainingBits = Int(prefixLength % 8)
        for index in 0..<fullBytes {
            masked[index] = bytes[index]
        }
        if remainingBits > 0, fullBytes < bytes.count {
            let bitMask = UInt8(0xFF) << (8 - remainingBits)
            masked[fullBytes] = bytes[fullBytes] & bitMask
        }
        return masked
    }

    private static func matches(address: [UInt8], network: [UInt8], prefixLength: UInt8) -> Bool {
        guard address.count == network.count else { return false }
        let fullBytes = Int(prefixLength / 8)
        let remainingBits = Int(prefixLength % 8)
        for index in 0..<fullBytes {
            if address[index] != network[index] { return false }
        }
        if remainingBits > 0 {
            let bitMask = UInt8(0xFF) << (8 - remainingBits)
            if (address[fullBytes] & bitMask) != (network[fullBytes] & bitMask) { return false }
        }
        return true
    }
}

// parity: P-network-policy
/// Mode-aware network access policy supporting Tailscale, EasyTier, Private LAN, and Custom CIDR allowlists.
public struct NetworkPolicy: Sendable, Equatable {
    public static let loopbackCidrs: [CIDRPrefix] = [
        CIDRPrefix("127.0.0.0/8")!,
        CIDRPrefix("::1/128")!,
    ]

    public static let tailscaleCidrs: [CIDRPrefix] = [
        CIDRPrefix("100.64.0.0/10")!,
        CIDRPrefix("fd7a:115c:a1e0::/48")!,
    ]

    /// Fallback subnets when EasyTier mode has neither dynamic EasyTier CIDRs nor user-configured allowed CIDRs.
    public static let defaultEasyTierCidrs: [CIDRPrefix] = [
        CIDRPrefix("10.126.126.0/24")!,
        CIDRPrefix("10.144.144.0/24")!,
    ]

    /// Private LAN, CGNAT, IPv6 ULA, and IPv6 link-local ranges (never public internet IPs).
    public static let lanCidrs: [CIDRPrefix] = [
        CIDRPrefix("10.0.0.0/8")!,
        CIDRPrefix("172.16.0.0/12")!,
        CIDRPrefix("192.168.0.0/16")!,
        CIDRPrefix("100.64.0.0/10")!,
        CIDRPrefix("fc00::/7")!,
        CIDRPrefix("fe80::/10")!,
    ]

    public var mode: NetworkAccessMode
    public var allowedCidrs: [CIDRPrefix]
    public var dynamicEasyTierCidrs: [CIDRPrefix]
    public var allowTailscaleAlongside: Bool

    public init(
        mode: NetworkAccessMode = .easytier,
        allowedCidrs: [CIDRPrefix] = [],
        dynamicEasyTierCidrs: [CIDRPrefix] = [],
        allowTailscaleAlongside: Bool = false
    ) {
        self.mode = mode
        self.allowedCidrs = allowedCidrs
        self.dynamicEasyTierCidrs = dynamicEasyTierCidrs
        self.allowTailscaleAlongside = allowTailscaleAlongside
    }

    public init(
        mode: NetworkAccessMode = .easytier,
        allowedCidrStrings: [String],
        dynamicEasyTierCidrs: [CIDRPrefix] = [],
        allowTailscaleAlongside: Bool = false
    ) {
        self.mode = mode
        self.allowedCidrs = allowedCidrStrings.compactMap(CIDRPrefix.init)
        self.dynamicEasyTierCidrs = dynamicEasyTierCidrs
        self.allowTailscaleAlongside = allowTailscaleAlongside
    }

    public static func isLoopback(_ ip: String) -> Bool {
        guard let normalized = CIDRPrefix.parseNormalizedIP(ip) else { return false }
        return loopbackCidrs.contains { $0.contains(normalized) }
    }

    public static func isTailscaleAddress(_ ip: String) -> Bool {
        guard let normalized = CIDRPrefix.parseNormalizedIP(ip) else { return false }
        return tailscaleCidrs.contains { $0.contains(normalized) }
    }

    public static func isPrivateLanAddress(_ ip: String) -> Bool {
        guard let normalized = CIDRPrefix.parseNormalizedIP(ip) else { return false }
        return loopbackCidrs.contains { $0.contains(normalized) } || lanCidrs.contains { $0.contains(normalized) }
    }

    public func isAllowed(_ ip: String) -> Bool {
        guard let normalized = CIDRPrefix.parseNormalizedIP(ip) else { return false }
        return isAllowed(normalized)
    }

    public func isAllowed(_ endpoint: NWEndpoint) -> Bool {
        guard let normalized = CIDRPrefix.normalizedIP(of: endpoint) else { return false }
        return isAllowed(normalized)
    }

    /// Whether `ip` is allowed specifically by EasyTier CIDRs (dynamic, allowed, or fallback defaults) excluding Tailscale-only fallback.
    public func isAllowedByEasyTierOnly(_ ip: String) -> Bool {
        guard let normalized = CIDRPrefix.parseNormalizedIP(ip) else { return false }
        if Self.loopbackCidrs.contains(where: { $0.contains(normalized) }) { return true }
        let effective = (dynamicEasyTierCidrs.isEmpty && allowedCidrs.isEmpty)
            ? Self.defaultEasyTierCidrs
            : (dynamicEasyTierCidrs + allowedCidrs)
        return effective.contains { $0.contains(normalized) }
    }

    private func isAllowed(_ address: CIDRPrefix.NormalizedIP) -> Bool {
        if Self.loopbackCidrs.contains(where: { $0.contains(address) }) {
            return true
        }
        switch mode {
        case .tailscale:
            return Self.tailscaleCidrs.contains { $0.contains(address) }
        case .easytier:
            let effective = (dynamicEasyTierCidrs.isEmpty && allowedCidrs.isEmpty)
                ? Self.defaultEasyTierCidrs
                : (dynamicEasyTierCidrs + allowedCidrs)
            if effective.contains(where: { $0.contains(address) }) {
                return true
            }
            if allowTailscaleAlongside && Self.tailscaleCidrs.contains(where: { $0.contains(address) }) {
                return true
            }
            return false
        case .lan:
            return Self.lanCidrs.contains(where: { $0.contains(address) })
                || allowedCidrs.contains(where: { $0.contains(address) })
        case .custom:
            return allowedCidrs.contains(where: { $0.contains(address) })
        }
    }
}
