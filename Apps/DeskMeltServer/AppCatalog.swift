import AppKit
import DMProtocol
import DMTransport
import Foundation

/// A local macOS application discovered from standard application folders or user-added `.app` bundles.
struct ScannedApp: Sendable, Equatable, Identifiable {
    var appId: String
    var displayName: String
    var version: String?
    /// Normalized category (`design`, `office`, `dev`, `media`, `browser`, `utility`, `other`).
    var category: String
    var bundleURL: URL
    var isRunning: Bool
    var isCustom: Bool
    var modifiedAt: Int64?

    var id: String { appId }
}

/// Scans local macOS applications and resolves server-side bundle URLs for authorized remote launches.
enum AppCatalog {
    /// Scans `/System/Applications`, `/Applications`, `~/Applications`, and user-added `.app` paths.
    @MainActor
    static func scanAll(customPaths: [String] = ServerSettings.current.withLock { $0.customAppPaths }) -> [ScannedApp] {
        let fm = FileManager.default
        let runningIDs = Set(NSWorkspace.shared.runningApplications.compactMap(\.bundleIdentifier))
        var seen: Set<String> = []
        var apps: [ScannedApp] = []

        func inspect(url: URL, isCustom: Bool) {
            guard url.pathExtension.lowercased() == "app",
                  let bundle = Bundle(url: url),
                  let bundleID = bundle.bundleIdentifier,
                  AppSharingPolicy.isValidAppIdentifier(bundleID),
                  !OwnApp.isOwn(appID: bundleID)
            else { return }
            let key = bundleID.lowercased()
            guard !seen.contains(key) else { return }
            seen.insert(key)

            let rawName = (bundle.localizedInfoDictionary?["CFBundleDisplayName"] as? String)
                ?? (bundle.infoDictionary?["CFBundleDisplayName"] as? String)
                ?? (bundle.localizedInfoDictionary?["CFBundleName"] as? String)
                ?? (bundle.infoDictionary?["CFBundleName"] as? String)
                ?? FileManager.default.displayName(atPath: url.path)
            let displayName = rawName.hasSuffix(".app") ? String(rawName.dropLast(4)) : rawName
            let version = (bundle.infoDictionary?["CFBundleShortVersionString"] as? String)
                ?? (bundle.infoDictionary?["CFBundleVersion"] as? String)
            let categoryType = bundle.infoDictionary?["LSApplicationCategoryType"] as? String
            let category = inferCategory(bundleID: bundleID, categoryType: categoryType, displayName: displayName)

            apps.append(ScannedApp(
                appId: bundleID,
                displayName: displayName.isEmpty ? bundleID : displayName,
                version: version?.isEmpty == false ? version : nil,
                category: category,
                bundleURL: url,
                isRunning: runningIDs.contains(bundleID),
                isCustom: isCustom,
                modifiedAt: DockApps.modificationDate(of: url)
            ))
        }

        // User-added `.app` bundles first so their explicit paths take precedence.
        for path in customPaths {
            let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { continue }
            inspect(url: URL(fileURLWithPath: trimmed), isCustom: true)
        }

        for folder in InstalledAppIndex.applicationFolders {
            let urls = (try? fm.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil, options: [.skipsHiddenFiles])) ?? []
            for url in urls where url.pathExtension.lowercased() == "app" {
                inspect(url: url, isCustom: false)
            }
        }

        // Also include currently running regular apps that may live outside standard folders.
        for running in NSWorkspace.shared.runningApplications where running.activationPolicy == .regular {
            if let url = running.bundleURL {
                inspect(url: url, isCustom: false)
            }
        }

        return apps.sorted { $0.displayName.localizedCaseInsensitiveCompare($1.displayName) == .orderedAscending }
    }

    /// Resolves a `.app` bundle URL strictly from server-side catalog / LaunchServices (never from untrusted client paths).
    @MainActor
    static func bundleURL(forAppID appId: String,
                          customPaths: [String] = ServerSettings.current.withLock { $0.customAppPaths }) -> URL? {
        guard AppSharingPolicy.isValidAppIdentifier(appId), !OwnApp.isOwn(appID: appId) else { return nil }
        let lowered = appId.lowercased()
        if let scanned = scanAll(customPaths: customPaths).first(where: { $0.appId.lowercased() == lowered }) {
            return scanned.bundleURL
        }
        return NSWorkspace.shared.urlForApplication(withBundleIdentifier: appId)
    }

    /// Returns ONLY launchable apps permitted by `policy` for `deviceId` and `permissions`.
    @MainActor
    static func launchableApps(
        allowedBy policy: AppSharingPolicy,
        deviceId: String?,
        permissions: DevicePermissions,
        customPaths: [String] = ServerSettings.current.withLock { $0.customAppPaths }
    ) -> [LaunchableApp] {
        guard permissions.permitsAction(.view) else { return [] }
        let dockList = DockApps.list()
        let dockIDs = Set(dockList.map { $0.bundleID.lowercased() })
        let scanned = scanAll(customPaths: customPaths)
        var byLowerID: [String: ScannedApp] = [:]
        for app in scanned {
            byLowerID[app.appId.lowercased()] = app
        }

        var result: [LaunchableApp] = []
        var seen: Set<String> = []

        // Keep Dock order first for Dock apps that pass policy.
        for dockApp in dockList {
            let key = dockApp.bundleID.lowercased()
            guard !seen.contains(key),
                  policy.isAppAllowed(dockApp.bundleID, deviceId: deviceId, permissions: permissions)
            else { continue }
            seen.insert(key)
            result.append(dockApp)
        }

        // Append remaining authorized apps from the scanned catalog.
        for app in scanned {
            let key = app.appId.lowercased()
            guard !seen.contains(key),
                  policy.isAppAllowed(app.appId, deviceId: deviceId, permissions: permissions)
            else { continue }
            seen.insert(key)
            result.append(LaunchableApp(
                bundleID: app.appId,
                name: app.displayName,
                isRunning: app.isRunning,
                isInDock: dockIDs.contains(key),
                modifiedAt: app.modifiedAt
            ))
        }

        return result
    }

    static func inferCategory(bundleID: String, categoryType: String?, displayName: String) -> String {
        let id = bundleID.lowercased()
        let cat = (categoryType ?? "").lowercased()
        let name = displayName.lowercased()

        if id.contains("safari") || id.contains("chrome") || id.contains("firefox")
            || id.contains("arc") || id.contains("brave") || id.contains("edge") {
            return "browser"
        }
        if cat.contains("graphics-design") || cat.contains("photography")
            || name.contains("autocad") || name.contains("photoshop") || name.contains("illustrator")
            || name.contains("figma") || name.contains("blender") || name.contains("solidworks") {
            return "design"
        }
        if cat.contains("developer-tools") || id.contains("xcode") || id.contains("vscode")
            || id.contains("jetbrains") || name.contains("terminal") || name.contains("iterm") {
            return "dev"
        }
        if cat.contains("productivity") || cat.contains("business") || cat.contains("finance")
            || id.contains("microsoft.word") || id.contains("microsoft.excel")
            || id.contains("microsoft.powerpoint") || id.contains("iwork") {
            return "office"
        }
        if cat.contains("video") || cat.contains("music") || cat.contains("entertainment") {
            return "media"
        }
        if cat.contains("utilities") {
            return "utility"
        }
        return "other"
    }
}
