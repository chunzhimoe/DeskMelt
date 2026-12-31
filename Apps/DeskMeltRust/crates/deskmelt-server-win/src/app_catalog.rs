//! Cross-platform Windows application catalog model, registry path extraction, filtering, and deduplication.
//!
//! Designed for Windows 10 Enterprise LTSC 2021 (Build 19044) where Microsoft Store is typically absent:
//! prioritizes Start Menu `.lnk`, Desktop `.lnk`, Registry `Uninstall` + `App Paths`, and manual `.exe` paths.

use dm_core::app_sharing_policy::{SharedAppEntry, infer_app_category, is_valid_app_identifier, windows_app_id_from_path};

/// Discovery tier in LTSC 2021 priority order (lower discriminant = higher preference on deduplication).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AppDiscoverySource {
    CustomExe = 0,
    StartMenu = 1,
    Desktop = 2,
    RegistryUninstall = 3,
    RegistryAppPaths = 4,
    AppsFolder = 5,
    Running = 6,
}

/// One locally installed or running application discovered on the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogApp {
    /// Stable, path-separator-free identifier (`win.<stem>.<hash8>` or packaged AUMID).
    pub app_id: String,
    pub display_name: String,
    pub version: Option<String>,
    pub category: String,
    /// Server-local executable path (when not a packaged AUMID). Never accepted from remote clients.
    pub executable_path: Option<String>,
    /// What `ShellExecuteW` opens (shortcut `.lnk`, `.exe` path, or `shell:AppsFolder\<AUMID>`).
    pub launch_target: String,
    pub source: AppDiscoverySource,
    pub is_running: bool,
    pub is_pinned: bool,
}

impl CatalogApp {
    /// Builds a `CatalogApp` from a local `.exe` path (and optional `.lnk` launch target).
    pub fn from_executable(
        exe_path: &str,
        display_name: Option<&str>,
        version: Option<String>,
        launch_target: Option<String>,
        source: AppDiscoverySource,
    ) -> Option<Self> {
        let trimmed = exe_path.trim().trim_matches('"');
        if trimmed.is_empty() || !trimmed.to_ascii_lowercase().ends_with(".exe") {
            return None;
        }
        let filename = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed);
        let fallback_name = filename.strip_suffix(".exe").or_else(|| filename.strip_suffix(".EXE")).unwrap_or(filename);
        let name = display_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_name)
            .to_string();
        if should_skip_discovered_exe(trimmed, &name) {
            return None;
        }
        let app_id = windows_app_id_from_path(trimmed);
        if !is_valid_app_identifier(&app_id) {
            return None;
        }
        let category = infer_app_category(&name, trimmed).to_string();
        Some(Self {
            app_id,
            display_name: name,
            version: version.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
            category,
            executable_path: Some(trimmed.to_string()),
            launch_target: launch_target.unwrap_or_else(|| trimmed.to_string()),
            source,
            is_running: source == AppDiscoverySource::Running,
            is_pinned: false,
        })
    }

    /// Converts this discovered app into a `SharedAppEntry` for `AppSharingPolicy`.
    pub fn to_shared_entry(&self, enabled: bool) -> SharedAppEntry {
        SharedAppEntry {
            app_id: self.app_id.clone(),
            display_name: self.display_name.clone(),
            version: self.version.clone(),
            category: Some(self.category.clone()),
            enabled,
            allowed_device_ids: None,
            executable_path: self.executable_path.clone(),
        }
    }
}

/// Extracts an `.exe` path from Windows Registry `DisplayIcon` (e.g. `"C:\Path\acad.exe",0` or `C:\Path\app.exe,-101`)
/// or `App Paths` default value.
pub fn extract_exe_path_from_registry_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or("")
    } else if let Some(pos) = trimmed.to_ascii_lowercase().find(".exe") {
        &trimmed[..pos + 4]
    } else {
        trimmed
    };
    let cleaned = candidate.trim().trim_matches('"');
    let lower = cleaned.to_ascii_lowercase();
    if lower.ends_with(".exe") && !lower.contains('%') && cleaned.len() > 4 {
        Some(cleaned.to_string())
    } else {
        None
    }
}

/// Filters out uninstallers, installers, crash reporters, and DeskMelt itself from automatic app discovery.
pub fn should_skip_discovered_exe(exe_path: &str, display_name: &str) -> bool {
    if dm_core::notification::is_own_app(exe_path) {
        return true;
    }
    let lower_path = exe_path.to_ascii_lowercase();
    let filename = lower_path.rsplit(['\\', '/']).next().unwrap_or(&lower_path);
    let lower_name = display_name.to_ascii_lowercase();

    const SKIP_EXES: &[&str] = &[
        "uninstall.exe",
        "uninst.exe",
        "unins000.exe",
        "unins001.exe",
        "setup.exe",
        "install.exe",
        "installer.exe",
        "msiexec.exe",
        "update.exe",
        "updater.exe",
        "crashpad_handler.exe",
        "crashhandler.exe",
        "vc_redist.x64.exe",
        "vc_redist.x86.exe",
        "rundll32.exe",
    ];
    if SKIP_EXES.contains(&filename) || filename.starts_with("unins") {
        return true;
    }
    if lower_name.contains("uninstall") || lower_name.starts_with("卸载") || lower_name.contains("アンインストール") {
        return true;
    }
    false
}

/// Merges discovered apps across all LTSC 2021 scan sources, deduplicating by `app_id` (preserving higher-priority
/// source metadata, merging `is_running` / `is_pinned` / `version`) and sorting alphabetically by display name.
pub fn merge_discovered_apps(items: Vec<CatalogApp>) -> Vec<CatalogApp> {
    let mut merged: Vec<CatalogApp> = Vec::new();
    for item in items {
        if let Some(existing) = merged.iter_mut().find(|e| e.app_id.eq_ignore_ascii_case(&item.app_id)) {
            existing.is_running |= item.is_running;
            existing.is_pinned |= item.is_pinned;
            let version = item.version.clone().or_else(|| existing.version.clone());
            if item.source < existing.source {
                let is_running = existing.is_running;
                let is_pinned = existing.is_pinned;
                *existing = item;
                existing.is_running = is_running;
                existing.is_pinned = is_pinned;
            }
            existing.version = version;
        } else {
            merged.push(item);
        }
    }
    merged.sort_by(|a, b| {
        a.display_name
            .to_ascii_lowercase()
            .cmp(&b.display_name.to_ascii_lowercase())
            .then_with(|| a.app_id.cmp(&b.app_id))
    });
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_exe_paths_from_registry_display_icon_and_app_paths() {
        assert_eq!(
            extract_exe_path_from_registry_value(r#""C:\Program Files\Autodesk\AutoCAD 2024\acad.exe",0"#).as_deref(),
            Some(r"C:\Program Files\Autodesk\AutoCAD 2024\acad.exe")
        );
        assert_eq!(
            extract_exe_path_from_registry_value(r"C:\Program Files\SOLIDWORKS Corp\SOLIDWORKS\SLDWORKS.exe,-101").as_deref(),
            Some(r"C:\Program Files\SOLIDWORKS Corp\SOLIDWORKS\SLDWORKS.exe")
        );
        assert_eq!(
            extract_exe_path_from_registry_value(r"C:\Program Files\Adobe\Adobe Photoshop 2024\Photoshop.exe").as_deref(),
            Some(r"C:\Program Files\Adobe\Adobe Photoshop 2024\Photoshop.exe")
        );
        assert_eq!(extract_exe_path_from_registry_value(r"C:\Windows\System32\shell32.dll,3"), None);
        assert_eq!(extract_exe_path_from_registry_value(""), None);
    }

    #[test]
    fn filters_uninstallers_and_own_app_and_deduplicates_by_priority() {
        assert!(should_skip_discovered_exe(r"C:\Program Files\Foo\unins000.exe", "Uninstall Foo"));
        assert!(should_skip_discovered_exe(r"C:\Program Files\DeskMelt\deskmelt-server.exe", "DeskMelt Server"));
        assert!(!should_skip_discovered_exe(r"C:\Program Files\Autodesk\AutoCAD 2024\acad.exe", "AutoCAD 2024"));

        let from_reg = CatalogApp::from_executable(
            r"C:\Program Files\Autodesk\AutoCAD 2024\acad.exe",
            Some("AutoCAD 2024"),
            Some("24.3".into()),
            None,
            AppDiscoverySource::RegistryUninstall,
        )
        .unwrap();
        let from_start = CatalogApp::from_executable(
            r"C:\Program Files\Autodesk\AutoCAD 2024\acad.exe",
            Some("AutoCAD 2024"),
            None,
            Some(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\AutoCAD 2024.lnk".into()),
            AppDiscoverySource::StartMenu,
        )
        .unwrap();
        let from_running = CatalogApp::from_executable(
            r"c:\program files\autodesk\autocad 2024\acad.exe",
            Some("AutoCAD"),
            None,
            None,
            AppDiscoverySource::Running,
        )
        .unwrap();

        let merged = merge_discovered_apps(vec![from_reg, from_start, from_running]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].source, AppDiscoverySource::StartMenu);
        assert_eq!(merged[0].version.as_deref(), Some("24.3"));
        assert!(merged[0].is_running);
        assert_eq!(merged[0].category, "design");
    }
}
