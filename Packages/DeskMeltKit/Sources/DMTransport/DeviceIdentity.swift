import CryptoKit
import Foundation

// parity: P-device-identity
/// Persistent cryptographic Ed25519 identity for a DeskMelt / EasyApp device.
public struct DeviceIdentity: Sendable, Equatable {
    public enum IdentityError: Error, Equatable, Sendable {
        case invalidSeedLength
        case invalidKeyData
    }

    /// Keychain service name for storing the device's Ed25519 seed.
    public static let keychainService = "com.dmng.deskmelt.EasyApp.deviceIdentity"

    private static let deviceIDDomainPrefix = Data("EasyApp-DeviceID-v1:".utf8)

    /// 32-byte raw Ed25519 private seed.
    public let privateSeed: Data
    /// 32-byte raw Ed25519 public key.
    public let publicKeyData: Data
    /// Lowercase 64-char hex encoding of `publicKeyData`.
    public let publicKeyHex: String
    /// Lowercase 32-char hex device identifier derived from `publicKeyData`.
    public let deviceID: String
    /// Uppercase `XXXX-XXXX-XXXX-XXXX` human-readable fingerprint.
    public let fingerprint: String

    public init(seed: Data) throws {
        guard seed.count == 32 else { throw IdentityError.invalidSeedLength }
        let key: Curve25519.Signing.PrivateKey
        do {
            key = try Curve25519.Signing.PrivateKey(rawRepresentation: seed)
        } catch {
            throw IdentityError.invalidKeyData
        }
        let pub = key.publicKey.rawRepresentation
        let id = Self.deriveDeviceID(publicKey: pub)
        self.privateSeed = key.rawRepresentation
        self.publicKeyData = pub
        self.publicKeyHex = Self.hexEncode(pub)
        self.deviceID = id
        self.fingerprint = Self.formatFingerprint(id)
    }

    public static func generate() -> DeviceIdentity {
        let key = Curve25519.Signing.PrivateKey()
        // A freshly generated CryptoKit key always has a valid 32-byte raw representation.
        return try! DeviceIdentity(seed: key.rawRepresentation)
    }

    /// Loads an existing identity from Keychain or generates and stores a new one.
    public static func loadOrCreate(account: String, service: String = keychainService) -> DeviceIdentity {
        if let hex = KeychainStore.read(service: service, account: account),
           let seed = hexDecode(hex),
           let existing = try? DeviceIdentity(seed: seed) {
            return existing
        }
        let created = generate()
        KeychainStore.write(hexEncode(created.privateSeed), service: service, account: account)
        return created
    }

    /// Derives the 32-char lowercase hex device ID: `hex(SHA256("EasyApp-DeviceID-v1:" || publicKey_32bytes)[0..<16])`.
    public static func deriveDeviceID(publicKey: Data) -> String {
        var hasher = SHA256()
        hasher.update(data: deviceIDDomainPrefix)
        hasher.update(data: publicKey)
        let digest = hasher.finalize()
        return hexEncode(Data(digest.prefix(16)))
    }

    /// Formats the first 16 hex characters of a device ID as uppercase 4x4 groups (`XXXX-XXXX-XXXX-XXXX`).
    public static func formatFingerprint(_ deviceID: String) -> String {
        let cleaned = deviceID.filter { !$0.isWhitespace && $0 != "-" }.uppercased()
        let prefix = Array(cleaned.prefix(16))
        guard !prefix.isEmpty else { return "" }
        return stride(from: 0, to: prefix.count, by: 4)
            .map { String(prefix[$0..<min($0 + 4, prefix.count)]) }
            .joined(separator: "-")
    }

    /// Signs `data` with this identity's Ed25519 private key (returns 64-byte signature).
    public func sign(_ data: Data) throws -> Data {
        let key = try Curve25519.Signing.PrivateKey(rawRepresentation: privateSeed)
        return try key.signature(for: data)
    }

    /// Verifies a 64-byte Ed25519 `signature` over `data` using a 32-byte raw `publicKey`.
    public static func verify(signature: Data, for data: Data, publicKey: Data) -> Bool {
        guard signature.count == 64, publicKey.count == 32,
              let key = try? Curve25519.Signing.PublicKey(rawRepresentation: publicKey)
        else {
            return false
        }
        return key.isValidSignature(signature, for: data)
    }

    public static func hexEncode(_ data: Data) -> String {
        let digits = Array("0123456789abcdef".utf8)
        var out = [UInt8]()
        out.reserveCapacity(data.count * 2)
        for byte in data {
            out.append(digits[Int(byte >> 4)])
            out.append(digits[Int(byte & 0x0F)])
        }
        return String(decoding: out, as: UTF8.self)
    }

    public static func hexDecode(_ hex: String) -> Data? {
        let trimmed = hex.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count % 2 == 0 else { return nil }
        var bytes = [UInt8]()
        bytes.reserveCapacity(trimmed.count / 2)
        let utf8 = Array(trimmed.utf8)
        var index = 0
        while index < utf8.count {
            guard let hi = hexNibble(utf8[index]), let lo = hexNibble(utf8[index + 1]) else { return nil }
            bytes.append((hi << 4) | lo)
            index += 2
        }
        return Data(bytes)
    }

    private static func hexNibble(_ byte: UInt8) -> UInt8? {
        switch byte {
        case 48...57: byte - 48           // '0'...'9'
        case 65...70: byte - 65 + 10      // 'A'...'F'
        case 97...102: byte - 97 + 10     // 'a'...'f'
        default: nil
        }
    }
}
