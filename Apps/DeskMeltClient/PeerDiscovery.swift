import DMClient
import DMLocalization
import DMTransport
import Foundation
import Network
import Observation
import os

/// Multi-provider peer discovery (EasyTier + Tailscale).
/// Skips missing or stopped tools gracefully, measures TCP connect RTT (`latencyMs`), and merges/deduplicates by IP/host.
@MainActor @Observable
final class PeerDiscovery: PeerProvider {
    private enum SourceOutcome: Sendable {
        case peers([DiscoveredPeer], addressKeys: [String: Set<String>])
        case unavailable(String)
    }

    private nonisolated static let probeTimeout: TimeInterval = 2

    private(set) var peers: [DiscoveredPeer] = []
    private(set) var message: String?
    private(set) var isRefreshing = false

    func refresh(port: UInt16) {
        guard !isRefreshing else { return }
        isRefreshing = true
        Task {
            defer { isRefreshing = false }
            async let easyTierResult = Self.discoverEasyTier()
            async let tailscaleResult = Self.discoverTailscale()
            let (etOutcome, tsOutcome) = await (easyTierResult, tailscaleResult)

            var merged: [DiscoveredPeer] = []
            var seenKeys: Set<String> = []
            var errors: [String] = []
            var hadWorkingSource = false

            // Prioritize EasyTier peers, then merge Tailscale peers skipping duplicate IPs/hosts.
            for outcome in [etOutcome, tsOutcome] {
                switch outcome {
                case .peers(let discovered, let addressKeys):
                    hadWorkingSource = true
                    for peer in discovered {
                        let keys = addressKeys[peer.id] ?? [peer.dnsName.lowercased()]
                        if keys.contains(where: { seenKeys.contains($0) }) {
                            continue
                        }
                        seenKeys.formUnion(keys)
                        merged.append(peer)
                    }
                case .unavailable(let reason):
                    errors.append(reason)
                }
            }

            self.peers = merged
            if merged.isEmpty {
                if hadWorkingSource {
                    message = L10n.text("No other Macs or Windows PCs discovered on EasyTier or Tailscale.")
                } else {
                    message = errors.isEmpty
                        ? L10n.text("Neither EasyTier CLI nor Tailscale is running. Add servers manually by IP.")
                        : errors.joined(separator: " ")
                }
            } else {
                message = nil
            }

            await withTaskGroup(of: (String, Bool, Double?).self) { group in
                for peer in merged where peer.serverState == .checking {
                    group.addTask {
                        let (isOpen, rttMs) = await Self.probe(host: peer.dnsName, port: port)
                        return (peer.id, isOpen, rttMs)
                    }
                }
                for await (id, isListening, rttMs) in group {
                    if let index = self.peers.firstIndex(where: { $0.id == id }) {
                        self.peers[index].serverState = isListening ? .available : .unavailable
                        if let rttMs {
                            self.peers[index].latencyMs = rttMs
                        }
                    }
                }
            }
        }
    }

    private nonisolated static func discoverEasyTier() async -> SourceOutcome {
        do {
            let list = try await EasyTierCLI.fetchPeers()
            var addressKeys: [String: Set<String>] = [:]
            let peers = list.peers.map { peer in
                let discovered = DiscoveredPeer(
                    dnsName: peer.ipv4,
                    name: peer.displayName,
                    serverState: .checking,
                    networkSource: .easytier,
                    latencyMs: peer.latencyMs,
                    connectionKind: peer.connectionKind
                )
                addressKeys[discovered.id] = [peer.ipv4.lowercased()]
                return discovered
            }
            return .peers(peers, addressKeys: addressKeys)
        } catch EasyTierCLI.CLIError.notInstalled {
            return .unavailable(L10n.text("EasyTier CLI is not installed."))
        } catch {
            return .unavailable(L10n.text("EasyTier is not running."))
        }
    }

    private nonisolated static func discoverTailscale() async -> SourceOutcome {
        do {
            let output = try await TailscaleCLI.run(["status", "--json"])
            let tsPeers = try TailscaleStatus.serverPeers(fromJSON: output)
            var addressKeys: [String: Set<String>] = [:]
            let peers = tsPeers.map { peer in
                let discovered = DiscoveredPeer(
                    dnsName: peer.dnsName,
                    name: peer.name,
                    serverState: peer.isOnline ? .checking : .offline,
                    networkSource: .tailscale
                )
                var keys = Set(peer.addresses.map { $0.lowercased() })
                keys.insert(peer.dnsName.lowercased())
                addressKeys[discovered.id] = keys
                return discovered
            }
            return .peers(peers, addressKeys: addressKeys)
        } catch TailscaleCLI.CLIError.notInstalled {
            return .unavailable(L10n.text("Tailscale is not installed."))
        } catch {
            return .unavailable(L10n.text("Tailscale is not running."))
        }
    }

    /// Probes TCP reachability and measures connect RTT in milliseconds.
    private nonisolated static func probe(host: String, port: UInt16) async -> (Bool, Double?) {
        await withCheckedContinuation { continuation in
            let startNs = HostClock.now()
            let connection = NWConnection(host: NWEndpoint.Host(host), port: NWEndpoint.Port(rawValue: port) ?? .any, using: .tcp)
            let isFinished = OSAllocatedUnfairLock(initialState: false)
            let finish: @Sendable (Bool, Double?) -> Void = { result, latencyMs in
                guard isFinished.withLock({ finished in
                    defer { finished = true }
                    return !finished
                }) else { return }
                connection.cancel()
                continuation.resume(returning: (result, latencyMs))
            }
            connection.stateUpdateHandler = { state in
                switch state {
                case .ready:
                    let elapsedMs = Double(HostClock.now() &- startNs) / 1_000_000.0
                    finish(true, elapsedMs)
                case .failed, .waiting:
                    finish(false, nil)
                default:
                    break
                }
            }
            connection.start(queue: .global())
            DispatchQueue.global().asyncAfter(deadline: .now() + probeTimeout) { finish(false, nil) }
        }
    }
}
