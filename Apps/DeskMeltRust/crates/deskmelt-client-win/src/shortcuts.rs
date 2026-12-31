//! Cross-platform shortcut naming/path/AppUserModelID logic and Windows native `.lnk` shortcut creation via
//! `IShellLinkW` + `IPropertyStore` (`PKEY_AppUserModel_ID`) + `IPersistFile`.
//!
//! Designed for Windows 10 Enterprise LTSC 2021 (Build 19044) and newer. The cross-platform helpers compile and run
//! unit tests natively on macOS and Windows; the COM implementation is gated under `#[cfg(windows)]`.

#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use uuid::Uuid;

const MAX_FILENAME_CHARS: usize = 120;

const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Sanitizes a single Windows filename component (without extension):
/// - Replaces forbidden characters (`< > : " / \ | ? *`) and ASCII control chars with spaces.
/// - Collapses consecutive whitespace and trims leading/trailing whitespace and trailing dots.
/// - Prefixes Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`..`COM9`, `LPT1`..`LPT9`).
/// - Caps length at 120 Unicode scalar values.
pub fn sanitize_windows_filename(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    let mut last_was_space = false;
    for ch in raw.chars() {
        let forbidden = matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            || (ch as u32) < 0x20
            || ch as u32 == 0x7F;
        if forbidden || ch.is_whitespace() {
            if !last_was_space {
                cleaned.push(' ');
                last_was_space = true;
            }
        } else {
            cleaned.push(ch);
            last_was_space = false;
        }
    }

    let trimmed = cleaned.trim().trim_end_matches('.').trim();
    let mut bounded: String = trimmed.chars().take(MAX_FILENAME_CHARS).collect();
    while bounded.ends_with(['.', ' ']) {
        bounded.pop();
    }
    let bounded = bounded.trim().to_string();
    if bounded.is_empty() {
        return "App".to_string();
    }

    let stem = bounded.split('.').next().unwrap_or("").trim();
    if WINDOWS_RESERVED_NAMES
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(stem))
    {
        format!("_{bounded}")
    } else {
        bounded
    }
}

/// Deterministic `.lnk` filename for a remote app shortcut: `"<AppName> (<ServerName>).lnk"`.
pub fn shortcut_filename(app_name: &str, server_name: &str) -> String {
    let app = sanitize_windows_filename(app_name);
    let server_raw = server_name.trim();
    let combined = if server_raw.is_empty() {
        app
    } else {
        let server = sanitize_windows_filename(server_raw);
        sanitize_windows_filename(&format!("{app} ({server})"))
    };
    format!("{combined}.lnk")
}

/// `%USERPROFILE%\Desktop\<AppName> (<ServerName>).lnk`.
pub fn desktop_shortcut_path(user_profile: &Path, app_name: &str, server_name: &str) -> PathBuf {
    user_profile
        .join("Desktop")
        .join(shortcut_filename(app_name, server_name))
}

/// `%APPDATA%\Microsoft\Windows\Start Menu\Programs\EasyApp\<AppName> (<ServerName>).lnk`.
pub fn start_menu_shortcut_path(appdata: &Path, app_name: &str, server_name: &str) -> PathBuf {
    appdata
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join("EasyApp")
        .join(shortcut_filename(app_name, server_name))
}

/// Deterministic `AppUserModelID` matching `viewer::taskbar::set_identity` (`DeskMelt.<launch_key>`)
/// so pinned shortcuts group seamlessly with the live remote stream window on the Windows Taskbar.
pub fn shortcut_app_user_model_id(launch_key: Uuid) -> String {
    format!("DeskMelt.{launch_key}")
}

/// Command-line arguments passed by a `.lnk` shortcut to invoke the silent launch flow.
pub fn shortcut_arguments(launch_key: Uuid) -> String {
    format!("--launch-app {launch_key}")
}

/// Human-readable tooltip/description stored in the `.lnk` file.
pub fn shortcut_description(app_name: &str, server_name: &str) -> String {
    let app = app_name.trim();
    let server = server_name.trim();
    if server.is_empty() {
        format!("Launch {app} via EasyApp")
    } else {
        format!("Launch {app} on {server} via EasyApp")
    }
}

/// Recorded filesystem paths of shortcuts created for a given opaque `launch_key`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShortcutPaths {
    pub desktop: Option<PathBuf>,
    pub start_menu: Option<PathBuf>,
}

/// Zero-dependency TSV registry mapping each `launch_key` to its created Desktop / Start Menu `.lnk` paths
/// so cleanup still removes shortcuts even after a remote app or server is renamed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShortcutRegistry {
    entries: BTreeMap<Uuid, ShortcutPaths>,
}

impl ShortcutRegistry {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .map(|text| Self::decode(&text))
            .unwrap_or_default()
    }

    pub fn decode(text: &str) -> Self {
        let mut reg = Self::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line == "v1" {
                continue;
            }
            let mut parts = line.splitn(3, '\t');
            let (Some(key_str), Some(kind), Some(path_str)) = (parts.next(), parts.next(), parts.next()) else {
                continue;
            };
            let Ok(key) = Uuid::parse_str(key_str) else { continue };
            if path_str.is_empty() {
                continue;
            }
            let entry = reg.entries.entry(key).or_default();
            match kind {
                "desktop" => entry.desktop = Some(PathBuf::from(path_str)),
                "start_menu" => entry.start_menu = Some(PathBuf::from(path_str)),
                _ => {}
            }
        }
        reg
    }

    pub fn encode(&self) -> String {
        let mut out = String::from("v1\n");
        for (key, paths) in &self.entries {
            if let Some(desktop) = &paths.desktop {
                out.push_str(&format!("{key}\tdesktop\t{}\n", desktop.to_string_lossy()));
            }
            if let Some(start_menu) = &paths.start_menu {
                out.push_str(&format!("{key}\tstart_menu\t{}\n", start_menu.to_string_lossy()));
            }
        }
        out
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("txt.tmp");
        std::fs::write(&tmp, self.encode())?;
        std::fs::rename(&tmp, path)
    }

    pub fn set_desktop(&mut self, key: Uuid, path: PathBuf) {
        self.entries.entry(key).or_default().desktop = Some(path);
    }

    pub fn set_start_menu(&mut self, key: Uuid, path: PathBuf) {
        self.entries.entry(key).or_default().start_menu = Some(path);
    }

    pub fn get(&self, key: Uuid) -> Option<&ShortcutPaths> {
        self.entries.get(&key)
    }

    pub fn has_desktop(&self, key: Uuid) -> bool {
        self.entries
            .get(&key)
            .and_then(|p| p.desktop.as_ref())
            .is_some_and(|p| p.is_file())
    }

    pub fn has_start_menu(&self, key: Uuid) -> bool {
        self.entries
            .get(&key)
            .and_then(|p| p.start_menu.as_ref())
            .is_some_and(|p| p.is_file())
    }

    /// Removes recorded entries for `key` and deletes the corresponding `.lnk` files on disk.
    pub fn remove_files_for_key(&mut self, key: Uuid) -> Vec<PathBuf> {
        let mut removed = Vec::new();
        if let Some(paths) = self.entries.remove(&key) {
            for path in [paths.desktop, paths.start_menu].into_iter().flatten() {
                if std::fs::remove_file(&path).is_ok() {
                    removed.push(path);
                }
            }
        }
        removed
    }

    pub fn remove_files_for_keys(&mut self, keys: &[Uuid]) -> Vec<PathBuf> {
        let mut removed = Vec::new();
        for &key in keys {
            removed.extend(self.remove_files_for_key(key));
        }
        removed
    }
}

#[cfg(windows)]
mod win_impl {
    use std::mem::ManuallyDrop;
    use std::path::{Path, PathBuf};

    use uuid::Uuid;
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::System::Com::StructuredStorage::{
        PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
    };
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile};
    use windows::Win32::System::Variant::VT_LPWSTR;
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
    use windows::Win32::UI::Shell::{IShellLinkW, SHStrDupW, ShellLink};
    use windows::core::{GUID, HSTRING, Interface, PCWSTR};

    use super::{
        ShortcutRegistry, desktop_shortcut_path, shortcut_app_user_model_id, shortcut_arguments,
        shortcut_description, start_menu_shortcut_path,
    };

    const PKEY_APP_USER_MODEL_ID: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3),
        pid: 5,
    };

    fn lpwstr(value: &str) -> windows::core::Result<PROPVARIANT> {
        let text = HSTRING::from(value);
        let copy = unsafe { SHStrDupW(PCWSTR(text.as_ptr()))? };
        Ok(PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_LPWSTR,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: PROPVARIANT_0_0_0 { pwszVal: copy },
                }),
            },
        })
    }

    fn ensure_icon_file(launch_key: Uuid, icon_png: Option<&[u8]>) -> Option<PathBuf> {
        let path = crate::store::launcher_icon_path(launch_key);
        if path.is_file() {
            return Some(path);
        }
        let png = icon_png?;
        let ico = crate::viewer::encode_launcher_ico(png)?;
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = path.with_extension("ico.tmp");
        if std::fs::write(&tmp, ico).is_ok() && std::fs::rename(&tmp, &path).is_ok() {
            return Some(path);
        }
        None
    }

    fn write_lnk(
        lnk_path: &Path,
        launch_key: Uuid,
        app_name: &str,
        server_name: &str,
        icon_png: Option<&[u8]>,
    ) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| format!("cannot locate client executable: {e}"))?;
        let working_dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
        if let Some(parent) = lnk_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("cannot create shortcut folder: {e}"))?;
        }
        let icon_path = ensure_icon_file(launch_key, icon_png).unwrap_or_else(|| exe.clone());

        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("CoCreateInstance(ShellLink) failed: {e}"))?;
            link.SetPath(&HSTRING::from(exe.as_os_str()))
                .map_err(|e| format!("IShellLinkW::SetPath failed: {e}"))?;
            link.SetArguments(&HSTRING::from(shortcut_arguments(launch_key)))
                .map_err(|e| format!("IShellLinkW::SetArguments failed: {e}"))?;
            if !working_dir.as_os_str().is_empty() {
                let _ = link.SetWorkingDirectory(&HSTRING::from(working_dir.as_os_str()));
            }
            let _ = link.SetDescription(&HSTRING::from(shortcut_description(app_name, server_name)));
            let _ = link.SetIconLocation(&HSTRING::from(icon_path.as_os_str()), 0);

            if let Ok(props) = link.cast::<IPropertyStore>() {
                let aumid = shortcut_app_user_model_id(launch_key);
                if let Ok(variant) = lpwstr(&aumid) {
                    let _ = props.SetValue(&PKEY_APP_USER_MODEL_ID, &variant);
                    let _ = props.Commit();
                }
            }

            let persist: IPersistFile = link
                .cast()
                .map_err(|e| format!("QueryInterface(IPersistFile) failed: {e}"))?;
            persist
                .Save(&HSTRING::from(lnk_path.as_os_str()), true)
                .map_err(|e| format!("IPersistFile::Save failed: {e}"))?;
        }
        Ok(())
    }

    pub fn create_desktop_shortcut(
        launch_key: Uuid,
        app_name: &str,
        server_name: &str,
        icon_png: Option<&[u8]>,
    ) -> Result<PathBuf, String> {
        let user_profile = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .ok_or_else(|| "USERPROFILE environment variable is not set".to_string())?;
        let path = desktop_shortcut_path(&user_profile, app_name, server_name);
        write_lnk(&path, launch_key, app_name, server_name, icon_png)?;
        let registry_path = crate::store::shortcuts_path();
        let mut reg = ShortcutRegistry::load(&registry_path);
        reg.set_desktop(launch_key, path.clone());
        let _ = reg.save(&registry_path);
        Ok(path)
    }

    pub fn create_start_menu_shortcut(
        launch_key: Uuid,
        app_name: &str,
        server_name: &str,
        icon_png: Option<&[u8]>,
    ) -> Result<PathBuf, String> {
        let appdata = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .ok_or_else(|| "APPDATA environment variable is not set".to_string())?;
        let path = start_menu_shortcut_path(&appdata, app_name, server_name);
        write_lnk(&path, launch_key, app_name, server_name, icon_png)?;
        let registry_path = crate::store::shortcuts_path();
        let mut reg = ShortcutRegistry::load(&registry_path);
        reg.set_start_menu(launch_key, path.clone());
        let _ = reg.save(&registry_path);
        Ok(path)
    }

    pub fn has_desktop_shortcut(launch_key: Uuid) -> bool {
        ShortcutRegistry::load(&crate::store::shortcuts_path()).has_desktop(launch_key)
    }

    pub fn has_start_menu_shortcut(launch_key: Uuid) -> bool {
        ShortcutRegistry::load(&crate::store::shortcuts_path()).has_start_menu(launch_key)
    }

    pub fn has_any_shortcut(launch_key: Uuid) -> bool {
        has_desktop_shortcut(launch_key) || has_start_menu_shortcut(launch_key)
    }

    pub fn remove_shortcuts(launch_key: Uuid) {
        remove_shortcuts_for_keys(&[launch_key]);
    }

    pub fn remove_shortcuts_for_keys(keys: &[Uuid]) {
        if keys.is_empty() {
            return;
        }
        let registry_path = crate::store::shortcuts_path();
        let mut reg = ShortcutRegistry::load(&registry_path);
        let _ = reg.remove_files_for_keys(keys);
        let _ = reg.save(&registry_path);
    }
}

#[cfg(windows)]
#[allow(unused_imports)]
pub use win_impl::{
    create_desktop_shortcut, create_start_menu_shortcut, has_any_shortcut, has_desktop_shortcut,
    has_start_menu_shortcut, remove_shortcuts, remove_shortcuts_for_keys,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_windows_forbidden_chars_reserved_names_and_length() {
        assert_eq!(sanitize_windows_filename("Adobe: Photoshop / CC?"), "Adobe Photoshop CC");
        assert_eq!(sanitize_windows_filename("  Notes...  "), "Notes");
        assert_eq!(sanitize_windows_filename("CON"), "_CON");
        assert_eq!(sanitize_windows_filename("com1.test"), "_com1.test");
        assert_eq!(sanitize_windows_filename("lpt9"), "_lpt9");
        assert_eq!(sanitize_windows_filename("nul"), "_nul");
        assert_eq!(sanitize_windows_filename("<>:\"/\\|?*\x01\x1f"), "App");
        assert_eq!(sanitize_windows_filename("日本語アプリ"), "日本語アプリ");

        let long_name = "A".repeat(200);
        assert_eq!(sanitize_windows_filename(&long_name).chars().count(), MAX_FILENAME_CHARS);
    }

    #[test]
    fn generates_deterministic_paths_aumid_and_arguments() {
        let key = Uuid::nil();
        assert_eq!(shortcut_filename("Photoshop", "Studio Mac"), "Photoshop (Studio Mac).lnk");
        assert_eq!(shortcut_filename("VS Code: Insiders", "PC/01"), "VS Code Insiders (PC 01).lnk");

        let desktop = desktop_shortcut_path(Path::new("/Users/test"), "Excel", "Workstation LTSC");
        assert_eq!(desktop, PathBuf::from("/Users/test/Desktop/Excel (Workstation LTSC).lnk"));

        let start = start_menu_shortcut_path(Path::new("/AppData"), "Excel", "Workstation LTSC");
        assert_eq!(
            start,
            PathBuf::from("/AppData/Microsoft/Windows/Start Menu/Programs/EasyApp/Excel (Workstation LTSC).lnk")
        );

        assert_eq!(shortcut_app_user_model_id(key), format!("DeskMelt.{key}"));
        assert_eq!(shortcut_arguments(key), format!("--launch-app {key}"));
        assert_eq!(
            shortcut_description("Photoshop", "Studio Mac"),
            "Launch Photoshop on Studio Mac via EasyApp"
        );
    }

    #[test]
    fn shortcut_registry_round_trips_and_removes_files_for_forgotten_keys() {
        let root = std::env::temp_dir().join(format!("easyapp-shortcuts-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let reg_path = root.join("shortcuts.txt");
        let desktop_a = root.join("AppA (Mac).lnk");
        let start_a = root.join("StartA (Mac).lnk");
        let desktop_b = root.join("AppB (PC).lnk");
        std::fs::write(&desktop_a, b"lnk").unwrap();
        std::fs::write(&start_a, b"lnk").unwrap();
        std::fs::write(&desktop_b, b"lnk").unwrap();

        let key_a = Uuid::new_v4();
        let key_b = Uuid::new_v4();
        let mut reg = ShortcutRegistry::default();
        reg.set_desktop(key_a, desktop_a.clone());
        reg.set_start_menu(key_a, start_a.clone());
        reg.set_desktop(key_b, desktop_b.clone());
        reg.save(&reg_path).unwrap();

        let mut loaded = ShortcutRegistry::load(&reg_path);
        assert_eq!(loaded, reg);
        assert!(loaded.has_desktop(key_a));
        assert!(loaded.has_start_menu(key_a));
        assert!(loaded.has_desktop(key_b));
        assert!(!loaded.has_start_menu(key_b));

        let removed = loaded.remove_files_for_keys(&[key_a]);
        assert_eq!(removed.len(), 2);
        assert!(!desktop_a.exists());
        assert!(!start_a.exists());
        assert!(desktop_b.exists());
        assert!(loaded.get(key_a).is_none());
        assert!(loaded.get(key_b).is_some());

        std::fs::remove_dir_all(root).unwrap();
    }
}
