import DMFileTransfer
import DMProtocol
import DMTransport
import Foundation
import Observation
import Synchronization

/// The server's preferences, kept per instance (`--instance`) in the user defaults; the pairing code is in the keychain.
/// The settings window edits this object on the main actor; connection queues read `ServerSettings.current`.
@MainActor @Observable
final class ServerSettings {
    /// What client sessions need, readable from any queue.
    struct Snapshot: Sendable {
        var serverName: String
        var pairingCode: String
        var allowsOtherTailscaleUsers: Bool
        var allowsFileTransfer: Bool
        /// Notifications shown on this Mac are sent to clients that ask for them (protocol 18).
        var forwardsNotifications: Bool
        /// Where received files are kept when no app takes them; empty: the Downloads folder.
        var fileSaveFolder: String
        var encoding: EncodingProfile
        /// Mode-aware network access policy settings (Phase 1 EasyTier adaptation).
        var networkAccessMode: NetworkAccessMode = .easytier
        var allowedCidrs: [String] = []
        var bindAddress: String? = nil
        var listenPort: UInt16 = TransportDefaults.serverPort
        var easyTierRpcPortal: String? = nil
        var easyTierCliPath: String? = nil
        var allowTailscaleAlongside: Bool = true
        /// Phase 2 transport security settings.
        var requireEncryption: Bool = true
        var allowLegacyPlaintextOnTailscale: Bool = false
        /// Phase 3 default-deny application sharing whitelist and user-added `.app` paths.
        var appSharingPolicy: AppSharingPolicy = .defaultDeny
        var customAppPaths: [String] = []
        /// Phase 6 coexistence guard: yield Compatible-mode global input while the local Mac user is active.
        var yieldToLocalInput: Bool = true
        /// Phase 7 independent global clipboard sharing toggle and file conflict resolution policy.
        var clipboardSharingEnabled: Bool = true
        var fileConflictPolicy: FileConflictPolicy = .rename
        /// Explicit alias for `allowsFileTransfer` alongside `clipboardSharingEnabled`.
        var fileTransferEnabled: Bool {
            get { allowsFileTransfer }
            set { allowsFileTransfer = newValue }
        }

        func networkPolicy(dynamicEasyTierCidrs: [CIDRPrefix] = []) -> NetworkPolicy {
            NetworkPolicy(
                mode: networkAccessMode,
                allowedCidrStrings: allowedCidrs,
                dynamicEasyTierCidrs: dynamicEasyTierCidrs,
                allowTailscaleAlongside: allowTailscaleAlongside
            )
        }
    }

    enum CodecChoice: String, CaseIterable, Sendable {
        case automatic, hevc, h264
    }

    enum ResolutionChoice: String, CaseIterable, Sendable {
        case automatic, retina, oneX
    }

    private enum Key {
        static let serverName = "serverName"
        static let port = "port"
        static let listenPort = "listenPort"
        static let keepsScreenUnlocked = "keepScreenUnlocked"
        static let allowsOtherTailscaleUsers = "allowOtherTailscaleUsers"
        static let allowsFileTransfer = "allowFileTransfer"
        static let forwardsNotifications = "forwardNotifications"
        static let fileSaveFolder = "fileSaveFolder"
        static let codec = "videoCodec"
        static let resolution = "videoResolution"
        static let frameRate = "videoFrameRate"
        static let networkAccessMode = "networkAccessMode"
        static let allowedCidrs = "allowedCidrs"
        static let bindAddress = "bindAddress"
        static let easyTierRpcPortal = "easyTierRpcPortal"
        static let easyTierCliPath = "easyTierCliPath"
        static let allowTailscaleAlongside = "allowTailscaleAlongside"
        static let requireEncryption = "requireEncryption"
        static let allowLegacyPlaintextOnTailscale = "allowLegacyPlaintextOnTailscale"
        static let appSharingPolicy = "appSharingPolicy"
        static let customAppPaths = "customAppPaths"
        static let yieldToLocalInput = "yieldToLocalInput"
        static let clipboardSharingEnabled = "clipboardSharingEnabled"
        static let fileConflictPolicy = "fileConflictPolicy"
    }

    nonisolated static let current = Mutex(Snapshot(serverName: "", pairingCode: "", allowsOtherTailscaleUsers: false,
                                                    allowsFileTransfer: true, forwardsNotifications: true,
                                                    fileSaveFolder: "", encoding: .recommendedForThisMac))

    @ObservationIgnored private let config: ServerInstanceConfig
    @ObservationIgnored private let defaults: UserDefaults
    /// Called after any change, e.g. to keep the screen unlocked.
    @ObservationIgnored var onChange: (() -> Void)?

    /// Empty uses the Mac's name.
    var serverNameOverride: String { didSet { save(serverNameOverride, Key.serverName) } }
    /// Takes effect when the server starts; `--port` overrides it.
    var port: Int {
        didSet {
            defaults.set(port, forKey: Key.listenPort)
            save(port, Key.port)
        }
    }
    /// Typed `UInt16` view of `port` (default `47800`).
    var listenPort: UInt16 {
        get { UInt16(clamping: port) }
        set { port = Int(newValue) }
    }
    var keepsScreenUnlocked: Bool { didSet { save(keepsScreenUnlocked, Key.keepsScreenUnlocked) } }
    var allowsOtherTailscaleUsers: Bool { didSet { save(allowsOtherTailscaleUsers, Key.allowsOtherTailscaleUsers) } }
    /// Files dropped on the server's windows are accepted (protocol 16).
    var allowsFileTransfer: Bool { didSet { save(allowsFileTransfer, Key.allowsFileTransfer) } }
    /// Notifications that appear on this Mac are sent to clients (protocol 18); reading them needs Accessibility.
    var forwardsNotifications: Bool { didSet { save(forwardsNotifications, Key.forwardsNotifications) } }
    /// A folder path; empty uses Downloads.
    var fileSaveFolder: String { didSet { save(fileSaveFolder, Key.fileSaveFolder) } }
    var codec: CodecChoice { didSet { save(codec.rawValue, Key.codec) } }
    var resolution: ResolutionChoice { didSet { save(resolution.rawValue, Key.resolution) } }
    var maxFrameRate: Int { didSet { save(maxFrameRate, Key.frameRate) } }
    var networkAccessMode: NetworkAccessMode { didSet { save(networkAccessMode.rawValue, Key.networkAccessMode) } }
    var allowedCidrs: [String] { didSet { save(allowedCidrs, Key.allowedCidrs) } }
    var bindAddress: String? { didSet { saveOptional(bindAddress, Key.bindAddress) } }
    var easyTierRpcPortal: String? { didSet { saveOptional(easyTierRpcPortal, Key.easyTierRpcPortal) } }
    var easyTierCliPath: String? { didSet { saveOptional(easyTierCliPath, Key.easyTierCliPath) } }
    var allowTailscaleAlongside: Bool { didSet { save(allowTailscaleAlongside, Key.allowTailscaleAlongside) } }
    var requireEncryption: Bool { didSet { save(requireEncryption, Key.requireEncryption) } }
    var allowLegacyPlaintextOnTailscale: Bool { didSet { save(allowLegacyPlaintextOnTailscale, Key.allowLegacyPlaintextOnTailscale) } }
    var appSharingPolicy: AppSharingPolicy { didSet { saveCodable(appSharingPolicy, Key.appSharingPolicy) } }
    var customAppPaths: [String] { didSet { save(customAppPaths, Key.customAppPaths) } }
    var yieldToLocalInput: Bool { didSet { save(yieldToLocalInput, Key.yieldToLocalInput) } }
    var clipboardSharingEnabled: Bool { didSet { save(clipboardSharingEnabled, Key.clipboardSharingEnabled) } }
    var fileConflictPolicy: FileConflictPolicy { didSet { save(fileConflictPolicy.rawValue, Key.fileConflictPolicy) } }
    var fileTransferEnabled: Bool {
        get { allowsFileTransfer }
        set { allowsFileTransfer = newValue }
    }
    private(set) var pairingCode: String

    init(config: ServerInstanceConfig) {
        self.config = config
        defaults = config.defaults
        serverNameOverride = defaults.string(forKey: Key.serverName) ?? ""
        port = defaults.object(forKey: Key.listenPort) as? Int
            ?? defaults.object(forKey: Key.port) as? Int
            ?? Int(TransportDefaults.serverPort)
        keepsScreenUnlocked = defaults.bool(forKey: Key.keepsScreenUnlocked)
        allowsOtherTailscaleUsers = defaults.bool(forKey: Key.allowsOtherTailscaleUsers)
        allowsFileTransfer = defaults.object(forKey: Key.allowsFileTransfer) as? Bool ?? true
        forwardsNotifications = defaults.object(forKey: Key.forwardsNotifications) as? Bool ?? true
        fileSaveFolder = defaults.string(forKey: Key.fileSaveFolder) ?? ""
        codec = defaults.string(forKey: Key.codec).flatMap(CodecChoice.init(rawValue:)) ?? .automatic
        resolution = defaults.string(forKey: Key.resolution).flatMap(ResolutionChoice.init(rawValue:)) ?? .automatic
        maxFrameRate = defaults.object(forKey: Key.frameRate) as? Int ?? 60
        networkAccessMode = defaults.string(forKey: Key.networkAccessMode).flatMap(NetworkAccessMode.init(rawValue:)) ?? .easytier
        allowedCidrs = defaults.stringArray(forKey: Key.allowedCidrs) ?? []
        bindAddress = Self.normalizedOptional(defaults.string(forKey: Key.bindAddress))
        easyTierRpcPortal = Self.normalizedOptional(defaults.string(forKey: Key.easyTierRpcPortal))
        easyTierCliPath = Self.normalizedOptional(defaults.string(forKey: Key.easyTierCliPath))
        allowTailscaleAlongside = defaults.object(forKey: Key.allowTailscaleAlongside) as? Bool ?? true
        requireEncryption = defaults.object(forKey: Key.requireEncryption) as? Bool ?? true
        allowLegacyPlaintextOnTailscale = defaults.object(forKey: Key.allowLegacyPlaintextOnTailscale) as? Bool ?? false
        appSharingPolicy = defaults.data(forKey: Key.appSharingPolicy)
            .flatMap { try? JSONDecoder().decode(AppSharingPolicy.self, from: $0) } ?? .defaultDeny
        customAppPaths = defaults.stringArray(forKey: Key.customAppPaths) ?? []
        yieldToLocalInput = defaults.object(forKey: Key.yieldToLocalInput) as? Bool ?? true
        clipboardSharingEnabled = defaults.object(forKey: Key.clipboardSharingEnabled) as? Bool ?? true
        fileConflictPolicy = defaults.string(forKey: Key.fileConflictPolicy)
            .flatMap(FileConflictPolicy.init(rawValue:)) ?? .rename
        pairingCode = KeychainStore.read(service: config.pairingCodeService, account: config.pairingCodeAccount) ?? ""
        if pairingCode.isEmpty { regeneratePairingCode() }
        publish()
    }

    /// The name clients show for this server.
    var serverName: String {
        let base = serverNameOverride.trimmingCharacters(in: .whitespaces).isEmpty ? Self.macName : serverNameOverride
        return config.instanceName.map { "\(base) (\($0))" } ?? base
    }

    static var macName: String { Host.current().localizedName ?? ProcessInfo.processInfo.hostName }

    /// The encoding new streams use when the client does not ask for one.
    var encoding: EncodingProfile {
        var profile = EncodingProfile.recommendedForThisMac
        switch codec {
        case .automatic: break
        case .hevc: profile.codec = .hevc
        case .h264: profile.codec = .h264
        }
        switch resolution {
        case .automatic: break
        case .retina: profile.scale = .native
        case .oneX: profile.scale = .oneX
        }
        profile.maxFrameRate = maxFrameRate
        return profile
    }

    /// A new code; clients that saved the old one need the new one the next time they connect.
    func regeneratePairingCode() {
        let code = PairingCode.generate()
        KeychainStore.write(code, service: config.pairingCodeService, account: config.pairingCodeAccount)
        pairingCode = code
        publish()
        // A six-digit code on show would hand out the old pairing code (G-94): its window closes.
        OneTimePairing.shown.withLock { $0 = nil }
    }

    private func save(_ value: Any, _ key: String) {
        defaults.set(value, forKey: key)
        publish()
        onChange?()
    }

    private func saveOptional(_ value: String?, _ key: String) {
        if let normalized = Self.normalizedOptional(value) {
            defaults.set(normalized, forKey: key)
        } else {
            defaults.removeObject(forKey: key)
        }
        publish()
        onChange?()
    }

    private static func normalizedOptional(_ value: String?) -> String? {
        guard let trimmed = value?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else { return nil }
        return trimmed
    }

    func setAppShared(_ enabled: Bool, app: ScannedApp) {
        var updated = appSharingPolicy
        updated.setEnabled(enabled, appId: app.appId, displayName: app.displayName,
                           version: app.version, category: app.category)
        appSharingPolicy = updated
    }

    func addCustomAppPath(_ path: String) {
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !customAppPaths.contains(trimmed) else { return }
        customAppPaths.append(trimmed)
    }

    func removeCustomAppPath(_ path: String) {
        customAppPaths.removeAll { $0 == path }
    }

    private func saveCodable<T: Encodable>(_ value: T, _ key: String) {
        if let data = try? JSONEncoder().encode(value) {
            defaults.set(data, forKey: key)
        }
        publish()
        onChange?()
    }

    private func publish() {
        let snapshot = Snapshot(serverName: serverName, pairingCode: pairingCode,
                                allowsOtherTailscaleUsers: allowsOtherTailscaleUsers,
                                allowsFileTransfer: allowsFileTransfer, forwardsNotifications: forwardsNotifications,
                                fileSaveFolder: fileSaveFolder, encoding: encoding,
                                networkAccessMode: networkAccessMode, allowedCidrs: allowedCidrs,
                                bindAddress: Self.normalizedOptional(bindAddress), listenPort: listenPort,
                                easyTierRpcPortal: Self.normalizedOptional(easyTierRpcPortal),
                                easyTierCliPath: Self.normalizedOptional(easyTierCliPath),
                                allowTailscaleAlongside: allowTailscaleAlongside,
                                requireEncryption: requireEncryption,
                                allowLegacyPlaintextOnTailscale: allowLegacyPlaintextOnTailscale,
                                appSharingPolicy: appSharingPolicy,
                                customAppPaths: customAppPaths,
                                yieldToLocalInput: yieldToLocalInput,
                                clipboardSharingEnabled: clipboardSharingEnabled,
                                fileConflictPolicy: fileConflictPolicy)
        Self.current.withLock { $0 = snapshot }
    }
}
