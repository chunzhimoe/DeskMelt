//! Honest 3-mode independent input policy, deterministic app compatibility classifier, and local-user coexistence
//! guard (`Packages/DeskMeltKit/Sources/DMInput/InputIsolationPolicy.swift`).
//!
//! Enforces strict **zero silent degradation**: `DeviceInputMode::Background` NEVER silently falls back to global
//! `SendInput` / `CGEvent.post(.cghidEventTap)` cursor or focus hijacking.

use serde::{Deserialize, Serialize};

use crate::device_permissions::DeviceInputMode;

/// Compatibility tier of a remote application for background (non-focus-stealing) input delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppInputSupportTier {
    /// Supports semantic AX/UIA actions (`AXPress`, `Invoke`, `Value`) without stealing focus, while raw pointer/key
    /// injection requires explicit `Compatible` mode.
    SemanticSupported,
    /// Classic Win32 / simple native apps (e.g. Notepad, TextEdit, Calculator) that accept targeted background
    /// message/event delivery (`PostMessageW` / `CGEvent.postToPid`) for plain text/keys/clicks/scrolls.
    BackgroundExperimental,
    /// Raw-input, Chromium/Electron, Office, CAD, Pro media, or elevated/UIPI apps that require `Compatible` mode
    /// for interactive pointer/keyboard input.
    CompatibleOnly,
}

/// High-level category of an incoming remote input or control event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputEventCategory {
    SemanticAction,
    PlainText,
    PlainKey,
    ModifierChord,
    MouseClick,
    MouseDrag,
    Scroll,
    ImeSwitch,
    WindowLifecycle,
}

/// Authoritative server-side dispatch decision for one remote input event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputDispatchDecision {
    ExecuteBackgroundSemantic,
    ExecuteBackgroundTargeted,
    ExecuteCompatibleGlobal,
    YieldToLocalUser,
    RejectReadOnly,
    RejectUnsupportedInBackground,
}

const COMPATIBLE_ONLY_WINDOW_CLASSES: &[&str] = &[
    "chrome_widgetwin_1",
    "chrome_widgetwin_0",
    "applicationframewindow",
    "mozillawindowclass",
    "opusapp",
    "xlmain",
    "pptframeclass",
];

const COMPATIBLE_ONLY_APP_TOKENS: &[&str] = &[
    "chrome",
    "chromium",
    "msedge",
    "edgemac",
    "electron",
    "code",
    "vscode",
    "acad",
    "autocad",
    "sldworks",
    "solidworks",
    "photoshop",
    "winword",
    "word",
    "excel",
    "powerpnt",
    "powerpoint",
    "xcode",
    "finalcut",
    "safari",
    "firefox",
];

const BACKGROUND_EXPERIMENTAL_WINDOW_CLASSES: &[&str] = &[
    "notepad",
    "edit",
    "richeditd2dpt",
    "calcframe",
];

const BACKGROUND_EXPERIMENTAL_APP_TOKENS: &[&str] = &[
    "notepad",
    "textedit",
    "calculator",
    "calc",
];

fn ascii_alnum_tokens(lower: &str) -> Vec<&str> {
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|tok| !tok.is_empty())
        .collect()
}

/// Classifies an application's background-input compatibility tier from its normalized app identifier, optional
/// native window class name, and elevation/UIPI status.
pub fn classify_app_compatibility(
    app_id: &str,
    window_class: Option<&str>,
    is_elevated: bool,
) -> AppInputSupportTier {
    if is_elevated {
        return AppInputSupportTier::CompatibleOnly;
    }

    let id = app_id.trim().to_ascii_lowercase();
    let class = window_class.unwrap_or("").trim().to_ascii_lowercase();

    if COMPATIBLE_ONLY_WINDOW_CLASSES.iter().any(|c| class == *c) {
        return AppInputSupportTier::CompatibleOnly;
    }

    let tokens = ascii_alnum_tokens(&id);
    if id.contains("final cut")
        || tokens
            .iter()
            .any(|tok| COMPATIBLE_ONLY_APP_TOKENS.contains(tok))
    {
        return AppInputSupportTier::CompatibleOnly;
    }

    if BACKGROUND_EXPERIMENTAL_WINDOW_CLASSES.iter().any(|c| class == *c)
        || tokens
            .iter()
            .any(|tok| BACKGROUND_EXPERIMENTAL_APP_TOKENS.contains(tok))
    {
        return AppInputSupportTier::BackgroundExperimental;
    }

    AppInputSupportTier::SemanticSupported
}

// parity: P-input-isolation
/// Evaluates the exact input dispatch decision for `(mode, event, tier, local_user_active)`.
///
/// Guarantees:
/// - `ReadOnly` ALWAYS returns `RejectReadOnly`.
/// - `Background` NEVER returns `ExecuteCompatibleGlobal` (zero silent degradation).
/// - `Compatible` yields (`YieldToLocalUser`) whenever the local physical user is actively interacting.
pub fn decide_input_dispatch(
    mode: DeviceInputMode,
    event: InputEventCategory,
    tier: AppInputSupportTier,
    local_user_active: bool,
) -> InputDispatchDecision {
    match mode {
        DeviceInputMode::ReadOnly => InputDispatchDecision::RejectReadOnly,
        DeviceInputMode::Compatible => {
            if local_user_active {
                InputDispatchDecision::YieldToLocalUser
            } else {
                InputDispatchDecision::ExecuteCompatibleGlobal
            }
        }
        DeviceInputMode::Background => match event {
            InputEventCategory::SemanticAction | InputEventCategory::WindowLifecycle => {
                InputDispatchDecision::ExecuteBackgroundSemantic
            }
            InputEventCategory::PlainText
            | InputEventCategory::PlainKey
            | InputEventCategory::MouseClick
            | InputEventCategory::Scroll => {
                if tier == AppInputSupportTier::BackgroundExperimental {
                    InputDispatchDecision::ExecuteBackgroundTargeted
                } else {
                    InputDispatchDecision::RejectUnsupportedInBackground
                }
            }
            InputEventCategory::ModifierChord
            | InputEventCategory::MouseDrag
            | InputEventCategory::ImeSwitch => InputDispatchDecision::RejectUnsupportedInBackground,
        },
    }
}

/// Default cooldown window (1.5 s) during which Compatible-mode remote input yields after local physical input.
pub const DEFAULT_YIELD_WINDOW_MS: u64 = 1_500;
/// Maximum timestamp skew between our own `SendInput`/`CGEvent` call and OS `GetLastInputInfo` echo.
pub const DEFAULT_SELF_ECHO_TOLERANCE_MS: u64 = 80;

/// Pure cooldown tracker distinguishing external local physical user input from our own recent injected input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalActivityGuard {
    yield_window_ms: u64,
    self_echo_tolerance_ms: u64,
    last_self_injected_ms: Option<u64>,
    last_external_activity_ms: Option<u64>,
}

impl Default for LocalActivityGuard {
    fn default() -> Self {
        Self::new(DEFAULT_YIELD_WINDOW_MS, DEFAULT_SELF_ECHO_TOLERANCE_MS)
    }
}

impl LocalActivityGuard {
    pub fn new(yield_window_ms: u64, self_echo_tolerance_ms: u64) -> Self {
        Self {
            yield_window_ms,
            self_echo_tolerance_ms,
            last_self_injected_ms: None,
            last_external_activity_ms: None,
        }
    }

    /// Records the monotonic timestamp (in ms) when the server itself injected input.
    pub fn note_self_injected(&mut self, now_ms: u64) {
        self.last_self_injected_ms = Some(now_ms);
    }

    /// Explicitly records confirmed local physical user input at `now_ms`, overriding any recent self-injection.
    pub fn record_local_activity(&mut self, now_ms: u64) {
        self.last_external_activity_ms = Some(now_ms);
    }

    /// Observes the OS-reported last input timestamp (`GetLastInputInfo` / HID idle time) at `now_ms`.
    /// Returns `true` if remote Compatible-mode input should yield to the active local user.
    pub fn observe_os_last_input(&mut self, os_last_input_ms: u64, now_ms: u64) -> bool {
        let is_self_echo = self.last_self_injected_ms.is_some_and(|self_ts| {
            os_last_input_ms <= self_ts || os_last_input_ms - self_ts <= self.self_echo_tolerance_ms
        });
        if !is_self_echo {
            let previous = self.last_external_activity_ms.unwrap_or(0);
            if os_last_input_ms >= previous {
                self.last_external_activity_ms = Some(os_last_input_ms);
            }
        }
        self.is_local_user_active(now_ms)
    }

    /// Returns `true` while external local user input occurred within `yield_window_ms` of `now_ms`.
    pub fn is_local_user_active(&self, now_ms: u64) -> bool {
        self.last_external_activity_ms
            .is_some_and(|last| now_ms < last || now_ms - last < self.yield_window_ms)
    }

    pub fn yield_window_ms(&self) -> u64 {
        self.yield_window_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_representative_apps_and_elevated_windows() {
        assert_eq!(
            classify_app_compatibility("win.notepad.12345678", Some("Notepad"), true),
            AppInputSupportTier::CompatibleOnly
        );
        for (id, class) in [
            ("com.google.Chrome", Some("Chrome_WidgetWin_1")),
            ("win.msedge.abcdef01", Some("Chrome_WidgetWin_1")),
            ("com.microsoft.VSCode", None),
            ("win.code.11112222", None),
            ("win.acad.33334444", None),
            ("win.sldworks.55556666", None),
            ("com.adobe.Photoshop", None),
            ("win.winword.77778888", None),
            ("win.excel.99990000", None),
            ("win.powerpnt.aaaa1111", None),
            ("com.apple.dt.Xcode", None),
            ("com.apple.FinalCut", None),
            ("com.apple.Safari", None),
            ("org.mozilla.firefox", None),
            ("win.uwp.app", Some("ApplicationFrameWindow")),
        ] {
            assert_eq!(
                classify_app_compatibility(id, class, false),
                AppInputSupportTier::CompatibleOnly,
                "expected CompatibleOnly for ({id}, {class:?})"
            );
        }

        for (id, class) in [
            ("win.notepad.12345678", Some("Notepad")),
            ("com.apple.TextEdit", None),
            ("com.apple.calculator", None),
            ("win.calc.deadbeef", None),
        ] {
            assert_eq!(
                classify_app_compatibility(id, class, false),
                AppInputSupportTier::BackgroundExperimental,
                "expected BackgroundExperimental for ({id}, {class:?})"
            );
        }

        assert_eq!(
            classify_app_compatibility("com.example.CustomTool", Some("MyCustomClass"), false),
            AppInputSupportTier::SemanticSupported
        );
    }

    #[test]
    fn enforces_zero_silent_degradation_and_local_activity_yield() {
        // ReadOnly always rejects.
        for event in [
            InputEventCategory::SemanticAction,
            InputEventCategory::PlainText,
            InputEventCategory::MouseClick,
            InputEventCategory::WindowLifecycle,
        ] {
            assert_eq!(
                decide_input_dispatch(DeviceInputMode::ReadOnly, event, AppInputSupportTier::BackgroundExperimental, false),
                InputDispatchDecision::RejectReadOnly
            );
        }

        // Background mode NEVER degrades to ExecuteCompatibleGlobal.
        for tier in [
            AppInputSupportTier::SemanticSupported,
            AppInputSupportTier::BackgroundExperimental,
            AppInputSupportTier::CompatibleOnly,
        ] {
            for event in [
                InputEventCategory::SemanticAction,
                InputEventCategory::PlainText,
                InputEventCategory::PlainKey,
                InputEventCategory::ModifierChord,
                InputEventCategory::MouseClick,
                InputEventCategory::MouseDrag,
                InputEventCategory::Scroll,
                InputEventCategory::ImeSwitch,
                InputEventCategory::WindowLifecycle,
            ] {
                let decision = decide_input_dispatch(DeviceInputMode::Background, event, tier, false);
                assert_ne!(decision, InputDispatchDecision::ExecuteCompatibleGlobal);
            }
        }

        // Background experimental apps permit targeted delivery for plain events, not chords/drags/IME.
        assert_eq!(
            decide_input_dispatch(
                DeviceInputMode::Background,
                InputEventCategory::PlainText,
                AppInputSupportTier::BackgroundExperimental,
                false
            ),
            InputDispatchDecision::ExecuteBackgroundTargeted
        );
        assert_eq!(
            decide_input_dispatch(
                DeviceInputMode::Background,
                InputEventCategory::ModifierChord,
                AppInputSupportTier::BackgroundExperimental,
                false
            ),
            InputDispatchDecision::RejectUnsupportedInBackground
        );
        assert_eq!(
            decide_input_dispatch(
                DeviceInputMode::Background,
                InputEventCategory::PlainText,
                AppInputSupportTier::CompatibleOnly,
                false
            ),
            InputDispatchDecision::RejectUnsupportedInBackground
        );

        // Compatible mode yields when local user is active.
        assert_eq!(
            decide_input_dispatch(
                DeviceInputMode::Compatible,
                InputEventCategory::MouseClick,
                AppInputSupportTier::CompatibleOnly,
                true
            ),
            InputDispatchDecision::YieldToLocalUser
        );
        assert_eq!(
            decide_input_dispatch(
                DeviceInputMode::Compatible,
                InputEventCategory::MouseClick,
                AppInputSupportTier::CompatibleOnly,
                false
            ),
            InputDispatchDecision::ExecuteCompatibleGlobal
        );
    }

    #[test]
    fn local_activity_guard_ignores_self_echo_and_yields_during_cooldown() {
        let mut guard = LocalActivityGuard::default();
        guard.note_self_injected(10_000);
        // Echo from our own SendInput 25ms later must NOT trigger local-user yield.
        assert!(!guard.observe_os_last_input(10_025, 10_030));

        // External user movement at 10_500 triggers 1500ms yield window.
        assert!(guard.observe_os_last_input(10_500, 10_510));
        assert!(guard.is_local_user_active(11_999));
        assert!(!guard.is_local_user_active(12_000));
    }
}
