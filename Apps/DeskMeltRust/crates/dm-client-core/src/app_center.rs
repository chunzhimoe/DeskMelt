//! Persistent Unified Remote App Center store: favorites, recent launches, custom ordering, and multi-device remote app
//! aggregation (`Packages/DeskMeltKit/Sources/DMClient/AppCenterStore.swift`).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use dm_core::app_sharing_policy::infer_app_category;
use dm_protocol::{LaunchableApp, ServerPlatform};
use serde::{Deserialize, Serialize};

const MAX_RECENT_ENTRIES: usize = 50;

/// A timestamped remote application launch recorded by `AppCenterStore`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentAppLaunch {
    pub app_key: String,
    /// Seconds since UNIX epoch.
    pub launched_at: u64,
}

/// Sidebar filter for the Unified Remote App Center.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum AppCenterFilter {
    All,
    Favorites,
    Recent,
    Running,
    Device(String),
}

/// Per-server snapshot fed into `AppCenterStore::build_entries`.
#[derive(Clone, Debug)]
pub struct ServerAppSnapshot {
    pub server_id_local: u32,
    pub server_host: String,
    pub server_port: u16,
    pub server_name: String,
    pub server_platform: Option<ServerPlatform>,
    pub device_online: bool,
    pub latency_ms: Option<f64>,
    pub apps: Vec<LaunchableApp>,
}

/// A remote application aggregated across all connected/saved hosts for the Unified App Center.
#[derive(Clone, Debug, PartialEq)]
pub struct AppCenterEntry {
    pub app_key: String,
    pub app_id: String,
    pub name: String,
    pub category: String,
    pub server_id_local: u32,
    pub server_host: String,
    pub server_port: u16,
    pub server_key: String,
    pub server_name: String,
    pub server_platform: Option<ServerPlatform>,
    pub device_online: bool,
    pub latency_ms: Option<f64>,
    pub is_running: bool,
    pub is_favorite: bool,
    pub last_used_at: Option<u64>,
}

/// Persistent client store for App Center favorites, recent launches, custom ordering, and multi-host aggregation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppCenterStore {
    #[serde(default)]
    pub favorite_app_keys: BTreeSet<String>,
    #[serde(default)]
    pub recent_launches: Vec<RecentAppLaunch>,
    #[serde(default)]
    pub custom_order: Vec<String>,
}

impl AppCenterStore {
    /// Canonical app key combining `host:port` and `app_id`.
    pub fn app_key(server_key: &str, app_id: &str) -> String {
        format!("{server_key}/{app_id}")
    }

    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .map(|json| Self::from_json(&json))
            .unwrap_or_default()
    }

    pub fn from_json(json: &str) -> Self {
        serde_json::from_str(json).unwrap_or_default()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string())
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, self.to_json())?;
        std::fs::rename(&tmp, path)
    }

    pub fn is_favorite(&self, server_key: &str, app_id: &str) -> bool {
        self.favorite_app_keys.contains(&Self::app_key(server_key, app_id))
    }

    /// Toggles favorite status and returns the new value (`true` if now favorited).
    pub fn toggle_favorite(&mut self, server_key: &str, app_id: &str) -> bool {
        let key = Self::app_key(server_key, app_id);
        if self.favorite_app_keys.remove(&key) {
            false
        } else {
            self.favorite_app_keys.insert(key);
            true
        }
    }

    pub fn set_favorite(&mut self, server_key: &str, app_id: &str, favorite: bool) {
        let key = Self::app_key(server_key, app_id);
        if favorite {
            self.favorite_app_keys.insert(key);
        } else {
            self.favorite_app_keys.remove(&key);
        }
    }

    pub fn record_launch(&mut self, server_key: &str, app_id: &str) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.record_launch_at(server_key, app_id, now);
    }

    pub fn record_launch_at(&mut self, server_key: &str, app_id: &str, launched_at: u64) {
        let key = Self::app_key(server_key, app_id);
        self.recent_launches.retain(|entry| entry.app_key != key);
        self.recent_launches.insert(0, RecentAppLaunch { app_key: key, launched_at });
        if self.recent_launches.len() > MAX_RECENT_ENTRIES {
            self.recent_launches.truncate(MAX_RECENT_ENTRIES);
        }
    }

    pub fn last_used_at(&self, app_key: &str) -> Option<u64> {
        self.recent_launches
            .iter()
            .find(|entry| entry.app_key == app_key)
            .map(|entry| entry.launched_at)
    }

    pub fn set_custom_order(&mut self, keys: Vec<String>) {
        self.custom_order = keys;
    }

    pub fn move_item(&mut self, app_key: &str, to_index: usize) {
        self.custom_order.retain(|k| k != app_key);
        let idx = to_index.min(self.custom_order.len());
        self.custom_order.insert(idx, app_key.to_string());
    }

    /// Removes all favorites, recent launches, and ordering entries belonging to `server_key`.
    pub fn forget_server(&mut self, server_key: &str) -> bool {
        let prefix = format!("{server_key}/");
        let before = (
            self.favorite_app_keys.len(),
            self.recent_launches.len(),
            self.custom_order.len(),
        );
        self.favorite_app_keys.retain(|k| !k.starts_with(&prefix));
        self.recent_launches.retain(|e| !e.app_key.starts_with(&prefix));
        self.custom_order.retain(|k| !k.starts_with(&prefix));
        before != (
            self.favorite_app_keys.len(),
            self.recent_launches.len(),
            self.custom_order.len(),
        )
    }

    /// Aggregates remote apps across all known servers into unified `AppCenterEntry` items.
    pub fn build_entries(&self, servers: &[ServerAppSnapshot]) -> Vec<AppCenterEntry> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let recent_map: HashMap<&str, u64> = self
            .recent_launches
            .iter()
            .map(|r| (r.app_key.as_str(), r.launched_at))
            .collect();

        for server in servers {
            let server_key = format!("{}:{}", server.server_host, server.server_port);
            for app in &server.apps {
                let app_key = Self::app_key(&server_key, &app.bundle_id);
                if !seen.insert(app_key.clone()) {
                    continue;
                }
                let category = infer_app_category(&app.bundle_id, &app.name).to_string();
                let is_favorite = self.favorite_app_keys.contains(&app_key);
                let last_used_at = recent_map.get(app_key.as_str()).copied();
                out.push(AppCenterEntry {
                    app_key,
                    app_id: app.bundle_id.clone(),
                    name: app.name.clone(),
                    category,
                    server_id_local: server.server_id_local,
                    server_host: server.server_host.clone(),
                    server_port: server.server_port,
                    server_key: server_key.clone(),
                    server_name: server.server_name.clone(),
                    server_platform: server.server_platform,
                    device_online: server.device_online,
                    latency_ms: if server.device_online { server.latency_ms } else { None },
                    is_running: app.is_running,
                    is_favorite,
                    last_used_at,
                });
            }
        }
        out
    }

    /// Filters and sorts `entries` according to the active sidebar filter, optional category, and search query.
    pub fn query(
        &self,
        entries: &[AppCenterEntry],
        filter: &AppCenterFilter,
        category: Option<&str>,
        search_text: &str,
    ) -> Vec<AppCenterEntry> {
        let query = search_text.trim().to_lowercase();
        let normalized_category = category
            .map(|c| c.trim().to_ascii_lowercase())
            .filter(|c| !c.is_empty() && c != "all");

        let mut matched: Vec<AppCenterEntry> = entries
            .iter()
            .filter(|item| {
                match filter {
                    AppCenterFilter::All => {}
                    AppCenterFilter::Favorites => {
                        if !item.is_favorite {
                            return false;
                        }
                    }
                    AppCenterFilter::Recent => {
                        if item.last_used_at.is_none() {
                            return false;
                        }
                    }
                    AppCenterFilter::Running => {
                        if !item.is_running {
                            return false;
                        }
                    }
                    AppCenterFilter::Device(server_key) => {
                        if &item.server_key != server_key {
                            return false;
                        }
                    }
                }
                if let Some(cat) = normalized_category.as_deref() {
                    if !item.category.eq_ignore_ascii_case(cat) {
                        return false;
                    }
                }
                if !query.is_empty() {
                    let hit = item.name.to_lowercase().contains(&query)
                        || item.app_id.to_lowercase().contains(&query)
                        || item.server_name.to_lowercase().contains(&query)
                        || item.category.to_lowercase().contains(&query);
                    if !hit {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect();

        if matches!(filter, AppCenterFilter::Recent) {
            matched.sort_by(|a, b| {
                b.last_used_at
                    .unwrap_or(0)
                    .cmp(&a.last_used_at.unwrap_or(0))
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                    .then_with(|| a.server_name.to_lowercase().cmp(&b.server_name.to_lowercase()))
            });
            return matched;
        }

        let order_index: HashMap<&str, usize> = self
            .custom_order
            .iter()
            .enumerate()
            .map(|(i, k)| (k.as_str(), i))
            .collect();

        matched.sort_by(|a, b| {
            match (
                order_index.get(a.app_key.as_str()),
                order_index.get(b.app_key.as_str()),
            ) {
                (Some(la), Some(lb)) => la.cmp(lb),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => b
                    .is_favorite
                    .cmp(&a.is_favorite)
                    .then_with(|| b.is_running.cmp(&a.is_running))
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                    .then_with(|| a.server_name.to_lowercase().cmp(&b.server_name.to_lowercase())),
            }
        });
        matched
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_app(id: &str, name: &str, is_running: bool) -> LaunchableApp {
        LaunchableApp {
            bundle_id: id.to_string(),
            name: name.to_string(),
            is_running,
            is_in_dock: false,
            modified_at: None,
        }
    }

    fn sample_servers() -> Vec<ServerAppSnapshot> {
        vec![
            ServerAppSnapshot {
                server_id_local: 1,
                server_host: "10.144.144.2".into(),
                server_port: 47800,
                server_name: "Studio Mac".into(),
                server_platform: Some(ServerPlatform::MacOs),
                device_online: true,
                latency_ms: Some(8.4),
                apps: vec![
                    sample_app("com.adobe.Photoshop", "Adobe Photoshop", true),
                    sample_app("com.microsoft.VSCode", "Visual Studio Code", false),
                ],
            },
            ServerAppSnapshot {
                server_id_local: 2,
                server_host: "10.144.144.3".into(),
                server_port: 47800,
                server_name: "Workstation LTSC".into(),
                server_platform: Some(ServerPlatform::Windows),
                device_online: true,
                latency_ms: Some(14.2),
                apps: vec![
                    sample_app("win.excel.12345678", "Microsoft Excel", false),
                    sample_app("win.notepad.abcdef01", "Notepad", true),
                ],
            },
        ]
    }

    #[test]
    fn favorites_recents_custom_order_and_persistence_round_trip() {
        let mut store = AppCenterStore::default();
        assert!(!store.is_favorite("10.144.144.2:47800", "com.adobe.Photoshop"));
        assert!(store.toggle_favorite("10.144.144.2:47800", "com.adobe.Photoshop"));
        assert!(store.is_favorite("10.144.144.2:47800", "com.adobe.Photoshop"));

        store.record_launch_at("10.144.144.3:47800", "win.excel.12345678", 1000);
        store.record_launch_at("10.144.144.2:47800", "com.adobe.Photoshop", 2000);
        store.move_item("10.144.144.3:47800/win.excel.12345678", 0);

        let dir = std::env::temp_dir().join(format!("easyapp-center-test-{}", uuid::Uuid::new_v4()));
        let path = dir.join("app_center.json");
        store.save(&path).unwrap();

        let loaded = AppCenterStore::load(&path);
        assert_eq!(loaded, store);
        assert_eq!(
            loaded.last_used_at("10.144.144.2:47800/com.adobe.Photoshop"),
            Some(2000)
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn aggregation_filtering_search_and_forget_server() {
        let mut store = AppCenterStore::default();
        store.set_favorite("10.144.144.3:47800", "win.excel.12345678", true);
        store.record_launch_at("10.144.144.2:47800", "com.microsoft.VSCode", 500);
        store.record_launch_at("10.144.144.3:47800", "win.notepad.abcdef01", 900);

        let entries = store.build_entries(&sample_servers());
        assert_eq!(entries.len(), 4);

        let all = store.query(&entries, &AppCenterFilter::All, None, "");
        assert_eq!(all[0].app_id, "win.excel.12345678"); // favorite first

        let favs = store.query(&entries, &AppCenterFilter::Favorites, None, "");
        assert_eq!(favs.len(), 1);
        assert_eq!(favs[0].name, "Microsoft Excel");

        let recent = store.query(&entries, &AppCenterFilter::Recent, None, "");
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].app_id, "win.notepad.abcdef01");
        assert_eq!(recent[1].app_id, "com.microsoft.VSCode");

        let running = store.query(&entries, &AppCenterFilter::Running, None, "");
        assert_eq!(running.len(), 2);

        let by_device = store.query(
            &entries,
            &AppCenterFilter::Device("10.144.144.2:47800".into()),
            Some("design"),
            "photo",
        );
        assert_eq!(by_device.len(), 1);
        assert_eq!(by_device[0].app_id, "com.adobe.Photoshop");

        let by_server_name = store.query(&entries, &AppCenterFilter::All, None, "ltsc");
        assert_eq!(by_server_name.len(), 2);

        assert!(store.forget_server("10.144.144.3:47800"));
        assert!(!store.is_favorite("10.144.144.3:47800", "win.excel.12345678"));
        assert_eq!(store.recent_launches.len(), 1);
    }
}
