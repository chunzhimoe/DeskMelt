import AppKit
import DMFileTransfer
import DMLocalization
import DMProtocol
import DMSettingsPictures
import DMTheme
import DMTransport
import DMVideo
import SwiftUI
import UniformTypeIdentifiers

private enum ServerSettingsPage: String, CaseIterable, SidebarSettingsPage {
    case general, security, apps, video, network, permissions, updates, about

    var id: String { rawValue }

    var title: String {
        switch self {
        case .general: L10n.text("General")
        case .security: L10n.text("Security")
        case .apps: L10n.text("App Sharing")
        case .video: L10n.text("Video")
        case .network: L10n.text("Network")
        case .permissions: L10n.text("Permissions")
        case .updates: L10n.text("Updates")
        case .about: L10n.text("About")
        }
    }

    var systemImage: String {
        switch self {
        case .general: "gearshape"
        case .security: "lock.shield"
        case .apps: "square.grid.2x2"
        case .video: "film"
        case .network: "network"
        case .permissions: "hand.raised"
        case .updates: "arrow.triangle.2.circlepath"
        case .about: "info.circle"
        }
    }
}

/// The server's Settings window.
struct ServerSettingsView: View {
    let controller: ServerController

    var body: some View {
        SidebarSettings(pages: ServerSettingsPage.allCases.filter { $0 != .updates || controller.config.updatesItself }) { page in
            switch page {
            case .general: GeneralTab(controller: controller)
            case .security: SecurityTab(controller: controller)
            case .apps: AppSharingTab(controller: controller)
            case .video: VideoTab(settings: controller.settings)
            case .network: NetworkTab(controller: controller)
            case .permissions: PermissionsTab(controller: controller)
            case .updates: UpdateSettingsView()
            case .about: AboutTab()
            }
        }
        .onAppear(perform: controller.refreshPermissions)
    }
}

private struct GeneralTab: View {
    let controller: ServerController

    var body: some View {
        @Bindable var settings = controller.settings
        Form {
            Section {
                TextField(L10n.text("Name"), text: $settings.serverNameOverride, prompt: Text(ServerSettings.macName))
            } footer: {
                Text(L10n.text("How this Mac appears in DeskMelt on your other Macs. Clients show the new name when they connect again."))
            }
            Section {
                if controller.config.instanceName == nil {
                    Toggle(L10n.text("Launch at Login"), isOn: Binding(get: { controller.launchesAtLogin },
                                                            set: { controller.setLaunchesAtLogin($0) }))
                }
                Toggle(L10n.text("Keep Screen Unlocked"), isOn: $settings.keepsScreenUnlocked)
            } footer: {
                Text(L10n.text("While clients are connected, the screen stays awake and unlocked anyway. With this setting it also stays unlocked while nobody is connected, so anyone at this Mac can use it."))
            }
        }
        .formStyle(.grouped)
    }
}

private struct SecurityTab: View {
    let controller: ServerController
    @State private var isConfirmingNewCode = false
    /// "Copied" is shown on the Copy button for a moment, as it is in the Windows server's settings.
    @State private var isCodeCopied = false

    var body: some View {
        @Bindable var settings = controller.settings
        Form {
            Section {
                LabeledContent(L10n.text("Pairing Code")) {
                    Text(settings.pairingCode)
                        .font(.system(.body, design: .monospaced))
                        .textSelection(.enabled)
                }
                HStack {
                    Button(isCodeCopied ? L10n.text("Copied") : L10n.text("Copy")) {
                        controller.copyPairingCode()
                        isCodeCopied = true
                        Task { @MainActor in
                            try? await Task.sleep(for: .seconds(1.5))
                            isCodeCopied = false
                        }
                    }
                    PairWithCodeButton { Text(L10n.text("Pair with Code…")) }
                    PairingQRButton(controller: controller) { Text(L10n.text("Show QR Code…")) }
                    Button(L10n.text("New Code…")) { isConfirmingNewCode = true }
                }
            } footer: {
                Text(L10n.text("Clients enter this code once, or the six digits Pair with Code shows; they keep the pairing code in their keychain."))
            }
            Section {
                LabeledContent(L10n.text("Device Fingerprint")) {
                    Text(controller.serverIdentity.fingerprint)
                        .font(.system(.body, design: .monospaced))
                        .textSelection(.enabled)
                }
                Toggle(L10n.text("Require Encrypted Connections"), isOn: $settings.requireEncryption)
                Toggle(L10n.text("Allow Legacy Plaintext on Tailscale"), isOn: $settings.allowLegacyPlaintextOnTailscale)
                    .disabled(!settings.requireEncryption)
            } header: {
                Text(L10n.text("Transport Security"))
            } footer: {
                Text(L10n.text("Uses X25519 + Ed25519 mutual authentication and ChaCha20-Poly1305 encryption for all traffic. Legacy plaintext compatibility only applies to Tailscale/loopback peers."))
            }
            Section {
                Toggle(L10n.text("Yield Compatible Input to Local User"), isOn: $settings.yieldToLocalInput)
            } header: {
                Text(L10n.text("Input Isolation & Coexistence"))
            } footer: {
                Text(L10n.text("When enabled, Compatible mode pauses remote mouse and keyboard injection for 1.5 seconds whenever you move the mouse or type locally on this Mac. Background mode runs Accessibility actions without stealing focus and never silently falls back to global input."))
            }
            Section {
                if controller.trustedDevices.isEmpty {
                    Text(L10n.text("No trusted devices paired yet."))
                        .foregroundStyle(.secondary)
                } else {
                    ForEach(controller.trustedDevices) { device in
                        TrustedDeviceRow(device: device, controller: controller)
                    }
                }
            } header: {
                Text(L10n.text("Trusted Devices"))
            } footer: {
                Text(L10n.text("Devices are authenticated by cryptographic identity. Revoking a device disconnects it immediately."))
            }
            Section {
                Toggle(L10n.text("Allow Other Tailscale Users"), isOn: $settings.allowsOtherTailscaleUsers)
                // Who can connect: the devices of this Mac's own user, and the devices of other users when this is on.
                SettingsThumbnailView(thumbnail: settings.allowsOtherTailscaleUsers ? .tailscaleOtherUsers : .tailscaleOwnDevices)
                    .frame(width: 140)
                    .frame(maxWidth: .infinity)
            } footer: {
                Text(L10n.text("Normally only devices of this Mac's own Tailscale user can connect, even with the pairing code."))
            }
            Section {
                Toggle(L10n.text("Allow Clipboard Sharing"), isOn: $settings.clipboardSharingEnabled)
            } footer: {
                Text(L10n.text("Shares clipboard contents with permitted devices. Remote clipboards are isolated per host so connected servers never cross-contaminate each other."))
            }
            Section {
                Toggle(L10n.text("Allow File Transfer"), isOn: $settings.allowsFileTransfer)
                Picker(L10n.text("File Conflict Policy"), selection: $settings.fileConflictPolicy) {
                    Text(L10n.text("Keep Both (Rename)")).tag(FileConflictPolicy.rename)
                    Text(L10n.text("Overwrite")).tag(FileConflictPolicy.overwrite)
                    Text(L10n.text("Skip")).tag(FileConflictPolicy.skip)
                }
                .disabled(!settings.allowsFileTransfer)
                LabeledContent(L10n.text("Save Folder")) {
                    HStack {
                        Text(saveFolderName(settings.fileSaveFolder))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                        Button(L10n.text("Choose…")) { chooseSaveFolder(settings) }
                        if !settings.fileSaveFolder.isEmpty {
                            Button(L10n.text("Use Downloads")) { settings.fileSaveFolder = "" }
                        }
                    }
                }
                .disabled(!settings.allowsFileTransfer)
            } footer: {
                Text(L10n.text("Clients can drop files on this Mac's windows. Files an app does not take are saved in the folder above. Only clients that have the pairing code can send files."))
            }
            Section {
                Toggle(L10n.text("Forward Notifications"), isOn: $settings.forwardsNotifications)
            } footer: {
                Text(L10n.text("Clients that ask get the notifications that appear on this Mac, with their text. Do Not Disturb hides them from the client too."))
            }
        }
        .formStyle(.grouped)
        .confirmationDialog(L10n.text("Create a new pairing code?"), isPresented: $isConfirmingNewCode) {
            Button(L10n.text("Create New Code"), role: .destructive) { settings.regeneratePairingCode() }
        } message: {
            Text(L10n.text("Connected clients stay connected. Next time, every client needs the new code."))
        }
    }
}

@MainActor
private struct TrustedDeviceRow: View {
    let device: TrustedDeviceRecord
    let controller: ServerController

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        Text(device.name).font(.headline)
                        if device.isRevoked {
                            Text(L10n.text("Revoked"))
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(DeskMeltTheme.danger)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(DeskMeltTheme.danger.opacity(0.14), in: Capsule())
                        }
                    }
                    Text(verbatim: "\(device.fingerprint) · \(device.lastSeenAt.formatted(date: .abbreviated, time: .shortened))")
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                }
                Spacer()
                if device.isRevoked {
                    Button(L10n.text("Restore")) { controller.unrevokeDevice(deviceID: device.deviceID) }
                } else {
                    Button(L10n.text("Revoke"), role: .destructive) { controller.revokeDevice(deviceID: device.deviceID) }
                }
                Button(L10n.text("Delete"), role: .destructive) { controller.deleteDevice(deviceID: device.deviceID) }
            }
            if !device.isRevoked {
                VStack(alignment: .leading, spacing: 6) {
                    Picker(L10n.text("Input Mode"), selection: binding(\.inputMode)) {
                        Text(L10n.text("Compatible")).tag(DeviceInputMode.compatible)
                        Text(L10n.text("Background")).tag(DeviceInputMode.background)
                        Text(L10n.text("Read Only")).tag(DeviceInputMode.readOnly)
                    }
                    .pickerStyle(.segmented)
                    Text(inputModeDescription(device.permissions.inputMode))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    HStack(spacing: 12) {
                        Toggle(L10n.text("View"), isOn: binding(\.allowView))
                        Toggle(L10n.text("Launch"), isOn: binding(\.allowLaunch))
                        Toggle(L10n.text("Control"), isOn: binding(\.allowControl))
                        Toggle(L10n.text("Files"), isOn: binding(\.allowFileTransfer))
                        Toggle(L10n.text("Clipboard"), isOn: binding(\.allowClipboard))
                        Toggle(L10n.text("Audio"), isOn: binding(\.allowAudio))
                    }
                    .toggleStyle(.checkbox)
                    .controlSize(.small)
                }
            }
        }
        .padding(.vertical, 4)
    }

    private func inputModeDescription(_ mode: DeviceInputMode) -> String {
        switch mode {
        case .background:
            L10n.text("Independent background mode (AX semantic actions + experimental targeted input for simple apps; never silently falls back to global cursor).")
        case .compatible:
            L10n.text("Compatible mode (full global mouse/keyboard control for browsers, Office, CAD, and pro apps; yields while local user is active).")
        case .readOnly:
            L10n.text("Read-only mode (view windows and audio only; all remote input, actions, and unlock requests are rejected).")
        }
    }

    private func binding<Value>(_ keyPath: WritableKeyPath<DevicePermissions, Value>) -> Binding<Value> {
        Binding(
            get: { device.permissions[keyPath: keyPath] },
            set: { newValue in
                var updated = device.permissions
                updated[keyPath: keyPath] = newValue
                controller.updateDevicePermissions(deviceID: device.deviceID, permissions: updated)
            }
        )
    }
}

@MainActor
private struct AppSharingTab: View {
    let controller: ServerController
    @State private var scannedApps: [ScannedApp] = []
    @State private var searchText = ""

    var body: some View {
        let settings = controller.settings
        let query = searchText.trimmingCharacters(in: .whitespacesAndNewlines)
        let filtered = scannedApps.filter { app in
            query.isEmpty
                || app.displayName.localizedCaseInsensitiveContains(query)
                || app.appId.localizedCaseInsensitiveContains(query)
                || app.category.localizedCaseInsensitiveContains(query)
        }
        let sharedCount = settings.appSharingPolicy.entries.filter(\.enabled).count

        Form {
            Section {
                Toggle(L10n.text("Whitelist Mode (Default Deny)"), isOn: Binding(
                    get: { settings.appSharingPolicy.whitelistOnly },
                    set: {
                        var updated = settings.appSharingPolicy
                        updated.whitelistOnly = $0
                        settings.appSharingPolicy = updated
                    }
                ))
                HStack {
                    TextField(L10n.text("Search local applications…"), text: $searchText)
                    Button(L10n.text("Add .app…")) { addCustomApp() }
                    Button(L10n.text("Rescan")) { reloadApps() }
                }
            } header: {
                Text(L10n.text("Application Whitelist"))
            } footer: {
                Text(L10n.text("When Whitelist Mode is on, only checked applications are visible, launchable, or streamable to remote clients (\(sharedCount) shared)."))
            }

            Section {
                if filtered.isEmpty {
                    Text(L10n.text("No matching applications found.")).foregroundStyle(.secondary)
                } else {
                    ForEach(filtered) { app in
                        HStack(spacing: 10) {
                            Toggle(isOn: Binding(
                                get: { settings.appSharingPolicy.isEnabled(app.appId) },
                                set: { settings.setAppShared($0, app: app) }
                            )) {
                                VStack(alignment: .leading, spacing: 2) {
                                    HStack(spacing: 6) {
                                        Text(app.displayName).lineLimit(1)
                                        if let version = app.version {
                                            Text(verbatim: version)
                                                .font(.caption2)
                                                .foregroundStyle(.secondary)
                                        }
                                        Text(verbatim: app.category.uppercased())
                                            .font(.caption2.weight(.semibold))
                                            .foregroundStyle(.secondary)
                                            .padding(.horizontal, 5)
                                            .padding(.vertical, 1)
                                            .background(.quaternary.opacity(0.6), in: Capsule())
                                    }
                                    Text(verbatim: app.appId)
                                        .font(.caption.monospaced())
                                        .foregroundStyle(.secondary)
                                        .lineLimit(1)
                                }
                            }
                            .toggleStyle(.checkbox)
                            Spacer()
                            if app.isRunning {
                                Text(L10n.text("Running"))
                                    .font(.caption2.weight(.medium))
                                    .foregroundStyle(DeskMeltTheme.success)
                            }
                            if let allowed = settings.appSharingPolicy.entries.first(where: { $0.appId.lowercased() == app.appId.lowercased() })?.allowedDeviceIds {
                                Text(L10n.text("\(allowed.count) devices"))
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                            }
                            if app.isCustom {
                                Button(role: .destructive) {
                                    settings.removeCustomAppPath(app.bundleURL.path)
                                    reloadApps()
                                } label: {
                                    Image(systemName: "trash")
                                }
                                .buttonStyle(.borderless)
                                .help(L10n.text("Remove custom application"))
                            }
                        }
                    }
                }
            } header: {
                Text(L10n.text("Installed Applications (\(filtered.count))"))
            }
        }
        .formStyle(.grouped)
        .onAppear(perform: reloadApps)
    }

    private func reloadApps() {
        scannedApps = AppCatalog.scanAll(customPaths: controller.settings.customAppPaths)
    }

    private func addCustomApp() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.allowedContentTypes = [.applicationBundle]
        if panel.runModal() == .OK, let url = panel.url {
            controller.settings.addCustomAppPath(url.path)
            reloadApps()
            if let added = scannedApps.first(where: { $0.bundleURL.path == url.path }) {
                controller.settings.setAppShared(true, app: added)
            }
        }
    }
}

@MainActor
private func chooseSaveFolder(_ settings: ServerSettings) {
    let panel = NSOpenPanel()
    panel.canChooseFiles = false
    panel.canChooseDirectories = true
    panel.canCreateDirectories = true
    panel.allowsMultipleSelection = false
    panel.directoryURL = FileDelivery.saveFolder()
    if panel.runModal() == .OK, let url = panel.url { settings.fileSaveFolder = url.path }
}

private func saveFolderName(_ path: String) -> String {
    let name = path.isEmpty ? FileDelivery.saveFolder().path : path
    return FileManager.default.displayName(atPath: name)
}

private struct VideoTab: View {
    let settings: ServerSettings

    var body: some View {
        @Bindable var settings = settings
        Form {
            Section {
                Picker(L10n.text("Codec"), selection: $settings.codec) {
                    Text(L10n.text("Automatic")).tag(ServerSettings.CodecChoice.automatic)
                    Text("HEVC").tag(ServerSettings.CodecChoice.hevc)
                    Text("H.264").tag(ServerSettings.CodecChoice.h264)
                }
                ThumbnailChoicePicker(title: L10n.text("Maximum Resolution"), options: [
                    .init(value: ServerSettings.ResolutionChoice.automatic, title: L10n.text("Automatic"), thumbnail: .resolutionAutomatic),
                    .init(value: ServerSettings.ResolutionChoice.retina, title: "Retina", thumbnail: .resolutionRetina),
                    .init(value: ServerSettings.ResolutionChoice.oneX, title: "1x", thumbnail: .resolutionOneX),
                ], selection: $settings.resolution, identifierPrefix: "MaximumResolution")
                Picker(L10n.text("Maximum Frame Rate"), selection: $settings.maxFrameRate) {
                    Text("60 fps").tag(60)
                    Text("30 fps").tag(30)
                }
            } footer: {
                Text(L10n.text("Automatic uses HEVC at Retina resolution on Apple silicon and H.264 at 1x on Intel Macs, which keep up at 60 fps. Applies to windows opened after the change."))
            }
        }
        .formStyle(.grouped)
    }
}

private struct NetworkTab: View {
    let controller: ServerController
    /// The port as typed. It reaches the settings only while it is a port, so that a half-typed number is not saved.
    @State private var portText = ""
    @State private var bindAddressText = ""
    @State private var allowedCidrsText = ""
    @State private var rpcPortalText = ""
    @State private var cliPathText = ""

    var body: some View {
        @Bindable var settings = controller.settings
        let config = controller.config
        let enteredPort = Self.port(portText)
        let invalidCidrs = Self.invalidCidrs(in: allowedCidrsText)
        Form {
            Section {
                Picker(L10n.text("Network Access Mode"), selection: $settings.networkAccessMode) {
                    Text(L10n.text("EasyTier")).tag(NetworkAccessMode.easytier)
                    Text(L10n.text("Tailscale")).tag(NetworkAccessMode.tailscale)
                    Text(L10n.text("Private LAN")).tag(NetworkAccessMode.lan)
                    Text(L10n.text("Custom CIDRs")).tag(NetworkAccessMode.custom)
                }
                if settings.networkAccessMode == .easytier {
                    Toggle(L10n.text("Also Allow Tailscale Peers"), isOn: $settings.allowTailscaleAlongside)
                }
                if settings.networkAccessMode == .lan {
                    Label(L10n.text("Private LAN traffic is currently unencrypted TCP; use EasyTier or Tailscale on untrusted networks."),
                          systemImage: "exclamationmark.triangle.fill")
                        .font(.caption)
                        .foregroundStyle(DeskMeltTheme.warning)
                }
                TextField(L10n.text("Allowed CIDRs"), text: $allowedCidrsText, prompt: Text("10.144.144.0/24, 10.126.126.0/24"))
                    .onChange(of: allowedCidrsText) { _, text in
                        settings.allowedCidrs = Self.parseCidrs(text)
                    }
            } header: {
                Text(L10n.text("Access Policy"))
            } footer: {
                VStack(alignment: .leading, spacing: 4) {
                    Text(L10n.text("Comma-separated IPv4/IPv6 CIDR ranges or single IPs. Loopback (127.0.0.1 / ::1) is always allowed."))
                    if !invalidCidrs.isEmpty {
                        Text(L10n.text("Ignored invalid CIDR entries: \(invalidCidrs.joined(separator: ", "))"))
                            .foregroundStyle(DeskMeltTheme.danger)
                    }
                }
            }
            Section {
                TextField(L10n.text("Bind Address"), text: $bindAddressText, prompt: Text(L10n.text("All interfaces (optional, e.g. 10.126.126.1)")))
                    .disabled(config.isBindAddressOverridden)
                    .onChange(of: bindAddressText) { _, text in
                        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
                        settings.bindAddress = trimmed.isEmpty ? nil : trimmed
                    }
                TextField(L10n.text("Port"), text: $portText)
                    .disabled(config.isPortOverridden)
                    .onChange(of: portText) { _, text in
                        if let port = Self.port(text) { settings.port = port }
                    }
                LabeledContent(L10n.text("Status"), value: controller.statusText)
            } header: {
                Text(L10n.text("Listener"))
            } footer: {
                VStack(alignment: .leading, spacing: 4) {
                    Text(L10n.text("Bind address and port changes take effect after DeskMelt Server is restarted."))
                    if config.isPortOverridden {
                        Text(L10n.text("This instance uses port \(String(config.port)), set at launch."))
                    } else if enteredPort == nil {
                        Text(L10n.text("Enter a port from 1 to 65535.")).foregroundStyle(DeskMeltTheme.danger)
                    } else if settings.port != Int(config.port) {
                        Text(L10n.text("A port change is saved. Restart the server to use it."))
                    }
                }
            }
            Section {
                TextField(L10n.text("EasyTier RPC Portal"), text: $rpcPortalText, prompt: Text("127.0.0.1:15888 / 127.0.0.1:15999"))
                    .onChange(of: rpcPortalText) { _, text in
                        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
                        settings.easyTierRpcPortal = trimmed.isEmpty ? nil : trimmed
                    }
                TextField(L10n.text("EasyTier CLI Path"), text: $cliPathText, prompt: Text("/opt/homebrew/bin/easytier-cli"))
                    .onChange(of: cliPathText) { _, text in
                        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
                        settings.easyTierCliPath = trimmed.isEmpty ? nil : trimmed
                    }
            } header: {
                Text(L10n.text("EasyTier Integration"))
            } footer: {
                Text(L10n.text("Leave empty to auto-detect easytier-cli and probe both 127.0.0.1:15888 (CLI daemon) and 127.0.0.1:15999 (EasyTier GUI)."))
            }
        }
        .formStyle(.grouped)
        .onAppear {
            portText = String(config.isPortOverridden ? Int(config.port) : settings.port)
            bindAddressText = (config.isBindAddressOverridden ? config.bindAddress : settings.bindAddress) ?? ""
            allowedCidrsText = settings.allowedCidrs.joined(separator: ", ")
            rpcPortalText = settings.easyTierRpcPortal ?? ""
            cliPathText = settings.easyTierCliPath ?? ""
        }
    }

    /// `text` as a port number: 1 to 65535.
    private static func port(_ text: String) -> Int? {
        Int(text.trimmingCharacters(in: .whitespaces)).flatMap { (1...65535).contains($0) ? $0 : nil }
    }

    private static func parseCidrs(_ text: String) -> [String] {
        text.split(separator: ",")
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty && CIDRPrefix($0) != nil }
    }

    private static func invalidCidrs(in text: String) -> [String] {
        text.split(separator: ",")
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty && CIDRPrefix($0) == nil }
    }
}

private struct PermissionsTab: View {
    let controller: ServerController

    var body: some View {
        Form {
            Section {
                permission(L10n.text("Screen Recording"), isGranted: controller.hasScreenRecordingAccess,
                           note: L10n.text("Shows windows and plays their sound."), allow: controller.requestScreenRecordingAccess)
                permission(AccessibilityAccess.name, isGranted: controller.hasAccessibilityAccess,
                           note: controller.withAccessibilityGuidance(L10n.text("Types and clicks into windows, follows them, reads menus and notifications.")), allow: controller.requestAccessibilityAccess)
            } footer: {
                Text(L10n.text("Quit and reopen DeskMelt Server after allowing."))
            }
        }
        .formStyle(.grouped)
    }

    private func permission(_ title: String, isGranted: Bool, note: String, allow: @escaping () -> Void) -> some View {
        LabeledContent {
            if isGranted {
                Label(L10n.text("Allowed"), systemImage: "checkmark.circle.fill").foregroundStyle(DeskMeltTheme.success)
            } else {
                Button(L10n.text("Allow…"), action: allow)
            }
        } label: {
            Text(title)
            Text(note)
        }
    }
}

private struct AboutTab: View {
    @State private var hevcEncode: VideoEncodeSupport?
    @State private var h264Encode: VideoEncodeSupport?
    @State private var capabilities: SystemCapabilities?
    @State private var easyTier: EasyTierProbeStatus?
    @State private var tailscale: TailscaleProbeStatus?

    var body: some View {
        let versionLine = L10n.text("Version \(version) · Protocol \(Int(ProtocolVersion.current))")
        AboutSystemInfoView(
            appName: "DeskMelt Server",
            versionLine: versionLine,
            tagline: L10n.text("Shares this Mac's windows with DeskMelt on your other devices."),
            systemInfoTitle: L10n.text("System Information"),
            copyHelp: L10n.text("Copy System Information"),
            copiedHelp: L10n.text("Copied"),
            copyHeader: "DeskMelt Server \(version) (Protocol \(Int(ProtocolVersion.current)))",
            rows: systemInfoRows
        ) {
            serverIcon
        }
        .task {
            let snapshot = ServerSettings.current.withLock { $0 }
            async let hevc = Task.detached(priority: .utility) { VideoHardwareCapabilities.encodeSupport(for: .hevc) }.value
            async let h264 = Task.detached(priority: .utility) { VideoHardwareCapabilities.encodeSupport(for: .h264) }.value
            async let caps = Task.detached(priority: .utility) { SystemCapabilities.detect() }.value
            async let et = EasyTierCLI.probeStatus(cliPath: snapshot.easyTierCliPath, rpcPortal: snapshot.easyTierRpcPortal)
            async let ts = TailscaleCLI.probeStatus()
            hevcEncode = await hevc
            h264Encode = await h264
            capabilities = await caps
            easyTier = await et
            tailscale = await ts
        }
    }

    @ViewBuilder
    private var serverIcon: some View {
        if let image = NSApp.applicationIconImage ?? NSImage(named: NSImage.applicationIconName) {
            Image(nsImage: image)
                .resizable()
                .aspectRatio(contentMode: .fit)
                .frame(width: 64, height: 64)
        } else {
            BrandAppIcon(size: 64)
        }
    }

    private var systemInfoRows: [SystemInfoRow] {
        var rows: [SystemInfoRow] = [
            SystemInfoRow(id: "os", label: L10n.text("OS"), value: SystemInfoOS.current(virtualMachineLabel: L10n.text("Virtual Machine"))),
        ]
        if let gpu = capabilities?.gpuName {
            rows.append(SystemInfoRow(id: "gpu", label: L10n.text("GPU"), value: gpu))
        }
        rows.append(contentsOf: [
            encodeRow(id: "hevc", label: L10n.text("HEVC Encode"), support: hevcEncode),
            encodeRow(id: "h264", label: L10n.text("H.264 Encode"), support: h264Encode),
            easyTierRow(easyTier),
            tailscaleRow(tailscale),
        ])
        return rows
    }

    private func easyTierRow(_ status: EasyTierProbeStatus?) -> SystemInfoRow {
        switch status {
        case nil:
            SystemInfoRow(id: "easytier", label: L10n.text("EasyTier"), value: L10n.text("Checking…"))
        case .connected(let address, let peerCount):
            SystemInfoRow(id: "easytier", label: L10n.text("EasyTier"), value: L10n.text("Connected (\(address), \(peerCount) peers)"), tone: .success)
        case .noVirtualIP:
            SystemInfoRow(id: "easytier", label: L10n.text("EasyTier"), value: L10n.text("No Virtual IP"), tone: .warning)
        case .notRunning:
            SystemInfoRow(id: "easytier", label: L10n.text("EasyTier"), value: L10n.text("Not Running"), tone: .warning)
        case .notInstalled:
            SystemInfoRow(id: "easytier", label: L10n.text("EasyTier"), value: L10n.text("CLI Not Installed"), tone: .neutral)
        }
    }

    private func encodeRow(id: String, label: String, support: VideoEncodeSupport?) -> SystemInfoRow {
        switch support {
        case nil:
            SystemInfoRow(id: id, label: label, value: L10n.text("Checking…"))
        case .hardwareLowLatency:
            SystemInfoRow(id: id, label: label, value: L10n.text("Hardware (Low Latency)"), tone: .success)
        case .hardware:
            SystemInfoRow(id: id, label: label, value: L10n.text("Hardware"), tone: .success)
        case .unavailable:
            SystemInfoRow(id: id, label: label, value: L10n.text("Unavailable"), tone: .danger)
        }
    }

    private func tailscaleRow(_ status: TailscaleProbeStatus?) -> SystemInfoRow {
        switch status {
        case nil:
            SystemInfoRow(id: "tailscale", label: L10n.text("Tailscale"), value: L10n.text("Checking…"))
        case .connected(let address):
            SystemInfoRow(id: "tailscale", label: L10n.text("Tailscale"), value: L10n.text("Connected (\(address))"), tone: .success)
        case .notLoggedIn:
            SystemInfoRow(id: "tailscale", label: L10n.text("Tailscale"), value: L10n.text("Not Logged In"), tone: .warning)
        case .notRunning:
            SystemInfoRow(id: "tailscale", label: L10n.text("Tailscale"), value: L10n.text("Not Running"), tone: .warning)
        case .notInstalled:
            SystemInfoRow(id: "tailscale", label: L10n.text("Tailscale"), value: L10n.text("Not Installed"), tone: .warning)
        }
    }

    private var version: String {
        Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "?"
    }
}
