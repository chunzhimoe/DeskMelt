import DMProtocol
import Foundation
import Observation

/// A timestamped remote application launch recorded by `AppCenterStore`.
public struct RecentAppLaunch: Codable, Sendable, Equatable {
    public var appKey: String
    public var launchedAt: Date

    public init(appKey: String, launchedAt: Date = Date()) {
        self.appKey = appKey
        self.launchedAt = launchedAt
    }
}

/// Sidebar filter for the unified Remote App Center.
public enum AppCenterFilter: Hashable, Sendable {
    case all
    case favorites
    case recent
    case running
    case device(String)
}

/// A remote application aggregated across all connected/saved hosts for the unified App Center.
public struct AppCenterItem: Identifiable, Sendable, Equatable {
    public var id: String
    public var appId: String
    public var name: String
    public var serverHost: String
    public var serverPort: UInt16
    public var serverKey: String
    public var serverName: String
    public var serverPlatform: ServerPlatform?
    public var deviceOnline: Bool
    public var latencyMs: Double?
    public var isRunning: Bool
    public var isFavorite: Bool
    public var lastUsedAt: Date?
    public var category: String

    public init(
        appId: String,
        name: String,
        serverHost: String,
        serverPort: UInt16,
        serverName: String,
        serverPlatform: ServerPlatform? = nil,
        deviceOnline: Bool,
        latencyMs: Double? = nil,
        isRunning: Bool,
        isFavorite: Bool,
        lastUsedAt: Date? = nil,
        category: String = "other"
    ) {
        let serverKey = "\(serverHost):\(serverPort)"
        self.id = AppCenterStore.appKey(serverKey: serverKey, appId: appId)
        self.appId = appId
        self.name = name
        self.serverHost = serverHost
        self.serverPort = serverPort
        self.serverKey = serverKey
        self.serverName = serverName
        self.serverPlatform = serverPlatform
        self.deviceOnline = deviceOnline
        self.latencyMs = latencyMs
        self.isRunning = isRunning
        self.isFavorite = isFavorite
        self.lastUsedAt = lastUsedAt
        self.category = category
    }
}

/// Persistent client store for App Center favorites, recent launches, custom ordering, and multi-host aggregation.
@MainActor @Observable
public final class AppCenterStore {
    private struct PersistedState: Codable {
        var favoriteAppKeys: [String] = []
        var recentLaunches: [RecentAppLaunch] = []
        var customOrder: [String] = []
    }

    private static let defaultsKey = "easyAppCenterState"
    private static let maxRecentEntries = 50

    @ObservationIgnored private let defaults: UserDefaults?
    @ObservationIgnored private let fileURL: URL?

    public private(set) var favoriteAppKeys: Set<String> = []
    public private(set) var recentLaunches: [RecentAppLaunch] = []
    public private(set) var customOrder: [String] = []

    public init(defaults: UserDefaults = .standard, fileURL: URL? = nil) {
        self.defaults = defaults
        self.fileURL = fileURL
        load()
    }

    public nonisolated static func appKey(serverKey: String, appId: String) -> String {
        "\(serverKey)/\(appId)"
    }

    public func isFavorite(serverKey: String, appId: String) -> Bool {
        favoriteAppKeys.contains(Self.appKey(serverKey: serverKey, appId: appId))
    }

    public func toggleFavorite(serverKey: String, appId: String) {
        let key = Self.appKey(serverKey: serverKey, appId: appId)
        if favoriteAppKeys.contains(key) {
            favoriteAppKeys.remove(key)
        } else {
            favoriteAppKeys.insert(key)
        }
        save()
    }

    public func setFavorite(_ isFavorite: Bool, serverKey: String, appId: String) {
        let key = Self.appKey(serverKey: serverKey, appId: appId)
        if isFavorite {
            favoriteAppKeys.insert(key)
        } else {
            favoriteAppKeys.remove(key)
        }
        save()
    }

    public func recordLaunch(serverKey: String, appId: String, at date: Date = Date()) {
        let key = Self.appKey(serverKey: serverKey, appId: appId)
        recentLaunches.removeAll { $0.appKey == key }
        recentLaunches.insert(RecentAppLaunch(appKey: key, launchedAt: date), at: 0)
        if recentLaunches.count > Self.maxRecentEntries {
            recentLaunches = Array(recentLaunches.prefix(Self.maxRecentEntries))
        }
        save()
    }

    public func lastUsedAt(appKey: String) -> Date? {
        recentLaunches.first { $0.appKey == appKey }?.launchedAt
    }

    public func setCustomOrder(_ keys: [String]) {
        customOrder = keys
        save()
    }

    public func moveItem(appKey: String, toIndex: Int) {
        var order = customOrder
        order.removeAll { $0 == appKey }
        let clamped = max(0, min(toIndex, order.count))
        order.insert(appKey, at: clamped)
        customOrder = order
        save()
    }

    public func forget(serverKey: String) {
        let prefix = "\(serverKey)/"
        favoriteAppKeys = favoriteAppKeys.filter { !$0.hasPrefix(prefix) }
        recentLaunches.removeAll { $0.appKey.hasPrefix(prefix) }
        customOrder.removeAll { $0.hasPrefix(prefix) }
        save()
    }

    /// Aggregates remote apps across all connected hosts in `manager`.
    public func items(from manager: ConnectionManager) -> [AppCenterItem] {
        var result: [AppCenterItem] = []
        var seen: Set<String> = []
        let recentByKey = Dictionary(recentLaunches.map { ($0.appKey, $0.launchedAt) }, uniquingKeysWith: { first, _ in first })

        for connection in manager.connections {
            let serverKey = connection.hostKey
            let online = connection.state == .connected
            let saved = manager.servers.servers.first { $0.id == serverKey }
            let serverName = connection.serverName ?? saved?.displayName ?? connection.host
            let platform = connection.serverPlatform

            for app in connection.apps {
                let key = Self.appKey(serverKey: serverKey, appId: app.bundleID)
                guard seen.insert(key).inserted else { continue }
                result.append(AppCenterItem(
                    appId: app.bundleID,
                    name: app.name,
                    serverHost: connection.host,
                    serverPort: connection.port,
                    serverName: serverName,
                    serverPlatform: platform,
                    deviceOnline: online,
                    latencyMs: online ? connection.latencyMs : nil,
                    isRunning: app.isRunning,
                    isFavorite: favoriteAppKeys.contains(key),
                    lastUsedAt: recentByKey[key],
                    category: Self.inferCategory(appId: app.bundleID, name: app.name)
                ))
            }
        }
        return result
    }

    /// Filters and sorts `items` according to the active sidebar filter, optional category, and search query.
    public func filtered(
        _ items: [AppCenterItem],
        filter: AppCenterFilter,
        category: String? = nil,
        searchText: String = ""
    ) -> [AppCenterItem] {
        let query = searchText.trimmingCharacters(in: .whitespacesAndNewlines)
        let normalizedCategory = category?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()

        let matched = items.filter { item in
            switch filter {
            case .all:
                break
            case .favorites:
                guard item.isFavorite else { return false }
            case .recent:
                guard item.lastUsedAt != nil else { return false }
            case .running:
                guard item.isRunning else { return false }
            case .device(let serverKey):
                guard item.serverKey == serverKey else { return false }
            }

            if let cat = normalizedCategory, !cat.isEmpty, cat != "all" {
                guard item.category.lowercased() == cat else { return false }
            }

            if !query.isEmpty {
                let matches = item.name.localizedCaseInsensitiveContains(query)
                    || item.appId.localizedCaseInsensitiveContains(query)
                    || item.serverName.localizedCaseInsensitiveContains(query)
                    || item.category.localizedCaseInsensitiveContains(query)
                guard matches else { return false }
            }
            return true
        }

        if case .recent = filter {
            return matched.sorted { lhs, rhs in
                let l = lhs.lastUsedAt ?? .distantPast
                let r = rhs.lastUsedAt ?? .distantPast
                if l != r { return l > r }
                return lhs.name.localizedCaseInsensitiveCompare(rhs.name) == .orderedAscending
            }
        }

        let orderIndex = Dictionary(uniqueKeysWithValues: customOrder.enumerated().map { ($0.element, $0.offset) })
        return matched.sorted { lhs, rhs in
            let lOrd = orderIndex[lhs.id]
            let rOrd = orderIndex[rhs.id]
            switch (lOrd, rOrd) {
            case let (l?, r?):
                if l != r { return l < r }
            case (_?, nil):
                return true
            case (nil, _?):
                return false
            case (nil, nil):
                break
            }
            if lhs.isFavorite != rhs.isFavorite { return lhs.isFavorite }
            if lhs.isRunning != rhs.isRunning { return lhs.isRunning }
            let cmp = lhs.name.localizedCaseInsensitiveCompare(rhs.name)
            if cmp != .orderedSame { return cmp == .orderedAscending }
            return lhs.serverName.localizedCaseInsensitiveCompare(rhs.serverName) == .orderedAscending
        }
    }

    public nonisolated static func inferCategory(appId: String, name: String) -> String {
        let combined = "\(appId) \(name)".lowercased()
        if combined.contains("autocad") || combined.contains("solidworks") || combined.contains("photoshop")
            || combined.contains("illustrator") || combined.contains("figma") || combined.contains("blender")
            || combined.contains("sketch") || combined.contains("cad") {
            return "design"
        }
        if combined.contains("word") || combined.contains("excel") || combined.contains("powerpoint")
            || combined.contains("office") || combined.contains("wps") || combined.contains("pages")
            || combined.contains("numbers") || combined.contains("keynote") || combined.contains("notion") {
            return "office"
        }
        if combined.contains("xcode") || combined.contains("code") || combined.contains("vscode")
            || combined.contains("jetbrains") || combined.contains("terminal") || combined.contains("iterm")
            || combined.contains("cursor") || combined.contains("git") {
            return "dev"
        }
        if combined.contains("safari") || combined.contains("chrome") || combined.contains("firefox")
            || combined.contains("edge") || combined.contains("arc") || combined.contains("brave") {
            return "browser"
        }
        if combined.contains("music") || combined.contains("spotify") || combined.contains("vlc")
            || combined.contains("video") || combined.contains("premiere") || combined.contains("davinci") {
            return "media"
        }
        if combined.contains("finder") || combined.contains("explorer") || combined.contains("settings")
            || combined.contains("calculator") || combined.contains("activity") {
            return "utility"
        }
        return "other"
    }

    private func load() {
        let data: Data?
        if let fileURL {
            data = try? Data(contentsOf: fileURL)
        } else {
            data = defaults?.data(forKey: Self.defaultsKey)
        }
        guard let data else { return }
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        guard let loaded = try? decoder.decode(PersistedState.self, from: data) else { return }
        favoriteAppKeys = Set(loaded.favoriteAppKeys)
        recentLaunches = loaded.recentLaunches
        customOrder = loaded.customOrder
    }

    private func save() {
        let state = PersistedState(
            favoriteAppKeys: Array(favoriteAppKeys).sorted(),
            recentLaunches: recentLaunches,
            customOrder: customOrder
        )
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        guard let data = try? encoder.encode(state) else { return }
        if let fileURL {
            try? FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? data.write(to: fileURL, options: .atomic)
        } else {
            defaults?.set(data, forKey: Self.defaultsKey)
        }
    }
}
