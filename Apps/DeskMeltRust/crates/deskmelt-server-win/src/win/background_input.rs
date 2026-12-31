//! Honest 3-mode background input delivery & local-user coexistence detector for Windows 10 Enterprise LTSC 2021+.
//!
//! - [`BackgroundInjector`]: sends targeted `PostMessageW` events (`WM_CHAR`, `WM_KEYDOWN`/`WM_KEYUP`,
//!   `WM_LBUTTONDOWN`/`WM_LBUTTONUP`, `WM_MOUSEWHEEL`) to resolved child windows ONLY when
//!   `dm_core::input_isolation::decide_input_dispatch` returns `ExecuteBackgroundTargeted`. Never calls `SendInput`
//!   or `SetForegroundWindow` (zero silent degradation).
//! - [`LocalActivityDetector`]: polls `GetLastInputInfo` through `dm_core::input_isolation::LocalActivityGuard` so
//!   Compatible-mode global input yields cleanly while the local physical user is typing or moving the mouse.

use std::mem::size_of;

use dm_core::input_isolation::{
    AppInputSupportTier, InputEventCategory, LocalActivityGuard, classify_app_compatibility,
};
use dm_core::keymap::{KeyTranslator, WinKey, flags, is_tap_key};
use dm_protocol::{InputEvent, MouseButton};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetLastInputInfo, LASTINPUTINFO, MAPVK_VSC_TO_VK_EX, MapVirtualKeyW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CWP_SKIPDISABLED, CWP_SKIPINVISIBLE, ChildWindowFromPointEx, FindWindowExW, GetWindowThreadProcessId,
    PostMessageW, WM_CHAR, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP,
};
use windows::core::w;

use crate::win::{app, window};

/// Result of attempting background-only targeted input delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackgroundInputResult {
    Delivered,
    Unsupported(&'static str),
}

/// Maps a wire `InputEvent` to its platform-neutral [`InputEventCategory`].
pub fn categorize_input_event(event: &InputEvent) -> InputEventCategory {
    match event {
        InputEvent::Text { .. } => InputEventCategory::PlainText,
        InputEvent::Key { key_code, modifiers, .. } => {
            if is_tap_key(*key_code) {
                InputEventCategory::ImeSwitch
            } else if *modifiers & (flags::COMMAND | flags::CONTROL | flags::OPTION) != 0 {
                InputEventCategory::ModifierChord
            } else {
                InputEventCategory::PlainKey
            }
        }
        InputEvent::FlagsChanged { .. } => InputEventCategory::ModifierChord,
        InputEvent::MouseDown { .. } | InputEvent::MouseUp { .. } | InputEvent::MouseMove { .. } => {
            InputEventCategory::MouseClick
        }
        InputEvent::MouseDrag { .. } => InputEventCategory::MouseDrag,
        InputEvent::Scroll { .. } => InputEventCategory::Scroll,
    }
}

/// Classifies a live Win32 window's background input support tier from its app identifier, window class, and UIPI
/// elevation state.
pub fn classify_window(hwnd: HWND) -> AppInputSupportTier {
    let class_name = window::class_name(hwnd);
    let is_elevated = window::blocks_input(hwnd);
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    let app_id = if pid != 0 {
        window::process_path(pid)
            .map(|path| app::identifier(&path))
            .unwrap_or_default()
    } else {
        String::new()
    };
    classify_app_compatibility(&app_id, Some(&class_name), is_elevated)
}

/// Tracks physical local-user keyboard/mouse activity on this PC using `GetLastInputInfo` while ignoring our own
/// recent `SendInput` calls.
pub struct LocalActivityDetector {
    guard: LocalActivityGuard,
    last_tick32: u32,
    monotonic_ms: u64,
}

impl Default for LocalActivityDetector {
    fn default() -> Self {
        Self {
            guard: LocalActivityGuard::default(),
            last_tick32: unsafe { GetTickCount() },
            monotonic_ms: 0,
        }
    }
}

impl LocalActivityDetector {
    fn now_ms(&mut self) -> u64 {
        let current = unsafe { GetTickCount() };
        let delta = current.wrapping_sub(self.last_tick32);
        self.last_tick32 = current;
        self.monotonic_ms = self.monotonic_ms.saturating_add(u64::from(delta));
        self.monotonic_ms
    }

    /// Call immediately when this server injects a global `SendInput` batch so the resulting OS timestamp update is
    /// not mistaken for local physical user activity.
    pub fn note_self_injected(&mut self) {
        let now = self.now_ms();
        self.guard.note_self_injected(now);
    }

    /// Queries `GetLastInputInfo` and returns `true` if the local physical user interacted within the yield window.
    pub fn is_local_user_active(&mut self) -> bool {
        let now = self.now_ms();
        let mut info = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        if !unsafe { GetLastInputInfo(&mut info) }.as_bool() {
            return false;
        }
        let elapsed_ms = self.last_tick32.wrapping_sub(info.dwTime);
        let os_last_input_ms = now.saturating_sub(u64::from(elapsed_ms));
        self.guard.observe_os_last_input(os_last_input_ms, now)
    }
}

/// Targeted background message injector (`PostMessageW`) for `BackgroundExperimental` windows.
/// Never calls `SendInput`, never moves the global mouse cursor, and never calls `SetForegroundWindow`.
pub struct BackgroundInjector;

impl BackgroundInjector {
    pub fn deliver(
        top_hwnd: HWND,
        event: &InputEvent,
        screen_point: Option<(i32, i32)>,
        translator: &mut KeyTranslator,
    ) -> BackgroundInputResult {
        match event {
            InputEvent::Text { value } => {
                let target = resolve_text_child(top_hwnd);
                for unit in value.encode_utf16() {
                    let _ = unsafe { PostMessageW(Some(target), WM_CHAR, WPARAM(usize::from(unit)), LPARAM(0)) };
                }
                BackgroundInputResult::Delivered
            }
            InputEvent::Key { key_code, is_down, modifiers, .. } => {
                let target = resolve_text_child(top_hwnd);
                let strokes = translator.key(*key_code, *is_down, *modifiers);
                if strokes.is_empty() {
                    return BackgroundInputResult::Unsupported("Key could not be translated for background delivery");
                }
                for stroke in strokes {
                    let (vk, scan, extended) = match stroke.key {
                        WinKey::Virtual(vk) => (vk, 0u8, false),
                        WinKey::Scan { code, extended } => {
                            let mapped = unsafe { MapVirtualKeyW(u32::from(code), MAPVK_VSC_TO_VK_EX) } as u16;
                            (mapped, code, extended)
                        }
                    };
                    if vk == 0 {
                        continue;
                    }
                    let msg = if stroke.is_down { WM_KEYDOWN } else { WM_KEYUP };
                    let mut lparam: usize = 1 | (usize::from(scan) << 16);
                    if extended {
                        lparam |= 1 << 24;
                    }
                    if !stroke.is_down {
                        lparam |= (1 << 30) | (1 << 31);
                    }
                    let _ = unsafe { PostMessageW(Some(target), msg, WPARAM(usize::from(vk)), LPARAM(lparam as isize)) };
                }
                BackgroundInputResult::Delivered
            }
            InputEvent::MouseDown { button, .. } => {
                let Some((sx, sy)) = screen_point else {
                    return BackgroundInputResult::Unsupported("Missing screen coordinate for background click");
                };
                let (target, lparam) = resolve_pointer_child(top_hwnd, sx, sy);
                let (msg, wparam) = match button {
                    MouseButton::Left => (WM_LBUTTONDOWN, 0x0001usize),
                    MouseButton::Right => (WM_RBUTTONDOWN, 0x0002usize),
                    MouseButton::Other => (WM_MBUTTONDOWN, 0x0010usize),
                };
                let _ = unsafe { PostMessageW(Some(target), msg, WPARAM(wparam), lparam) };
                BackgroundInputResult::Delivered
            }
            InputEvent::MouseUp { button, .. } => {
                let Some((sx, sy)) = screen_point else {
                    return BackgroundInputResult::Unsupported("Missing screen coordinate for background release");
                };
                let (target, lparam) = resolve_pointer_child(top_hwnd, sx, sy);
                let msg = match button {
                    MouseButton::Left => WM_LBUTTONUP,
                    MouseButton::Right => WM_RBUTTONUP,
                    MouseButton::Other => WM_MBUTTONUP,
                };
                let _ = unsafe { PostMessageW(Some(target), msg, WPARAM(0), lparam) };
                BackgroundInputResult::Delivered
            }
            InputEvent::MouseMove { .. } => {
                let Some((sx, sy)) = screen_point else {
                    return BackgroundInputResult::Delivered;
                };
                let (target, lparam) = resolve_pointer_child(top_hwnd, sx, sy);
                let _ = unsafe { PostMessageW(Some(target), WM_MOUSEMOVE, WPARAM(0), lparam) };
                BackgroundInputResult::Delivered
            }
            InputEvent::Scroll { value } => {
                let Some((sx, sy)) = screen_point else {
                    return BackgroundInputResult::Unsupported("Missing screen coordinate for background scroll");
                };
                let (target, _) = resolve_pointer_child(top_hwnd, sx, sy);
                let wheel_delta = value
                    .delta_y
                    .saturating_mul(120)
                    .clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
                if wheel_delta != 0 {
                    let wparam = WPARAM((wheel_delta as u16 as usize) << 16);
                    let lparam = LPARAM((((sy as i16 as u16 as usize) << 16) | (sx as i16 as u16 as usize)) as isize);
                    let _ = unsafe { PostMessageW(Some(target), WM_MOUSEWHEEL, wparam, lparam) };
                }
                BackgroundInputResult::Delivered
            }
            InputEvent::MouseDrag { .. } | InputEvent::FlagsChanged { .. } => {
                BackgroundInputResult::Unsupported("Drags and modifier chords are not supported in Background mode")
            }
        }
    }
}

fn resolve_text_child(top_hwnd: HWND) -> HWND {
    unsafe {
        if let Ok(edit) = FindWindowExW(Some(top_hwnd), None, w!("Edit"), None)
            && !edit.is_invalid()
        {
            return edit;
        }
        if let Ok(rich) = FindWindowExW(Some(top_hwnd), None, w!("RichEditD2DPT"), None)
            && !rich.is_invalid()
        {
            return rich;
        }
    }
    top_hwnd
}

fn resolve_pointer_child(top_hwnd: HWND, screen_x: i32, screen_y: i32) -> (HWND, LPARAM) {
    let mut top_pt = POINT { x: screen_x, y: screen_y };
    let _ = unsafe { ScreenToClient(top_hwnd, &mut top_pt) };
    let child = unsafe { ChildWindowFromPointEx(top_hwnd, top_pt, CWP_SKIPINVISIBLE | CWP_SKIPDISABLED) };
    let target = if !child.is_invalid() { child } else { top_hwnd };
    let mut client_pt = POINT { x: screen_x, y: screen_y };
    let _ = unsafe { ScreenToClient(target, &mut client_pt) };
    let lparam = LPARAM((((client_pt.y as i16 as u16 as usize) << 16) | (client_pt.x as i16 as u16 as usize)) as isize);
    (target, lparam)
}
