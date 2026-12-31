import DMLocalization
import DMTransport
import Foundation
import Network
import os
import Synchronization

/// Composite peer authorizer wrapping `NetworkPolicy`, `EasyTierCLI`, and `TailnetAuthorizer`.
/// Works without Tailscale installed in EasyTier / LAN / Custom modes while preserving full
/// Tailscale user verification in Tailscale mode (and for Tailscale peers when allowed alongside EasyTier).
actor PeerAuthorizer {
    static let shared = PeerAuthorizer()

    private static let logger = Logger(subsystem: "com.dmng.deskmelt.DeskMeltServer", category: "peer-auth")
    private static let easyTierRefreshCooldown: TimeInterval = 15

    /// Synchronous snapshot of dynamic EasyTier CIDRs for non-blocking accept-time filtering in `ServerListener`.
    private nonisolated static let cachedEasyTierCidrs = Mutex<[CIDRPrefix]>([])

    private var lastEasyTierRefresh = Date.distantPast
    private var refreshTask: Task<[CIDRPrefix], Never>?

    /// Synchronous accept-time IP policy check (never spawns subprocesses).
    /// In `.easytier` mode, falls back to fast in-process `getifaddrs` private interface subnets on cache miss
    /// so custom EasyTier GUI subnets work immediately without `easytier-cli` (and even if EasyTier starts late).
    nonisolated func isAddressAllowed(_ endpoint: NWEndpoint) -> Bool {
        let settings = ServerSettings.current.withLock { $0 }
        let dynamicCidrs = Self.cachedEasyTierCidrs.withLock { $0 }
        if settings.networkPolicy(dynamicEasyTierCidrs: dynamicCidrs).isAllowed(endpoint) {
            return true
        }
        guard settings.networkAccessMode == .easytier else {
            return false
        }
        let refreshed = Self.mergeEasyTierDynamicCidrs(cliCidrs: dynamicCidrs)
        Self.cachedEasyTierCidrs.withLock { $0 = refreshed }
        return settings.networkPolicy(dynamicEasyTierCidrs: refreshed).isAllowed(endpoint)
    }

    /// Merges CLI-discovered EasyTier CIDRs with default EasyTier ranges and active local private interface CIDRs.
    /// Public internet IPs are never included (`LocalNetworkAddress.activePrivateInterfaceCidrs` enforces RFC1918/CGNAT only).
    private nonisolated static func mergeEasyTierDynamicCidrs(cliCidrs: [CIDRPrefix]) -> [CIDRPrefix] {
        var seen = Set<CIDRPrefix>()
        var merged: [CIDRPrefix] = []
        for cidr in cliCidrs + NetworkPolicy.defaultEasyTierCidrs + LocalNetworkAddress.activePrivateInterfaceCidrs() {
            if seen.insert(cidr).inserted {
                merged.append(cidr)
            }
        }
        return merged
    }

    /// Triggers a best-effort refresh of active EasyTier subnets (non-fatal if `easytier-cli` is absent or stopped).
    @discardableResult
    func refreshEasyTierSubnets(force: Bool = false) async -> [CIDRPrefix] {
        let now = Date()
        if !force, now.timeIntervalSince(lastEasyTierRefresh) < Self.easyTierRefreshCooldown {
            return Self.cachedEasyTierCidrs.withLock { $0 }
        }
        if let existing = refreshTask {
            return await existing.value
        }
        let settings = ServerSettings.current.withLock { $0 }
        let task = Task<[CIDRPrefix], Never> {
            var cidrs: [CIDRPrefix] = []
            if let list = try? await EasyTierCLI.fetchPeers(cliPath: settings.easyTierCliPath,
                                                            rpcPortal: settings.easyTierRpcPortal) {
                cidrs.append(contentsOf: list.dynamicCidrs)
            }
            if cidrs.isEmpty,
               let node = try? await EasyTierCLI.fetchNode(cliPath: settings.easyTierCliPath,
                                                           rpcPortal: settings.easyTierRpcPortal),
               let rawCidr = node.cidr,
               let prefix = CIDRPrefix(rawCidr) {
                cidrs.append(prefix)
            }
            return cidrs
        }
        refreshTask = task
        let cliCidrs = await task.value
        let cidrs = Self.mergeEasyTierDynamicCidrs(cliCidrs: cliCidrs)
        refreshTask = nil
        lastEasyTierRefresh = Date()
        Self.cachedEasyTierCidrs.withLock { $0 = cidrs }
        if !cidrs.isEmpty {
            let summary = cidrs.map(\.description).joined(separator: ", ")
            Self.logger.info("active EasyTier/private subnets: \(summary, privacy: .public)")
        }
        return cidrs
    }

    /// Authorizes a peer during `hello`, enforcing the active `NetworkAccessMode`.
    func check(_ endpoint: NWEndpoint) async -> TailnetAuthorizer.Decision {
        if RemoteAddressPolicy.isLoopback(endpoint) {
            return .allowed
        }
        guard let address = RemoteAddressPolicy.address(of: endpoint) else {
            return .refused(L10n.text("Unknown peer address."))
        }

        let settings = ServerSettings.current.withLock { $0 }
        var dynamicCidrs = Self.cachedEasyTierCidrs.withLock { $0 }
        var policy = settings.networkPolicy(dynamicEasyTierCidrs: dynamicCidrs)

        // In EasyTier mode, refresh dynamic subnets once on miss (e.g. after EasyTier DHCP renegotiation).
        if settings.networkAccessMode == .easytier, !policy.isAllowed(address) {
            dynamicCidrs = await refreshEasyTierSubnets()
            policy = settings.networkPolicy(dynamicEasyTierCidrs: dynamicCidrs)
        }

        guard policy.isAllowed(address) else {
            Self.logger.notice("rejected \(address, privacy: .public) under mode \(settings.networkAccessMode.rawValue, privacy: .public)")
            return .refused(L10n.text("Connections from \(address) are not permitted by this server's network access policy."))
        }

        switch settings.networkAccessMode {
        case .tailscale:
            return await TailnetAuthorizer.shared.check(endpoint)
        case .easytier:
            // EasyTier peers never require Tailscale; only Tailscale-only fallback peers go through Tailscale verification.
            if policy.isAllowedByEasyTierOnly(address) {
                return .allowed
            }
            if settings.allowTailscaleAlongside && NetworkPolicy.isTailscaleAddress(address) {
                return await TailnetAuthorizer.shared.check(endpoint)
            }
            return .allowed
        case .lan, .custom:
            // Pairing code / one-time code authentication is still enforced by ClientSession.
            return .allowed
        }
    }

    /// Resolves the best address to advertise in QR codes / pairing links:
    /// bind override -> EasyTier virtual IP -> Tailscale self address -> local private NIC IP.
    func resolveLocalAddress(bindOverride: String? = nil) async -> (address: String, source: String)? {
        let settings = ServerSettings.current.withLock { $0 }

        if let bind = (bindOverride ?? settings.bindAddress)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !bind.isEmpty, bind != "0.0.0.0", bind != "::" {
            return (bind, "Bind Address")
        }

        if let node = try? await EasyTierCLI.fetchNode(cliPath: settings.easyTierCliPath,
                                                       rpcPortal: settings.easyTierRpcPortal),
           let ipv4 = node.ipv4, !ipv4.isEmpty {
            return (ipv4, "EasyTier")
        }

        if let peers = try? await EasyTierCLI.fetchPeers(cliPath: settings.easyTierCliPath,
                                                         rpcPortal: settings.easyTierRpcPortal),
           let ipv4 = peers.localNode?.ipv4, !ipv4.isEmpty {
            return (ipv4, "EasyTier")
        }

        if let data = try? await TailscaleCLI.run(["status", "--json"]),
           let tsAddr = try? TailscaleStatus.selfAddress(fromJSON: data), !tsAddr.isEmpty {
            return (tsAddr, "Tailscale")
        }

        if let local = LocalNetworkAddress.preferredPrivateIPv4() {
            return (local.ipv4, local.name)
        }

        return nil
    }
}
