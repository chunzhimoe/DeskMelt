import Foundation
import Testing
@testable import DMTransport

/// Shared fixture tests for `P-device-permissions` (`Tests/Fixtures/transport/device-permissions.json`).
@Suite struct DevicePermissionsFixtureTests {
    private static func fixture() throws -> [String: Any] {
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "Fixtures/transport/device-permissions.json")
        return try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
    }

    @Test func cases() throws {
        let decoder = JSONDecoder()
        for item in try #require(try Self.fixture()["cases"] as? [[String: Any]]) {
            let name = item["name"] as? String ?? "?"
            let permData = try JSONSerialization.data(withJSONObject: try #require(item["permissions"]))
            let permissions = try decoder.decode(DevicePermissions.self, from: permData)
            let actions = try #require(item["actions"] as? [String: Bool])
            for (actionKey, expected) in actions {
                let action = try #require(DeviceAction(rawValue: actionKey), "\(name): unknown action \(actionKey)")
                #expect(permissions.permitsAction(action) == expected, "\(name): \(actionKey)")
            }
            for app in try #require(item["apps"] as? [[String: Any]]) {
                let appID = try #require(app["appId"] as? String)
                let expected = try #require(app["allowed"] as? Bool)
                #expect(permissions.permitsApp(appID) == expected, "\(name): app \(appID)")
            }
        }
    }
}
