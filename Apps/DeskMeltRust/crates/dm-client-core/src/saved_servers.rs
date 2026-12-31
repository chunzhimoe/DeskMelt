//! `DMClient/SavedServerStore.swift`: the servers this client has connected to, most recent first. The list is a JSON
//! file; a pairing code is a secret and goes to the system's store (Credential Manager on Windows) through
//! `PairingCodeStore`, one item per `host:port`, so that this crate stays free of the system.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use dm_protocol::ServerPlatform;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A server this client has connected to; its pairing code is in the secret store.
// parity: P-saved-servers
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedServer {
    pub host: String,
    pub port: u16,
    /// The server's name from its last `helloAck`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_id: Option<Uuid>,
    /// Seconds since 1970.
    pub last_connected: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_platform: Option<ServerPlatform>,
    /// Optional user notes (e.g. "Home desktop via EasyTier").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// Optional network mode label (`"easytier"`, `"tailscale"`, `"lan"`, `"custom"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_mode: Option<String>,
    /// Pinned cryptographic server device ID (`derive_device_id`), verified on reconnect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_device_id: Option<String>,
    /// Pinned 64-char hex Ed25519 server public key (MITM protection on reconnect).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_public_key_hex: Option<String>,
}

impl SavedServer {
    /// `host:port`: the key of the pairing code and of the server's colour.
    pub fn id(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.host)
    }
}

/// Where pairing codes are kept. The account is `host:port`.
pub trait PairingCodeStore {
    fn read(&self, account: &str) -> Option<String>;
    fn write(&self, account: &str, code: &str);
    fn delete(&self, account: &str);
}

/// A store in memory, for tests and for a client that cannot reach the system's.
#[derive(Debug, Default)]
pub struct MemoryPairingCodes {
    codes: std::sync::Mutex<BTreeMap<String, String>>,
}

impl PairingCodeStore for MemoryPairingCodes {
    fn read(&self, account: &str) -> Option<String> {
        self.codes.lock().unwrap().get(account).cloned()
    }

    fn write(&self, account: &str, code: &str) {
        self.codes.lock().unwrap().insert(account.to_string(), code.to_string());
    }

    fn delete(&self, account: &str) {
        self.codes.lock().unwrap().remove(account);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedServerStore {
    servers: Vec<SavedServer>,
}

impl SavedServerStore {
    pub fn servers(&self) -> &[SavedServer] {
        &self.servers
    }

    /// Order a live snapshot by successful connections, preserving unknown servers' relative order at the end.
    pub fn sort_recent<T>(&self, values: &mut [T], address: impl Fn(&T) -> (&str, u16)) {
        values.sort_by_key(|value| {
            let (host, port) = address(value);
            self.servers.iter().position(|saved| saved.host == host && saved.port == port).unwrap_or(usize::MAX)
        });
    }

    /// From a JSON text; a file that is not a list of servers is an empty list.
    pub fn from_json(text: &str) -> Self {
        Self { servers: serde_json::from_str(text).unwrap_or_default() }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(&self.servers).expect("servers are plain data")
    }

    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path).map(|text| Self::from_json(&text)).unwrap_or_default()
    }

    /// Writes the file through a temporary one, so that a crash never leaves half a file.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, self.to_json())?;
        std::fs::rename(&temporary, path)
    }

    pub fn has_pairing_code(&self, secrets: &dyn PairingCodeStore, host: &str, port: u16) -> bool {
        self.pairing_code(secrets, host, port).is_some()
    }

    pub fn pairing_code(&self, secrets: &dyn PairingCodeStore, host: &str, port: u16) -> Option<String> {
        secrets.read(&format!("{host}:{port}"))
    }

    /// After a successful hello: keeps the pairing code and moves the server to the top, preserving any existing
    /// user notes or network mode metadata stored for this endpoint.
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        secrets: &dyn PairingCodeStore,
        host: &str,
        port: u16,
        pairing_code: &str,
        name: &str,
        server_id: Uuid,
        server_platform: Option<ServerPlatform>,
        now: u64,
    ) {
        let previous = self
            .servers
            .iter()
            .find(|server| server.host == host && server.port == port)
            .map(|server| {
                (
                    server.notes.clone(),
                    server.network_mode.clone(),
                    server.server_device_id.clone(),
                    server.server_public_key_hex.clone(),
                )
            });
        let (notes, network_mode, server_device_id, server_public_key_hex) =
            previous.unwrap_or((None, None, None, None));
        secrets.write(&format!("{host}:{port}"), pairing_code);
        self.servers.retain(|server| !(server.host == host && server.port == port));
        self.servers.insert(
            0,
            SavedServer {
                host: host.to_string(),
                port,
                name: Some(name.to_string()),
                server_id: Some(server_id),
                last_connected: now,
                server_platform,
                notes: notes.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
                network_mode: network_mode.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
                server_device_id,
                server_public_key_hex,
            },
        );
    }

    /// Records a server connection with explicit optional notes and network mode metadata, preserving any pinned
    /// server cryptographic identity.
    #[allow(clippy::too_many_arguments)]
    pub fn record_with_metadata(
        &mut self,
        secrets: &dyn PairingCodeStore,
        host: &str,
        port: u16,
        pairing_code: &str,
        name: &str,
        server_id: Uuid,
        server_platform: Option<ServerPlatform>,
        now: u64,
        notes: Option<String>,
        network_mode: Option<String>,
    ) {
        let pinned = self
            .servers
            .iter()
            .find(|server| server.host == host && server.port == port)
            .map(|server| (server.server_device_id.clone(), server.server_public_key_hex.clone()));
        let (server_device_id, server_public_key_hex) = pinned.unwrap_or((None, None));
        secrets.write(&format!("{host}:{port}"), pairing_code);
        self.servers.retain(|server| !(server.host == host && server.port == port));
        self.servers.insert(
            0,
            SavedServer {
                host: host.to_string(),
                port,
                name: Some(name.to_string()),
                server_id: Some(server_id),
                last_connected: now,
                server_platform,
                notes: notes.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
                network_mode: network_mode.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
                server_device_id,
                server_public_key_hex,
            },
        );
    }

    /// Returns the pinned 64-char hex Ed25519 public key for `host:port`, if one has been trusted.
    pub fn pinned_server_public_key_hex(&self, host: &str, port: u16) -> Option<String> {
        self.servers
            .iter()
            .find(|server| server.host == host && server.port == port)
            .and_then(|server| server.server_public_key_hex.clone())
    }

    /// Pins a verified server cryptographic identity (`device_id` + `public_key_hex`) for `host:port`.
    pub fn pin_server_identity(&mut self, host: &str, port: u16, device_id: &str, public_key_hex: &str) {
        if let Some(existing) = self.servers.iter_mut().find(|server| server.host == host && server.port == port) {
            existing.server_device_id = Some(device_id.to_string());
            existing.server_public_key_hex = Some(public_key_hex.to_string());
        } else {
            self.servers.insert(
                0,
                SavedServer {
                    host: host.to_string(),
                    port,
                    name: None,
                    server_id: None,
                    last_connected: 0,
                    server_platform: None,
                    notes: None,
                    network_mode: None,
                    server_device_id: Some(device_id.to_string()),
                    server_public_key_hex: Some(public_key_hex.to_string()),
                },
            );
        }
    }

    /// Updates optional display name, notes, and network mode metadata for an existing or newly added server entry.
    pub fn set_metadata(
        &mut self,
        host: &str,
        port: u16,
        name: Option<String>,
        notes: Option<String>,
        network_mode: Option<String>,
    ) {
        let name = name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let notes = notes.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let network_mode = network_mode.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if let Some(existing) = self.servers.iter_mut().find(|server| server.host == host && server.port == port) {
            if name.is_some() {
                existing.name = name;
            }
            if notes.is_some() {
                existing.notes = notes;
            }
            if network_mode.is_some() {
                existing.network_mode = network_mode;
            }
        } else {
            self.servers.insert(
                0,
                SavedServer {
                    host: host.to_string(),
                    port,
                    name,
                    server_id: None,
                    last_connected: 0,
                    server_platform: None,
                    notes,
                    network_mode,
                    server_device_id: None,
                    server_public_key_hex: None,
                },
            );
        }
    }

    /// Removes the server and its pairing code.
    pub fn forget(&mut self, secrets: &dyn PairingCodeStore, id: &str) {
        secrets.delete(id);
        self.servers.retain(|server| server.id() != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(number: u128) -> Uuid {
        Uuid::from_u128(number)
    }

    #[test]
    fn a_connected_server_goes_to_the_top_and_keeps_its_code() {
        let secrets = MemoryPairingCodes::default();
        let mut store = SavedServerStore::default();
        store.record(&secrets, "win-pc", 47800, "AAAA", "GPD", id(1), Some(ServerPlatform::Windows), 100);
        store.record(&secrets, "mac-a", 47800, "BBBB", "Mac", id(2), Some(ServerPlatform::MacOs), 200);
        assert_eq!(store.servers().iter().map(SavedServer::id).collect::<Vec<_>>(), ["mac-a:47800", "win-pc:47800"]);
        // Connecting again moves it to the top, with the new name and time, and does not repeat it.
        store.record(&secrets, "win-pc", 47800, "CCCC", "GPD 2", id(1), Some(ServerPlatform::Windows), 300);
        assert_eq!(store.servers().len(), 2);
        assert_eq!(store.servers()[0].display_name(), "GPD 2");
        assert_eq!(store.servers()[0].last_connected, 300);
        assert_eq!(store.pairing_code(&secrets, "win-pc", 47800).as_deref(), Some("CCCC"));
        assert!(store.has_pairing_code(&secrets, "mac-a", 47800));
        assert!(!store.has_pairing_code(&secrets, "other", 47800));
    }

    #[test]
    fn live_snapshots_follow_reconnections_with_tied_times_and_keep_unknown_servers_stable() {
        let secrets = MemoryPairingCodes::default();
        let mut store = SavedServerStore::default();
        let mut views = [(1, "host", 47800), (2, "unsaved-a", 47800), (3, "host", 47801), (4, "unsaved-b", 47800)];
        store.record(&secrets, "host", 47800, "A", "one", id(1), None, 10);
        store.record(&secrets, "host", 47801, "B", "two", id(2), None, 10);
        store.sort_recent(&mut views, |view| (view.1, view.2));
        assert_eq!(views.map(|view| view.0), [3, 1, 2, 4]);
        store.record(&secrets, "host", 47800, "A", "renamed", id(1), None, 10);
        store.sort_recent(&mut views, |view| (view.1, view.2));
        assert_eq!(views.map(|view| view.0), [1, 3, 2, 4]);
        store.sort_recent(&mut views, |view| (view.1, view.2));
        assert_eq!(views.map(|view| view.0), [1, 3, 2, 4]);
    }

    #[test]
    fn the_same_host_on_another_port_is_another_server() {
        let secrets = MemoryPairingCodes::default();
        let mut store = SavedServerStore::default();
        store.record(&secrets, "host", 47800, "A", "one", id(1), None, 1);
        store.record(&secrets, "host", 47801, "B", "two", id(2), None, 2);
        assert_eq!(store.servers().len(), 2);
        assert_eq!(store.pairing_code(&secrets, "host", 47800).as_deref(), Some("A"));
    }

    #[test]
    fn forgetting_removes_the_server_and_its_code() {
        let secrets = MemoryPairingCodes::default();
        let mut store = SavedServerStore::default();
        store.record(&secrets, "win-pc", 47800, "AAAA", "GPD", id(1), None, 1);
        store.record(&secrets, "mac-b", 47800, "BBBB", "Mini", id(2), None, 2);
        store.forget(&secrets, "win-pc:47800");
        assert_eq!(store.servers().len(), 1);
        assert!(!store.has_pairing_code(&secrets, "win-pc", 47800));
        assert!(store.has_pairing_code(&secrets, "mac-b", 47800));
    }

    #[test]
    fn a_server_without_a_name_is_shown_by_its_host() {
        let server = SavedServer {
            host: "win-pc".into(),
            port: 47800,
            name: None,
            server_id: None,
            last_connected: 0,
            server_platform: None,
            notes: None,
            network_mode: None,
            server_device_id: None,
            server_public_key_hex: None,
        };
        assert_eq!(server.display_name(), "win-pc");
    }

    #[test]
    fn server_identity_pinning_is_optional_and_preserved_across_reconnects() {
        let secrets = MemoryPairingCodes::default();
        let mut store = SavedServerStore::default();
        let pub_hex = "ab".repeat(32);
        let dev_id = "0123456789abcdef0123456789abcdef";
        store.pin_server_identity("10.126.126.2", 47800, dev_id, &pub_hex);
        assert_eq!(store.pinned_server_public_key_hex("10.126.126.2", 47800).as_deref(), Some(pub_hex.as_str()));

        store.record(&secrets, "10.126.126.2", 47800, "AAAA", "Box", id(3), Some(ServerPlatform::Windows), 999);
        assert_eq!(store.servers()[0].server_device_id.as_deref(), Some(dev_id));
        assert_eq!(store.servers()[0].server_public_key_hex.as_deref(), Some(pub_hex.as_str()));
        let json = store.to_json();
        assert!(json.contains("\"serverDeviceId\""));
        assert!(json.contains("\"serverPublicKeyHex\""));
        assert_eq!(SavedServerStore::from_json(&json), store);
    }

    #[test]
    fn metadata_fields_are_optional_backward_compatible_and_preserved_on_reconnect() {
        let legacy = r#"[{"host":"100.64.0.2","port":47800,"name":"Legacy","lastConnected":42}]"#;
        let parsed = SavedServerStore::from_json(legacy);
        assert_eq!(parsed.servers().len(), 1);
        assert_eq!(parsed.servers()[0].notes, None);
        assert_eq!(parsed.servers()[0].network_mode, None);
        assert!(!parsed.to_json().contains("notes"));
        assert!(!parsed.to_json().contains("networkMode"));

        let secrets = MemoryPairingCodes::default();
        let mut store = SavedServerStore::default();
        store.set_metadata("10.126.126.2", 47800, Some("Work PC".into()), Some("EasyTier mesh".into()), Some("easytier".into()));
        assert_eq!(store.servers()[0].display_name(), "Work PC");
        assert_eq!(store.servers()[0].notes.as_deref(), Some("EasyTier mesh"));
        assert_eq!(store.servers()[0].network_mode.as_deref(), Some("easytier"));

        // Reconnecting preserves notes and network_mode while updating server_id and last_connected.
        store.record(&secrets, "10.126.126.2", 47800, "AAAA", "Work PC", id(9), Some(ServerPlatform::Windows), 500);
        assert_eq!(store.servers()[0].notes.as_deref(), Some("EasyTier mesh"));
        assert_eq!(store.servers()[0].network_mode.as_deref(), Some("easytier"));
        let json = store.to_json();
        assert!(json.contains("\"networkMode\": \"easytier\""));
        assert!(json.contains("\"notes\": \"EasyTier mesh\""));
        assert_eq!(SavedServerStore::from_json(&json), store);
    }

    #[test]
    fn round_trips_through_json_and_a_file() {
        let secrets = MemoryPairingCodes::default();
        let mut store = SavedServerStore::default();
        store.record(&secrets, "win-pc", 47800, "AAAA", "GPD", id(7), Some(ServerPlatform::Windows), 123);
        assert_eq!(SavedServerStore::from_json(&store.to_json()), store);
        assert!(!store.to_json().contains("AAAA"), "the pairing code is never in the file");

        let folder = std::env::temp_dir().join(format!("dm-client-core-servers-{}", std::process::id()));
        let path = folder.join("servers.json");
        assert!(SavedServerStore::load(&path).servers().is_empty());
        store.save(&path).unwrap();
        assert_eq!(SavedServerStore::load(&path), store);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_broken_file_is_an_empty_list() {
        assert!(SavedServerStore::from_json("{ nonsense").servers().is_empty());
        assert!(SavedServerStore::from_json("{}").servers().is_empty());
    }
}
