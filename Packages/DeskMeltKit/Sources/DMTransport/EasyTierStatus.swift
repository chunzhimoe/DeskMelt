import Foundation

/// A peer entry reported by `easytier-cli -o json peer`.
public struct EasyTierPeer: Sendable, Equatable, Identifiable {
    /// Bare IPv4 address (stripped of any `/prefix`), e.g. `10.126.126.2`.
    public var ipv4: String
    /// CIDR string when reported (e.g. `10.126.126.2/24`).
    public var cidr: String?
    public var hostname: String
    /// Route cost label from EasyTier (`Local`, `p2p`, `relay(1)`, `ring`, etc.).
    public var cost: String
    public var latencyMs: Double?
    /// Packet loss percentage (e.g. `0.0` from `"0.0%"`).
    public var lossRate: Double?
    public var tunnelProto: String?
    public var natType: String?
    public var peerID: String
    public var version: String?
    public var isLocal: Bool

    public var id: String { ipv4.isEmpty ? peerID : ipv4 }

    public var displayName: String { hostname.isEmpty ? ipv4 : hostname }

    /// Human-readable connection kind derived from `cost` (e.g. `"P2P"`, `"Relay (1)"`, `"Ring"`).
    public var connectionKind: String? {
        let lower = cost.lowercased()
        if lower == "p2p" { return "P2P" }
        if lower == "ring" { return "Ring" }
        if lower.hasPrefix("relay("), lower.hasSuffix(")") {
            let hops = lower.dropFirst("relay(".count).dropLast()
            return "Relay (\(hops))"
        }
        if lower == "relay" { return "Relay" }
        return nil
    }

    public init(
        ipv4: String,
        cidr: String? = nil,
        hostname: String,
        cost: String,
        latencyMs: Double? = nil,
        lossRate: Double? = nil,
        tunnelProto: String? = nil,
        natType: String? = nil,
        peerID: String = "",
        version: String? = nil,
        isLocal: Bool = false
    ) {
        self.ipv4 = ipv4
        self.cidr = cidr
        self.hostname = hostname
        self.cost = cost
        self.latencyMs = latencyMs
        self.lossRate = lossRate
        self.tunnelProto = tunnelProto
        self.natType = natType
        self.peerID = peerID
        self.version = version
        self.isLocal = isLocal
    }
}

/// Local node information reported by `easytier-cli -o json node`.
public struct EasyTierNodeInfo: Sendable, Equatable {
    public var peerID: UInt64?
    /// Bare IPv4 address (stripped of any `/prefix`), nil in `--no-tun` mode.
    public var ipv4: String?
    /// Full CIDR string from `ipv4_addr` (e.g. `10.126.126.1/24`), nil if absent/empty.
    public var cidr: String?
    public var hostname: String
    public var proxyCidrs: [String]
    public var instanceID: String?
    public var version: String?

    public init(
        peerID: UInt64? = nil,
        ipv4: String? = nil,
        cidr: String? = nil,
        hostname: String = "",
        proxyCidrs: [String] = [],
        instanceID: String? = nil,
        version: String? = nil
    ) {
        self.peerID = peerID
        self.ipv4 = ipv4
        self.cidr = cidr
        self.hostname = hostname
        self.proxyCidrs = proxyCidrs
        self.instanceID = instanceID
        self.version = version
    }
}

/// Parsed peer listing from `easytier-cli -o json peer`.
public struct EasyTierPeerList: Sendable, Equatable {
    /// Local node row (`cost == "Local"`), if present.
    public var localNode: EasyTierPeer?
    /// Connectable remote peers (excludes `Local`, empty IP, and `PublicServer_*`).
    public var peers: [EasyTierPeer]
    /// Unique valid subnet CIDRs discovered from local and remote peer entries.
    public var dynamicCidrs: [CIDRPrefix]

    public init(localNode: EasyTierPeer? = nil, peers: [EasyTierPeer] = [], dynamicCidrs: [CIDRPrefix] = []) {
        self.localNode = localNode
        self.peers = peers
        self.dynamicCidrs = dynamicCidrs
    }
}

// parity: P-easytier-status
/// Parses JSON output from `easytier-cli -o json peer` and `easytier-cli -o json node` (v2.3–v2.7+).
public enum EasyTierStatus {
    public enum ParseError: Error, Equatable, Sendable {
        case invalidJSON
        case unexpectedShape
    }

    private struct MultiInstancePeersWrapper: Decodable {
        var instance_id: String?
        var instance_name: String?
        var result: [RawPeerItem]
    }

    private struct MultiInstanceNodeWrapper: Decodable {
        var instance_id: String?
        var instance_name: String?
        var result: RawNodeInfo
    }

    private struct RawPeerItem: Decodable {
        var cidr: String?
        var ipv4: String?
        var hostname: String?
        var cost: String?
        var lat_ms: StringOrNumber?
        var loss_rate: StringOrNumber?
        var tunnel_proto: String?
        var nat_type: String?
        var id: StringOrNumber?
        var version: String?
    }

    private struct RawNodeInfo: Decodable {
        var peer_id: UInt64?
        var ipv4_addr: String?
        var proxy_cidrs: [String]?
        var hostname: String?
        var inst_id: String?
        var version: String?
    }

    /// Tolerates EasyTier string fields (`"12.34"`, `"-"`, `"2258486380"`) and numeric JSON values alike.
    private enum StringOrNumber: Decodable {
        case string(String)
        case double(Double)
        case int(Int64)

        init(from decoder: any Decoder) throws {
            let container = try decoder.singleValueContainer()
            if let value = try? container.decode(String.self) {
                self = .string(value)
            } else if let value = try? container.decode(Int64.self) {
                self = .int(value)
            } else if let value = try? container.decode(Double.self) {
                self = .double(value)
            } else {
                self = .string("")
            }
        }

        var asString: String {
            switch self {
            case .string(let value): value
            case .int(let value): String(value)
            case .double(let value): String(value)
            }
        }
    }

    /// Parses `easytier-cli -o json peer` (both single-instance array and v2.7+ multi-instance wrapped array).
    public static func parsePeers(fromJSON data: Data) throws -> EasyTierPeerList {
        let decoder = JSONDecoder()
        let rawItems: [RawPeerItem]
        if let wrapped = try? decoder.decode([MultiInstancePeersWrapper].self, from: data),
           !wrapped.isEmpty,
           wrapped.allSatisfy({ $0.instance_id != nil || $0.instance_name != nil }) {
            rawItems = wrapped.flatMap(\.result)
        } else if let direct = try? decoder.decode([RawPeerItem].self, from: data) {
            rawItems = direct
        } else {
            throw ParseError.invalidJSON
        }

        var localNode: EasyTierPeer?
        var remotePeers: [EasyTierPeer] = []
        var cidrs: [CIDRPrefix] = []

        func recordCidr(_ text: String?) {
            guard let text, text.contains("/"), let prefix = CIDRPrefix(text), !cidrs.contains(prefix) else { return }
            cidrs.append(prefix)
        }

        for item in rawItems {
            let cost = (item.cost ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            let hostname = (item.hostname ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            let (bareIP, resolvedCidr) = normalizeIPv4AndCidr(ipv4: item.ipv4, cidr: item.cidr)
            let isLocal = cost.caseInsensitiveCompare("Local") == .orderedSame

            let peer = EasyTierPeer(
                ipv4: bareIP,
                cidr: resolvedCidr,
                hostname: hostname,
                cost: cost,
                latencyMs: parseMetricNumber(item.lat_ms?.asString),
                lossRate: parseLossRate(item.loss_rate?.asString),
                tunnelProto: normalizeOptionalString(item.tunnel_proto),
                natType: normalizeOptionalString(item.nat_type),
                peerID: (item.id?.asString ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
                version: normalizeOptionalString(item.version),
                isLocal: isLocal
            )

            if isLocal {
                if localNode == nil || (localNode?.ipv4.isEmpty == true && !bareIP.isEmpty) {
                    localNode = peer
                }
                recordCidr(resolvedCidr)
                continue
            }

            // Exclude public/foreign relay servers and peers without a virtual IP.
            if bareIP.isEmpty || hostname.hasPrefix("PublicServer_") {
                continue
            }

            recordCidr(resolvedCidr)
            remotePeers.append(peer)
        }

        return EasyTierPeerList(localNode: localNode, peers: remotePeers, dynamicCidrs: cidrs)
    }

    /// Parses `easytier-cli -o json node` (both single-instance object and v2.7+ multi-instance wrapped array).
    public static func parseNode(fromJSON data: Data) throws -> EasyTierNodeInfo {
        let decoder = JSONDecoder()
        if let wrapped = try? decoder.decode([MultiInstanceNodeWrapper].self, from: data) {
            guard !wrapped.isEmpty else { throw ParseError.unexpectedShape }
            let chosen = wrapped.first {
                let raw = ($0.result.ipv4_addr ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                return !raw.isEmpty
            } ?? wrapped[0]
            return buildNodeInfo(chosen.result, fallbackInstanceID: chosen.instance_id)
        }
        if let direct = try? decoder.decode(RawNodeInfo.self, from: data) {
            return buildNodeInfo(direct, fallbackInstanceID: nil)
        }
        throw ParseError.invalidJSON
    }

    private static func buildNodeInfo(_ raw: RawNodeInfo, fallbackInstanceID: String?) -> EasyTierNodeInfo {
        let rawAddr = (raw.ipv4_addr ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let bareIP = stripPrefix(rawAddr)
        return EasyTierNodeInfo(
            peerID: raw.peer_id,
            ipv4: bareIP.isEmpty ? nil : bareIP,
            cidr: rawAddr.isEmpty ? nil : rawAddr,
            hostname: (raw.hostname ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
            proxyCidrs: (raw.proxy_cidrs ?? []).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty },
            instanceID: normalizeOptionalString(raw.inst_id) ?? normalizeOptionalString(fallbackInstanceID),
            version: normalizeOptionalString(raw.version)
        )
    }

    private static func normalizeIPv4AndCidr(ipv4: String?, cidr: String?) -> (bareIP: String, cidr: String?) {
        let rawIP = (ipv4 ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let rawCidr = (cidr ?? "").trimmingCharacters(in: .whitespacesAndNewlines)

        let bareFromIP = stripPrefix(rawIP)
        let bareFromCidr = stripPrefix(rawCidr)
        let bareIP = !bareFromIP.isEmpty ? bareFromIP : bareFromCidr

        let resolvedCidr: String?
        if rawCidr.contains("/") {
            resolvedCidr = rawCidr
        } else if rawIP.contains("/") {
            resolvedCidr = rawIP
        } else if !rawCidr.isEmpty {
            resolvedCidr = rawCidr
        } else {
            resolvedCidr = nil
        }

        return (bareIP, resolvedCidr)
    }

    private static func stripPrefix(_ value: String) -> String {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed != "-" else { return "" }
        if let slash = trimmed.firstIndex(of: "/") {
            return String(trimmed[..<slash]).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return trimmed
    }

    private static func parseMetricNumber(_ value: String?) -> Double? {
        guard let raw = value?.trimmingCharacters(in: .whitespacesAndNewlines),
              !raw.isEmpty, raw != "-"
        else {
            return nil
        }
        guard let parsed = Double(raw), parsed.isFinite else { return nil }
        return parsed
    }

    private static func parseLossRate(_ value: String?) -> Double? {
        guard let raw = value?.trimmingCharacters(in: .whitespacesAndNewlines),
              !raw.isEmpty, raw != "-"
        else {
            return nil
        }
        let cleaned = raw.hasSuffix("%") ? String(raw.dropLast()).trimmingCharacters(in: .whitespacesAndNewlines) : raw
        guard let parsed = Double(cleaned), parsed.isFinite else { return nil }
        return parsed
    }

    private static func normalizeOptionalString(_ value: String?) -> String? {
        guard let trimmed = value?.trimmingCharacters(in: .whitespacesAndNewlines),
              !trimmed.isEmpty, trimmed != "-"
        else {
            return nil
        }
        return trimmed
    }
}
