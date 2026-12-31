//! The server's settings (`ServerSettings` / `ServerInstanceConfig` on the Mac): one JSON file per instance in
//! `%APPDATA%\DeskMelt\<instance>\settings.json`. The pairing code is not in it (Credential Manager, `win::credential`).

use std::fs;
use std::io;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use crate::encoding::{Capabilities, CodecChoice};
use dm_core::app_sharing_policy::AppSharingPolicy;
use dm_core::keymap::CommandKeyMapping;
use dm_core::network_policy::{Cidr, NetworkAccessMode, NetworkPolicy};
use dm_core::transfer_policy::FileConflictPolicy;
use dm_protocol::{DEFAULT_SERVER_PORT, EncodingProfile, Scale};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// `--instance NAME`, `--port N`, `--bind ADDR` and `-DMNoWelcome`, so that a second server can run beside the first for testing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InstanceArguments {
    pub instance: Option<String>,
    pub port: Option<u16>,
    pub bind: Option<IpAddr>,
    pub suppress_welcome: bool,
}

impl InstanceArguments {
    pub fn parse(arguments: &[String]) -> Self {
        let value = |name: &str| {
            let index = arguments.iter().position(|argument| argument == name)?;
            arguments.get(index + 1).cloned()
        };
        Self {
            instance: value("--instance").filter(|name| !name.is_empty()),
            port: value("--port").and_then(|port| port.parse().ok()),
            bind: value("--bind").and_then(|addr| addr.trim().parse().ok()),
            suppress_welcome: arguments.iter().any(|argument| argument == "-DMNoWelcome"),
        }
    }

    /// The folder of this instance's files inside `%APPDATA%\DeskMelt`.
    pub fn folder_name(&self) -> &str {
        self.instance.as_deref().unwrap_or("default")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CommandKey {
    #[default]
    Control,
    Windows,
    /// The left ⌘ is Ctrl, the right ⌘ the Windows key.
    LeftControlRightWindows,
}

impl CommandKey {
    /// In the order of the settings window's list.
    pub const ALL: [Self; 3] = [Self::Control, Self::Windows, Self::LeftControlRightWindows];

    /// What ⌘ becomes for one client: with ⌘ as Ctrl, a client that wants its right ⌘ to be the Windows key gets
    /// `Split`; the other settings already decide both keys.
    pub fn mapping_for(self, client_wants_right_command_as_windows: bool) -> CommandKeyMapping {
        match self {
            Self::Control if client_wants_right_command_as_windows => CommandKeyMapping::Split,
            _ => self.into(),
        }
    }

    /// Position in the settings window's list.
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&key| key == self).expect("listed in ALL")
    }

    /// What the left and the right ⌘ become on this PC with this setting, as the settings window's picture names them: `"Ctrl"` or
    /// `"Windows"`.
    pub fn targets(self) -> (&'static str, &'static str) {
        match self {
            Self::Control => ("Ctrl", "Ctrl"),
            Self::Windows => ("Windows", "Windows"),
            Self::LeftControlRightWindows => ("Ctrl", "Windows"),
        }
    }

    /// The choice at a position of the list; Control for anything else (no selection).
    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }
}

impl From<CommandKey> for CommandKeyMapping {
    fn from(key: CommandKey) -> Self {
        match key {
            CommandKey::Control => Self::Control,
            CommandKey::Windows => Self::Windows,
            CommandKey::LeftControlRightWindows => Self::Split,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Identifies the server to clients across restarts and address changes.
    pub server_id: Uuid,
    /// Empty: the computer's name.
    pub server_name: String,
    pub port: u16,
    pub allows_other_tailscale_users: bool,
    pub codec: CodecChoice,
    pub max_frame_rate: i64,
    pub command_key: CommandKey,
    /// Files dropped on the server's windows are accepted, and files can be dragged out of them.
    pub allows_file_transfer: bool,
    /// Toasts that appear on this PC are sent to clients that ask for them (protocol 18).
    pub forwards_notifications: bool,
    /// Where received files are kept when no app takes them; empty: the Downloads folder.
    pub file_save_folder: String,
    /// The screen stays awake and unlocked also while no client is connected (the Mac server's "Keep Screen Unlocked").
    /// The Windows power worker honors OS idle-reset policy and never unlocks an already locked session.
    pub keeps_screen_unlocked: bool,
    /// Whether the user has completed the first-run setup guide (`hasCompletedSetup` on the Mac server).
    pub has_completed_setup: bool,
    /// Network access control mode (`easytier`, `tailscale`, `lan`, `custom`).
    pub network_access_mode: NetworkAccessMode,
    /// Extra CIDR ranges allowed by `network_access_mode` (e.g. `"10.144.144.0/24"`).
    pub allowed_cidrs: Vec<String>,
    /// Whether Tailscale ranges are also permitted when running in `EasyTier` mode.
    pub allow_tailscale_alongside: bool,
    /// Optional explicit IP address to bind the TCP listener to (`None` or empty = dual-stack wildcard).
    pub bind_address: Option<String>,
    /// Preferred listen port (additive alias kept in sync with `port`; defaults to 47800).
    pub listen_port: u16,
    /// Optional custom EasyTier RPC portal (e.g. `"127.0.0.1:15999"`).
    pub easytier_rpc_portal: Option<String>,
    /// Optional custom path to `easytier-cli.exe`.
    pub easytier_cli_path: Option<String>,
    /// Require the `EAPP\x01` mutually authenticated encrypted channel for all connections (default `true`).
    pub require_encryption: bool,
    /// Allow legacy plaintext connections only from Tailscale / loopback addresses when `require_encryption` is true.
    pub allow_legacy_plaintext_on_tailscale: bool,
    /// Server-side application sharing whitelist policy (defaults to `whitelist_only = true`, sharing nothing).
    pub app_sharing_policy: AppSharingPolicy,
    /// User-manually-added local `.exe` paths scanned alongside Start Menu, Desktop, and Registry apps.
    pub custom_shared_apps: Vec<String>,
    /// Optional explicit UI language override (`"zh-Hans"`, `"en"`, `"ja"`, or `None` for system UI language).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Pause remote Compatible-mode global input while the local physical user is actively typing or moving the mouse.
    pub yield_to_local_input: bool,
    /// Global master toggle for server clipboard sharing (enforced alongside per-device `DevicePermissions`).
    pub clipboard_sharing_enabled: bool,
    /// Destination conflict strategy for saved incoming files (`rename`, `overwrite`, `skip`).
    pub file_conflict_policy: FileConflictPolicy,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            server_id: Uuid::new_v4(),
            server_name: String::new(),
            port: DEFAULT_SERVER_PORT,
            allows_other_tailscale_users: false,
            codec: CodecChoice::Automatic,
            max_frame_rate: 60,
            command_key: CommandKey::Control,
            allows_file_transfer: true,
            forwards_notifications: true,
            file_save_folder: String::new(),
            keeps_screen_unlocked: false,
            has_completed_setup: false,
            network_access_mode: NetworkAccessMode::EasyTier,
            allowed_cidrs: Vec::new(),
            allow_tailscale_alongside: false,
            bind_address: None,
            listen_port: DEFAULT_SERVER_PORT,
            easytier_rpc_portal: None,
            easytier_cli_path: None,
            require_encryption: true,
            allow_legacy_plaintext_on_tailscale: false,
            app_sharing_policy: AppSharingPolicy::default(),
            custom_shared_apps: Vec::new(),
            language: None,
            yield_to_local_input: true,
            clipboard_sharing_enabled: true,
            file_conflict_policy: FileConflictPolicy::Rename,
        }
    }
}

/// Whether the setup guide opens automatically at launch (matches Mac `ServerController.opensSetupAtLaunch`):
/// until its "Done" is clicked, except for named test instances and `-DMNoWelcome`.
pub fn opens_setup_at_launch(settings: &Settings, arguments: &InstanceArguments) -> bool {
    !settings.has_completed_setup && arguments.instance.is_none() && !arguments.suppress_welcome
}

impl Settings {
    /// Reads the file; a missing or unreadable file gives the defaults (with a new server ID), which are saved.
    pub fn load_or_create(path: &Path) -> io::Result<Self> {
        if let Ok(data) = fs::read(path)
            && let Ok(settings) = serde_json::from_slice(&data)
        {
            return Ok(settings);
        }
        let settings = Self::default();
        settings.save(path)?;
        Ok(settings)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let data = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        // Written beside and renamed, so that a crash never leaves half a file.
        let temporary = path.with_extension("json.tmp");
        fs::write(&temporary, data)?;
        fs::rename(temporary, path)
    }

    pub fn display_name(&self, computer_name: &str) -> String {
        if self.server_name.trim().is_empty() { computer_name.to_string() } else { self.server_name.clone() }
    }

    /// Resolves the configured listen port, honoring `listen_port` when customized and preserving legacy `port`.
    pub fn effective_port(&self) -> u16 {
        if self.listen_port != DEFAULT_SERVER_PORT && self.listen_port != 0 {
            self.listen_port
        } else if self.port != 0 {
            self.port
        } else {
            DEFAULT_SERVER_PORT
        }
    }

    /// Parses `bind_address` when set and non-empty.
    pub fn parsed_bind_address(&self) -> Result<Option<IpAddr>, String> {
        parse_bind_address(self.bind_address.as_deref())
    }

    /// Builds the `NetworkPolicy` corresponding to these settings and any dynamically discovered EasyTier CIDRs.
    pub fn network_policy(&self, dynamic_easytier_cidrs: Vec<Cidr>) -> NetworkPolicy {
        NetworkPolicy::from_strings(
            self.network_access_mode,
            &self.allowed_cidrs,
            dynamic_easytier_cidrs,
            self.allow_tailscale_alongside,
        )
    }

    /// What `helloAck` offers. Low latency, at the monitor's own scale (S13: the Intel encoders keep up at 1440p60).
    pub fn encoding(&self, capabilities: &Capabilities) -> EncodingProfile {
        EncodingProfile {
            codec: self.codec.preferred(capabilities),
            low_latency: true,
            scale: Scale::Native,
            max_frame_rate: self.max_frame_rate,
        }
    }
}

pub fn settings_path(base: &Path, arguments: &InstanceArguments) -> PathBuf {
    base.join(arguments.folder_name()).join("settings.json")
}

/// Path to the per-instance `trusted_devices.json` registry beside `settings.json`.
pub fn trusted_devices_path(settings_path: &Path) -> PathBuf {
    settings_path.with_file_name("trusted_devices.json")
}

/// Parses an optional bind address string (`None` or blank means dual-stack wildcard).
pub fn parse_bind_address(raw: Option<&str>) -> Result<Option<IpAddr>, String> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    trimmed
        .trim_matches(['[', ']'])
        .parse::<IpAddr>()
        .map(Some)
        .map_err(|_| format!("invalid bind address: {trimmed}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(text: &str) -> Vec<String> {
        text.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn the_command_key_picture_names_what_each_command_key_becomes() {
        assert_eq!(CommandKey::Control.targets(), ("Ctrl", "Ctrl"));
        assert_eq!(CommandKey::Windows.targets(), ("Windows", "Windows"));
        assert_eq!(CommandKey::LeftControlRightWindows.targets(), ("Ctrl", "Windows"));
        // Every choice of the list has a picture: the list and the targets agree with the mapping the server applies.
        for key in CommandKey::ALL {
            let mapping: CommandKeyMapping = key.into();
            let (left, right) = key.targets();
            assert_eq!(left == "Windows", mapping == CommandKeyMapping::Windows, "{key:?}");
            assert_eq!(right == "Windows", matches!(mapping, CommandKeyMapping::Windows | CommandKeyMapping::Split), "{key:?}");
        }
    }

    #[test]
    fn parses_instance_and_port() {
        let parsed = InstanceArguments::parse(&arguments("--instance test --port 47801 --bind 10.126.126.1"));
        assert_eq!(
            parsed,
            InstanceArguments {
                instance: Some("test".into()),
                port: Some(47801),
                bind: Some("10.126.126.1".parse().unwrap()),
                suppress_welcome: false,
            }
        );
        assert_eq!(parsed.folder_name(), "test");
        assert_eq!(InstanceArguments::parse(&[]).folder_name(), "default");
        assert_eq!(InstanceArguments::parse(&arguments("--port nope --bind nope")).port, None);
        assert_eq!(InstanceArguments::parse(&arguments("--port nope --bind nope")).bind, None);
        assert!(InstanceArguments::parse(&arguments("-DMNoWelcome")).suppress_welcome);
    }

    #[test]
    fn network_settings_default_and_round_trip() {
        let defaults = Settings::default();
        assert_eq!(defaults.network_access_mode, NetworkAccessMode::EasyTier);
        assert_eq!(defaults.listen_port, DEFAULT_SERVER_PORT);
        assert_eq!(defaults.effective_port(), DEFAULT_SERVER_PORT);
        assert!(defaults.allowed_cidrs.is_empty());
        assert_eq!(defaults.bind_address, None);
        assert_eq!(defaults.easytier_rpc_portal, None);
        assert_eq!(defaults.easytier_cli_path, None);

        let json = r#"{
            "networkAccessMode": "custom",
            "allowedCidrs": ["10.144.144.0/24"],
            "bindAddress": "10.144.144.2",
            "listenPort": 48000,
            "easytierRpcPortal": "127.0.0.1:15999",
            "easytierCliPath": "C:\\easytier\\easytier-cli.exe",
            "allowsOtherTailscaleUsers": true
        }"#;
        let parsed: Settings = serde_json::from_str(json).unwrap();
        assert_eq!(parsed.network_access_mode, NetworkAccessMode::Custom);
        assert_eq!(parsed.allowed_cidrs, vec!["10.144.144.0/24"]);
        assert_eq!(parsed.parsed_bind_address().unwrap(), Some("10.144.144.2".parse().unwrap()));
        assert_eq!(parsed.effective_port(), 48000);
        assert_eq!(parsed.easytier_rpc_portal.as_deref(), Some("127.0.0.1:15999"));
        assert_eq!(parsed.easytier_cli_path.as_deref(), Some(r"C:\easytier\easytier-cli.exe"));
        assert!(parsed.allows_other_tailscale_users);
    }

    #[test]
    fn opens_setup_at_launch_matches_first_run_rules() {
        let mut settings = Settings::default();
        assert!(opens_setup_at_launch(&settings, &InstanceArguments::default()));
        assert!(!opens_setup_at_launch(&settings, &InstanceArguments { instance: Some("dev".into()), ..Default::default() }));
        assert!(!opens_setup_at_launch(&settings, &InstanceArguments { suppress_welcome: true, ..Default::default() }));
        settings.has_completed_setup = true;
        assert!(!opens_setup_at_launch(&settings, &InstanceArguments::default()));
    }

    #[test]
    fn command_keys_match_the_settings_list_and_the_file() {
        for (index, key) in CommandKey::ALL.into_iter().enumerate() {
            assert_eq!(key.index(), index);
            assert_eq!(CommandKey::from_index(index), key);
        }
        assert_eq!(CommandKey::from_index(3), CommandKey::Control);
        assert_eq!(CommandKey::from_index(usize::MAX), CommandKey::Control);
        assert_eq!(CommandKeyMapping::from(CommandKey::LeftControlRightWindows), CommandKeyMapping::Split);
        // A client's wish only changes ⌘ as Ctrl.
        assert_eq!(CommandKey::Control.mapping_for(false), CommandKeyMapping::Control);
        assert_eq!(CommandKey::Control.mapping_for(true), CommandKeyMapping::Split);
        assert_eq!(CommandKey::Windows.mapping_for(true), CommandKeyMapping::Windows);
        assert_eq!(CommandKey::LeftControlRightWindows.mapping_for(false), CommandKeyMapping::Split);
        let json = serde_json::to_string(&CommandKey::LeftControlRightWindows).unwrap();
        assert_eq!(json, r#""leftControlRightWindows""#);
        assert_eq!(serde_json::from_str::<CommandKey>(&json).unwrap(), CommandKey::LeftControlRightWindows);
    }

    #[test]
    fn settings_survive_a_round_trip_and_missing_fields() {
        let folder = std::env::temp_dir().join(format!("deskmelt-settings-{}", Uuid::new_v4()));
        let path = settings_path(&folder, &InstanceArguments::default());
        let created = Settings::load_or_create(&path).unwrap();
        assert_eq!(Settings::load_or_create(&path).unwrap(), created);
        // A file from an older version without some fields keeps its ID and takes defaults for the rest.
        fs::write(&path, format!(r#"{{"serverId":"{}","port":47900}}"#, created.server_id)).unwrap();
        let older = Settings::load_or_create(&path).unwrap();
        assert_eq!(older.server_id, created.server_id);
        assert_eq!(older.port, 47900);
        assert_eq!(older.codec, CodecChoice::Automatic);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn names_default_to_the_computer() {
        let mut settings = Settings::default();
        assert_eq!(settings.display_name("WINDOWS-PC"), "WINDOWS-PC");
        settings.server_name = "Office PC".into();
        assert_eq!(settings.display_name("WINDOWS-PC"), "Office PC");
    }

    #[test]
    fn saved_codec_choices_survive_and_missing_codec_is_automatic() {
        for (text, choice) in
            [("h264", CodecChoice::H264), ("hevc", CodecChoice::Hevc), ("automatic", CodecChoice::Automatic)]
        {
            let settings: Settings = serde_json::from_str(&format!(r#"{{"codec":"{text}"}}"#)).unwrap();
            assert_eq!(settings.codec, choice);
            let encoded = serde_json::to_value(&settings).unwrap();
            assert_eq!(encoded["codec"], text);
        }
        assert_eq!(serde_json::from_str::<Settings>("{}").unwrap().codec, CodecChoice::Automatic);
    }
}
