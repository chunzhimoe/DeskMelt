import Foundation
import Testing
@testable import DMTransport

/// Shared fixture tests for `P-network-policy` (`Tests/Fixtures/transport/network-policy.json`).
@Suite struct NetworkPolicyFixtureTests {
    private static func fixture() throws -> [String: Any] {
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "Fixtures/transport/network-policy.json")
        return try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
    }

    @Test func cidrParse() throws {
        for item in try #require(try Self.fixture()["cidrParse"] as? [[String: Any]]) {
            let input = try #require(item["input"] as? String)
            let valid = try #require(item["valid"] as? Bool)
            #expect((CIDRPrefix(input) != nil) == valid, "cidr: \(input)")
        }
    }

    @Test func policies() throws {
        for group in try #require(try Self.fixture()["policies"] as? [[String: Any]]) {
            let name = group["name"] as? String ?? "?"
            let mode = try #require((group["mode"] as? String).flatMap(NetworkAccessMode.init(rawValue:)), "\(name)")
            let allowed = (group["allowedCidrs"] as? [String] ?? []).compactMap(CIDRPrefix.init)
            let dynamic = (group["dynamicEasyTierCidrs"] as? [String] ?? []).compactMap(CIDRPrefix.init)
            let allowTailscale = group["allowTailscaleAlongside"] as? Bool ?? false
            let policy = NetworkPolicy(
                mode: mode,
                allowedCidrs: allowed,
                dynamicEasyTierCidrs: dynamic,
                allowTailscaleAlongside: allowTailscale
            )
            for testCase in try #require(group["cases"] as? [[String: Any]]) {
                let ip = try #require(testCase["ip"] as? String)
                let expected = try #require(testCase["allowed"] as? Bool)
                #expect(policy.isAllowed(ip) == expected, "\(name): \(ip)")
            }
        }
    }
}
