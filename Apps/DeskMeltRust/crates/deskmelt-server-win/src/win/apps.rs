//! The apps a client can start, and their icons (`AppCatalog`, `AppLauncher` and `AppIconProvider` on the Mac).
//!
//! Optimized for Windows 10 Enterprise LTSC 2021 (Build 19044) where Microsoft Store is absent by default:
//! 1. Start Menu `.lnk` recursive (`%ProgramData%` + `%APPDATA%`)
//! 2. Desktop `.lnk` (`%PUBLIC%\Desktop` + `%USERPROFILE%\Desktop`)
//! 3. Registry `Uninstall` (`HKLM`/`HKCU` + `WOW6432Node`) & `App Paths` (AutoCAD, SolidWorks, Photoshop, Office, VS Code)
//! 4. User manually added `.exe` entries (`Settings.custom_shared_apps`)
//! 5. Optional non-failing taskbar pins / `shell:AppsFolder` packaged apps + running windows

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use dm_core::app_sharing_policy::{AppSharingPolicy, infer_app_category, is_valid_app_identifier};
use dm_core::taskband;
use dm_protocol::{LaunchableApp, WindowInfo};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IBindCtx, IPersistFile, STGM_READ,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegCloseKey,
    RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    IShellItem, IShellItemImageFactory, IShellLinkW, SHCreateItemFromIDList, SHCreateItemFromParsingName, SIGDN,
    SIGDN_FILESYSPATH, SIGDN_PARENTRELATIVEPARSING, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY, ShellExecuteW, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, Interface, PWSTR, w};

use super::app::{self, Identity};
use crate::app_catalog::{
    AppDiscoverySource, CatalogApp, extract_exe_path_from_registry_value, merge_discovered_apps,
};
use crate::clipboard;

const ICON_PIXELS: i32 = 256;
const MAX_SHORTCUT_DEPTH: usize = 6;
const MAX_REGISTRY_SUBKEYS: usize = 2048;

pub struct App {
    pub identity: Identity,
    pub is_running: bool,
    pub is_pinned: bool,
}

impl App {
    pub fn launchable(&self) -> LaunchableApp {
        LaunchableApp {
            bundle_id: self.identity.id.clone(),
            name: self.identity.name.clone(),
            is_running: self.is_running,
            is_in_dock: self.is_pinned,
            modified_at: self.modified_at(),
        }
    }

    /// When the executable was last changed: a client keeps the icon with it and asks again only when it differs. None
    /// for a packaged app (its files are in a package folder; the client then compares the icon itself).
    fn modified_at(&self) -> Option<i64> {
        if self.identity.launch.starts_with("shell:") {
            return None;
        }
        dm_core::file_date::modified_at(Path::new(&self.identity.launch))
    }
}

/// The app of a listed window: its packaged identity when the list already resolved one (a UWP frame whose process is
/// only ApplicationFrameHost), else the app of its process.
fn window_identity(window: &WindowInfo) -> Option<Identity> {
    match window.bundle_id.as_deref() {
        Some(id) if id.contains('!') => Some(app::packaged(id)),
        _ => app::identity(window.process_id as u32),
    }
}

/// Scans all local applications in Win10 Enterprise LTSC 2021-first priority order (never fails if Store is absent).
pub fn scan_catalog(custom_exe_paths: &[String], windows: &[WindowInfo]) -> Vec<CatalogApp> {
    let mut found = Vec::new();

    // 1. Start Menu `.lnk` recursive (%ProgramData% + %APPDATA%)
    for folder in start_menu_folders() {
        scan_shortcuts_recursive(&folder, 0, AppDiscoverySource::StartMenu, &mut found);
    }

    // 2. Desktop `.lnk` (%PUBLIC%\Desktop + %USERPROFILE%\Desktop)
    for folder in desktop_folders() {
        scan_shortcuts_recursive(&folder, MAX_SHORTCUT_DEPTH, AppDiscoverySource::Desktop, &mut found);
    }

    // 3. Uninstall & App Paths Registry (AutoCAD, SolidWorks, Photoshop, Office, VS Code, etc.)
    scan_uninstall_registry(&mut found);
    scan_app_paths_registry(&mut found);

    // 4. User manually added `.exe` entries
    for raw in custom_exe_paths {
        let path = Path::new(raw.trim());
        if path.is_file() {
            let name = app::name(raw.trim());
            if let Some(item) = CatalogApp::from_executable(
                raw.trim(),
                Some(&name),
                None,
                None,
                AppDiscoverySource::CustomExe,
            ) {
                found.push(item);
            }
        }
    }

    // 5. Optional non-failing taskbar pins / packaged apps + running windows
    let windows_folder = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
    if let Some(mut explorer) = CatalogApp::from_executable(
        &format!(r"{windows_folder}\explorer.exe"),
        Some("File Explorer"),
        None,
        None,
        AppDiscoverySource::AppsFolder,
    ) {
        explorer.is_pinned = true;
        found.push(explorer);
    }
    for pinned in pinned() {
        if let Some(mut item) = catalog_from_identity(&pinned, AppDiscoverySource::AppsFolder) {
            item.is_pinned = true;
            found.push(item);
        }
    }
    for identity in windows
        .iter()
        .filter(|window| window.display_id.is_none())
        .filter_map(window_identity)
    {
        if let Some(mut item) = catalog_from_identity(&identity, AppDiscoverySource::Running) {
            item.is_running = true;
            found.push(item);
        }
    }

    merge_discovered_apps(found)
}

fn catalog_from_identity(identity: &Identity, source: AppDiscoverySource) -> Option<CatalogApp> {
    if !is_valid_app_identifier(&identity.id) {
        return None;
    }
    let category = infer_app_category(&identity.name, &identity.launch).to_string();
    let executable_path = (!identity.launch.starts_with("shell:") && identity.launch.to_ascii_lowercase().ends_with(".exe"))
        .then(|| identity.launch.clone());
    Some(CatalogApp {
        app_id: identity.id.clone(),
        display_name: identity.name.clone(),
        version: None,
        category,
        executable_path,
        launch_target: identity.launch.clone(),
        source,
        is_running: source == AppDiscoverySource::Running,
        is_pinned: false,
    })
}

/// Converts scanned catalog + server-configured policy entries into `App` list for client listing, launch, and icons.
pub fn list_with_catalog(windows: &[WindowInfo], custom_exe_paths: &[String], policy: &AppSharingPolicy) -> Vec<App> {
    let mut apps: Vec<App> = scan_catalog(custom_exe_paths, windows)
        .into_iter()
        .map(|item| App {
            identity: Identity {
                id: item.app_id,
                name: item.display_name,
                launch: item.launch_target,
            },
            is_running: item.is_running,
            is_pinned: item.is_pinned,
        })
        .collect();

    // Ensure any policy entry with a verified server-side executable_path is launchable even if not in Start Menu.
    for entry in &policy.entries {
        if apps.iter().any(|app| app.identity.id.eq_ignore_ascii_case(&entry.app_id)) {
            continue;
        }
        if let Some(exe) = entry.executable_path.as_deref()
            && Path::new(exe).is_file()
            && is_valid_app_identifier(&entry.app_id)
        {
            apps.push(App {
                identity: Identity {
                    id: entry.app_id.clone(),
                    name: entry.display_name.clone(),
                    launch: exe.to_string(),
                },
                is_running: false,
                is_pinned: false,
            });
        }
    }
    apps
}

/// File Explorer, the taskbar's pinned apps, then the apps of `windows` (legacy convenience helper).
pub fn list(windows: &[WindowInfo]) -> Vec<App> {
    list_with_catalog(windows, &[], &AppSharingPolicy::default())
}

fn start_menu_folders() -> Vec<PathBuf> {
    let mut folders = Vec::new();
    if let Some(program_data) = std::env::var_os("ProgramData") {
        folders.push(PathBuf::from(program_data).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        folders.push(PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    folders
}

fn desktop_folders() -> Vec<PathBuf> {
    let mut folders = Vec::new();
    if let Some(public) = std::env::var_os("PUBLIC") {
        folders.push(PathBuf::from(public).join("Desktop"));
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        folders.push(PathBuf::from(profile).join("Desktop"));
    }
    folders
}

fn scan_shortcuts_recursive(folder: &Path, depth: usize, source: AppDiscoverySource, out: &mut Vec<CatalogApp>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.file_type() else { continue };
        if meta.is_dir() && !meta.is_symlink() {
            if depth < MAX_SHORTCUT_DEPTH {
                scan_shortcuts_recursive(&path, depth + 1, source, out);
            }
            continue;
        }
        if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("lnk")) {
            continue;
        }
        let Some(target) = shortcut_target(&path) else { continue };
        if !Path::new(&target).is_file() {
            continue;
        }
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned());
        if let Some(item) = CatalogApp::from_executable(
            &target,
            name.as_deref(),
            None,
            Some(path.to_string_lossy().into_owned()),
            source,
        ) {
            out.push(item);
        }
    }
}

fn reg_read_string(key: HKEY, value_name: Option<&str>) -> Option<String> {
    let name_h = value_name.map(HSTRING::from);
    let pcwstr = name_h.as_ref().map_or(windows::core::PCWSTR::null(), |h| windows::core::PCWSTR(h.as_ptr()));
    let mut size = 0u32;
    unsafe { RegGetValueW(key, None, pcwstr, RRF_RT_REG_SZ, None, None, Some(&mut size)) }.ok().ok()?;
    if size < 2 || size > 4096 {
        return None;
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    unsafe {
        RegGetValueW(
            key,
            None,
            pcwstr,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    let end = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
    let text = String::from_utf16_lossy(&buf[..end]).trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn enum_subkeys(root: HKEY, subkey_path: &str) -> Vec<(HKEY, String)> {
    let mut parent = HKEY::default();
    if unsafe { RegOpenKeyExW(root, &HSTRING::from(subkey_path), Some(0), KEY_READ, &mut parent) }.is_err() {
        return Vec::new();
    }
    let mut result = Vec::new();
    let mut name_buf = [0u16; 256];
    for index in 0..MAX_REGISTRY_SUBKEYS as u32 {
        let mut len = name_buf.len() as u32;
        let status = unsafe {
            RegEnumKeyExW(
                parent,
                index,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            )
        };
        if status.is_err() {
            break;
        }
        let subname = String::from_utf16_lossy(&name_buf[..len as usize]);
        let mut child = HKEY::default();
        if unsafe { RegOpenKeyExW(parent, &HSTRING::from(subname.as_str()), Some(0), KEY_READ, &mut child) }.is_ok() {
            result.push((child, subname));
        }
    }
    let _ = unsafe { RegCloseKey(parent) };
    result
}

fn scan_uninstall_registry(out: &mut Vec<CatalogApp>) {
    const ROOTS: [(HKEY, &str); 3] = [
        (HKEY_LOCAL_MACHINE, r"Software\Microsoft\Windows\CurrentVersion\Uninstall"),
        (HKEY_LOCAL_MACHINE, r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"),
        (HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Uninstall"),
    ];
    for (root, path) in ROOTS {
        for (subkey, _name) in enum_subkeys(root, path) {
            let display_name = reg_read_string(subkey, Some("DisplayName"));
            let display_version = reg_read_string(subkey, Some("DisplayVersion"));
            let display_icon = reg_read_string(subkey, Some("DisplayIcon"));
            let _ = unsafe { RegCloseKey(subkey) };

            let Some(name) = display_name else { continue };
            let Some(icon_raw) = display_icon else { continue };
            let Some(exe) = extract_exe_path_from_registry_value(&icon_raw) else { continue };
            if !Path::new(&exe).is_file() {
                continue;
            }
            if let Some(item) = CatalogApp::from_executable(
                &exe,
                Some(&name),
                display_version,
                None,
                AppDiscoverySource::RegistryUninstall,
            ) {
                out.push(item);
            }
        }
    }
}

fn scan_app_paths_registry(out: &mut Vec<CatalogApp>) {
    const ROOTS: [(HKEY, &str); 2] = [
        (HKEY_LOCAL_MACHINE, r"Software\Microsoft\Windows\CurrentVersion\App Paths"),
        (HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\App Paths"),
    ];
    for (root, path) in ROOTS {
        for (subkey, _name) in enum_subkeys(root, path) {
            let default_val = reg_read_string(subkey, None);
            let _ = unsafe { RegCloseKey(subkey) };
            let Some(raw) = default_val else { continue };
            let Some(exe) = extract_exe_path_from_registry_value(&raw) else { continue };
            if !Path::new(&exe).is_file() {
                continue;
            }
            let name = app::name(&exe);
            if let Some(item) = CatalogApp::from_executable(
                &exe,
                Some(&name),
                None,
                None,
                AppDiscoverySource::RegistryAppPaths,
            ) {
                out.push(item);
            }
        }
    }
}

/// The taskbar's pins in its order (`Taskband\Favorites`), else the shortcuts in its `User Pinned` folder (which
/// leave out pinned packaged apps).
fn pinned() -> Vec<Identity> {
    let pins: Vec<Identity> = favorites()
        .map(|blob| taskband::favorite_items(&blob).into_iter().filter_map(pin).collect())
        .unwrap_or_default();
    if pins.is_empty() { pinned_shortcuts() } else { pins }
}

fn favorites() -> Option<Vec<u8>> {
    let key = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Taskband");
    let value = w!("Favorites");
    let mut size = 0u32;
    unsafe { RegGetValueW(HKEY_CURRENT_USER, key, value, RRF_RT_REG_BINARY, None, None, Some(&mut size)) }.ok().ok()?;
    let mut blob = vec![0u8; size as usize];
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            value,
            RRF_RT_REG_BINARY,
            None,
            Some(blob.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    blob.truncate(size as usize);
    Some(blob)
}

/// A pin's app: a shortcut's target, or a packaged app (an item of the Apps folder, named by its user model ID).
fn pin(item_ids: &[u8]) -> Option<Identity> {
    let item: IShellItem = unsafe { SHCreateItemFromIDList(item_ids.as_ptr() as *const ITEMIDLIST) }.ok()?;
    if let Some(path) = display_name(&item, SIGDN_FILESYSPATH) {
        return path.to_lowercase().ends_with(".lnk").then(|| shortcut(Path::new(&path))).flatten();
    }
    display_name(&item, SIGDN_PARENTRELATIVEPARSING)
        .filter(|aumid| aumid.contains('!'))
        .and_then(|aumid| app::installed_package(&aumid))
}

fn display_name(item: &IShellItem, kind: SIGDN) -> Option<String> {
    let name = unsafe { item.GetDisplayName(kind) }.ok()?;
    let text = unsafe { name.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(name.0 as *const c_void)) };
    text.filter(|text| !text.is_empty())
}

/// The shortcuts in the taskbar's `User Pinned` folder, by name.
fn pinned_shortcuts() -> Vec<Identity> {
    let Some(folder) = std::env::var_os("APPDATA")
        .map(|folder| Path::new(&folder).join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"))
    else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut shortcuts: Vec<_> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("lnk")))
        .collect();
    shortcuts.sort();
    shortcuts.iter().filter_map(|path| shortcut(path)).collect()
}

/// The app of a shortcut that points at an executable.
fn shortcut(shortcut: &Path) -> Option<Identity> {
    let target = shortcut_target(shortcut)?;
    let mut identity = app::executable(&target);
    // The shortcut's name is what the taskbar shows; it also keeps its arguments when started.
    if let Some(name) = shortcut.file_stem() {
        identity.name = name.to_string_lossy().into_owned();
    }
    identity.launch = shortcut.to_string_lossy().into_owned();
    Some(identity)
}

fn shortcut_target(shortcut: &Path) -> Option<String> {
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let file: IPersistFile = link.cast().ok()?;
    unsafe { file.Load(&HSTRING::from(shortcut.as_os_str()), STGM_READ) }.ok()?;
    let mut buffer = [0u16; 1024];
    unsafe { link.GetPath(&mut buffer, std::ptr::null_mut(), 0) }.ok()?;
    let length = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
    let target = String::from_utf16_lossy(&buffer[..length]);
    target.to_lowercase().ends_with(".exe").then_some(target)
}

/// Starts the app as the Start menu would.
pub fn launch(identity: &Identity) -> bool {
    let result =
        unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(identity.launch.as_str()), None, None, SW_SHOWNORMAL) };
    result.0 as usize > 32
}

/// The app's icon as a square PNG of up to 256 pixels.
pub fn icon_png(identity: &Identity) -> Option<Vec<u8>> {
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(&HSTRING::from(identity.launch.as_str()), None::<&IBindCtx>) }.ok()?;
    let size = SIZE { cx: ICON_PIXELS, cy: ICON_PIXELS };
    let bitmap = unsafe { factory.GetImage(size, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK) }.ok()?;
    let mut description = BITMAP::default();
    unsafe {
        GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some(&mut description as *mut BITMAP as *mut c_void))
    };
    let (width, height) = (description.bmWidth, description.bmHeight);
    let mut header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u8; width.max(0) as usize * height.max(0) as usize * 4];
    let screen = unsafe { GetDC(None) };
    let lines = unsafe {
        GetDIBits(
            screen,
            bitmap,
            0,
            height.max(0) as u32,
            Some(pixels.as_mut_ptr() as *mut c_void),
            &mut header,
            DIB_RGB_COLORS,
        )
    };
    unsafe { ReleaseDC(None, screen) };
    let _ = unsafe { DeleteObject(bitmap.into()) };
    if lines == 0 || pixels.is_empty() {
        return None;
    }
    let rgba = straight_rgba(&pixels);
    clipboard::encode_png(width as u32, height as u32, &rgba)
}

/// Premultiplied BGRA to straight RGBA; an image without any alpha is opaque.
fn straight_rgba(bgra: &[u8]) -> Vec<u8> {
    let pixels = bgra.as_chunks::<4>().0;
    let has_alpha = pixels.iter().any(|pixel| pixel[3] != 0);
    pixels
        .iter()
        .flat_map(|pixel| {
            let alpha = if has_alpha { pixel[3] } else { 255 };
            let unpremultiply = |value: u8| {
                if has_alpha && alpha > 0 { (u32::from(value) * 255 / u32::from(alpha)).min(255) as u8 } else { value }
            };
            [unpremultiply(pixel[2]), unpremultiply(pixel[1]), unpremultiply(pixel[0]), alpha]
        })
        .collect()
}
