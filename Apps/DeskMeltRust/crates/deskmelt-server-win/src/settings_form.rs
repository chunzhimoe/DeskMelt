//! Settings-window input and transactional persistence, independent of Windows for regression tests.

use std::io;
use std::path::Path;

use dm_core::network_policy::{Cidr, NetworkAccessMode};

use crate::config::{CommandKey, Settings, parse_bind_address};
use crate::encoding::CodecChoice;

#[derive(Clone, Debug)]
pub struct SettingsForm {
    pub name: String,
    pub port: String,
    pub allows_other_users: bool,
    pub allows_file_transfer: bool,
    pub forwards_notifications: bool,
    pub keeps_screen_unlocked: bool,
    /// Where files no app takes are saved; empty is the Downloads folder.
    pub save_folder: String,
    pub frame_rate: i64,
    pub codec: CodecChoice,
    pub command_key: CommandKey,
    pub network_access_mode: NetworkAccessMode,
    /// Comma- or whitespace-separated CIDR list.
    pub allowed_cidrs: String,
    pub allow_tailscale_alongside: bool,
    /// Optional explicit IPv4/IPv6 bind address; empty means dual-stack wildcard.
    pub bind_address: String,
    pub easytier_rpc_portal: String,
    pub easytier_cli_path: String,
    pub require_encryption: bool,
    pub allow_legacy_plaintext_on_tailscale: bool,
    pub yield_to_local_input: bool,
    pub clipboard_sharing_enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvalidField {
    Port,
    FrameRate,
    Name,
    BindAddress,
    AllowedCidrs,
}

impl From<&Settings> for SettingsForm {
    fn from(settings: &Settings) -> Self {
        Self {
            name: settings.server_name.clone(),
            port: settings.effective_port().to_string(),
            allows_other_users: settings.allows_other_tailscale_users,
            allows_file_transfer: settings.allows_file_transfer,
            forwards_notifications: settings.forwards_notifications,
            keeps_screen_unlocked: settings.keeps_screen_unlocked,
            save_folder: settings.file_save_folder.clone(),
            frame_rate: settings.max_frame_rate,
            codec: settings.codec,
            command_key: settings.command_key,
            network_access_mode: settings.network_access_mode,
            allowed_cidrs: settings.allowed_cidrs.join(", "),
            allow_tailscale_alongside: settings.allow_tailscale_alongside,
            bind_address: settings.bind_address.clone().unwrap_or_default(),
            easytier_rpc_portal: settings.easytier_rpc_portal.clone().unwrap_or_default(),
            easytier_cli_path: settings.easytier_cli_path.clone().unwrap_or_default(),
            require_encryption: settings.require_encryption,
            allow_legacy_plaintext_on_tailscale: settings.allow_legacy_plaintext_on_tailscale,
            yield_to_local_input: settings.yield_to_local_input,
            clipboard_sharing_enabled: settings.clipboard_sharing_enabled,
        }
    }
}

/// Parses a comma-, semicolon-, or whitespace-separated list of CIDR entries into canonical strings.
pub fn parse_cidr_list(raw: &str) -> Result<Vec<String>, InvalidField> {
    let mut result = Vec::new();
    for token in raw.split(|c: char| c == ',' || c == ';' || c.is_whitespace()) {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed = Cidr::parse(trimmed).map_err(|_| InvalidField::AllowedCidrs)?;
        let canonical = parsed.to_string();
        if !result.contains(&canonical) {
            result.push(canonical);
        }
    }
    Ok(result)
}

impl SettingsForm {
    /// Applies only editable fields, preserving server identity and encoding settings not offered by the UI.
    pub fn validated(&self, current: &Settings) -> Result<Settings, InvalidField> {
        let port = self.port.trim().parse::<u16>().ok().filter(|port| *port != 0).ok_or(InvalidField::Port)?;
        if ![30, 60].contains(&self.frame_rate) {
            return Err(InvalidField::FrameRate);
        }
        if self.name.contains('\0') {
            return Err(InvalidField::Name);
        }
        let bind_address = parse_bind_address(Some(&self.bind_address))
            .map_err(|_| InvalidField::BindAddress)?
            .map(|ip| ip.to_string());
        let allowed_cidrs = parse_cidr_list(&self.allowed_cidrs)?;
        let opt_trimmed = |s: &str| {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_string())
        };

        let mut result = current.clone();
        result.server_name = self.name.trim().into();
        result.port = port;
        result.listen_port = port;
        result.allows_other_tailscale_users = self.allows_other_users;
        result.allows_file_transfer = self.allows_file_transfer;
        result.forwards_notifications = self.forwards_notifications;
        result.keeps_screen_unlocked = self.keeps_screen_unlocked;
        result.file_save_folder = self.save_folder.trim().into();
        result.max_frame_rate = self.frame_rate;
        result.codec = self.codec;
        result.command_key = self.command_key;
        result.network_access_mode = self.network_access_mode;
        result.allowed_cidrs = allowed_cidrs;
        result.allow_tailscale_alongside = self.allow_tailscale_alongside;
        result.bind_address = bind_address;
        result.easytier_rpc_portal = opt_trimmed(&self.easytier_rpc_portal);
        result.easytier_cli_path = opt_trimmed(&self.easytier_cli_path);
        result.require_encryption = self.require_encryption;
        result.allow_legacy_plaintext_on_tailscale = self.allow_legacy_plaintext_on_tailscale;
        result.yield_to_local_input = self.yield_to_local_input;
        result.clipboard_sharing_enabled = self.clipboard_sharing_enabled;
        Ok(result)
    }
}

/// Publish the new snapshot only after it is safely on disk. A failed write leaves all running settings intact.
pub fn save_settings(current: &mut Settings, updated: Settings, path: &Path) -> io::Result<()> {
    if *current != updated {
        updated.save(path)?;
        *current = updated;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn rejects_invalid_ports_and_preserves_identity() {
        let original = Settings::default();
        let mut form = SettingsForm::from(&original);
        for port in ["", "0", "65536", "-1", "abc", "47,800"] {
            form.port = port.into();
            assert_eq!(form.validated(&original), Err(InvalidField::Port));
        }
        form.port = " 47801 ".into();
        form.name = " 作業用 PC ".into();
        form.command_key = CommandKey::LeftControlRightWindows;
        form.frame_rate = 30;
        form.allows_other_users = true;
        form.allows_file_transfer = false;
        form.forwards_notifications = false;
        form.keeps_screen_unlocked = true;
        let updated = form.validated(&original).unwrap();
        assert_eq!(updated.server_id, original.server_id);
        assert_eq!(updated.codec, original.codec);
        assert_eq!(updated.server_name, "作業用 PC");
        assert_eq!(updated.port, 47801);
        assert_eq!(updated.listen_port, 47801);
        assert_eq!(updated.command_key, CommandKey::LeftControlRightWindows);
        assert_eq!(updated.max_frame_rate, 30);
        assert!(updated.allows_other_tailscale_users);
        assert!(!updated.allows_file_transfer);
        assert!(!updated.forwards_notifications);
        assert!(updated.keeps_screen_unlocked);
        assert!(!original.keeps_screen_unlocked, "off unless chosen");
        // The save folder is part of the form and comes back as it was entered, trimmed.
        assert_eq!(updated.file_save_folder, original.file_save_folder);
        form.save_folder = "  D:\\Received  ".into();
        assert_eq!(form.validated(&original).unwrap().file_save_folder, "D:\\Received");
        form.frame_rate = 0;
        assert_eq!(form.validated(&original), Err(InvalidField::FrameRate));
    }

    #[test]
    fn validates_network_mode_bind_address_and_cidrs() {
        let original = Settings::default();
        let mut form = SettingsForm::from(&original);
        form.network_access_mode = NetworkAccessMode::Custom;
        form.bind_address = "10.144.144.2".into();
        form.allowed_cidrs = "10.144.144.5/24, 192.168.10.2".into();
        form.allow_tailscale_alongside = true;
        form.easytier_rpc_portal = " 127.0.0.1:15999 ".into();

        let updated = form.validated(&original).unwrap();
        assert_eq!(updated.network_access_mode, NetworkAccessMode::Custom);
        assert_eq!(updated.bind_address.as_deref(), Some("10.144.144.2"));
        assert_eq!(updated.allowed_cidrs, vec!["10.144.144.0/24", "192.168.10.2/32"]);
        assert!(updated.allow_tailscale_alongside);
        assert_eq!(updated.easytier_rpc_portal.as_deref(), Some("127.0.0.1:15999"));

        form.bind_address = "not-an-ip".into();
        assert_eq!(form.validated(&original), Err(InvalidField::BindAddress));
        form.bind_address.clear();

        form.allowed_cidrs = "10.0.0.1/33".into();
        assert_eq!(form.validated(&original), Err(InvalidField::AllowedCidrs));
    }

    #[test]
    fn saves_changes_and_rolls_back_on_failure() {
        let folder = std::env::temp_dir().join(format!("deskmelt-form-{}", Uuid::new_v4()));
        let path = folder.join("settings.json");
        let mut current = Settings::default();
        let mut form = SettingsForm::from(&current);
        form.name = "Office".into();
        form.codec = CodecChoice::Hevc;
        let updated = form.validated(&current).unwrap();
        save_settings(&mut current, updated.clone(), &path).unwrap();
        assert_eq!(Settings::load_or_create(&path).unwrap(), updated);
        form.name = "Unsaved".into();
        form.codec = CodecChoice::H264;
        let failed = form.validated(&current).unwrap();
        // A regular file cannot be used as the settings directory (even when the test runs as administrator).
        assert!(save_settings(&mut current, failed, &path.join("settings.json")).is_err());
        assert_eq!(current, updated);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
