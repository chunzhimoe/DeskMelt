import DMLocalization
import DMProtocol
import DMTransport
import Foundation
import Observation

/// All servers this client is connected to, with the settings and saved servers they share.
@MainActor @Observable
public final class ConnectionManager {
    public private(set) var connections: [HostConnection] = []
    public let settings: ClientSettings
    public let windowListHistory: WindowListHistoryStore
    public let appListHistory: AppListHistoryStore
    public let servers: SavedServerStore
    public let launchers: AppLaunchStore
    /// Unified cross-device App Center store (favorites, recent launches, custom order).
    public let appCenter: AppCenterStore
    /// Optional platform bridge for creating and cleaning up local Spotlight/Dock `.app` launchers.
    @ObservationIgnored public weak var launcherBridge: (any LocalLauncherBridge)?
    /// Timeout for silent local-launcher invocations before surfacing an actionable error.
    @ObservationIgnored public var silentLaunchTimeout: Duration = .seconds(15)
    /// The app icons kept between launches (G-46); nil keeps none, as in tests that must not write to the user's caches.
    public let iconCache: AppIconCache?
    /// Main views follow this request even when the same server is selected repeatedly.
    public private(set) var launchRequestID: UUID?
    public private(set) var launchServerID: String?
    public var launchError: String?
    /// Whether outgoing connections require EasyApp `SecureChannel` encryption (default `true` for production stores).
    public let requireEncryption: Bool
    /// Persistent cryptographic identity presented during `SecureChannel` mutual authentication.
    public let deviceIdentity: DeviceIdentity?
    @ObservationIgnored private let platform: any ClientPlatform

    public init(platform: any ClientPlatform, settings: ClientSettings = .shared, servers: SavedServerStore = .shared,
                launchers: AppLaunchStore? = nil, iconCache: AppIconCache? = nil,
                deviceIdentity: DeviceIdentity? = nil, requireEncryption: Bool? = nil,
                appCenter: AppCenterStore? = nil) {
        self.platform = platform
        self.iconCache = iconCache
        self.settings = settings
        windowListHistory = settings.windowListHistory
        appListHistory = settings.appListHistory
        self.servers = servers
        self.launchers = launchers ?? servers.makeLaunchStore()
        self.appCenter = appCenter ?? AppCenterStore(defaults: servers === SavedServerStore.shared ? .standard : UserDefaults())
        let usesEncryption = requireEncryption ?? (deviceIdentity != nil || servers === SavedServerStore.shared)
        self.requireEncryption = usesEncryption
        self.deviceIdentity = deviceIdentity ?? (usesEncryption ? DeviceIdentity.loadOrCreate(account: "client") : nil)
    }

    /// Connects, or returns the existing connection to the same host and port.
    /// An empty `pairingCode` uses the one saved for this host.
    @discardableResult
    public func connect(host: String, port: UInt16, pairingCode: String = "",
                        displayName: String? = nil, notes: String? = nil, networkMode: String? = nil) -> HostConnection {
        if let existing = connection(host: host, port: port) {
            switch existing.state {
            case .connecting, .connected, .reconnecting:
                if pairingCode.isEmpty { return existing }
            case .failed, .closed:
                break
            }
            remove(existing)
        }
        let connection = HostConnection(host: host, port: port, pairingCode: pairingCode, platform: platform,
                                        settings: settings, servers: servers, iconCache: iconCache,
                                        displayName: displayName, notes: notes, networkMode: networkMode,
                                        deviceIdentity: deviceIdentity, requireEncryption: requireEncryption)
        connections.append(connection)
        connection.connect()
        return connection
    }

    public func connection(host: String, port: UInt16) -> HostConnection? {
        connections.first { $0.host == host && $0.port == port }
    }

    /// The connection to the server with this `host:port`.
    public func connection(hostKey: String) -> HostConnection? {
        connections.first { $0.hostKey == hostKey }
    }

    /// Reconnects at once the connections that are waiting to (after the app was in the background).
    public func reconnectNow() {
        connections.forEach { $0.reconnectNow() }
    }

    /// iOS stops the app's audio in the background; nothing may be played there (`AudioOutput`).
    public func setAppInBackground(_ isInBackground: Bool) {
        AudioOutput.shared.setInBackground(isInBackground)
    }

    public func remove(_ connection: HostConnection) {
        connection.disconnect()
        connections.removeAll { $0.id == connection.id }
    }

    /// Disconnects (if connected) and forgets the saved server, its pairing code, and any installed local launchers.
    public func forget(_ server: SavedServer) {
        if let connection = connection(host: server.host, port: server.port) { remove(connection) }
        windowListHistory.forget(hostKey: server.id)
        appListHistory.forget(hostKey: server.id)
        appCenter.forget(serverKey: server.id)
        settings.widgetSelection.forget(hostKey: server.id)
        iconCache?.forget(hostKey: server.id)
        launcherBridge?.removeAllLaunchers(forServerKey: server.id)
        launchers.forget(serverID: server.id)
        servers.forget(server)
    }

    /// Launches a remote app from the unified App Center and records it in recent launches.
    public func launchApp(serverKey: String, appId: String) {
        appCenter.recordLaunch(serverKey: serverKey, appId: appId)
        if let existing = connection(hostKey: serverKey) {
            if let app = existing.apps.first(where: { $0.bundleID == appId }) {
                existing.launch(app)
            } else {
                existing.requestLaunch(bundleID: appId)
            }
            return
        }
        if let saved = servers.servers.first(where: { $0.id == serverKey }) {
            let conn = connect(host: saved.host, port: saved.port)
            conn.requestLaunch(bundleID: appId)
        }
    }

    /// A local launcher may start or signal this client silently without popping up the management window.
    /// Auto-connects using saved encrypted credentials, attaches to an existing window or launches the app,
    /// and presents a clear native error alert if offline, unauthorized, or timed out.
    public func launchSavedApp(key: UUID) {
        launchError = nil
        launchServerID = nil
        defer { launchRequestID = UUID() }
        let title = L10n.text("Could Not Open App")
        guard let target = launchers.target(key: key) else {
            let msg = L10n.text("This app shortcut is no longer available. Open the remote app and recreate its local launcher.")
            launchError = msg
            platform.presentLaunchError(title: title, message: msg)
            return
        }
        launchServerID = target.serverID
        guard let server = servers.servers.first(where: { $0.id == target.serverID }) else {
            let msg = L10n.text("This shortcut's server is no longer saved. Add the server and recreate the local launcher.")
            launchError = msg
            platform.presentLaunchError(title: title, message: msg)
            return
        }
        let existing = connection(hostKey: server.id)
        let canReuse = existing.map { !Self.isDown($0.state) } ?? false
        guard canReuse || servers.hasPairingCode(host: server.host, port: server.port) else {
            let msg = L10n.text("Enter this server's pairing code in Add Server, then open the app again.")
            launchError = msg
            platform.presentLaunchError(title: title, message: msg)
            return
        }
        appCenter.recordLaunch(serverKey: server.id, appId: target.bundleID)
        let connection = connect(host: server.host, port: server.port)
        var didComplete = false
        let timeout = silentLaunchTimeout
        let timeoutTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: timeout)
            guard let self, !Task.isCancelled, !didComplete else { return }
            didComplete = true
            let msg = L10n.text("Timed out launching \(target.name) on \(server.displayName). Check that the remote device is online and reachable.")
            self.launchError = msg
            self.platform.presentLaunchError(title: title, message: msg)
        }
        connection.requestLaunch(bundleID: target.bundleID) { [weak self] result in
            guard !didComplete else { return }
            didComplete = true
            timeoutTask.cancel()
            if case .failure(let error) = result, let self {
                self.launchError = error.message
                self.platform.presentLaunchError(title: title, message: error.message)
            }
        }
        connection.reconnectNow()
    }

    public func setAudioMode(_ mode: AudioMode) {
        settings.audioMode = mode
        connections.forEach { $0.applyAudioMode() }
    }

    public func setShowsRemoteNotifications(_ isShown: Bool) {
        settings.showsRemoteNotifications = isShown
        connections.forEach { $0.applyNotificationForwarding() }
    }

    /// The user clicked the local copy of a notification of the server `hostKey`. The click may have launched the app,
    /// or the connection may have given up since: the saved server is connected again (a server that was forgotten
    /// is not), and the click is sent once the connection is up.
    public func openNotification(hostKey: String, id: UInt32, appID: String?) {
        var target = connection(hostKey: hostKey)
        if target.map({ Self.isDown($0.state) }) ?? true {
            guard let server = servers.servers.first(where: { $0.id == hostKey }) else { return }
            target = connect(host: server.host, port: server.port)
        }
        guard let target else { return }
        target.openNotification(id: id, appID: appID)
        if target.state != .connected { reconnectNow() }
    }

    /// A connection that has failed or been closed: it is not there any more, whatever the list still shows (G-58).
    public static func isDown(_ state: HostConnection.State) -> Bool {
        switch state {
        case .failed, .closed: true
        case .connecting, .connected, .reconnecting: false
        }
    }

    public func setPriority(_ priority: StreamPriority) {
        settings.priority = priority
        connections.forEach { $0.applySettings() }
    }

    public func setStatisticsVisible(_ isVisible: Bool) {
        settings.showsStatistics = isVisible
        connections.forEach { $0.applySettings() }
    }

    public func setDiagnosticsVisible(_ isVisible: Bool) {
        settings.showsDiagnostics = isVisible
        connections.forEach { $0.applySettings() }
    }

    public func setStatisticsStyle(_ style: StatisticsStyle) {
        settings.statisticsStyle = style
        connections.forEach { $0.applySettings() }
    }

    public func setStatisticsCorner(_ corner: OverlayCorner) {
        settings.statisticsCorner = corner
        connections.forEach { $0.applySettings() }
    }

    public func setWindowBorder(_ border: WindowBorder) {
        settings.windowBorder = border
        connections.forEach { $0.applySettings() }
    }
}
