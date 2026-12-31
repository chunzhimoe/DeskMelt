//! Trusted device registry and per-device RBAC permissions (`DMTransport/DevicePermissions.swift` on Apple).
//!
//! Enforced server-side for every authenticated cryptographic `device_id`.

use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::device_identity::format_fingerprint;

/// How a trusted client device is permitted to inject input on this server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceInputMode {
    /// No input injection allowed (even if `allow_control` is toggled on).
    ReadOnly,
    /// Non-intrusive background input mode where supported.
    Background,
    /// Full compatible input injection.
    #[default]
    Compatible,
}

impl DeviceInputMode {
    pub const ALL: [Self; 3] = [Self::Compatible, Self::Background, Self::ReadOnly];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::Background => "background",
            Self::Compatible => "compatible",
        }
    }
}

/// Server-side action gated by `DevicePermissions`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeviceAction {
    View,
    Launch,
    Control,
    FileTransfer,
    Clipboard,
    Audio,
}

/// Per-device permission policy enforced by the server on every request.
// parity: P-device-permissions
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DevicePermissions {
    pub allow_view: bool,
    pub allow_launch: bool,
    pub allow_control: bool,
    pub allow_file_transfer: bool,
    pub allow_clipboard: bool,
    pub allow_audio: bool,
    pub input_mode: DeviceInputMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_app_ids: Option<Vec<String>>,
}

impl Default for DevicePermissions {
    fn default() -> Self {
        Self::full_access()
    }
}

impl DevicePermissions {
    /// Full access granted by default when a device pairs with a valid pairing code.
    pub fn full_access() -> Self {
        Self {
            allow_view: true,
            allow_launch: true,
            allow_control: true,
            allow_file_transfer: true,
            allow_clipboard: true,
            allow_audio: true,
            input_mode: DeviceInputMode::Compatible,
            allowed_app_ids: None,
        }
    }

    /// Strict read-only preset: can view streams and audio only; no launch, input, files, or clipboard.
    pub fn view_only() -> Self {
        Self {
            allow_view: true,
            allow_launch: false,
            allow_control: false,
            allow_file_transfer: false,
            allow_clipboard: false,
            allow_audio: true,
            input_mode: DeviceInputMode::ReadOnly,
            allowed_app_ids: None,
        }
    }

    /// Evaluates whether this device is permitted to perform `action`.
    ///
    /// `DeviceAction::Control` requires BOTH `allow_control == true` AND `input_mode != DeviceInputMode::ReadOnly`.
    pub fn permits_action(&self, action: DeviceAction) -> bool {
        match action {
            DeviceAction::View => self.allow_view,
            DeviceAction::Launch => self.allow_launch,
            DeviceAction::Control => self.allow_control && self.input_mode != DeviceInputMode::ReadOnly,
            DeviceAction::FileTransfer => self.allow_file_transfer,
            DeviceAction::Clipboard => self.allow_clipboard,
            DeviceAction::Audio => self.allow_audio,
        }
    }

    /// Checks whether `app_id` is allowed by `allowed_app_ids` (`None` means unrestricted).
    pub fn permits_app(&self, app_id: &str) -> bool {
        match &self.allowed_app_ids {
            None => true,
            Some(list) => list.iter().any(|allowed| allowed.eq_ignore_ascii_case(app_id)),
        }
    }
}

/// Persistent record of one paired/trusted (or revoked) client device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustedDeviceRecord {
    pub device_id: String,
    pub public_key_hex: String,
    #[serde(default)]
    pub fingerprint: String,
    pub device_name: String,
    pub paired_at: u64,
    pub last_seen: u64,
    #[serde(default)]
    pub revoked: bool,
    #[serde(default)]
    pub permissions: DevicePermissions,
}

/// Persistent JSON registry of trusted devices on the server (`trusted_devices.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrustedDeviceStore {
    devices: Vec<TrustedDeviceRecord>,
}

impl TrustedDeviceStore {
    pub fn devices(&self) -> &[TrustedDeviceRecord] {
        &self.devices
    }

    pub fn from_json(text: &str) -> Self {
        let mut devices: Vec<TrustedDeviceRecord> = serde_json::from_str(text).unwrap_or_default();
        for device in &mut devices {
            if device.fingerprint.is_empty() {
                device.fingerprint = format_fingerprint(&device.device_id);
            }
        }
        Self { devices }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(&self.devices).expect("trusted devices are plain data")
    }

    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path).map(|text| Self::from_json(&text)).unwrap_or_default()
    }

    /// Atomically persists the store via a sibling `.tmp` file and rename.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let temp = path.with_extension("json.tmp");
        fs::write(&temp, self.to_json())?;
        fs::rename(temp, path)
    }

    pub fn get(&self, device_id: &str) -> Option<&TrustedDeviceRecord> {
        self.devices.iter().find(|record| record.device_id.eq_ignore_ascii_case(device_id))
    }

    /// True if `device_id` is present in the store AND has not been revoked.
    pub fn is_trusted(&self, device_id: &str) -> bool {
        self.get(device_id).is_some_and(|record| !record.revoked)
    }

    /// True if `device_id` has been explicitly revoked.
    pub fn is_revoked(&self, device_id: &str) -> bool {
        self.get(device_id).is_some_and(|record| record.revoked)
    }

    /// Registers or re-trusts a device after successful pairing.
    pub fn trust_device(
        &mut self,
        device_id: String,
        public_key_hex: String,
        device_name: String,
        now: u64,
        permissions: DevicePermissions,
    ) -> TrustedDeviceRecord {
        let fingerprint = format_fingerprint(&device_id);
        if let Some(existing) = self.devices.iter_mut().find(|r| r.device_id.eq_ignore_ascii_case(&device_id)) {
            existing.public_key_hex = public_key_hex;
            existing.fingerprint = fingerprint;
            existing.device_name = device_name;
            existing.last_seen = now;
            existing.revoked = false;
            existing.permissions = permissions;
            return existing.clone();
        }
        let record = TrustedDeviceRecord {
            device_id,
            public_key_hex,
            fingerprint,
            device_name,
            paired_at: now,
            last_seen: now,
            revoked: false,
            permissions,
        };
        self.devices.push(record.clone());
        record
    }

    /// Updates `last_seen` (and `device_name` when non-empty) on reconnect.
    pub fn touch_last_seen(&mut self, device_id: &str, now: u64, device_name: Option<&str>) -> bool {
        let Some(existing) = self.devices.iter_mut().find(|r| r.device_id.eq_ignore_ascii_case(device_id)) else {
            return false;
        };
        existing.last_seen = now;
        if let Some(name) = device_name.map(str::trim).filter(|s| !s.is_empty()) {
            existing.device_name = name.to_string();
        }
        true
    }

    /// Updates per-device permissions for an existing record.
    pub fn update_permissions(&mut self, device_id: &str, permissions: DevicePermissions) -> bool {
        let Some(existing) = self.devices.iter_mut().find(|r| r.device_id.eq_ignore_ascii_case(device_id)) else {
            return false;
        };
        existing.permissions = permissions;
        true
    }

    /// Marks `device_id` as revoked (retains audit record so reconnects are immediately refused).
    pub fn revoke(&mut self, device_id: &str) -> bool {
        let Some(existing) = self.devices.iter_mut().find(|r| r.device_id.eq_ignore_ascii_case(device_id)) else {
            return false;
        };
        existing.revoked = true;
        true
    }

    /// Permanently removes `device_id` from the store.
    pub fn remove(&mut self, device_id: &str) -> bool {
        let before = self.devices.len();
        self.devices.retain(|r| !r.device_id.eq_ignore_ascii_case(device_id));
        self.devices.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permits_action_enforces_read_only_input_mode_override() {
        let mut perms = DevicePermissions::full_access();
        assert!(perms.permits_action(DeviceAction::View));
        assert!(perms.permits_action(DeviceAction::Launch));
        assert!(perms.permits_action(DeviceAction::Control));
        assert!(perms.permits_action(DeviceAction::FileTransfer));
        assert!(perms.permits_action(DeviceAction::Clipboard));
        assert!(perms.permits_action(DeviceAction::Audio));

        // Even with allow_control = true, ReadOnly input mode MUST deny Control.
        perms.input_mode = DeviceInputMode::ReadOnly;
        assert!(!perms.permits_action(DeviceAction::Control));

        perms.input_mode = DeviceInputMode::Background;
        assert!(perms.permits_action(DeviceAction::Control));

        perms.allow_control = false;
        assert!(!perms.permits_action(DeviceAction::Control));

        let ro = DevicePermissions::view_only();
        assert!(ro.permits_action(DeviceAction::View));
        assert!(ro.permits_action(DeviceAction::Audio));
        assert!(!ro.permits_action(DeviceAction::Launch));
        assert!(!ro.permits_action(DeviceAction::Control));
        assert!(!ro.permits_action(DeviceAction::FileTransfer));
        assert!(!ro.permits_action(DeviceAction::Clipboard));
    }

    #[test]
    fn trusted_device_store_trusts_updates_revokes_and_persists() {
        let mut store = TrustedDeviceStore::default();
        let dev_id = "0123456789abcdef0123456789abcdef".to_string();
        let pub_hex = "aa".repeat(32);
        let rec = store.trust_device(dev_id.clone(), pub_hex.clone(), "MacBook".into(), 100, DevicePermissions::full_access());
        assert_eq!(rec.fingerprint, "0123-4567-89AB-CDEF");
        assert!(store.is_trusted(&dev_id));
        assert!(!store.is_revoked(&dev_id));

        assert!(store.update_permissions(&dev_id, DevicePermissions::view_only()));
        assert!(!store.get(&dev_id).unwrap().permissions.permits_action(DeviceAction::Control));

        assert!(store.revoke(&dev_id));
        assert!(!store.is_trusted(&dev_id));
        assert!(store.is_revoked(&dev_id));

        let dir = std::env::temp_dir().join(format!("dm-core-trusted-{}", std::process::id()));
        let path = dir.join("trusted_devices.json");
        store.save(&path).unwrap();
        let loaded = TrustedDeviceStore::load(&path);
        assert_eq!(loaded, store);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
