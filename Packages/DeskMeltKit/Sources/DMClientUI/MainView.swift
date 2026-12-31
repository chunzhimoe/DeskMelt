import DMClient
import DMLocalization
import DMProtocol
import DMTheme
import DMTransport
import SwiftUI

private struct OpenClientSettingsKey: EnvironmentKey {
    static var defaultValue: (() -> Void)? { nil }
}

private struct StartControlsOnlyKey: EnvironmentKey {
    static var defaultValue: ((HostConnection) -> Void)? { nil }
}

private struct MainToolbarExtraKey: EnvironmentKey {
    static var defaultValue: AnyView? { nil }
}

private struct IsMainScreenCoveredKey: EnvironmentKey {
    static let defaultValue = false
}

private struct LocalLauncherBridgeKey: EnvironmentKey {
    static var defaultValue: (any LocalLauncherBridge)? { nil }
}

extension EnvironmentValues {
    /// Opens the settings from the main screen's gear (iPad / iPhone: the settings sheet; the Mac has `SettingsLink`).
    public var openClientSettings: (() -> Void)? {
        get { self[OpenClientSettingsKey.self] }
        set { self[OpenClientSettingsKey.self] = newValue }
    }
    /// Turns this device into the server's keyboard, trackpad and game pad (G-118); nil where the app has none on its screen.
    public var startControlsOnly: ((HostConnection) -> Void)? {
        get { self[StartControlsOnlyKey.self] }
        set { self[StartControlsOnlyKey.self] = newValue }
    }
    /// Another button beside the gear (the iPad's "Windows (n)", the way back to the stage while windows are open).
    public var mainToolbarExtra: AnyView? {
        get { self[MainToolbarExtraKey.self] }
        set { self[MainToolbarExtraKey.self] = newValue }
    }
    /// Whether something covers the main screen (the iPad's stage). Its search field is then disabled: hidden under the stage it
    /// still took the focus from the stage's text field when the software keyboard's Tab key looked for the next field (I-20).
    public var isMainScreenCovered: Bool {
        get { self[IsMainScreenCoveredKey.self] }
        set { self[IsMainScreenCoveredKey.self] = newValue }
    }
    /// Platform bridge for creating, revealing, and removing standalone local `.app` launchers in `~/Applications/EasyApp/`.
    public var localLauncherBridge: (any LocalLauncherBridge)? {
        get { self[LocalLauncherBridgeKey.self] }
        set { self[LocalLauncherBridgeKey.self] = newValue }
    }
}

/// The client's main window: servers in the sidebar (saved ones and computers on the tailnet), the selected server's
/// windows as cards. Shared by the Mac and (later) iPad apps; the platform adds its own banner through `accessory`.
public struct MainView<Accessory: View>: View {
    private let manager: ConnectionManager
    private let peerProvider: (any PeerProvider)?
    private let accessory: Accessory
    @State private var selection: SidebarItem? = .appCenter(.all)
    @State private var addServerRequest: AddServerRequest?
    @State private var searchText = ""
    @Environment(\.openClientSettings) private var openClientSettings
    @Environment(\.mainToolbarExtra) private var toolbarExtra
    #if os(iOS)
    @Environment(\.horizontalSizeClass) private var sizeClass
    #endif

    public init(manager: ConnectionManager, peerProvider: (any PeerProvider)?, @ViewBuilder accessory: () -> Accessory) {
        self.manager = manager
        self.peerProvider = peerProvider
        self.accessory = accessory()
    }

    public var body: some View {
        NavigationSplitView {
            ServerSidebar(manager: manager, peerProvider: peerProvider, selection: $selection,
                          addServer: { addServerRequest = AddServerRequest(host: "") })
                .navigationSplitViewColumnWidth(min: 200, ideal: 230, max: 320)
                #if os(iOS)
                // Where the list fills the screen (compact width) the detail is not on it: the gear is on the list's own bar.
                .toolbar { if sizeClass == .compact { settingsToolbar(showsSearch: false) } }
                #endif
        } detail: {
            VStack(spacing: 0) {
                accessory
                // The empty state is only as tall as its text: without this the banner above it sat in the middle (M-34, 2026-12-07).
                detail
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            .toolbar { settingsToolbar(showsSearch: showsSearch) }
        }
        .sheet(item: $addServerRequest) { request in
            AddServerView(manager: manager, peerProvider: peerProvider, initialHost: request.host) { host, port in
                selection = .server(id: "\(host):\(port)")
            }
        }
        .onChange(of: OnboardingCenter.shared.addServerRequests) { _, _ in openRequestedAddServer() }
        .onAppear {
            followAppLaunch()
            openRequestedAddServer()
        }
        .onChange(of: manager.launchRequestID) { _, _ in followAppLaunch() }
        .alert(L10n.text("Could Not Open App"), isPresented: Binding(get: { manager.launchError != nil },
                                                                      set: { if !$0 { manager.launchError = nil } })) {
            Button(L10n.text("OK")) { manager.launchError = nil }
        } message: {
            Text(manager.launchError ?? "")
        }
        .onChange(of: selection) { _, item in connectIfSaved(item) }
    }

    /// The tutorial's "Add Server…" (`OnboardingCenter`), when this screen is the first to see it.
    private func openRequestedAddServer() {
        if OnboardingCenter.shared.takeAddServerRequest() { addServerRequest = AddServerRequest(host: "") }
    }

    /// Whether the search field is shown (App Center or a selected server's windows).
    private var showsSearch: Bool {
        switch selection {
        case .appCenter:
            return true
        case .server(let id):
            return ServerEntry.all(in: manager).contains { $0.id == id }
        case .peer, nil:
            return false
        }
    }

    /// The search field and the settings gear at the top right of the main screen: on every client the gear is right of the search
    /// field. The field is made here, not by `.searchable`, which the system always puts last in the toolbar.
    @ToolbarContentBuilder
    private func settingsToolbar(showsSearch: Bool) -> some ToolbarContent {
        if showsSearch {
            ToolbarItem(placement: .primaryAction) {
                MainSearchField(text: $searchText)
            }
        }
        ToolbarItemGroup(placement: .primaryAction) {
            if let toolbarExtra { toolbarExtra }
            settingsButton
        }
    }

    @ViewBuilder
    private var settingsButton: some View {
        #if os(macOS)
        SettingsLink {
            Image(systemName: "gearshape")
        }
        .help(L10n.text("Settings"))
        .accessibilityLabel(L10n.text("Settings"))
        #else
        if let openClientSettings {
            Button(action: openClientSettings) {
                Image(systemName: "gearshape")
            }
            .accessibilityLabel(L10n.text("Settings"))
        }
        #endif
    }

    @ViewBuilder
    private var detail: some View {
        switch selection {
        case .appCenter(let filter):
            AppCenterGridView(manager: manager, filter: filter, searchText: $searchText) {
                addServerRequest = AddServerRequest(host: "")
            }
        case .server(let id):
            if let entry = ServerEntry.all(in: manager).first(where: { $0.id == id }) {
                ServerDetailView(manager: manager, entry: entry, searchText: $searchText)
            } else {
                emptyState
            }
        case .peer(let dnsName):
            PeerDetailView(peer: peerProvider?.peers.first { $0.dnsName == dnsName }, dnsName: dnsName) {
                addServerRequest = AddServerRequest(host: dnsName)
            }
        case nil:
            emptyState
        }
    }

    private var emptyState: some View {
        ContentUnavailableView {
            Label(L10n.text("No Server Selected"), systemImage: "rectangle.on.rectangle")
        } description: {
            Text(L10n.text("Add a Mac or Windows PC running DeskMelt Server, or pick one in the sidebar."))
        } actions: {
            Button(L10n.text("Add Server…")) { addServerRequest = AddServerRequest(host: "") }
                .buttonStyle(.brand)
        }
    }

    private func followAppLaunch() {
        if let id = manager.launchServerID { selection = .server(id: id) }
    }

    /// Selecting a saved server connects to it, as long as its pairing code is known.
    private func connectIfSaved(_ item: SidebarItem?) {
        guard case .server(let id) = item, let entry = ServerEntry.all(in: manager).first(where: { $0.id == id }),
              entry.connection == nil, manager.servers.hasPairingCode(host: entry.host, port: entry.port) else { return }
        manager.connect(host: entry.host, port: entry.port)
    }
}

extension MainView where Accessory == EmptyView {
    public init(manager: ConnectionManager, peerProvider: (any PeerProvider)?) {
        self.init(manager: manager, peerProvider: peerProvider) { EmptyView() }
    }
}

enum SidebarItem: Hashable {
    case appCenter(AppCenterFilter)
    case server(id: String)
    case peer(dnsName: String)
}

private struct AddServerRequest: Identifiable {
    var host: String
    var id: String { host }
}

/// A server in the sidebar: saved, connected, or both.
struct ServerEntry: Identifiable {
    var host: String
    var port: UInt16
    var name: String
    var saved: SavedServer?
    var connection: HostConnection?

    var id: String { "\(host):\(port)" }
    @MainActor var platform: ServerPlatform? { connection?.serverPlatform ?? saved?.serverPlatform }

    /// Saved servers (most recent first), then connections that are not saved yet (still connecting).
    @MainActor
    static func all(in manager: ConnectionManager) -> [ServerEntry] {
        var entries = manager.servers.servers.map { saved in
            let connection = manager.connection(host: saved.host, port: saved.port)
            return ServerEntry(host: saved.host, port: saved.port, name: connection?.serverName ?? saved.displayName,
                               saved: saved, connection: connection)
        }
        for connection in manager.connections where !entries.contains(where: { $0.host == connection.host && $0.port == connection.port }) {
            entries.append(ServerEntry(host: connection.host, port: connection.port, name: connection.displayName,
                                       saved: nil, connection: connection))
        }
        return entries
    }
}

// MARK: - Sidebar

private struct ServerSidebar: View {
    let manager: ConnectionManager
    let peerProvider: (any PeerProvider)?
    @Binding var selection: SidebarItem?
    let addServer: () -> Void

    var body: some View {
        let allItems = manager.appCenter.items(from: manager)
        let favCount = allItems.filter(\.isFavorite).count
        let recentCount = allItems.filter { $0.lastUsedAt != nil }.count
        let runningCount = allItems.filter(\.isRunning).count

        List(selection: $selection) {
            Section(L10n.text("App Center")) {
                appCenterSidebarRow(title: L10n.text("All Apps"), systemImage: "square.grid.2x2", count: allItems.count)
                    .tag(SidebarItem.appCenter(.all))
                appCenterSidebarRow(title: L10n.text("Favorites"), systemImage: "star.fill", count: favCount)
                    .tag(SidebarItem.appCenter(.favorites))
                appCenterSidebarRow(title: L10n.text("Recent"), systemImage: "clock", count: recentCount)
                    .tag(SidebarItem.appCenter(.recent))
                appCenterSidebarRow(title: L10n.text("Running"), systemImage: "play.circle.fill", count: runningCount)
                    .tag(SidebarItem.appCenter(.running))
            }
            Section(L10n.text("My Devices")) {
                ForEach(ServerEntry.all(in: manager)) { entry in
                    ServerRow(entry: entry)
                        .tag(SidebarItem.server(id: entry.id))
                        .contextMenu { contextMenu(for: entry) }
                }
            }
            if let peerProvider {
                Section {
                    ForEach(unsavedPeers(peerProvider)) { peer in
                        PeerRow(peer: peer)
                            .tag(SidebarItem.peer(dnsName: peer.dnsName))
                    }
                    if let message = peerProvider.message {
                        Text(message).font(.caption).foregroundStyle(.secondary)
                    }
                } header: {
                    HStack {
                        Text(L10n.text("Network"))
                        Spacer()
                        Button {
                            peerProvider.refresh(port: TransportDefaults.serverPort)
                        } label: {
                            Image(systemName: "arrow.clockwise")
                        }
                        .buttonStyle(.borderless)
                        .disabled(peerProvider.isRefreshing)
                        .help(L10n.text("Look for Macs and Windows PCs on EasyTier or Tailscale"))
                    }
                }
            }
        }
        .listStyle(.sidebar)
        .safeAreaInset(edge: .bottom) {
            Button(action: addServer) {
                Label(L10n.text("Add Server"), systemImage: "plus")
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.brand)
            .padding(12)
        }
        .onAppear { peerProvider?.refresh(port: TransportDefaults.serverPort) }
    }

    private func appCenterSidebarRow(title: String, systemImage: String, count: Int) -> some View {
        HStack {
            Label(title, systemImage: systemImage)
            Spacer()
            if count > 0 {
                Text(verbatim: "\(count)")
                    .font(.caption2.monospacedDigit())
                    .foregroundStyle(.secondary)
            }
        }
    }

    /// Macs and Windows PCs on the tailnet that are not saved yet; those running DeskMelt Server first.
    private func unsavedPeers(_ provider: any PeerProvider) -> [DiscoveredPeer] {
        let saved = Set(manager.servers.servers.map(\.host))
        let unsaved = provider.peers.filter { !saved.contains($0.dnsName) }
        return unsaved.filter { $0.serverState == .available } + unsaved.filter { $0.serverState != .available }
    }

    @ViewBuilder
    private func contextMenu(for entry: ServerEntry) -> some View {
        // A connection that failed or closed is offered "Connect", as on Windows (G-58): there is nothing to disconnect.
        if let connection = entry.connection, !ConnectionManager.isDown(connection.state) {
            Button(L10n.text("Disconnect")) { manager.remove(connection) }
            if let isOn = connection.controlsElevatedWindows {
                Toggle(L10n.text("Control Administrator Windows"), isOn: Binding(get: { isOn }, set: { connection.setElevatedInput($0) }))
            }
        } else {
            Button(L10n.text("Connect")) { manager.connect(host: entry.host, port: entry.port) }
        }
        if let saved = entry.saved {
            Divider()
            Button(L10n.text("Forget Server"), role: .destructive) { manager.forget(saved) }
        }
    }
}

private struct ServerRow: View {
    let entry: ServerEntry

    var body: some View {
        HStack(spacing: 10) {
            ServerIcon(size: 28, platform: entry.platform)
            VStack(alignment: .leading, spacing: 1) {
                Text(entry.name).lineLimit(1)
                Text(verbatim: subtitle).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            Spacer(minLength: 4)
            if let latency = entry.connection?.latencyMs, entry.connection?.state == .connected {
                Text(verbatim: "\(Int(latency.rounded())) ms")
                    .font(.caption2.monospacedDigit())
                    .foregroundStyle(.secondary)
            }
            ConnectionIndicator(connection: entry.connection)
        }
        .padding(.vertical, 2)
    }

    private var subtitle: String {
        let base = "\(entry.host):\(entry.port)"
        if let mode = entry.saved?.networkMode, !mode.isEmpty {
            return "\(base) · \(mode.uppercased())"
        }
        return base
    }
}

private struct PeerRow: View {
    let peer: DiscoveredPeer

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "desktopcomputer")
                .frame(width: 28)
                .foregroundStyle(.secondary)
            VStack(alignment: .leading, spacing: 1) {
                Text(peer.name).lineLimit(1)
                Text(verbatim: peerSubtitle)
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            Spacer(minLength: 4)
            if let latency = peer.latencyMs {
                Text(verbatim: "\(Int(latency.rounded())) ms")
                    .font(.caption2.monospacedDigit())
                    .foregroundStyle(.secondary)
            }
            StatusDot(color(peer.serverState))
        }
        .help(help(peer))
    }

    private var peerSubtitle: String {
        let sourceLabel: String = switch peer.networkSource {
        case .easytier: "EasyTier"
        case .tailscale: "Tailscale"
        case .lan: "LAN"
        }
        if let kind = peer.connectionKind, !kind.isEmpty {
            return "\(sourceLabel) · \(kind)"
        }
        return sourceLabel
    }

    private func color(_ state: DiscoveredPeer.ServerState) -> Color {
        switch state {
        case .available: DeskMeltTheme.success
        case .checking: DeskMeltTheme.warning
        case .unavailable, .offline: .gray.opacity(0.5)
        }
    }

    private func help(_ peer: DiscoveredPeer) -> String {
        switch peer.serverState {
        case .available: L10n.text("\(peer.dnsName) — DeskMelt Server is running")
        case .checking: L10n.text("\(peer.dnsName) — checking…")
        case .unavailable: L10n.text("\(peer.dnsName) — DeskMelt Server is not running")
        case .offline: L10n.text("\(peer.dnsName) — offline")
        }
    }
}

/// The server's icon: a display on the brand gradient, showing the server's platform logo when known.
struct ServerIcon: View {
    let size: CGFloat
    var platform: ServerPlatform? = nil

    var body: some View {
        RoundedRectangle(cornerRadius: size * 0.2237)
            .fill(DeskMeltTheme.brandGradient)
            .frame(width: size, height: size)
            .overlay {
                Image(systemName: systemImageName)
                    .font(.system(size: size * 0.45, weight: .semibold))
                    .foregroundStyle(.white)
            }
    }

    private var systemImageName: String {
        switch platform {
        case .macOS: "apple.logo"
        case .windows: "square.grid.2x2.fill"
        case nil: "rectangle.on.rectangle"
        }
    }
}

/// Connection state as a dot, or a lock while the server's screen is locked.
struct ConnectionIndicator: View {
    let connection: HostConnection?

    var body: some View {
        if let connection, connection.state == .connected, connection.sessionState?.isScreenLocked == true {
            Image(systemName: "lock.fill")
                .font(.caption)
                .foregroundStyle(DeskMeltTheme.warning)
                .help(L10n.text("The remote machine is locked"))
        } else {
            StatusDot(color)
        }
    }

    private var color: Color {
        switch connection?.state {
        case .connected: DeskMeltTheme.success
        case .connecting, .reconnecting: DeskMeltTheme.warning
        case .failed: DeskMeltTheme.danger
        case .closed, nil: .gray.opacity(0.4)
        }
    }
}

// MARK: - Unified App Center Grid

private struct AppCenterGridView: View {
    let manager: ConnectionManager
    let filter: AppCenterFilter
    @Binding var searchText: String
    let addServer: () -> Void

    @Environment(\.localLauncherBridge) private var launcherBridge
    @State private var selectedCategory = "all"
    @State private var pendingQuitItem: AppCenterItem?
    @State private var launcherError: String?

    private static let categories = ["all", "design", "office", "dev", "browser", "media", "utility", "other"]

    var body: some View {
        let allItems = manager.appCenter.items(from: manager)
        let shown = manager.appCenter.filtered(allItems, filter: filter, category: selectedCategory, searchText: searchText)
        let favorites = allItems.filter(\.isFavorite)

        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                HStack(alignment: .firstTextBaseline) {
                    Text(title)
                        .font(.title2.weight(.semibold))
                    Spacer()
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            ForEach(Self.categories, id: \.self) { category in
                                Button(categoryLabel(category)) {
                                    selectedCategory = category
                                }
                                .buttonStyle(.bordered)
                                .controlSize(.small)
                                .tint(selectedCategory == category ? DeskMeltTheme.brand : Color.secondary)
                            }
                        }
                    }
                }

                if filter == .all, searchText.trimmingCharacters(in: .whitespaces).isEmpty,
                   selectedCategory == "all", !favorites.isEmpty {
                    VStack(alignment: .leading, spacing: 10) {
                        Text(L10n.text("Favorites")).font(.headline)
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 12) {
                                ForEach(favorites) { item in
                                    AppCenterTile(item: item, icon: icon(for: item),
                                                  hasLocalLauncher: isLauncherInstalled(for: item),
                                                  supportsLocalLauncher: launcherBridge != nil,
                                                  onLaunch: { manager.launchApp(serverKey: item.serverKey, appId: item.appId) },
                                                  onToggleFavorite: { manager.appCenter.toggleFavorite(serverKey: item.serverKey, appId: item.appId) },
                                                  onCreateLauncher: { createLauncher(for: item) },
                                                  onRevealLauncher: { launcherBridge?.revealLauncher(serverKey: item.serverKey, appId: item.appId) },
                                                  onRemoveLauncher: { launcherBridge?.removeLauncher(serverKey: item.serverKey, appId: item.appId) },
                                                  onStopViewing: { stopViewing(item) },
                                                  onRequestQuit: { pendingQuitItem = item })
                                }
                            }
                            .padding(.vertical, 4)
                        }
                    }
                }

                if allItems.isEmpty {
                    ContentUnavailableView {
                        Label(L10n.text("No Remote Apps Yet"), systemImage: "square.grid.2x2")
                    } description: {
                        Text(L10n.text("Connect to a Mac or Windows server and enable shared apps in its App Sharing whitelist."))
                    } actions: {
                        Button(L10n.text("Add Server…"), action: addServer)
                            .buttonStyle(.brand)
                    }
                    .padding(.top, 40)
                } else if shown.isEmpty {
                    ContentUnavailableView.search(text: searchText)
                        .padding(.top, 40)
                } else {
                    LazyVGrid(columns: [GridItem(.adaptive(minimum: 150, maximum: 200), spacing: 16)], spacing: 16) {
                        ForEach(shown) { item in
                            AppCenterTile(item: item, icon: icon(for: item),
                                          hasLocalLauncher: isLauncherInstalled(for: item),
                                          supportsLocalLauncher: launcherBridge != nil,
                                          onLaunch: { manager.launchApp(serverKey: item.serverKey, appId: item.appId) },
                                          onToggleFavorite: { manager.appCenter.toggleFavorite(serverKey: item.serverKey, appId: item.appId) },
                                          onCreateLauncher: { createLauncher(for: item) },
                                          onRevealLauncher: { launcherBridge?.revealLauncher(serverKey: item.serverKey, appId: item.appId) },
                                          onRemoveLauncher: { launcherBridge?.removeLauncher(serverKey: item.serverKey, appId: item.appId) },
                                          onStopViewing: { stopViewing(item) },
                                          onRequestQuit: { pendingQuitItem = item })
                        }
                    }
                }
            }
            .padding(24)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .alert(
            L10n.text("Quit Remote App?"),
            isPresented: Binding(get: { pendingQuitItem != nil }, set: { if !$0 { pendingQuitItem = nil } }),
            presenting: pendingQuitItem
        ) { item in
            Button(L10n.text("Cancel"), role: .cancel) { pendingQuitItem = nil }
            Button(L10n.text("Quit \(item.name)"), role: .destructive) {
                manager.connection(hostKey: item.serverKey)?.quit(bundleID: item.appId)
                pendingQuitItem = nil
            }
        } message: { item in
            Text(L10n.text("This will quit \(item.name) on \(item.serverName). Unsaved work on the remote machine may be lost."))
        }
        .alert(
            L10n.text("Could Not Create Local Launcher"),
            isPresented: Binding(get: { launcherError != nil }, set: { if !$0 { launcherError = nil } })
        ) {
            Button(L10n.text("OK")) { launcherError = nil }
        } message: {
            Text(launcherError ?? "")
        }
    }

    private func isLauncherInstalled(for item: AppCenterItem) -> Bool {
        guard let launcherBridge else { return false }
        _ = launcherBridge.changeRevision
        return launcherBridge.isLauncherInstalled(serverKey: item.serverKey, appId: item.appId)
    }

    private func createLauncher(for item: AppCenterItem) {
        guard let launcherBridge,
              let target = manager.launchers.register(serverID: item.serverKey, bundleID: item.appId, name: item.name)
        else { return }
        let iconPNG = manager.connection(hostKey: item.serverKey)?.iconPNG(for: item.appId)
        Task {
            let result = await launcherBridge.installLauncher(for: item, launchTarget: target, iconPNG: iconPNG)
            if case .failure(let error) = result {
                launcherError = error.localizedDescription
            }
        }
    }

    private var title: String {
        switch filter {
        case .all: L10n.text("All Apps")
        case .favorites: L10n.text("Favorites")
        case .recent: L10n.text("Recent Apps")
        case .running: L10n.text("Running Apps")
        case .device(let key): manager.connection(hostKey: key)?.displayName ?? key
        }
    }

    private func categoryLabel(_ category: String) -> String {
        switch category {
        case "all": L10n.text("All")
        case "design": L10n.text("Design")
        case "office": L10n.text("Office")
        case "dev": L10n.text("Dev")
        case "browser": L10n.text("Browser")
        case "media": L10n.text("Media")
        case "utility": L10n.text("Utility")
        default: L10n.text("Other")
        }
    }

    private func icon(for item: AppCenterItem) -> CGImage? {
        manager.connection(hostKey: item.serverKey)?.appIcons[item.appId]
    }

    private func stopViewing(_ item: AppCenterItem) {
        guard let conn = manager.connection(hostKey: item.serverKey) else { return }
        for window in conn.windows where window.bundleID == item.appId && conn.openWindowIDs.contains(window.windowID) {
            conn.stopViewing(windowID: window.windowID)
        }
    }
}

private struct AppCenterTile: View {
    let item: AppCenterItem
    let icon: CGImage?
    let hasLocalLauncher: Bool
    let supportsLocalLauncher: Bool
    let onLaunch: () -> Void
    let onToggleFavorite: () -> Void
    let onCreateLauncher: () -> Void
    let onRevealLauncher: () -> Void
    let onRemoveLauncher: () -> Void
    let onStopViewing: () -> Void
    let onRequestQuit: () -> Void
    @State private var isHovered = false

    var body: some View {
        Button(action: onLaunch) {
            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .top) {
                    ZStack {
                        if let icon {
                            Image(decorative: icon, scale: 1)
                                .resizable()
                                .scaledToFit()
                        } else {
                            Image(systemName: "app.dashed")
                                .font(.system(size: 32))
                                .foregroundStyle(.secondary)
                        }
                    }
                    .frame(width: 44, height: 44)
                    Spacer()
                    if item.isFavorite {
                        Image(systemName: "star.fill")
                            .font(.caption)
                            .foregroundStyle(DeskMeltTheme.warning)
                    }
                }
                Text(item.name)
                    .font(.callout.weight(.semibold))
                    .lineLimit(1)
                HStack(spacing: 4) {
                    StatusDot(item.deviceOnline ? DeskMeltTheme.success : .gray.opacity(0.5))
                    Text(item.serverName)
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                    if let latency = item.latencyMs {
                        Spacer(minLength: 2)
                        Text(verbatim: "\(Int(latency.rounded())) ms")
                            .font(.caption2.monospacedDigit())
                            .foregroundStyle(.secondary)
                    }
                }
                if item.isRunning {
                    Text(L10n.text("Running"))
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(DeskMeltTheme.success)
                }
            }
            .padding(12)
            .frame(minWidth: 148, alignment: .leading)
            .background(.background, in: RoundedRectangle(cornerRadius: DeskMeltTheme.Radius.card))
            .overlay(RoundedRectangle(cornerRadius: DeskMeltTheme.Radius.card).strokeBorder(DeskMeltTheme.cardBorder, lineWidth: 1))
            .shadow(color: DeskMeltTheme.shadow.opacity(isHovered ? 0.14 : 0.06), radius: isHovered ? 8 : 3, y: isHovered ? 4 : 1)
            .offset(y: isHovered ? -2 : 0)
        }
        .buttonStyle(.plain)
        .onHover { hovering in
            withAnimation(DeskMeltTheme.animation) { isHovered = hovering }
        }
        .contextMenu {
            Button(L10n.text("Launch"), action: onLaunch)
            Button(item.isFavorite ? L10n.text("Remove from Favorites") : L10n.text("Add to Favorites"), action: onToggleFavorite)
            if supportsLocalLauncher {
                Divider()
                if hasLocalLauncher {
                    Button(L10n.text("Reveal Local Launcher"), action: onRevealLauncher)
                    Button(L10n.text("Remove Local Launcher"), role: .destructive, action: onRemoveLauncher)
                } else {
                    Button(L10n.text("Create Local App Launcher"), action: onCreateLauncher)
                }
            }
            if item.isRunning {
                Divider()
                Button(L10n.text("Stop Viewing"), action: onStopViewing)
                Button(L10n.text("Quit \(item.name)…"), role: .destructive, action: onRequestQuit)
            }
        }
    }
}

// MARK: - Peer detail

private struct PeerDetailView: View {
    let peer: DiscoveredPeer?
    let dnsName: String
    let addServer: () -> Void

    var body: some View {
        ContentUnavailableView {
            Label(peer?.name ?? dnsName, systemImage: "desktopcomputer")
        } description: {
            VStack(spacing: 6) {
                if let peer {
                    Text(verbatim: peerMetadata(peer))
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                }
                Text(peer?.serverState == .available
                     ? L10n.text("DeskMelt Server is running on this machine. Connect with its pairing code, shown in the DeskMelt Server menu.")
                     : L10n.text("DeskMelt Server does not answer on this machine."))
            }
        } actions: {
            Button(L10n.text("Connect…"), action: addServer)
                .buttonStyle(.brand)
                .disabled(peer?.serverState != .available)
        }
    }

    private func peerMetadata(_ peer: DiscoveredPeer) -> String {
        var parts: [String] = [peer.dnsName, peer.networkSource.rawValue.uppercased()]
        if let kind = peer.connectionKind, !kind.isEmpty { parts.append(kind) }
        if let latency = peer.latencyMs { parts.append("\(Int(latency.rounded())) ms") }
        return parts.joined(separator: " · ")
    }
}

/// The search field of the server's apps and windows, in the toolbar (⌘F focuses it): a magnifier, the field and a button that
/// clears it.
private struct MainSearchField: View {
    @Binding var text: String
    @FocusState private var isFocused: Bool
    @Environment(\.isMainScreenCovered) private var isCovered

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
            TextField(L10n.text("Search Apps and Windows"), text: $text)
                .textFieldStyle(.plain)
                .focused($isFocused)
                .disabled(isCovered)
                .autocorrectionDisabled()
                #if os(iOS)
                .textInputAutocapitalization(.never)
                #endif
            if !text.isEmpty {
                Button {
                    text = ""
                } label: {
                    Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(L10n.text("Clear"))
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .frame(minWidth: 140, idealWidth: 300, maxWidth: 300)
        .background(.quaternary.opacity(0.6), in: Capsule())
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("MainSearchField")
        .background {
            // ⌘F, as the system's search field has it.
            Button("") { isFocused = true }
                .keyboardShortcut("f", modifiers: .command)
                .opacity(0)
                .accessibilityHidden(true)
        }
    }
}
