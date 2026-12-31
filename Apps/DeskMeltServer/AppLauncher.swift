import AppKit
import DMLocalization
import DMTransport

enum AppLaunchError: LocalizedError {
    case appNotAvailable(String)

    var errorDescription: String? {
        switch self {
        case .appNotAvailable(let bundleID): L10n.text("The remote machine does not offer \(bundleID) for launch.")
        }
    }
}

enum AppLauncher {
    /// Launches an app authorized by `policy` and `permissions`, resolving its `.app` URL strictly from server-side `AppCatalog`.
    @MainActor
    static func launch(
        bundleID: String,
        deviceId: String? = nil,
        permissions: DevicePermissions = .fullAccess,
        policy: AppSharingPolicy = ServerSettings.current.withLock { $0.appSharingPolicy },
        customAppPaths: [String] = ServerSettings.current.withLock { $0.customAppPaths }
    ) async throws -> UInt32? {
        guard AppSharingPolicy.isValidAppIdentifier(bundleID),
              policy.isLaunchAllowed(bundleID, deviceId: deviceId, permissions: permissions),
              let url = AppCatalog.bundleURL(forAppID: bundleID, customPaths: customAppPaths)
        else {
            throw AppLaunchError.appNotAvailable(bundleID)
        }
        let previousPID = NSRunningApplication.runningApplications(withBundleIdentifier: bundleID).first?.processIdentifier
        let before = Set(previousPID.map { windowIDs(processID: $0) } ?? [])
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.activates = true
        let app = try await NSWorkspace.shared.openApplication(at: url, configuration: configuration)
        let start = ContinuousClock.now
        while start.duration(to: .now) < .seconds(15) {
            try Task.checkCancellation()
            let windows = windowIDs(processID: app.processIdentifier)
            let new = windows.filter { !before.contains($0) }
            let candidates = start.duration(to: .now) >= .seconds(1) ? new + windows.filter { before.contains($0) } : new
            for id in candidates {
                // SCK may briefly lag behind CGWindowList after launch; try again on the next poll.
                if (try? await WindowCatalog.window(id, policy: policy, deviceId: deviceId, permissions: permissions)) != nil {
                    return id
                }
            }
            try await Task.sleep(for: .milliseconds(250))
        }
        return nil
    }

    /// The frontmost window of the process that the server would offer, if it has one yet.
    @MainActor
    static func frontWindow(processID: pid_t) async -> UInt32? {
        for id in windowIDs(processID: processID) where (try? await WindowCatalog.window(id)) != nil { return id }
        return nil
    }

    /// CGWindowList is front to back. Only consider top-level, visible windows of useful size.
    static func windowIDs(processID: pid_t) -> [UInt32] {
        let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
        return list.compactMap { info in
            guard (info[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value == processID,
                  (info[kCGWindowLayer as String] as? NSNumber)?.intValue == 0,
                  let bounds = info[kCGWindowBounds as String] as? NSDictionary,
                  let frame = CGRect(dictionaryRepresentation: bounds), frame.width >= 50, frame.height >= 50 else { return nil }
            return (info[kCGWindowNumber as String] as? NSNumber)?.uint32Value
        }
    }
}
