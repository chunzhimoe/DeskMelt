import Foundation

/// A single local application entry in the server's sharing whitelist.
public struct SharedAppEntry: Codable, Sendable, Equatable, Hashable, Identifiable {
    /// Stable application identifier (bundle ID on macOS, normalized ID/AUMID on Windows — never a raw path).
    public var appId: String
    public var displayName: String
    public var version: String?
    public var category: String?
    public var enabled: Bool
    /// Optional per-device allowlist (`nil` means any trusted device whose `DevicePermissions` allow it).
    public var allowedDeviceIds: [String]?

    public var id: String { appId }

    public init(
        appId: String,
        displayName: String,
        version: String? = nil,
        category: String? = nil,
        enabled: Bool = false,
        allowedDeviceIds: [String]? = nil
    ) {
        self.appId = appId
        self.displayName = displayName
        self.version = version
        self.category = category
        self.enabled = enabled
        self.allowedDeviceIds = allowedDeviceIds
    }
}

// parity: P-app-sharing-policy
/// Server-side application sharing whitelist policy (default-deny: `whitelistOnly == true`, empty `entries`).
public struct AppSharingPolicy: Codable, Sendable, Equatable {
    /// When `true` (default), ONLY explicitly enabled apps in `entries` may be listed, launched, or streamed.
    public var whitelistOnly: Bool
    public var entries: [SharedAppEntry]

    public static let defaultDeny = AppSharingPolicy(whitelistOnly: true, entries: [])

    public init(whitelistOnly: Bool = true, entries: [SharedAppEntry] = []) {
        self.whitelistOnly = whitelistOnly
        self.entries = entries
    }

    /// Rejects empty, whitespace-only, or path-like/traversal identifiers (`/`, `\`, `..`, NUL, control chars).
    public static func isValidAppIdentifier(_ appId: String) -> Bool {
        let trimmed = appId.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed == appId else { return false }
        if appId.contains("/") || appId.contains("\\") || appId.contains("..") || appId.contains("\0") {
            return false
        }
        for scalar in appId.unicodeScalars {
            if scalar.value < 0x20 || scalar.value == 0x7F {
                return false
            }
        }
        return true
    }

    /// Whether `appId` may be listed and its windows viewed/streamed by `deviceId` under `permissions`.
    public func isAppAllowed(_ appId: String, deviceId: String?, permissions: DevicePermissions) -> Bool {
        guard Self.isValidAppIdentifier(appId) else { return false }
        guard permissions.permitsAction(.view) else { return false }
        guard permissions.permitsApp(appId) else { return false }

        let lowered = appId.lowercased()
        let entry = entries.first { $0.appId.lowercased() == lowered }

        if whitelistOnly {
            guard let entry, entry.enabled else { return false }
            if let allowedDevices = entry.allowedDeviceIds {
                guard let deviceId, allowedDevices.contains(deviceId) else { return false }
            }
            return true
        } else {
            if let entry {
                guard entry.enabled else { return false }
                if let allowedDevices = entry.allowedDeviceIds {
                    guard let deviceId, allowedDevices.contains(deviceId) else { return false }
                }
            }
            return true
        }
    }

    /// Whether `appId` may be launched by `deviceId` under `permissions`.
    public func isLaunchAllowed(_ appId: String, deviceId: String?, permissions: DevicePermissions) -> Bool {
        permissions.permitsAction(.launch) && isAppAllowed(appId, deviceId: deviceId, permissions: permissions)
    }

    /// Returns whether an entry for `appId` is currently enabled in the whitelist.
    public func isEnabled(_ appId: String) -> Bool {
        let lowered = appId.lowercased()
        return entries.first(where: { $0.appId.lowercased() == lowered })?.enabled == true
    }

    /// Upserts or toggles an entry in `entries`.
    public mutating func setEnabled(_ enabled: Bool, appId: String, displayName: String,
                                    version: String? = nil, category: String? = nil) {
        let lowered = appId.lowercased()
        if let index = entries.firstIndex(where: { $0.appId.lowercased() == lowered }) {
            entries[index].enabled = enabled
            if !displayName.isEmpty { entries[index].displayName = displayName }
            if let version { entries[index].version = version }
            if let category { entries[index].category = category }
        } else {
            entries.append(SharedAppEntry(appId: appId, displayName: displayName,
                                          version: version, category: category, enabled: enabled))
        }
    }
}
