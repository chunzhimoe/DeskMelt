import DMProtocol
import Foundation
import Network
import Synchronization

extension NWParameters {
    /// TCP without Nagle's algorithm (input and small control messages must not wait) and with keep-alive.
    public static var deskMelt: NWParameters {
        let tcp = NWProtocolTCP.Options()
        tcp.noDelay = true
        tcp.enableKeepalive = true
        tcp.keepaliveIdle = TCPKeepalive.idleSeconds
        tcp.keepaliveInterval = TCPKeepalive.intervalSeconds
        tcp.keepaliveCount = TCPKeepalive.probes
        return NWParameters(tls: nil, tcp: tcp)
    }
}

/// Transport security mode for `MessageConnection`.
public enum TransportSecurity: Sendable {
    /// Legacy plaintext framing (unit tests or explicit legacy Tailscale compatibility).
    case plaintext
    /// Client-initiated `EAPP\x01` X25519 + Ed25519 mutual-auth ChaCha20-Poly1305 channel.
    case clientEncrypted(identity: DeviceIdentity, expectedServerPublicKeyHex: String? = nil)
    /// Server-side `EAPP\x01` auto-detection; rejects plaintext unless `allowPlaintextFallback == true`.
    case serverAutoDetect(identity: DeviceIdentity, allowPlaintextFallback: Bool)
}

/// A framed, bidirectional DeskMelt connection over `NWConnection` with optional EasyApp `SecureChannel` encryption.
/// All events are delivered on `queue`; internal state is confined to it.
public final class MessageConnection: @unchecked Sendable {
    public enum Event: Sendable {
        case ready
        case message(WireMessage)
        /// The connection is gone. `reason` is nil for an orderly close.
        case closed(reason: String?)
    }

    public let queue: DispatchQueue
    private let connection: NWConnection
    private let security: TransportSecurity
    private var eventHandler: (@Sendable (Event) -> Void)?
    private var isClosed = false
    private var didStartTransport = false
    private var sendCipher: SecureRecordCipher?
    private var recvCipher: SecureRecordCipher?
    private let peerInfoLock = Mutex<SecurePeerInfo?>(nil)
    private let encryptedLock = Mutex(false)

    public init(connection: NWConnection, label: String = "DeskMelt.connection",
                security: TransportSecurity = .plaintext) {
        self.connection = connection
        self.security = security
        queue = DispatchQueue(label: label)
    }

    public convenience init(host: String, port: UInt16, security: TransportSecurity = .plaintext) {
        let endpointPort = NWEndpoint.Port(rawValue: port) ?? .any
        self.init(connection: NWConnection(host: NWEndpoint.Host(host), port: endpointPort, using: .deskMelt),
                  security: security)
    }

    public var remoteEndpoint: NWEndpoint { connection.endpoint }

    /// Cryptographically authenticated identity of the remote peer once the `SecureChannel` handshake succeeds.
    public var peerIdentity: SecurePeerInfo? {
        peerInfoLock.withLock { $0 }
    }

    /// Whether this connection is protected by `SecureChannel` encryption.
    public var isEncrypted: Bool {
        encryptedLock.withLock { $0 }
    }

    public func start(eventHandler: @escaping @Sendable (Event) -> Void) {
        queue.async { [self] in
            self.eventHandler = eventHandler
            connection.stateUpdateHandler = { [weak self] state in self?.handle(state) }
            connection.start(queue: queue)
        }
    }

    /// Sends a message. `completion` runs on `queue` once the data has been handed to the network stack.
    public func send(_ message: WireMessage, completion: (@Sendable (Bool) -> Void)? = nil) {
        let frameData: Data
        do {
            frameData = try FrameCodec.encode(message)
        } catch {
            queue.async { completion?(false) }
            return
        }
        queue.async { [self] in
            guard !isClosed else {
                completion?(false)
                return
            }
            let wirePayload: Data
            if sendCipher != nil {
                do {
                    wirePayload = try sendCipher!.encryptRecord(frameData)
                } catch {
                    completion?(false)
                    close(reason: error.localizedDescription)
                    return
                }
            } else {
                wirePayload = frameData
            }
            connection.send(content: wirePayload, completion: .contentProcessed { error in completion?(error == nil) })
        }
    }

    public func cancel() {
        queue.async { [self] in close(reason: nil) }
    }

    private func handle(_ state: NWConnection.State) {
        switch state {
        case .ready:
            guard !isClosed, !didStartTransport else { return }
            didStartTransport = true
            switch security {
            case .plaintext:
                eventHandler?(.ready)
                receiveHeader()
            case .clientEncrypted(let identity, let expectedServerPublicKeyHex):
                beginClientHandshake(identity: identity, expectedServerPublicKeyHex: expectedServerPublicKeyHex)
            case .serverAutoDetect(let identity, let allowPlaintextFallback):
                beginServerAutoDetect(identity: identity, allowPlaintextFallback: allowPlaintextFallback)
            }
        case .waiting(let error), .failed(let error):
            // `waiting` means the peer is unreachable right now (e.g. connection refused); treat it as a failure.
            close(reason: error.localizedDescription)
        case .cancelled:
            close(reason: nil)
        default:
            break
        }
    }

    // MARK: - SecureChannel Handshake

    private func beginClientHandshake(identity: DeviceIdentity, expectedServerPublicKeyHex: String?) {
        let handshake: SecureClientHandshake
        do {
            handshake = try SecureClientHandshake(identity: identity, expectedServerPublicKeyHex: expectedServerPublicKeyHex)
        } catch {
            close(reason: error.localizedDescription)
            return
        }
        let clientHello = handshake.makeClientHelloBytes()
        connection.send(content: clientHello, completion: .contentProcessed { [weak self] error in
            guard let self else { return }
            if let error {
                close(reason: error.localizedDescription)
                return
            }
            receiveExact(
                SecureChannel.serverHelloSize,
                onEOFReason: "Server closed the connection during handshake — check the server's Network Access Mode / Allowed Subnets or encryption settings."
            ) { [weak self] data in
                guard let self else { return }
                do {
                    let completed = try handshake.processServerHello(data)
                    peerInfoLock.withLock { $0 = completed.peer }
                    encryptedLock.withLock { $0 = true }
                    sendCipher = SecureRecordCipher(key: completed.keys.c2sKey)
                    recvCipher = SecureRecordCipher(key: completed.keys.s2cKey)
                    connection.send(content: completed.clientFinishBytes, completion: .contentProcessed { [weak self] error in
                        guard let self, !isClosed else { return }
                        if let error {
                            close(reason: error.localizedDescription)
                            return
                        }
                        eventHandler?(.ready)
                        if !isClosed { receiveEncryptedRecordLength() }
                    })
                } catch {
                    close(reason: error.localizedDescription)
                }
            }
        })
    }

    private func beginServerAutoDetect(identity: DeviceIdentity, allowPlaintextFallback: Bool) {
        // Both `SecureChannel.magic` and `FrameCodec.headerSize` are exactly 5 bytes, and `EAPP\x01` has
        // length field 0x45415050 (~1.16 GiB >> 32 MiB max frame size), so detection is unambiguous.
        receiveExact(SecureChannel.magic.count) { [weak self] first5 in
            guard let self else { return }
            if first5 == SecureChannel.magic {
                receiveExact(SecureChannel.clientHelloSize - SecureChannel.magic.count) { [weak self] rest in
                    guard let self else { return }
                    let handshake: SecureServerHandshake
                    let pending: SecureServerHandshake.PendingClientFinish
                    do {
                        handshake = try SecureServerHandshake(identity: identity)
                        var fullHello = Data()
                        fullHello.reserveCapacity(SecureChannel.clientHelloSize)
                        fullHello.append(first5)
                        fullHello.append(rest)
                        pending = try handshake.processClientHello(fullHello)
                    } catch {
                        close(reason: error.localizedDescription)
                        return
                    }
                    connection.send(content: pending.serverHelloBytes, completion: .contentProcessed { [weak self] error in
                        guard let self else { return }
                        if let error {
                            close(reason: error.localizedDescription)
                            return
                        }
                        receiveExact(SecureChannel.clientFinishSize) { [weak self] finishBytes in
                            guard let self else { return }
                            do {
                                let completed = try handshake.processClientFinish(finishBytes, pending: pending)
                                peerInfoLock.withLock { $0 = completed.peer }
                                encryptedLock.withLock { $0 = true }
                                sendCipher = SecureRecordCipher(key: completed.keys.s2cKey)
                                recvCipher = SecureRecordCipher(key: completed.keys.c2sKey)
                                eventHandler?(.ready)
                                if !isClosed { receiveEncryptedRecordLength() }
                            } catch {
                                close(reason: error.localizedDescription)
                            }
                        }
                    })
                }
            } else {
                guard allowPlaintextFallback else {
                    close(reason: SecureChannelError.encryptionRequired.localizedDescription)
                    return
                }
                eventHandler?(.ready)
                guard !isClosed else { return }
                do {
                    let header = try FrameCodec.parseHeader(first5)
                    receivePayload(kind: header.kind, length: header.length)
                } catch {
                    close(reason: "invalid frame header: \(error)")
                }
            }
        }
    }

    private func receiveExact(
        _ count: Int,
        onEOFReason: String? = nil,
        onComplete: @escaping @Sendable (Data) -> Void
    ) {
        guard count > 0 else {
            onComplete(Data())
            return
        }
        receiveExactLoop(remaining: count, accumulated: Data(), onEOFReason: onEOFReason, onComplete: onComplete)
    }

    private func receiveExactLoop(
        remaining: Int,
        accumulated: Data,
        onEOFReason: String?,
        onComplete: @escaping @Sendable (Data) -> Void
    ) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: remaining) { [weak self] data, _, isComplete, error in
            guard let self else { return }
            if let error {
                close(reason: error.localizedDescription)
                return
            }
            var buffer = accumulated
            if let data, !data.isEmpty {
                buffer.append(data)
            }
            let newRemaining = remaining - (data?.count ?? 0)
            if newRemaining == 0 {
                onComplete(buffer)
                return
            }
            if isComplete || (data?.isEmpty ?? true) {
                close(reason: onEOFReason ?? (isComplete ? nil : "connection closed during handshake or record read"))
                return
            }
            receiveExactLoop(remaining: newRemaining, accumulated: buffer, onEOFReason: onEOFReason, onComplete: onComplete)
        }
    }

    // MARK: - Encrypted Record Loop

    private func receiveEncryptedRecordLength() {
        receiveExact(4) { [weak self] lengthBytes in
            guard let self else { return }
            let rawLength = lengthBytes.withUnsafeBytes { raw -> UInt32 in
                UInt32(bigEndian: raw.loadUnaligned(as: UInt32.self))
            }
            let length = Int(rawLength)
            guard length >= SecureChannel.tagSize else {
                close(reason: SecureChannelError.recordTooShort.localizedDescription)
                return
            }
            guard length <= SecureChannel.maxRecordCiphertextLength else {
                close(reason: SecureChannelError.recordTooLarge.localizedDescription)
                return
            }
            receiveExact(length) { [weak self] ciphertextAndTag in
                guard let self else { return }
                guard recvCipher != nil else {
                    close(reason: "missing receive cipher")
                    return
                }
                do {
                    let plaintext = try recvCipher!.decryptRecord(ciphertextAndTag: ciphertextAndTag)
                    guard plaintext.count >= FrameCodec.headerSize else {
                        close(reason: "decrypted frame too short")
                        return
                    }
                    let header = try FrameCodec.parseHeader(Data(plaintext.prefix(FrameCodec.headerSize)))
                    guard plaintext.count == FrameCodec.headerSize + header.length else {
                        close(reason: "decrypted frame length mismatch")
                        return
                    }
                    let payload = Data(plaintext.dropFirst(FrameCodec.headerSize))
                    let message = try FrameCodec.decode(kind: header.kind, payload: payload)
                    eventHandler?(.message(message))
                    if !isClosed { receiveEncryptedRecordLength() }
                } catch {
                    close(reason: error.localizedDescription)
                }
            }
        }
    }

    // MARK: - Plaintext Frame Loop

    private func receiveHeader() {
        connection.receive(minimumIncompleteLength: FrameCodec.headerSize, maximumLength: FrameCodec.headerSize) {
            [weak self] data, _, isComplete, error in
            guard let self else { return }
            if let error {
                close(reason: error.localizedDescription)
                return
            }
            guard let data, data.count == FrameCodec.headerSize else {
                close(reason: isComplete ? nil : "incomplete frame header")
                return
            }
            do {
                let header = try FrameCodec.parseHeader(data)
                receivePayload(kind: header.kind, length: header.length)
            } catch {
                close(reason: "invalid frame header: \(error)")
            }
        }
    }

    private func receivePayload(kind: UInt8, length: Int) {
        guard length > 0 else {
            deliver(kind: kind, payload: Data())
            return
        }
        connection.receive(minimumIncompleteLength: length, maximumLength: length) { [weak self] data, _, _, error in
            guard let self else { return }
            if let error {
                close(reason: error.localizedDescription)
                return
            }
            guard let data, data.count == length else {
                close(reason: "incomplete frame payload")
                return
            }
            deliver(kind: kind, payload: data)
        }
    }

    private func deliver(kind: UInt8, payload: Data) {
        do {
            let message = try FrameCodec.decode(kind: kind, payload: payload)
            eventHandler?(.message(message))
            if !isClosed { receiveHeader() }
        } catch {
            close(reason: "invalid message: \(error)")
        }
    }

    private func close(reason: String?) {
        guard !isClosed else { return }
        isClosed = true
        connection.cancel()
        eventHandler?(.closed(reason: reason))
        eventHandler = nil
    }
}
