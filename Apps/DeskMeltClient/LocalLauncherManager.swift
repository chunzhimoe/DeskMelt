import AppKit
import CoreServices
import DMClient
import DMLocalization
import Foundation
import Observation
import OSLog

/// Installs and manages standalone Spotlight/Launchpad-indexable `.app` launchers in `~/Applications/EasyApp/`.
@MainActor @Observable
final class LocalLauncherManager: LocalLauncherBridge {
    static let shared = LocalLauncherManager()

    private nonisolated static let logger = Logger(subsystem: "com.dmng.deskmelt", category: "LocalLauncher")
    private nonisolated static let defaultsKey = "installedEasyAppLaunchers"
    private nonisolated static let bundleIDPrefix = "com.dmng.deskmelt.launcher."
    private nonisolated static let hashKey = "DMProxyHash"
    private nonisolated static let serverKeyInfoKey = "DMProxyServerKey"
    private nonisolated static let appIDInfoKey = "DMProxyAppID"

    private struct InstalledRecord: Codable {
        var launchKey: UUID
        var serverKey: String
        var appId: String
        var bundlePath: String
    }

    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private let applicationsDirectory: URL
    private var recordsByAppKey: [String: InstalledRecord] = [:]
    /// Incremented whenever the installed launcher map changes so SwiftUI context menus refresh immediately.
    private(set) var changeRevision: Int = 0

    init(defaults: UserDefaults = .standard,
         applicationsDirectory: URL = LocalLauncherNaming.defaultApplicationsDirectory()) {
        self.defaults = defaults
        self.applicationsDirectory = applicationsDirectory
        load()
        reconcileWithDisk()
    }

    func isLauncherInstalled(serverKey: String, appId: String) -> Bool {
        let key = AppCenterStore.appKey(serverKey: serverKey, appId: appId)
        guard let record = recordsByAppKey[key] else { return false }
        let exists = FileManager.default.fileExists(atPath: URL(fileURLWithPath: record.bundlePath)
            .appendingPathComponent("Contents/Info.plist").path)
        if !exists {
            recordsByAppKey.removeValue(forKey: key)
            save()
        }
        return exists
    }

    func isLauncherInstalled(launchKey: UUID) -> Bool {
        launcherURL(launchKey: launchKey) != nil
    }

    func launcherURL(serverKey: String, appId: String) -> URL? {
        let key = AppCenterStore.appKey(serverKey: serverKey, appId: appId)
        guard let record = recordsByAppKey[key] else { return nil }
        let url = URL(fileURLWithPath: record.bundlePath)
        guard FileManager.default.fileExists(atPath: url.appendingPathComponent("Contents/Info.plist").path) else {
            return nil
        }
        return url
    }

    func launcherURL(launchKey: UUID) -> URL? {
        if let record = recordsByAppKey.values.first(where: { $0.launchKey == launchKey }) {
            let url = URL(fileURLWithPath: record.bundlePath)
            if FileManager.default.fileExists(atPath: url.appendingPathComponent("Contents/Info.plist").path) {
                return url
            }
        }
        return scanDiskForLaunchKey(launchKey)
    }

    func installLauncher(for item: AppCenterItem, launchTarget: AppLaunchTarget, iconPNG: Data?) async -> Result<URL, Error> {
        let targetDir = applicationsDirectory
        let templateURL = ProxyBundleBuilder.template
        let clientURL = Bundle.main.bundleURL
        let stableKey = "\(item.serverKey)|\(item.appId)"
        let bundleKey = ProxyBundleBuilder.key(for: stableKey)
        let displayName = LocalLauncherNaming.bundleDisplayName(appName: item.name, serverName: item.serverName)
        let destination = LocalLauncherNaming.bundleURL(in: targetDir, appName: item.name, serverName: item.serverName)
        let previousPath = recordsByAppKey[item.id]?.bundlePath

        let buildResult: Result<URL, Error> = await Task.detached(priority: .userInitiated) {
            Self.buildBundle(
                templateURL: templateURL,
                destination: destination,
                previousPath: previousPath,
                bundleKey: bundleKey,
                displayName: displayName,
                iconPNG: iconPNG,
                launchKey: launchTarget.id,
                serverKey: item.serverKey,
                appId: item.appId,
                clientURL: clientURL
            )
        }.value

        if case .success(let url) = buildResult {
            recordsByAppKey[item.id] = InstalledRecord(
                launchKey: launchTarget.id,
                serverKey: item.serverKey,
                appId: item.appId,
                bundlePath: url.path
            )
            save()
            changeRevision += 1
        }
        return buildResult
    }

    func revealLauncher(serverKey: String, appId: String) {
        guard let url = launcherURL(serverKey: serverKey, appId: appId) else { return }
        NSWorkspace.shared.activateFileViewerSelecting([url])
    }

    func removeLauncher(serverKey: String, appId: String) {
        let key = AppCenterStore.appKey(serverKey: serverKey, appId: appId)
        guard let record = recordsByAppKey.removeValue(forKey: key) else { return }
        let url = URL(fileURLWithPath: record.bundlePath)
        Task.detached(priority: .utility) { Self.removeBundle(at: url) }
        save()
        changeRevision += 1
    }

    func removeLauncher(launchKey: UUID) {
        let matchingKeys = recordsByAppKey.filter { $0.value.launchKey == launchKey }.map(\.key)
        for key in matchingKeys {
            if let record = recordsByAppKey.removeValue(forKey: key) {
                let url = URL(fileURLWithPath: record.bundlePath)
                Task.detached(priority: .utility) { Self.removeBundle(at: url) }
            }
        }
        if let onDisk = scanDiskForLaunchKey(launchKey) {
            Task.detached(priority: .utility) { Self.removeBundle(at: onDisk) }
        }
        save()
        changeRevision += 1
    }

    func removeAllLaunchers(forServerKey serverKey: String) {
        let matching = recordsByAppKey.filter { $0.value.serverKey == serverKey }
        for (key, record) in matching {
            recordsByAppKey.removeValue(forKey: key)
            let url = URL(fileURLWithPath: record.bundlePath)
            Task.detached(priority: .utility) { Self.removeBundle(at: url) }
        }
        // Also remove any orphaned bundle on disk tagged with this serverKey.
        let dir = applicationsDirectory
        Task.detached(priority: .utility) {
            guard let items = try? FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil) else { return }
            for bundle in items where bundle.pathExtension == "app" {
                let infoURL = bundle.appendingPathComponent("Contents/Info.plist")
                if let info = NSDictionary(contentsOf: infoURL),
                   (info[Self.serverKeyInfoKey] as? String) == serverKey {
                    Self.removeBundle(at: bundle)
                }
            }
        }
        save()
        changeRevision += 1
    }

    // MARK: - Bundle Construction (off main actor)

    private nonisolated static func buildBundle(
        templateURL: URL,
        destination: URL,
        previousPath: String?,
        bundleKey: String,
        displayName: String,
        iconPNG: Data?,
        launchKey: UUID,
        serverKey: String,
        appId: String,
        clientURL: URL
    ) -> Result<URL, Error> {
        let fm = FileManager.default
        guard fm.fileExists(atPath: templateURL.path) else {
            return .failure(CocoaError(.fileNoSuchFile, userInfo: [
                NSLocalizedDescriptionKey: L10n.text("DeskMeltProxy.app helper is not bundled in this build."),
            ]))
        }
        do {
            let folder = destination.deletingLastPathComponent()
            try fm.createDirectory(at: folder, withIntermediateDirectories: true)
            if let previousPath, previousPath != destination.path {
                removeBundle(at: URL(fileURLWithPath: previousPath))
            }
            if fm.fileExists(atPath: destination.path) {
                removeBundle(at: destination)
            }
            try fm.copyItem(at: templateURL, to: destination)
            let infoURL = destination.appendingPathComponent("Contents/Info.plist")
            guard let info = NSMutableDictionary(contentsOf: infoURL) else {
                return .failure(CocoaError(.fileReadCorruptFile))
            }
            info["CFBundleIdentifier"] = bundleIDPrefix + bundleKey
            info["CFBundleName"] = displayName
            info["CFBundleDisplayName"] = displayName
            info["CFBundleIconFile"] = "AppIcon"
            info.removeObject(forKey: "CFBundleIconName")
            info[ProxyLaunchRequest.keyName] = launchKey.uuidString
            info[ProxyLaunchRequest.clientName] = clientURL.absoluteString
            info[serverKeyInfoKey] = serverKey
            info[appIDInfoKey] = appId
            info[hashKey] = UUID().uuidString
            try info.write(to: infoURL)

            let resources = destination.appendingPathComponent("Contents/Resources", isDirectory: true)
            try fm.createDirectory(at: resources, withIntermediateDirectories: true)
            guard ProxyIconRenderer.writeICNS(appIconPNG: iconPNG, to: resources.appendingPathComponent("AppIcon.icns")) else {
                return .failure(CocoaError(.fileWriteUnknown, userInfo: [
                    NSLocalizedDescriptionKey: L10n.text("Could not render the application icon."),
                ]))
            }
            run("/usr/bin/xattr", ["-cr", destination.path])
            guard run("/usr/bin/codesign", ["--force", "--sign", "-", "--options", "runtime", destination.path]) else {
                return .failure(CocoaError(.fileWriteUnknown, userInfo: [
                    NSLocalizedDescriptionKey: L10n.text("Could not sign the local launcher bundle."),
                ]))
            }
            // Register immediately with LaunchServices so Spotlight & Launchpad discover it right away.
            LSRegisterURL(destination as CFURL, true)
            run("/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister",
                ["-f", destination.path])
            return .success(destination)
        } catch {
            logger.error("installLauncher \(displayName, privacy: .public) failed: \(error.localizedDescription, privacy: .public)")
            return .failure(error)
        }
    }

    private nonisolated static func removeBundle(at url: URL) {
        let fm = FileManager.default
        guard fm.fileExists(atPath: url.path) else { return }
        run("/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister",
            ["-u", url.path])
        try? fm.removeItem(at: url)
    }

    @discardableResult
    private nonisolated static func run(_ path: String, _ arguments: [String]) -> Bool {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: path)
        process.arguments = arguments
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = pipe
        do {
            try process.run()
        } catch {
            logger.error("\(path, privacy: .public): \(error.localizedDescription, privacy: .public)")
            return false
        }
        process.waitUntilExit()
        return process.terminationStatus == 0
    }

    // MARK: - Persistence

    private func scanDiskForLaunchKey(_ key: UUID) -> URL? {
        guard let items = try? FileManager.default.contentsOfDirectory(at: applicationsDirectory, includingPropertiesForKeys: nil) else {
            return nil
        }
        for bundle in items where bundle.pathExtension == "app" {
            let infoURL = bundle.appendingPathComponent("Contents/Info.plist")
            if let info = NSDictionary(contentsOf: infoURL),
               let raw = info[ProxyLaunchRequest.keyName] as? String,
               UUID(uuidString: raw) == key {
                return bundle
            }
        }
        return nil
    }

    private func reconcileWithDisk() {
        guard let items = try? FileManager.default.contentsOfDirectory(at: applicationsDirectory, includingPropertiesForKeys: nil) else {
            return
        }
        var changed = false
        for bundle in items where bundle.pathExtension == "app" {
            let infoURL = bundle.appendingPathComponent("Contents/Info.plist")
            guard let info = NSDictionary(contentsOf: infoURL),
                  let rawKey = info[ProxyLaunchRequest.keyName] as? String,
                  let launchKey = UUID(uuidString: rawKey),
                  let serverKey = info[Self.serverKeyInfoKey] as? String,
                  let appId = info[Self.appIDInfoKey] as? String
            else { continue }
            let appKey = AppCenterStore.appKey(serverKey: serverKey, appId: appId)
            if recordsByAppKey[appKey]?.bundlePath != bundle.path {
                recordsByAppKey[appKey] = InstalledRecord(launchKey: launchKey, serverKey: serverKey,
                                                          appId: appId, bundlePath: bundle.path)
                changed = true
            }
        }
        if changed { save() }
    }

    private func load() {
        guard let data = defaults.data(forKey: Self.defaultsKey),
              let records = try? JSONDecoder().decode([InstalledRecord].self, from: data)
        else { return }
        for record in records {
            let key = AppCenterStore.appKey(serverKey: record.serverKey, appId: record.appId)
            recordsByAppKey[key] = record
        }
    }

    private func save() {
        if let data = try? JSONEncoder().encode(Array(recordsByAppKey.values)) {
            defaults.set(data, forKey: Self.defaultsKey)
        }
    }
}
