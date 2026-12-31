import Foundation
import Testing
@testable import DMTransport

/// Shared fixture tests for `P-app-sharing-policy` (`Tests/Fixtures/transport/app-sharing-policy.json`).
@Suite struct AppSharingPolicyFixtureTests {
    private static func fixture() throws -> [String: Any] {
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "Fixtures/transport/app-sharing-policy.json")
        return try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
    }

    @Test func validIdentifiers() throws {
        for item in try #require(try Self.fixture()["validIdentifiers"] as? [[String: Any]]) {
            let appId = try #require(item["appId"] as? String)
            let valid = try #require(item["valid"] as? Bool)
            #expect(AppSharingPolicy.isValidAppIdentifier(appId) == valid, "identifier: \(appId)")
        }
    }

    @Test func cases() throws {
        let decoder = JSONDecoder()
        for item in try #require(try Self.fixture()["cases"] as? [[String: Any]]) {
            let name = item["name"] as? String ?? "?"
            let policyData = try JSONSerialization.data(withJSONObject: try #require(item["policy"]))
            let permData = try JSONSerialization.data(withJSONObject: try #require(item["permissions"]))
            let policy = try decoder.decode(AppSharingPolicy.self, from: policyData)
            let permissions = try decoder.decode(DevicePermissions.self, from: permData)
            let deviceId = item["deviceId"] as? String
            for check in try #require(item["checks"] as? [[String: Any]]) {
                let appId = try #require(check["appId"] as? String)
                let expectedApp = try #require(check["appAllowed"] as? Bool)
                let expectedLaunch = try #require(check["launchAllowed"] as? Bool)
                #expect(policy.isAppAllowed(appId, deviceId: deviceId, permissions: permissions) == expectedApp, "\(name): isAppAllowed(\(appId))")
                #expect(policy.isLaunchAllowed(appId, deviceId: deviceId, permissions: permissions) == expectedLaunch, "\(name): isLaunchAllowed(\(appId))")
            }
        }
    }
}
