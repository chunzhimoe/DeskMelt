import Foundation
import Testing
@testable import DMTransport

/// Shared fixture tests for `P-easytier-status` (`Tests/Fixtures/transport/easytier-status.json`).
@Suite struct EasyTierStatusFixtureTests {
    private static func fixture() throws -> [String: Any] {
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "Fixtures/transport/easytier-status.json")
        return try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
    }

    @Test func peers() throws {
        for item in try #require(try Self.fixture()["peers"] as? [[String: Any]]) {
            let name = item["name"] as? String ?? "?"
            let json = try JSONSerialization.data(withJSONObject: try #require(item["json"]))
            let parsed = try EasyTierStatus.parsePeers(fromJSON: json)
            #expect(parsed.localNode?.ipv4 == item["localIpv4"] as? String, "\(name): localIpv4")
            #expect(parsed.localNode?.cidr == item["localCidr"] as? String, "\(name): localCidr")

            let expectedPeers = try #require(item["peers"] as? [[String: Any]])
            #expect(parsed.peers.count == expectedPeers.count, "\(name): count")
            for (actual, expected) in zip(parsed.peers, expectedPeers) {
                #expect(actual.ipv4 == expected["ipv4"] as? String, "\(name): ipv4")
                #expect(actual.cidr == expected["cidr"] as? String, "\(name): cidr")
                #expect(actual.hostname == expected["hostname"] as? String, "\(name): hostname")
                #expect(actual.cost == expected["cost"] as? String, "\(name): cost")
                #expect(actual.latencyMs == (expected["latencyMs"] as? NSNumber)?.doubleValue, "\(name): latencyMs")
                #expect(actual.lossRate == (expected["lossRate"] as? NSNumber)?.doubleValue, "\(name): lossRate")
                #expect(actual.tunnelProto == expected["tunnelProto"] as? String, "\(name): tunnelProto")
                #expect(actual.natType == expected["natType"] as? String, "\(name): natType")
                #expect(actual.version == expected["version"] as? String, "\(name): version")
            }
        }
    }

    @Test func nodes() throws {
        for item in try #require(try Self.fixture()["nodes"] as? [[String: Any]]) {
            let name = item["name"] as? String ?? "?"
            let json = try JSONSerialization.data(withJSONObject: try #require(item["json"]))
            let parsed = try EasyTierStatus.parseNode(fromJSON: json)
            #expect(parsed.ipv4 == item["ipv4"] as? String, "\(name): ipv4")
            #expect(parsed.cidr == item["cidr"] as? String, "\(name): cidr")
            #expect(parsed.hostname == item["hostname"] as? String, "\(name): hostname")
            #expect(parsed.version == item["version"] as? String, "\(name): version")
        }
    }
}
