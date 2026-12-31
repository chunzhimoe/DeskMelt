//! Default-deny application sharing whitelist policy (`DMTransport/AppSharingPolicy.swift` on Apple).
//!
//! By default (`whitelist_only = true`, empty `entries`), the server shares ZERO applications until the user
//! explicitly enables apps. Clients can only list, view, and launch apps authorized by BOTH this server-side
//! whitelist AND the authenticated peer's `DevicePermissions`.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::device_identity::encode_hex;
use crate::device_permissions::{DeviceAction, DevicePermissions};

const WIN_APP_ID_DOMAIN: &[u8] = b"EasyApp-WinAppID-v1:";

/// Validates that a client- or config-supplied `app_id` is a safe opaque identifier (non-empty, not whitespace-only,
/// and contains no path separators, traversal sequences, or NUL bytes).
pub fn is_valid_app_identifier(app_id: &str) -> bool {
    let trimmed = app_id.trim();
    if trimmed.is_empty() || trimmed != app_id {
        return false;
    }
    if app_id.contains('/')
        || app_id.contains('\\')
        || app_id.contains("..")
        || app_id.contains('\0')
        || app_id.bytes().any(|b| b.is_ascii_control())
    {
        return false;
    }
    true
}

/// Derives a deterministic, path-separator-free Windows app identifier (`win.<stem>.<hash8>`) from a local
/// executable path so raw filesystem paths never cross the wire or fail `is_valid_app_identifier`.
pub fn windows_app_id_from_path(executable_path: &str) -> String {
    let normalized = executable_path.trim().replace('/', "\\").to_ascii_lowercase();
    let filename = normalized.rsplit('\\').next().unwrap_or(&normalized);
    let raw_stem = filename.strip_suffix(".exe").unwrap_or(filename);
    let stem: String = raw_stem
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' { ch } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(32)
        .collect();
    let stem = if stem.is_empty() { "app".to_string() } else { stem };

    let mut hasher = Sha256::new();
    hasher.update(WIN_APP_ID_DOMAIN);
    hasher.update(normalized.as_bytes());
    let digest = hasher.finalize();
    let hash8 = encode_hex(&digest[..4]);
    format!("win.{stem}.{hash8}")
}

/// Heuristic app category classification from display name, executable stem, or bundle/AUMID.
pub fn infer_app_category(display_name: &str, app_id_or_path: &str) -> &'static str {
    let haystack = format!("{} {}", display_name.to_ascii_lowercase(), app_id_or_path.to_ascii_lowercase());
    let matches_any = |keywords: &[&str]| keywords.iter().any(|kw| haystack.contains(kw));
    if matches_any(&[
        "autocad", "acad", "solidworks", "sldworks", "photoshop", "illustrator", "figma", "blender",
        "sketch", "indesign", "premiere", "after effects", "davinci", "cad", "revit", "maya", "3dsmax",
        "rhino", "krita", "gimp", "inkscape", "coreldraw", "lightroom",
    ]) {
        "design"
    } else if matches_any(&[
        "word", "excel", "powerpoint", "outlook", "onenote", "winword", "powerpnt", "wps", "libreoffice",
        "pages", "numbers", "keynote", "notion", "obsidian", "acrobat", "pdf", "office", "visio",
    ]) {
        "office"
    } else if matches_any(&[
        "code", "vscode", "visual studio", "devenv", "xcode", "intellij", "pycharm", "webstorm", "clion",
        "goland", "rider", "cursor", "windsurf", "terminal", "powershell", "iterm", "sublime", "neovim",
        "android studio", "git", "docker", "postman",
    ]) {
        "dev"
    } else if matches_any(&[
        "chrome", "firefox", "edge", "msedge", "safari", "brave", "arc", "opera", "vivaldi", "browser",
    ]) {
        "browser"
    } else if matches_any(&[
        "spotify", "music", "vlc", "potplayer", "mpv", "obs", "audacity", "steam", "discord", "telegram",
        "wechat", "weixin", "slack", "teams", "zoom", "feishu", "lark", "dingtalk", "qq",
    ]) {
        "media"
    } else if matches_any(&[
        "explorer", "finder", "notepad", "calc", "calculator", "settings", "taskmgr", "regedit", "7z",
        "winrar", "everything", "preview",
    ]) {
        "utility"
    } else {
        "other"
    }
}

/// One application entry in the server's sharing whitelist.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedAppEntry {
    pub app_id: String,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default)]
    pub enabled: bool,
    /// `None` = any trusted device whose `DevicePermissions` allow it; `Some(list)` = explicit per-device allowlist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_device_ids: Option<Vec<String>>,
    /// Server-local executable or shortcut path (never trusted from remote clients).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable_path: Option<String>,
}

/// Server-side application sharing policy. Defaults to `whitelist_only = true` with zero enabled apps.
// parity: P-app-sharing-policy
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSharingPolicy {
    /// When `true` (default), ONLY apps explicitly enabled in `entries` may be listed, viewed, or launched.
    pub whitelist_only: bool,
    pub entries: Vec<SharedAppEntry>,
}

impl Default for AppSharingPolicy {
    fn default() -> Self {
        Self { whitelist_only: true, entries: Vec::new() }
    }
}

impl AppSharingPolicy {
    /// Returns whether `app_id` may be listed or viewed by `device_id` under `permissions`.
    pub fn is_app_allowed(&self, app_id: &str, device_id: Option<&str>, permissions: &DevicePermissions) -> bool {
        if !is_valid_app_identifier(app_id) {
            return false;
        }
        if !permissions.permits_action(DeviceAction::View) || !permissions.permits_app(app_id) {
            return false;
        }
        if !self.whitelist_only {
            // Even when whitelist_only is disabled, an explicit entry with enabled == false or restricted devices
            // is honored if present; otherwise allow all valid apps permitted by DevicePermissions.
            if let Some(entry) = self.find_entry(app_id) {
                return entry.enabled && device_matches_entry(entry, device_id);
            }
            return true;
        }
        let Some(entry) = self.find_entry(app_id) else {
            return false;
        };
        entry.enabled && device_matches_entry(entry, device_id)
    }

    /// Returns whether `app_id` may be launched by `device_id` under `permissions`.
    pub fn is_launch_allowed(&self, app_id: &str, device_id: Option<&str>, permissions: &DevicePermissions) -> bool {
        permissions.permits_action(DeviceAction::Launch) && self.is_app_allowed(app_id, device_id, permissions)
    }

    /// Finds an entry by case-insensitive `app_id`.
    pub fn find_entry(&self, app_id: &str) -> Option<&SharedAppEntry> {
        self.entries.iter().find(|entry| entry.app_id.eq_ignore_ascii_case(app_id))
    }

    /// Enables or disables `app_id` in `entries`, inserting a new entry if not already present.
    pub fn set_enabled(&mut self, entry: SharedAppEntry, enabled: bool) {
        if let Some(existing) = self.entries.iter_mut().find(|e| e.app_id.eq_ignore_ascii_case(&entry.app_id)) {
            existing.enabled = enabled;
            if !entry.display_name.is_empty() {
                existing.display_name = entry.display_name;
            }
            if entry.version.is_some() {
                existing.version = entry.version;
            }
            if entry.category.is_some() {
                existing.category = entry.category;
            }
            if entry.executable_path.is_some() {
                existing.executable_path = entry.executable_path;
            }
        } else {
            let mut inserted = entry;
            inserted.enabled = enabled;
            self.entries.push(inserted);
        }
    }
}

fn device_matches_entry(entry: &SharedAppEntry, device_id: Option<&str>) -> bool {
    match &entry.allowed_device_ids {
        None => true,
        Some(allowed) => {
            let Some(device_id) = device_id else { return false };
            allowed.iter().any(|id| id.eq_ignore_ascii_case(device_id))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_policy_shares_nothing() {
        let policy = AppSharingPolicy::default();
        assert!(policy.whitelist_only);
        assert!(policy.entries.is_empty());
        let perms = DevicePermissions::full_access();
        assert!(!policy.is_app_allowed("win.acad.12345678", Some("dev-1"), &perms));
        assert!(!policy.is_launch_allowed("win.acad.12345678", Some("dev-1"), &perms));
    }

    #[test]
    fn rejects_path_traversal_and_unsafe_app_identifiers() {
        for bad in ["", "  ", "foo/bar", r"C:\Windows\cmd.exe", "../secret", "app..id", "bad\0id", " leading"] {
            assert!(!is_valid_app_identifier(bad), "should reject {bad:?}");
        }
        for good in ["com.apple.Safari", "win.acad.a1b2c3d4", "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"] {
            assert!(is_valid_app_identifier(good), "should accept {good:?}");
        }
    }

    #[test]
    fn enforces_whitelist_device_allowlist_and_permissions_intersection() {
        let mut policy = AppSharingPolicy::default();
        policy.entries.push(SharedAppEntry {
            app_id: "win.acad.deadbeef".into(),
            display_name: "AutoCAD".into(),
            version: Some("2024".into()),
            category: Some("design".into()),
            enabled: true,
            allowed_device_ids: Some(vec!["dev-mac".into()]),
            executable_path: Some(r"C:\Program Files\Autodesk\AutoCAD\acad.exe".into()),
        });
        policy.entries.push(SharedAppEntry {
            app_id: "win.notepad.11223344".into(),
            display_name: "Notepad".into(),
            version: None,
            category: Some("utility".into()),
            enabled: false,
            allowed_device_ids: None,
            executable_path: None,
        });

        let full = DevicePermissions::full_access();
        // Matching case-insensitive app_id and allowed device_id
        assert!(policy.is_app_allowed("WIN.ACAD.DEADBEEF", Some("DEV-MAC"), &full));
        assert!(policy.is_launch_allowed("win.acad.deadbeef", Some("dev-mac"), &full));
        // Wrong device or missing device
        assert!(!policy.is_app_allowed("win.acad.deadbeef", Some("dev-other"), &full));
        assert!(!policy.is_app_allowed("win.acad.deadbeef", None, &full));
        // Disabled entry
        assert!(!policy.is_app_allowed("win.notepad.11223344", Some("dev-mac"), &full));

        // DevicePermissions allow_launch = false blocks launch but allows view
        let mut no_launch = DevicePermissions::full_access();
        no_launch.allow_launch = false;
        assert!(policy.is_app_allowed("win.acad.deadbeef", Some("dev-mac"), &no_launch));
        assert!(!policy.is_launch_allowed("win.acad.deadbeef", Some("dev-mac"), &no_launch));

        // DevicePermissions allowed_app_ids intersection
        let mut restricted = DevicePermissions::full_access();
        restricted.allowed_app_ids = Some(vec!["win.other.00000000".into()]);
        assert!(!policy.is_app_allowed("win.acad.deadbeef", Some("dev-mac"), &restricted));
    }

    #[test]
    fn windows_app_id_is_deterministic_and_valid_identifier() {
        let a = windows_app_id_from_path(r"C:\Program Files\Autodesk\AutoCAD 2024\acad.exe");
        let b = windows_app_id_from_path(r"c:/program files/autodesk/autocad 2024/ACAD.EXE");
        let c = windows_app_id_from_path(r"D:\Tools\acad.exe");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(a.starts_with("win.acad."));
        assert!(is_valid_app_identifier(&a));
        assert_eq!(infer_app_category("AutoCAD 2024", &a), "design");
        assert_eq!(infer_app_category("Microsoft Excel", "win.excel.12345678"), "office");
        assert_eq!(infer_app_category("Visual Studio Code", "win.code.12345678"), "dev");
    }
}
