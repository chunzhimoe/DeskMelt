import Foundation
import Synchronization

/// Input delivery mode granted to a trusted client device.
public enum DeviceInputMode: String, Codable, Sendable, Equatable, Hashable, CaseIterable {
    case readOnly = "read_only"
    case background = "background"
    case compatible = "compatible"
}

/// High-level remote capability enforced server-side per trusted device.
public enum DeviceAction: String, Codable, Sendable, Equatable, Hashable, CaseIterable {
    case view
    case launch
    case control
    case fileTransfer = "file_transfer"
    case clipboard
    case audio
}

// parity: P-device-permissions
/// Per-device permission policy enforced server-side on every incoming client action.
public struct DevicePermissions: Codable, Sendable, Equatable, Hashable {
    public var allowView: Bool
    public var allowLaunch: Bool
    public var allowControl: Bool
    public var allowFileTransfer: Bool
    public var allowClipboard: Bool
    public var allowAudio: Bool
    public var inputMode: DeviceInputMode
    /// Optional app bundle ID / AUMID allowlist; `nil` permits all offered apps.
    public var allowedAppIds: [String]?

    public static let fullAccess = DevicePermissions(
        allowView: true,
        allowLaunch: true,
        allowControl: true,
        allowFileTransfer: true,
        allowClipboard: true,
        allowAudio: true,
        inputMode: .compatible,
        allowedAppIds: nil
    )

    public static let readOnly = DevicePermissions(
        allowView: true,
        allowLaunch: false,
        allowControl: false,
        allowFileTransfer: false,
        allowClipboard: false,
        allowAudio: true,
        inputMode: .readOnly,
        allowedAppIds: nil
    )

    public init(
        allowView: Bool = true,
        allowLaunch: Bool = true,
        allowControl: Bool = true,
        allowFileTransfer: Bool = true,
        allowClipboard: Bool = true,
        allowAudio: Bool = true,
        inputMode: DeviceInputMode = .compatible,
        allowedAppIds: [String]? = nil
    ) {
        self.allowView = allowView
        self.allowLaunch = allowLaunch
        self.allowControl = allowControl
        self.allowFileTransfer = allowFileTransfer
        self.allowClipboard = allowClipboard
        self.allowAudio = allowAudio
        self.inputMode = inputMode
        self.allowedAppIds = allowedAppIds
    }

    /// Evaluates whether a device with these permissions may perform `action`.
    /// Note: `.control` requires both `allowControl == true` AND `inputMode != .readOnly`.
    public func permitsAction(_ action: DeviceAction) -> Bool {
        switch action {
        case .view: allowView
        case .launch: allowLaunch
        case .control: allowControl && inputMode != .readOnly
        case .fileTransfer: allowFileTransfer
        case .clipboard: allowClipboard
        case .audio: allowAudio
        }
    }

    /// Evaluates whether a specific app ID (bundle ID / AUMID) is allowed for this device.
    public func permitsApp(_ appID: String) -> Bool {
        guard let allowedAppIds else { return true }
        return allowedAppIds.contains(appID)
    }
}

/// A cryptographically paired client device persisted by the server.
public struct TrustedDeviceRecord: Codable, Sendable, Equatable, Identifiable {
    public var deviceID: String
    public var publicKeyHex: String
    public var name: String
    public var pairedAt: Date
    public var lastSeenAt: Date
    public var permissions: DevicePermissions
    public var isRevoked: Bool

    public var id: String { deviceID }
    public var fingerprint: String { DeviceIdentity.formatFingerprint(deviceID) }

    public init(
        deviceID: String,
        publicKeyHex: String,
        name: String,
        pairedAt: Date = Date(),
        lastSeenAt: Date = Date(),
        permissions: DevicePermissions = .fullAccess,
        isRevoked: Bool = false
    ) {
        self.deviceID = deviceID
        self.publicKeyHex = publicKeyHex.lowercased()
        self.name = name
        self.pairedAt = pairedAt
        self.lastSeenAt = lastSeenAt
        self.permissions = permissions
        self.isRevoked = isRevoked
    }
}

/// Thread-safe persistent store of trusted client devices and their RBAC permissions.
public final class TrustedDeviceStore: @unchecked Sendable {
    private struct State: Sendable {
        var devices: [TrustedDeviceRecord] = []
        var onRevoke: (@Sendable (String) -> Void)?
        var onChange: (@Sendable () -> Void)?
    }

    private let fileURL: URL?
    private let state = Mutex(State())

    /// Creates a store backed by `fileURL` (or an in-memory store if `fileURL == nil`).
    public init(fileURL: URL?) {
        self.fileURL = fileURL
        if let fileURL, let data = try? Data(contentsOf: fileURL) {
            let decoder = JSONDecoder()
            decoder.dateDecodingStrategy = .iso8601
            if let loaded = try? decoder.decode([TrustedDeviceRecord].self, from: data) {
                state.withLock { $0.devices = loaded }
            }
        }
    }

    public static func defaultURL(instanceName: String? = nil) -> URL {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        let folder = base.appending(path: "DeskMelt", directoryHint: .isDirectory)
        let suffix = instanceName.map { "-\($0)" } ?? ""
        return folder.appending(path: "trusted-devices\(suffix).json")
    }

    public func setOnRevoke(_ handler: (@Sendable (String) -> Void)?) {
        state.withLock { $0.onRevoke = handler }
    }

    public func setOnChange(_ handler: (@Sendable () -> Void)?) {
        state.withLock { $0.onChange = handler }
    }

    public func allDevices() -> [TrustedDeviceRecord] {
        state.withLock { $0.devices }
    }

    public func device(id deviceID: String) -> TrustedDeviceRecord? {
        state.withLock { $0.devices.first { $0.deviceID == deviceID } }
    }

    public func isRevoked(deviceID: String) -> Bool {
        state.withLock { $0.devices.first { $0.deviceID == deviceID }?.isRevoked == true }
    }

    public func isTrusted(deviceID: String, publicKeyHex: String) -> Bool {
        let lower = publicKeyHex.lowercased()
        return state.withLock {
            guard let record = $0.devices.first(where: { $0.deviceID == deviceID }) else { return false }
            return !record.isRevoked && record.publicKeyHex.lowercased() == lower
        }
    }

    public func permissions(for deviceID: String) -> DevicePermissions? {
        state.withLock {
            guard let record = $0.devices.first(where: { $0.deviceID == deviceID }), !record.isRevoked else { return nil }
            return record.permissions
        }
    }

    @discardableResult
    public func trust(
        deviceID: String,
        publicKeyHex: String,
        name: String,
        permissions: DevicePermissions = .fullAccess
    ) -> TrustedDeviceRecord {
        let now = Date()
        let lower = publicKeyHex.lowercased()
        let (record, snapshot, onChange) = state.withLock { state -> (TrustedDeviceRecord, [TrustedDeviceRecord], (@Sendable () -> Void)?) in
            if let index = state.devices.firstIndex(where: { $0.deviceID == deviceID }) {
                state.devices[index].publicKeyHex = lower
                if !name.isEmpty { state.devices[index].name = name }
                state.devices[index].lastSeenAt = now
                state.devices[index].isRevoked = false
                return (state.devices[index], state.devices, state.onChange)
            }
            let created = TrustedDeviceRecord(
                deviceID: deviceID,
                publicKeyHex: lower,
                name: name.isEmpty ? deviceID : name,
                pairedAt: now,
                lastSeenAt: now,
                permissions: permissions,
                isRevoked: false
            )
            state.devices.insert(created, at: 0)
            return (created, state.devices, state.onChange)
        }
        persist(snapshot)
        onChange?()
        return record
    }

    public func touchLastSeen(deviceID: String, name: String? = nil) {
        let now = Date()
        let (snapshot, onChange) = state.withLock { state -> ([TrustedDeviceRecord]?, (@Sendable () -> Void)?) in
            guard let index = state.devices.firstIndex(where: { $0.deviceID == deviceID }) else { return (nil, nil) }
            state.devices[index].lastSeenAt = now
            if let name, !name.isEmpty { state.devices[index].name = name }
            return (state.devices, state.onChange)
        }
        if let snapshot {
            persist(snapshot)
            onChange?()
        }
    }

    public func updatePermissions(deviceID: String, permissions: DevicePermissions) {
        let (snapshot, onChange) = state.withLock { state -> ([TrustedDeviceRecord]?, (@Sendable () -> Void)?) in
            guard let index = state.devices.firstIndex(where: { $0.deviceID == deviceID }) else { return (nil, nil) }
            state.devices[index].permissions = permissions
            return (state.devices, state.onChange)
        }
        if let snapshot {
            persist(snapshot)
            onChange?()
        }
    }

    public func revoke(deviceID: String) {
        let (snapshot, onRevoke, onChange) = state.withLock { state -> ([TrustedDeviceRecord]?, (@Sendable (String) -> Void)?, (@Sendable () -> Void)?) in
            guard let index = state.devices.firstIndex(where: { $0.deviceID == deviceID }) else {
                return (nil, state.onRevoke, nil)
            }
            state.devices[index].isRevoked = true
            return (state.devices, state.onRevoke, state.onChange)
        }
        if let snapshot {
            persist(snapshot)
            onChange?()
        }
        onRevoke?(deviceID)
    }

    public func unrevoke(deviceID: String) {
        let (snapshot, onChange) = state.withLock { state -> ([TrustedDeviceRecord]?, (@Sendable () -> Void)?) in
            guard let index = state.devices.firstIndex(where: { $0.deviceID == deviceID }) else { return (nil, nil) }
            state.devices[index].isRevoked = false
            return (state.devices, state.onChange)
        }
        if let snapshot {
            persist(snapshot)
            onChange?()
        }
    }

    public func delete(deviceID: String) {
        let (snapshot, onRevoke, onChange) = state.withLock { state -> ([TrustedDeviceRecord]?, (@Sendable (String) -> Void)?, (@Sendable () -> Void)?) in
            let before = state.devices.count
            state.devices.removeAll { $0.deviceID == deviceID }
            guard state.devices.count != before else { return (nil, state.onRevoke, nil) }
            return (state.devices, state.onRevoke, state.onChange)
        }
        if let snapshot {
            persist(snapshot)
            onChange?()
        }
        onRevoke?(deviceID)
    }

    private func persist(_ records: [TrustedDeviceRecord]) {
        guard let fileURL else { return }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        encoder.dateEncodingStrategy = .iso8601
        guard let data = try? encoder.encode(records) else { return }
        let dir = fileURL.deletingLastPathComponent()
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try? data.write(to: fileURL, options: .atomic)
    }
}
