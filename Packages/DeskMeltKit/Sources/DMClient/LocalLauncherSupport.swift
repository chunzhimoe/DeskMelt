import Foundation

/// Pure cross-platform naming and path helpers for macOS Spotlight/Launchpad `.app` launchers in `~/Applications/EasyApp/`.
public enum LocalLauncherNaming {
    /// Sanitizes an app or server name for safe macOS bundle filenames (strips `/`, `:`, `\`, NUL, control chars, leading dots).
    public static func sanitizeFilename(_ raw: String, maxLength: Int = 80) -> String {
        var cleanedScalars: [UnicodeScalar] = []
        cleanedScalars.reserveCapacity(raw.unicodeScalars.count)
        for scalar in raw.unicodeScalars {
            if scalar.value < 0x20 || scalar.value == 0x7F { continue }
            if scalar == "/" || scalar == ":" || scalar == "\\" {
                cleanedScalars.append("-")
            } else {
                cleanedScalars.append(scalar)
            }
        }
        var text = String(String.UnicodeScalarView(cleanedScalars))
            .trimmingCharacters(in: .whitespacesAndNewlines)
        while text.hasPrefix(".") {
            text.removeFirst()
        }
        while text.contains("..") {
            text = text.replacingOccurrences(of: "..", with: "-")
        }
        // Collapse repeated spaces.
        while text.contains("  ") {
            text = text.replacingOccurrences(of: "  ", with: " ")
        }
        text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.count > maxLength {
            text = String(text.prefix(maxLength)).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return text.isEmpty ? "Remote App" : text
    }

    /// Display name for a local launcher bundle: `"<AppName> (<ServerName>)"`.
    public static func bundleDisplayName(appName: String, serverName: String) -> String {
        let safeApp = sanitizeFilename(appName, maxLength: 60)
        let safeServer = sanitizeFilename(serverName, maxLength: 40)
        return "\(safeApp) (\(safeServer))"
    }

    /// Target `.app` bundle URL inside `directory` (default `~/Applications/EasyApp/`).
    public static func bundleURL(in directory: URL, appName: String, serverName: String) -> URL {
        let displayName = bundleDisplayName(appName: appName, serverName: serverName)
        return directory.appendingPathComponent("\(displayName).app", isDirectory: true)
    }

    /// Default Spotlight-indexed directory for installed macOS local app launchers.
    public static func defaultApplicationsDirectory() -> URL {
        FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Applications/EasyApp", isDirectory: true)
    }
}

/// Platform bridge allowing `DMClient` / `DMClientUI` to create, reveal, and remove local Spotlight/Dock launchers.
@MainActor
public protocol LocalLauncherBridge: AnyObject {
    /// Observable revision token incremented whenever launcher installation state changes.
    var changeRevision: Int { get }
    func isLauncherInstalled(serverKey: String, appId: String) -> Bool
    func installLauncher(for item: AppCenterItem, launchTarget: AppLaunchTarget, iconPNG: Data?) async -> Result<URL, Error>
    func revealLauncher(serverKey: String, appId: String)
    func removeLauncher(serverKey: String, appId: String)
    func removeAllLaunchers(forServerKey serverKey: String)
}

/// Result of a silent background app launch initiated from a local launcher or shortcut.
public enum SilentLaunchResult: Sendable, Equatable {
    case presented
    case failed(title: String, message: String)
}
