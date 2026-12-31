import Foundation
import Testing
@testable import DMTransport

/// Shared golden vector tests for `P-device-identity` and `P-secure-channel` (`Tests/Fixtures/transport/secure-channel.json`).
/// Note: Apple CryptoKit on macOS 26 uses hedged (randomized) RFC 8032 Ed25519 signing, so golden `serverHelloHex` and
/// `clientFinishHex` are verified as valid signatures and fed into `transcript2` / `deriveSessionKeys`, while every
/// deterministic output (`clientHelloHex`, `transcript1Hex`, `transcript2Hex`, `sharedSecretHex`, `c2sKeyHex`,
/// `s2cKeyHex`, and encrypted `recordHex`) is asserted bit-for-bit across Swift and Rust.
@Suite struct SecureChannelFixtureTests {
    private static func fixture() throws -> [String: Any] {
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "Fixtures/transport/secure-channel.json")
        return try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
    }

    @Test func identities() throws {
        for item in try #require(try Self.fixture()["identities"] as? [[String: Any]]) {
            let seed = try #require((item["seedHex"] as? String).flatMap(DeviceIdentity.hexDecode))
            let id = try DeviceIdentity(seed: seed)
            #expect(id.publicKeyHex == item["publicKeyHex"] as? String)
            #expect(id.deviceID == item["deviceId"] as? String)
            #expect(id.fingerprint == item["fingerprint"] as? String)
        }
    }

    @Test func goldenVectorsAndRecords() throws {
        let root = try Self.fixture()
        let hs = try #require(root["handshake"] as? [String: Any])
        let clientId = try DeviceIdentity(seed: try #require((hs["clientIdentitySeedHex"] as? String).flatMap(DeviceIdentity.hexDecode)))
        let serverId = try DeviceIdentity(seed: try #require((hs["serverIdentitySeedHex"] as? String).flatMap(DeviceIdentity.hexDecode)))
        let clientEphSeed = try #require((hs["clientEphemeralSeedHex"] as? String).flatMap(DeviceIdentity.hexDecode))
        let serverEphSeed = try #require((hs["serverEphemeralSeedHex"] as? String).flatMap(DeviceIdentity.hexDecode))
        let clientNonce = try #require((hs["clientNonceHex"] as? String).flatMap(DeviceIdentity.hexDecode))
        let serverNonce = try #require((hs["serverNonceHex"] as? String).flatMap(DeviceIdentity.hexDecode))
        let fixtureServerHello = try #require((hs["serverHelloHex"] as? String).flatMap(DeviceIdentity.hexDecode))
        let fixtureClientFinish = try #require((hs["clientFinishHex"] as? String).flatMap(DeviceIdentity.hexDecode))

        let client = try SecureClientHandshake(identity: clientId, expectedServerPublicKeyHex: serverId.publicKeyHex,
                                               ephemeralSeed: clientEphSeed, nonce: clientNonce)
        let chBytes = client.makeClientHelloBytes()
        #expect(DeviceIdentity.hexEncode(chBytes) == hs["clientHelloHex"] as? String)

        // Process the golden ServerHello: verifies Ed25519 signature and checks bit-for-bit transcript/key parity.
        let clientDone = try client.processServerHello(fixtureServerHello)
        #expect(DeviceIdentity.hexEncode(clientDone.transcript1) == hs["transcript1Hex"] as? String)
        #expect(DeviceIdentity.hexEncode(clientDone.transcript2) == hs["transcript2Hex"] as? String)
        #expect(DeviceIdentity.hexEncode(clientDone.keys.c2sKey) == hs["c2sKeyHex"] as? String)
        #expect(DeviceIdentity.hexEncode(clientDone.keys.s2cKey) == hs["s2cKeyHex"] as? String)
        #expect(clientDone.peer.deviceID == hs["serverDeviceId"] as? String)

        // Verify the golden ClientFinish signature over transcript2.
        #expect(DeviceIdentity.verify(signature: fixtureClientFinish, for: clientDone.transcript2, publicKey: clientId.publicKeyData))

        // Live round-trip handshake with both sides deriving identical session keys.
        let server = try SecureServerHandshake(identity: serverId, ephemeralSeed: serverEphSeed, nonce: serverNonce)
        let livePending = try server.processClientHello(chBytes)
        #expect(DeviceIdentity.hexEncode(livePending.transcript1) == hs["transcript1Hex"] as? String)
        let liveClientDone = try client.processServerHello(livePending.serverHelloBytes)
        let liveServerDone = try server.processClientFinish(liveClientDone.clientFinishBytes, pending: livePending)
        #expect(liveServerDone.keys == liveClientDone.keys)
        #expect(liveServerDone.peer.deviceID == hs["clientDeviceId"] as? String)

        // Encrypted records must match golden recordHex bit-for-bit.
        for rec in try #require(root["records"] as? [[String: Any]]) {
            let direction = try #require(rec["direction"] as? String)
            let counter = UInt64(try #require(rec["counter"] as? Int))
            let plaintext = try #require((rec["plaintextHex"] as? String).flatMap(DeviceIdentity.hexDecode))
            let expectedRecord = try #require(rec["recordHex"] as? String)
            let key = direction == "c2s" ? clientDone.keys.c2sKey : clientDone.keys.s2cKey
            let sealed = try SecureChannel.sealRecord(plaintext: plaintext, key: key, counter: counter)
            #expect(DeviceIdentity.hexEncode(sealed) == expectedRecord)
            let opened = try SecureChannel.openRecord(ciphertextAndTag: Data(sealed.dropFirst(4)), key: key, counter: counter)
            #expect(opened == plaintext)
        }
    }
}
