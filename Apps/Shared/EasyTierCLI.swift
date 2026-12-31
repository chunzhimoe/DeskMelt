import Darwin
import DMLocalization
import DMTheme
import DMTransport
import Foundation
import os

/// Runs the EasyTier command-line interface (`easytier-cli -o json ...`) off the calling thread.
/// Gracefully handles absent CLI binaries or `easytier-gui` running without TCP RPC enabled.
enum EasyTierCLI {
    enum CLIError: LocalizedError, Equatable {
        case notInstalled
        case notRunning(String)
        case failed(String)
        case timedOut

        var errorDescription: String? {
            switch self {
            case .notInstalled: L10n.text("EasyTier CLI is not installed.")
            case .notRunning(let detail): L10n.text("EasyTier is not running: \(detail)")
            case .failed(let output): L10n.text("easytier-cli failed: \(output)")
            case .timedOut: L10n.text("EasyTier did not answer in time.")
            }
        }
    }

    static let defaultRpcPortals = ["127.0.0.1:15888", "127.0.0.1:15999"]

    private static let fallbackPaths = [
        "/opt/homebrew/bin/easytier-cli",
        "/usr/local/bin/easytier-cli",
        "/opt/easytier/easytier-cli",
    ]

    /// Matches `TailscaleCLI.timeout` and `dm_win::easytier::TIMEOUT` so a stalled daemon never blocks hello or discovery.
    static let timeout: TimeInterval = 5
    /// Output cap (4 MiB) matching the Windows CLI runner.
    private static let maxOutputBytes = 4 * 1024 * 1024

    /// Locates `easytier-cli`: configured path, then `PATH`, then standard macOS install locations.
    static func findCLI(configuredPath: String? = nil) -> String? {
        let fm = FileManager.default
        if let custom = configuredPath?.trimmingCharacters(in: .whitespacesAndNewlines),
           !custom.isEmpty,
           fm.isExecutableFile(atPath: custom) {
            return custom
        }
        if let pathEnv = ProcessInfo.processInfo.environment["PATH"] {
            for dir in pathEnv.split(separator: ":") {
                let candidate = URL(fileURLWithPath: String(dir)).appendingPathComponent("easytier-cli").path
                if fm.isExecutableFile(atPath: candidate) {
                    return candidate
                }
            }
        }
        return fallbackPaths.first(where: fm.isExecutableFile(atPath:))
    }

    static func portals(configuredPortal: String? = nil) -> [String] {
        if let custom = configuredPortal?.trimmingCharacters(in: .whitespacesAndNewlines), !custom.isEmpty {
            return [custom]
        }
        return defaultRpcPortals
    }

    /// Probes EasyTier status without throwing.
    static func probeStatus(cliPath: String? = nil, rpcPortal: String? = nil) async -> EasyTierProbeStatus {
        guard findCLI(configuredPath: cliPath) != nil else {
            return .notInstalled
        }
        do {
            let list = try await fetchPeers(cliPath: cliPath, rpcPortal: rpcPortal)
            if let ip = list.localNode?.ipv4, !ip.isEmpty {
                return .connected(address: ip, peerCount: list.peers.count)
            }
            if let node = try? await fetchNode(cliPath: cliPath, rpcPortal: rpcPortal),
               let ip = node.ipv4, !ip.isEmpty {
                return .connected(address: ip, peerCount: list.peers.count)
            }
            return .noVirtualIP
        } catch CLIError.notInstalled {
            return .notInstalled
        } catch {
            return .notRunning
        }
    }

    /// Fetches and parses `easytier-cli [-p <portal>] -o json peer`.
    static func fetchPeers(cliPath: String? = nil, rpcPortal: String? = nil) async throws -> EasyTierPeerList {
        let data = try await run(subcommand: ["peer"], cliPath: cliPath, rpcPortal: rpcPortal)
        return try EasyTierStatus.parsePeers(fromJSON: data)
    }

    /// Fetches and parses `easytier-cli [-p <portal>] -o json node`.
    static func fetchNode(cliPath: String? = nil, rpcPortal: String? = nil) async throws -> EasyTierNodeInfo {
        let data = try await run(subcommand: ["node"], cliPath: cliPath, rpcPortal: rpcPortal)
        return try EasyTierStatus.parseNode(fromJSON: data)
    }

    /// Runs `easytier-cli -p <portal> -o json <subcommand>`, probing configured or default RPC portals.
    static func run(subcommand: [String], cliPath: String? = nil, rpcPortal: String? = nil) async throws -> Data {
        guard let executable = findCLI(configuredPath: cliPath) else {
            throw CLIError.notInstalled
        }
        let candidates = portals(configuredPortal: rpcPortal)
        var lastError: any Error = CLIError.notRunning("no RPC portal answered")
        for portal in candidates {
            let args = ["-p", portal, "-o", "json"] + subcommand
            do {
                return try await withCheckedThrowingContinuation { continuation in
                    DispatchQueue.global(qos: .utility).async {
                        continuation.resume(with: Result { try runBlocking(path: executable, arguments: args) })
                    }
                }
            } catch {
                lastError = error
            }
        }
        throw lastError
    }

    private static func runBlocking(path: String, arguments: [String]) throws -> Data {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: path)
        process.arguments = arguments
        let stdout = Pipe()
        let stderr = Pipe()
        process.standardOutput = stdout
        process.standardError = stderr

        let collectedOut = OSAllocatedUnfairLock(initialState: Data())
        let collectedErr = OSAllocatedUnfairLock(initialState: Data())
        let outDone = DispatchSemaphore(value: 0)
        let errDone = DispatchSemaphore(value: 0)

        stdout.fileHandleForReading.readabilityHandler = { handle in
            let chunk = handle.availableData
            if chunk.isEmpty {
                handle.readabilityHandler = nil
                outDone.signal()
            } else {
                collectedOut.withLock { buffer in
                    let remaining = maxOutputBytes - buffer.count
                    if remaining > 0 { buffer.append(chunk.prefix(remaining)) }
                }
            }
        }
        stderr.fileHandleForReading.readabilityHandler = { handle in
            let chunk = handle.availableData
            if chunk.isEmpty {
                handle.readabilityHandler = nil
                errDone.signal()
            } else {
                collectedErr.withLock { buffer in
                    let remaining = 4096 - buffer.count
                    if remaining > 0 { buffer.append(chunk.prefix(remaining)) }
                }
            }
        }

        let exited = DispatchSemaphore(value: 0)
        process.terminationHandler = { _ in exited.signal() }
        do {
            try process.run()
        } catch {
            stdout.fileHandleForReading.readabilityHandler = nil
            stderr.fileHandleForReading.readabilityHandler = nil
            throw error
        }

        if exited.wait(timeout: .now() + timeout) == .timedOut {
            process.terminate()
            if exited.wait(timeout: .now() + 1) == .timedOut {
                kill(process.processIdentifier, SIGKILL)
                _ = exited.wait(timeout: .now() + 1)
            }
            stdout.fileHandleForReading.readabilityHandler = nil
            stderr.fileHandleForReading.readabilityHandler = nil
            throw CLIError.timedOut
        }
        _ = outDone.wait(timeout: .now() + 1)
        _ = errDone.wait(timeout: .now() + 1)
        stdout.fileHandleForReading.readabilityHandler = nil
        stderr.fileHandleForReading.readabilityHandler = nil

        let outData = collectedOut.withLock { $0 }
        let errData = collectedErr.withLock { $0 }
        guard process.terminationStatus == 0 else {
            let message = String(decoding: (errData.isEmpty ? outData : errData).prefix(200), as: UTF8.self)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            if message.localizedCaseInsensitiveContains("connection refused")
                || message.localizedCaseInsensitiveContains("failed to connect") {
                throw CLIError.notRunning(message)
            }
            throw CLIError.failed(message)
        }
        return outData
    }
}

/// Enumerates local private IPv4 interfaces on macOS as a fallback when `easytier-cli` / `tailscale` are absent.
enum LocalNetworkAddress {
    struct InterfaceAddress: Sendable, Equatable {
        var name: String
        var ipv4: String
        var cidr: CIDRPrefix?
    }

    static func localPrivateIPv4Addresses() -> [InterfaceAddress] {
        var list: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&list) == 0, let first = list else { return [] }
        defer { freeifaddrs(list) }

        var results: [InterfaceAddress] = []
        var cursor: UnsafeMutablePointer<ifaddrs>? = first
        while let current = cursor {
            defer { cursor = current.pointee.ifa_next }
            let flags = Int32(current.pointee.ifa_flags)
            let isUp = (flags & IFF_UP) != 0 && (flags & IFF_RUNNING) != 0
            let isLoopback = (flags & IFF_LOOPBACK) != 0
            guard isUp, !isLoopback,
                  let addr = current.pointee.ifa_addr,
                  addr.pointee.sa_family == UInt8(AF_INET)
            else { continue }

            let name = String(cString: current.pointee.ifa_name)
            var sin = sockaddr_in()
            memcpy(&sin, addr, MemoryLayout<sockaddr_in>.size)
            var buffer = [CChar](repeating: 0, count: Int(INET_ADDRSTRLEN))
            guard let ptr = inet_ntop(AF_INET, &sin.sin_addr, &buffer, socklen_t(INET_ADDRSTRLEN)) else { continue }
            let ip = String(cString: ptr)
            guard isAllowedPrivateIPv4(ip) else { continue }

            var maskBytes: [UInt8] = [255, 255, 255, 0]
            if let maskAddr = current.pointee.ifa_netmask,
               maskAddr.pointee.sa_family == UInt8(AF_INET)
            {
                var maskSin = sockaddr_in()
                memcpy(&maskSin, maskAddr, MemoryLayout<sockaddr_in>.size)
                maskBytes = withUnsafeBytes(of: &maskSin.sin_addr) { Array($0) }
            }
            let cidr = privateInterfaceCidr(ipv4: ip, netmaskBytes: maskBytes)
            results.append(InterfaceAddress(name: name, ipv4: ip, cidr: cidr))
        }
        return results
    }

    /// Computes a safe private CIDR for a local IPv4 interface, clamping prefix length to `[16, 32]`.
    /// Rejects loopback, link-local (`169.254.0.0/16`), benchmark (`198.18.0.0/15`), and all public internet IPs.
    static func privateInterfaceCidr(ipv4: String, netmaskBytes: [UInt8]) -> CIDRPrefix? {
        guard isAllowedPrivateIPv4(ipv4), netmaskBytes.count == 4 else { return nil }
        var bits = 0
        for byte in netmaskBytes {
            if byte == 0xFF {
                bits += 8
            } else {
                var shifted = byte
                while (shifted & 0x80) != 0 {
                    bits += 1
                    shifted <<= 1
                }
                break
            }
        }
        let clampedPrefix = bits == 0 ? 24 : min(max(bits, 16), 32)
        return CIDRPrefix("\(ipv4)/\(clampedPrefix)")
    }

    /// Active non-loopback private IPv4 interface subnets on this Mac (RFC1918 + CGNAT, never public IPs).
    static func activePrivateInterfaceCidrs() -> [CIDRPrefix] {
        var seen = Set<CIDRPrefix>()
        var cidrs: [CIDRPrefix] = []
        for entry in localPrivateIPv4Addresses() {
            if let cidr = entry.cidr, seen.insert(cidr).inserted {
                cidrs.append(cidr)
            }
        }
        return cidrs
    }

    /// Strictly RFC1918 (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`) and CGNAT (`100.64.0.0/10`),
    /// explicitly excluding loopback, link-local (`169.254.0.0/16`), benchmark (`198.18.0.0/15`), and public IPs.
    static func isAllowedPrivateIPv4(_ ip: String) -> Bool {
        guard NetworkPolicy.isPrivateLanAddress(ip),
              !NetworkPolicy.isLoopback(ip),
              !ip.hasPrefix("169.254."),
              !ip.hasPrefix("198.18."),
              !ip.hasPrefix("198.19.")
        else { return false }
        return true
    }

    /// Best fallback private IPv4: prioritizes EasyTier-like `utun*`/`feth*` (non-Tailscale) over physical `en*` NICs.
    static func preferredPrivateIPv4() -> InterfaceAddress? {
        let all = localPrivateIPv4Addresses()
        if let utunNonTailscale = all.first(where: { $0.name.hasPrefix("utun") && !NetworkPolicy.isTailscaleAddress($0.ipv4) }) {
            return utunNonTailscale
        }
        if let fethNonTailscale = all.first(where: { $0.name.hasPrefix("feth") && !NetworkPolicy.isTailscaleAddress($0.ipv4) }) {
            return fethNonTailscale
        }
        if let physical = all.first(where: { $0.name.hasPrefix("en") }) {
            return physical
        }
        return all.first
    }
}
