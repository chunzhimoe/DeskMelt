import DMProtocol
import DMTransport
import Foundation
import Network
import os

/// Accepts client connections on the configured port. Only loopback and Tailscale peers are let in.
final class ServerListener: @unchecked Sendable {
    enum State: Sendable, Equatable {
        case starting
        case listening
        case failed(String)
    }

    private static let logger = Logger(subsystem: "com.dmng.deskmelt.DeskMeltServer", category: "listener")

    private let config: ServerInstanceConfig
    private let identity: DeviceIdentity
    private let trustedDevices: TrustedDeviceStore
    private let queue = DispatchQueue(label: "DeskMelt.listener")
    private let onStateChange: @Sendable (State) -> Void
    private let onClientCountChange: @Sendable (Int) -> Void
    private var listener: NWListener?
    private var sessions: [UUID: ClientSession] = [:]
    /// The sessions whose hello passed. Only these count as connected clients: a socket that never sends a valid hello
    /// must not keep the Mac awake or show up in the panel (the Windows server counts the same way).
    private var authenticatedSessions: Set<UUID> = []

    init(config: ServerInstanceConfig,
         identity: DeviceIdentity = DeviceIdentity.loadOrCreate(account: "server-default"),
         trustedDevices: TrustedDeviceStore = TrustedDeviceStore(fileURL: TrustedDeviceStore.defaultURL()),
         onStateChange: @escaping @Sendable (State) -> Void,
         onClientCountChange: @escaping @Sendable (Int) -> Void) {
        self.config = config
        self.identity = identity
        self.trustedDevices = trustedDevices
        self.onStateChange = onStateChange
        self.onClientCountChange = onClientCountChange
        trustedDevices.setOnRevoke { [weak self] deviceID in
            self?.disconnectSessions(forDeviceID: deviceID)
        }
    }

    /// Immediately disconnects all active sessions belonging to a revoked or deleted device ID.
    func disconnectSessions(forDeviceID deviceID: String) {
        queue.async { [self] in
            for session in sessions.values where session.peerDeviceID == deviceID {
                Self.logger.notice("disconnecting revoked device \(deviceID, privacy: .public)")
                session.revokeAndDisconnect()
            }
        }
    }

    func start() {
        queue.async { [self] in
            do {
                let port = NWEndpoint.Port(rawValue: config.port) ?? .any
                let parameters = NWParameters.deskMelt
                let listener: NWListener
                if let bindAddress = config.bindAddress, !bindAddress.isEmpty {
                    parameters.requiredLocalEndpoint = NWEndpoint.hostPort(host: NWEndpoint.Host(bindAddress), port: port)
                    listener = try NWListener(using: parameters)
                } else {
                    listener = try NWListener(using: parameters, on: port)
                }
                listener.stateUpdateHandler = { [weak self] state in self?.handle(state) }
                listener.newConnectionHandler = { [weak self] connection in self?.accept(connection) }
                listener.start(queue: queue)
                self.listener = listener
            } catch {
                onStateChange(.failed(error.localizedDescription))
            }
        }
    }

    func broadcast(_ message: ControlMessage) {
        queue.async { [self] in
            sessions.values.forEach { $0.sendIfAuthenticated(message) }
        }
    }

    /// Sends a notification to the clients that asked for them.
    func broadcastNotification(_ notification: RemoteNotification) {
        queue.async { [self] in
            sessions.values.forEach { $0.sendNotification(notification) }
        }
    }

    /// Whether any connected client asked for notifications.
    var wantsNotifications: Bool {
        queue.sync { sessions.values.contains { $0.forwardsNotifications.withLock { $0 } } }
    }

    private func handle(_ state: NWListener.State) {
        switch state {
        case .ready:
            Self.logger.info("listening on port \(self.config.port)")
            onStateChange(.listening)
        case .failed(let error):
            onStateChange(.failed(error.localizedDescription))
        default:
            break
        }
    }

    private func accept(_ connection: NWConnection) {
        let settings = ServerSettings.current.withLock { $0 }
        guard PeerAuthorizer.shared.isAddressAllowed(connection.endpoint) else {
            let peer = RemoteAddressPolicy.address(of: connection.endpoint) ?? String(describing: connection.endpoint)
            Self.logger.notice("rejected connection from \(peer, privacy: .public) (mode=\(settings.networkAccessMode.rawValue, privacy: .public))")
            // An inbound connection that was never started is not closed by cancel() alone.
            connection.start(queue: queue)
            connection.cancel()
            return
        }
        let allowPlaintextFallback = !settings.requireEncryption
            || (settings.allowLegacyPlaintextOnTailscale && RemoteAddressPolicy.isAllowed(connection.endpoint))
        let security = TransportSecurity.serverAutoDetect(identity: identity, allowPlaintextFallback: allowPlaintextFallback)
        let session = ClientSession(connection: connection, config: config, security: security,
                                    trustedDevices: trustedDevices,
                                    onAuthenticated: { [weak self] id in self?.markAuthenticated(id) },
                                    onClose: { [weak self] id in self?.remove(id) })
        sessions[session.id] = session
        session.start()
    }

    private func markAuthenticated(_ id: UUID) {
        queue.async { [self] in
            guard sessions[id] != nil, authenticatedSessions.insert(id).inserted else { return }
            onClientCountChange(authenticatedSessions.count)
        }
    }

    private func remove(_ id: UUID) {
        queue.async { [self] in
            sessions[id] = nil
            guard authenticatedSessions.remove(id) != nil else { return }
            onClientCountChange(authenticatedSessions.count)
        }
    }
}
