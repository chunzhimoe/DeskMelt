import CryptoKit
import Foundation
import Security

/// Cryptographically verified identity of the remote peer after a `SecureChannel` handshake.
public struct SecurePeerInfo: Sendable, Equatable {
    public let deviceID: String
    public let publicKeyData: Data
    public let publicKeyHex: String
    public let fingerprint: String

    public init(publicKeyData: Data) {
        self.publicKeyData = publicKeyData
        self.publicKeyHex = DeviceIdentity.hexEncode(publicKeyData)
        self.deviceID = DeviceIdentity.deriveDeviceID(publicKey: publicKeyData)
        self.fingerprint = DeviceIdentity.formatFingerprint(self.deviceID)
    }
}

public enum SecureChannelError: Error, LocalizedError, Equatable, Sendable {
    case invalidMagic
    case invalidMessageLength
    case invalidPublicKey
    case invalidSignature
    case weakSharedSecret
    case peerKeyMismatch(expected: String, actual: String)
    case recordTooLarge
    case recordTooShort
    case counterOverflow
    case decryptionFailed
    case encryptionRequired

    public var errorDescription: String? {
        switch self {
        case .invalidMagic: "Invalid EasyApp secure channel header."
        case .invalidMessageLength: "Invalid secure handshake message length."
        case .invalidPublicKey: "Invalid peer cryptographic public key."
        case .invalidSignature: "Peer handshake signature verification failed."
        case .weakSharedSecret: "Rejected weak all-zero X25519 shared secret."
        case .peerKeyMismatch(let expected, let actual):
            "Server identity key changed (expected \(expected.prefix(12))…, got \(actual.prefix(12))…)."
        case .recordTooLarge: "Encrypted record exceeds maximum allowed size."
        case .recordTooShort: "Encrypted record is shorter than the authentication tag."
        case .counterOverflow: "Encrypted session nonce counter exhausted."
        case .decryptionFailed: "Encrypted frame authentication or decryption failed."
        case .encryptionRequired: "Server requires an encrypted connection."
        }
    }
}

// parity: P-secure-channel
/// Authenticated encrypted transport primitives: X25519 ECDH + Ed25519 mutual authentication + HKDF-SHA256 + ChaCha20-Poly1305.
public enum SecureChannel {
    /// 5-byte preamble `EAPP\x01`.
    public static let magic = Data([0x45, 0x41, 0x50, 0x50, 0x01])
    public static let clientHelloSize = 85    // 5 + 32 + 32 + 16
    public static let serverHelloSize = 149   // 5 + 32 + 32 + 16 + 64
    public static let clientFinishSize = 64   // 64
    public static let tagSize = 16
    public static let maxRecordCiphertextLength = 32 * 1024 * 1024 + tagSize

    private static let handshakeDomainPrefix = Data("EasyApp-Handshake-v1:".utf8)
    private static let c2sInfo = Data("EasyApp-c2s-v1".utf8)
    private static let s2cInfo = Data("EasyApp-s2c-v1".utf8)

    public struct SessionKeys: Sendable, Equatable {
        public let c2sKey: Data
        public let s2cKey: Data

        public init(c2sKey: Data, s2cKey: Data) {
            self.c2sKey = c2sKey
            self.s2cKey = s2cKey
        }
    }

    public struct ClientHello: Sendable, Equatable {
        public let ephemeralPublicKey: Data // 32 bytes (X25519)
        public let identityPublicKey: Data  // 32 bytes (Ed25519)
        public let nonce: Data              // 16 bytes

        public init(ephemeralPublicKey: Data, identityPublicKey: Data, nonce: Data) throws {
            guard ephemeralPublicKey.count == 32, identityPublicKey.count == 32, nonce.count == 16 else {
                throw SecureChannelError.invalidMessageLength
            }
            self.ephemeralPublicKey = ephemeralPublicKey
            self.identityPublicKey = identityPublicKey
            self.nonce = nonce
        }

        public func encode() -> Data {
            var out = Data()
            out.reserveCapacity(SecureChannel.clientHelloSize)
            out.append(SecureChannel.magic)
            out.append(ephemeralPublicKey)
            out.append(identityPublicKey)
            out.append(nonce)
            return out
        }

        public static func decode(_ data: Data) throws -> ClientHello {
            guard data.count == SecureChannel.clientHelloSize else {
                throw SecureChannelError.invalidMessageLength
            }
            guard data.prefix(5) == SecureChannel.magic else {
                throw SecureChannelError.invalidMagic
            }
            let eph = Data(data[data.startIndex + 5 ..< data.startIndex + 37])
            let idPub = Data(data[data.startIndex + 37 ..< data.startIndex + 69])
            let nonce = Data(data[data.startIndex + 69 ..< data.startIndex + 85])
            return try ClientHello(ephemeralPublicKey: eph, identityPublicKey: idPub, nonce: nonce)
        }
    }

    public struct ServerHello: Sendable, Equatable {
        public let ephemeralPublicKey: Data // 32 bytes (X25519)
        public let identityPublicKey: Data  // 32 bytes (Ed25519)
        public let nonce: Data              // 16 bytes
        public let signature: Data          // 64 bytes (Ed25519 over transcript_1)

        public init(ephemeralPublicKey: Data, identityPublicKey: Data, nonce: Data, signature: Data) throws {
            guard ephemeralPublicKey.count == 32, identityPublicKey.count == 32,
                  nonce.count == 16, signature.count == 64
            else {
                throw SecureChannelError.invalidMessageLength
            }
            self.ephemeralPublicKey = ephemeralPublicKey
            self.identityPublicKey = identityPublicKey
            self.nonce = nonce
            self.signature = signature
        }

        public func encode() -> Data {
            var out = Data()
            out.reserveCapacity(SecureChannel.serverHelloSize)
            out.append(SecureChannel.magic)
            out.append(ephemeralPublicKey)
            out.append(identityPublicKey)
            out.append(nonce)
            out.append(signature)
            return out
        }

        public static func decode(_ data: Data) throws -> ServerHello {
            guard data.count == SecureChannel.serverHelloSize else {
                throw SecureChannelError.invalidMessageLength
            }
            guard data.prefix(5) == SecureChannel.magic else {
                throw SecureChannelError.invalidMagic
            }
            let eph = Data(data[data.startIndex + 5 ..< data.startIndex + 37])
            let idPub = Data(data[data.startIndex + 37 ..< data.startIndex + 69])
            let nonce = Data(data[data.startIndex + 69 ..< data.startIndex + 85])
            let sig = Data(data[data.startIndex + 85 ..< data.startIndex + 149])
            return try ServerHello(ephemeralPublicKey: eph, identityPublicKey: idPub, nonce: nonce, signature: sig)
        }
    }

    public static func randomBytes(_ count: Int) -> Data {
        var bytes = [UInt8](repeating: 0, count: count)
        let status = SecRandomCopyBytes(kSecRandomDefault, count, &bytes)
        precondition(status == errSecSuccess, "SecRandomCopyBytes failed")
        return Data(bytes)
    }

    /// `SHA256("EasyApp-Handshake-v1:" || c_eph || c_id || c_nonce || s_eph || s_id || s_nonce)`.
    public static func transcript1(
        clientEphemeralPub: Data,
        clientIdentityPub: Data,
        clientNonce: Data,
        serverEphemeralPub: Data,
        serverIdentityPub: Data,
        serverNonce: Data
    ) -> Data {
        var hasher = SHA256()
        hasher.update(data: handshakeDomainPrefix)
        hasher.update(data: clientEphemeralPub)
        hasher.update(data: clientIdentityPub)
        hasher.update(data: clientNonce)
        hasher.update(data: serverEphemeralPub)
        hasher.update(data: serverIdentityPub)
        hasher.update(data: serverNonce)
        return Data(hasher.finalize())
    }

    /// `SHA256(transcript_1 || server_sig)`.
    public static func transcript2(transcript1: Data, serverSignature: Data) -> Data {
        var hasher = SHA256()
        hasher.update(data: transcript1)
        hasher.update(data: serverSignature)
        return Data(hasher.finalize())
    }

    /// Computes X25519 shared secret and rejects all-zero output.
    public static func computeSharedSecret(ephemeralPrivateSeed: Data, peerEphemeralPublicKey: Data) throws -> Data {
        guard ephemeralPrivateSeed.count == 32, peerEphemeralPublicKey.count == 32 else {
            throw SecureChannelError.invalidPublicKey
        }
        let priv: Curve25519.KeyAgreement.PrivateKey
        let pub: Curve25519.KeyAgreement.PublicKey
        do {
            priv = try Curve25519.KeyAgreement.PrivateKey(rawRepresentation: ephemeralPrivateSeed)
            pub = try Curve25519.KeyAgreement.PublicKey(rawRepresentation: peerEphemeralPublicKey)
        } catch {
            throw SecureChannelError.invalidPublicKey
        }
        let secret: SharedSecret
        do {
            secret = try priv.sharedSecretFromKeyAgreement(with: pub)
        } catch {
            throw SecureChannelError.weakSharedSecret
        }
        let raw = secret.withUnsafeBytes { Data($0) }
        guard raw.count == 32, !raw.allSatisfy({ $0 == 0 }) else {
            throw SecureChannelError.weakSharedSecret
        }
        return raw
    }

    /// Derives `c2s_key` and `s2c_key` via HKDF-SHA256 over the X25519 shared secret and `transcript_2` salt.
    public static func deriveSessionKeys(sharedSecret: Data, transcript2: Data) throws -> SessionKeys {
        guard sharedSecret.count == 32, !sharedSecret.allSatisfy({ $0 == 0 }) else {
            throw SecureChannelError.weakSharedSecret
        }
        guard transcript2.count == 32 else {
            throw SecureChannelError.invalidMessageLength
        }
        let ikm = SymmetricKey(data: sharedSecret)
        let c2s = HKDF<SHA256>.deriveKey(inputKeyMaterial: ikm, salt: transcript2, info: c2sInfo, outputByteCount: 32)
        let s2c = HKDF<SHA256>.deriveKey(inputKeyMaterial: ikm, salt: transcript2, info: s2cInfo, outputByteCount: 32)
        let c2sData = c2s.withUnsafeBytes { Data($0) }
        let s2cData = s2c.withUnsafeBytes { Data($0) }
        return SessionKeys(c2sKey: c2sData, s2cKey: s2cData)
    }

    /// Builds a 12-byte ChaCha20-Poly1305 nonce: `[0, 0, 0, 0] || counter_u64_be`.
    public static func makeNonce(counter: UInt64) throws -> ChaChaPoly.Nonce {
        var bytes = Data(count: 12)
        var be = counter.bigEndian
        withUnsafeBytes(of: &be) { raw in
            bytes.replaceSubrange(4..<12, with: raw)
        }
        return try ChaChaPoly.Nonce(data: bytes)
    }

    /// Builds 12-byte AAD: `counter_u64_be || plaintext_len_u32_be`.
    public static func makeAAD(counter: UInt64, plaintextLength: UInt32) -> Data {
        var aad = Data(count: 12)
        var c = counter.bigEndian
        var len = plaintextLength.bigEndian
        withUnsafeBytes(of: &c) { aad.replaceSubrange(0..<8, with: $0) }
        withUnsafeBytes(of: &len) { aad.replaceSubrange(8..<12, with: $0) }
        return aad
    }

    /// Encrypts one plaintext payload into `ciphertext_len(u32 BE) || ciphertext || tag(16)`.
    public static func sealRecord(plaintext: Data, key: Data, counter: UInt64) throws -> Data {
        guard plaintext.count <= maxRecordCiphertextLength - tagSize else {
            throw SecureChannelError.recordTooLarge
        }
        guard key.count == 32 else { throw SecureChannelError.weakSharedSecret }
        let nonce = try makeNonce(counter: counter)
        let aad = makeAAD(counter: counter, plaintextLength: UInt32(plaintext.count))
        let sealed = try ChaChaPoly.seal(plaintext, using: SymmetricKey(data: key), nonce: nonce, authenticating: aad)
        let bodyLength = UInt32(sealed.ciphertext.count + sealed.tag.count)
        var out = Data()
        out.reserveCapacity(4 + Int(bodyLength))
        var beLen = bodyLength.bigEndian
        withUnsafeBytes(of: &beLen) { out.append(contentsOf: $0) }
        out.append(sealed.ciphertext)
        out.append(sealed.tag)
        return out
    }

    /// Decrypts one record payload (`ciphertext || tag(16)`, without the 4-byte length prefix).
    public static func openRecord(ciphertextAndTag: Data, key: Data, counter: UInt64) throws -> Data {
        guard ciphertextAndTag.count >= tagSize else {
            throw SecureChannelError.recordTooShort
        }
        guard ciphertextAndTag.count <= maxRecordCiphertextLength else {
            throw SecureChannelError.recordTooLarge
        }
        guard key.count == 32 else { throw SecureChannelError.weakSharedSecret }
        let plaintextLength = ciphertextAndTag.count - tagSize
        let ciphertext = ciphertextAndTag.prefix(plaintextLength)
        let tag = ciphertextAndTag.suffix(tagSize)
        let nonce = try makeNonce(counter: counter)
        let aad = makeAAD(counter: counter, plaintextLength: UInt32(plaintextLength))
        do {
            let box = try ChaChaPoly.SealedBox(nonce: nonce, ciphertext: ciphertext, tag: tag)
            return try ChaChaPoly.open(box, using: SymmetricKey(data: key), authenticating: aad)
        } catch {
            throw SecureChannelError.decryptionFailed
        }
    }
}

/// Stateful per-direction record cipher with strict monotonic counter enforcement.
public struct SecureRecordCipher: Sendable {
    private let key: Data
    public private(set) var counter: UInt64 = 0

    public init(key: Data) {
        self.key = key
    }

    public mutating func encryptRecord(_ plaintext: Data) throws -> Data {
        guard counter < UInt64.max else { throw SecureChannelError.counterOverflow }
        let record = try SecureChannel.sealRecord(plaintext: plaintext, key: key, counter: counter)
        counter += 1
        return record
    }

    public mutating func decryptRecord(ciphertextAndTag: Data) throws -> Data {
        guard counter < UInt64.max else { throw SecureChannelError.counterOverflow }
        let plaintext = try SecureChannel.openRecord(ciphertextAndTag: ciphertextAndTag, key: key, counter: counter)
        counter += 1
        return plaintext
    }
}

/// Client-side handshake state machine (supports deterministic seeds/nonces for golden vector testing).
public struct SecureClientHandshake: Sendable {
    private let identity: DeviceIdentity
    private let ephemeralSeed: Data
    private let clientHello: SecureChannel.ClientHello
    private let expectedServerPublicKeyHex: String?

    public init(
        identity: DeviceIdentity,
        expectedServerPublicKeyHex: String? = nil,
        ephemeralSeed: Data? = nil,
        nonce: Data? = nil
    ) throws {
        self.identity = identity
        self.expectedServerPublicKeyHex = expectedServerPublicKeyHex?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let seed: Data
        let ephPub: Data
        if let ephemeralSeed {
            guard ephemeralSeed.count == 32 else { throw SecureChannelError.invalidPublicKey }
            let priv = try Curve25519.KeyAgreement.PrivateKey(rawRepresentation: ephemeralSeed)
            seed = priv.rawRepresentation
            ephPub = priv.publicKey.rawRepresentation
        } else {
            let priv = Curve25519.KeyAgreement.PrivateKey()
            seed = priv.rawRepresentation
            ephPub = priv.publicKey.rawRepresentation
        }
        self.ephemeralSeed = seed
        let clientNonce = nonce ?? SecureChannel.randomBytes(16)
        self.clientHello = try SecureChannel.ClientHello(
            ephemeralPublicKey: ephPub,
            identityPublicKey: identity.publicKeyData,
            nonce: clientNonce
        )
    }

    public func makeClientHelloBytes() -> Data {
        clientHello.encode()
    }

    public struct Completed: Sendable {
        public let clientFinishBytes: Data
        public let peer: SecurePeerInfo
        public let keys: SecureChannel.SessionKeys
        public let transcript1: Data
        public let transcript2: Data
    }

    public func processServerHello(_ bytes: Data) throws -> Completed {
        let serverHello = try SecureChannel.ServerHello.decode(bytes)
        let t1 = SecureChannel.transcript1(
            clientEphemeralPub: clientHello.ephemeralPublicKey,
            clientIdentityPub: clientHello.identityPublicKey,
            clientNonce: clientHello.nonce,
            serverEphemeralPub: serverHello.ephemeralPublicKey,
            serverIdentityPub: serverHello.identityPublicKey,
            serverNonce: serverHello.nonce
        )
        guard DeviceIdentity.verify(signature: serverHello.signature, for: t1, publicKey: serverHello.identityPublicKey) else {
            throw SecureChannelError.invalidSignature
        }
        let peer = SecurePeerInfo(publicKeyData: serverHello.identityPublicKey)
        if let expected = expectedServerPublicKeyHex, !expected.isEmpty, expected != peer.publicKeyHex {
            throw SecureChannelError.peerKeyMismatch(expected: expected, actual: peer.publicKeyHex)
        }
        let t2 = SecureChannel.transcript2(transcript1: t1, serverSignature: serverHello.signature)
        let clientSig = try identity.sign(t2)
        let shared = try SecureChannel.computeSharedSecret(
            ephemeralPrivateSeed: ephemeralSeed,
            peerEphemeralPublicKey: serverHello.ephemeralPublicKey
        )
        let keys = try SecureChannel.deriveSessionKeys(sharedSecret: shared, transcript2: t2)
        return Completed(clientFinishBytes: clientSig, peer: peer, keys: keys, transcript1: t1, transcript2: t2)
    }
}

/// Server-side handshake state machine (supports deterministic seeds/nonces for golden vector testing).
public struct SecureServerHandshake: Sendable {
    private let identity: DeviceIdentity
    private let ephemeralSeed: Data
    private let serverNonce: Data

    public init(identity: DeviceIdentity, ephemeralSeed: Data? = nil, nonce: Data? = nil) throws {
        self.identity = identity
        if let ephemeralSeed {
            guard ephemeralSeed.count == 32 else { throw SecureChannelError.invalidPublicKey }
            let priv = try Curve25519.KeyAgreement.PrivateKey(rawRepresentation: ephemeralSeed)
            self.ephemeralSeed = priv.rawRepresentation
        } else {
            self.ephemeralSeed = Curve25519.KeyAgreement.PrivateKey().rawRepresentation
        }
        self.serverNonce = nonce ?? SecureChannel.randomBytes(16)
    }

    public struct PendingClientFinish: Sendable {
        public let serverHelloBytes: Data
        public let clientIdentityPublicKey: Data
        public let clientEphemeralPublicKey: Data
        public let transcript1: Data
        public let transcript2: Data
    }

    public struct Completed: Sendable {
        public let peer: SecurePeerInfo
        public let keys: SecureChannel.SessionKeys
        public let transcript1: Data
        public let transcript2: Data
    }

    public func processClientHello(_ bytes: Data) throws -> PendingClientFinish {
        let clientHello = try SecureChannel.ClientHello.decode(bytes)
        let serverEphPriv = try Curve25519.KeyAgreement.PrivateKey(rawRepresentation: ephemeralSeed)
        let serverEphPub = serverEphPriv.publicKey.rawRepresentation
        let t1 = SecureChannel.transcript1(
            clientEphemeralPub: clientHello.ephemeralPublicKey,
            clientIdentityPub: clientHello.identityPublicKey,
            clientNonce: clientHello.nonce,
            serverEphemeralPub: serverEphPub,
            serverIdentityPub: identity.publicKeyData,
            serverNonce: serverNonce
        )
        let serverSig = try identity.sign(t1)
        let serverHello = try SecureChannel.ServerHello(
            ephemeralPublicKey: serverEphPub,
            identityPublicKey: identity.publicKeyData,
            nonce: serverNonce,
            signature: serverSig
        )
        let t2 = SecureChannel.transcript2(transcript1: t1, serverSignature: serverSig)
        return PendingClientFinish(
            serverHelloBytes: serverHello.encode(),
            clientIdentityPublicKey: clientHello.identityPublicKey,
            clientEphemeralPublicKey: clientHello.ephemeralPublicKey,
            transcript1: t1,
            transcript2: t2
        )
    }

    public func processClientFinish(_ bytes: Data, pending: PendingClientFinish) throws -> Completed {
        guard bytes.count == SecureChannel.clientFinishSize else {
            throw SecureChannelError.invalidMessageLength
        }
        guard DeviceIdentity.verify(signature: bytes, for: pending.transcript2, publicKey: pending.clientIdentityPublicKey) else {
            throw SecureChannelError.invalidSignature
        }
        let shared = try SecureChannel.computeSharedSecret(
            ephemeralPrivateSeed: ephemeralSeed,
            peerEphemeralPublicKey: pending.clientEphemeralPublicKey
        )
        let keys = try SecureChannel.deriveSessionKeys(sharedSecret: shared, transcript2: pending.transcript2)
        let peer = SecurePeerInfo(publicKeyData: pending.clientIdentityPublicKey)
        return Completed(peer: peer, keys: keys, transcript1: pending.transcript1, transcript2: pending.transcript2)
    }
}
