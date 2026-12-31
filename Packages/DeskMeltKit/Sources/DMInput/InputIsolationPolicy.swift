import Foundation

/// Input delivery mode granted to a trusted client device.
///
/// EasyApp enforces three explicit, transparent modes with **zero silent downgrade**:
/// - `readOnly`: strictly view-only; every remote input/action request is rejected server-side.
/// - `background`: independent background operation (Layer 1A semantic AX/UIA actions + Layer 1B
///   experimental targeted delivery for whitelisted classic apps). Unsupported events are explicitly
///   rejected rather than silently falling back to global cursor/focus hijacking.
/// - `compatible`: full global input delivery (`CGEvent`/HID on macOS, `SendInput` on Windows)
///   with a local-user coexistence guard that yields when the local user actively operates the host.
public enum DeviceInputMode: String, Codable, Sendable, Equatable, Hashable, CaseIterable {
    case readOnly = "read_only"
    case background = "background"
    case compatible = "compatible"
}

/// Compatibility classification for how an application responds to background (non-foreground) input.
public enum AppInputSupportTier: String, Codable, Sendable, Equatable, Hashable, CaseIterable {
    /// Semantic Accessibility / UI Automation actions and window lifecycle operations work without
    /// foreground focus stealing; raw pointer/keyboard input requires explicit Compatible mode.
    case semanticSupported = "semantic_supported"
    /// Classic native apps where experimental targeted background input (`CGEvent.postToPid` /
    /// `PostMessageW`) works for plain text, plain keys, basic clicks, and scroll.
    case backgroundExperimental = "background_experimental"
    /// Elevated/UIPI, Chromium/Electron, Office, CAD, and pro-media apps that require foreground
    /// global input (Compatible mode) for raw pointer/keyboard interaction.
    case compatibleOnly = "compatible_only"
}

/// High-level category of a remote input request used by the 3-mode dispatch policy.
public enum InputEventCategory: String, Codable, Sendable, Equatable, Hashable, CaseIterable {
    case semanticAction = "semantic_action"
    case plainText = "plain_text"
    case plainKey = "plain_key"
    case modifierChord = "modifier_chord"
    case mouseClick = "mouse_click"
    case mouseDrag = "mouse_drag"
    case scroll = "scroll"
    case imeSwitch = "ime_switch"
    case windowLifecycle = "window_lifecycle"
}

/// Deterministic routing outcome returned by `InputIsolationPolicy.decideInputDispatch`.
public enum InputDispatchDecision: String, Codable, Sendable, Equatable, Hashable, CaseIterable {
    case executeBackgroundSemantic = "execute_background_semantic"
    case executeBackgroundTargeted = "execute_background_targeted"
    case executeCompatibleGlobal = "execute_compatible_global"
    case yieldToLocalUser = "yield_to_local_user"
    case rejectReadOnly = "reject_read_only"
    case rejectUnsupportedInBackground = "reject_unsupported_in_background"
}

// parity: P-input-isolation
/// Shared cross-platform 3-mode input isolation policy, app compatibility classifier,
/// and strict zero-silent-downgrade dispatcher.
public enum InputIsolationPolicy {
    private static let compatibleOnlyWindowClasses: Set<String> = [
        "chrome_widgetwin_1",
        "chrome_widgetwin_0",
        "applicationframewindow",
        "mozillawindowclass",
        "opusapp",
        "xlmain",
        "pptframeclass",
    ]

    private static let compatibleOnlyAppTokens: Set<String> = [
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
    ]

    private static let backgroundExperimentalAppTokens: Set<String> = [
        "notepad",
        "textedit",
        "calculator",
        "calc",
    ]

    private static let backgroundExperimentalWindowClasses: Set<String> = [
        "notepad",
        "edit",
        "richeditd2dpt",
        "calcframe",
    ]

    /// Classifies an application's background-input support tier deterministically.
    ///
    /// Rules (in precedence order):
    /// 1. Elevated/UIPI windows are always `.compatibleOnly`.
    /// 2. Known raw-input / Chromium / Electron / Office / CAD / pro-media apps or window classes
    ///    are `.compatibleOnly`.
    /// 3. Classic native text/calculator apps are `.backgroundExperimental`.
    /// 4. All other applications default to `.semanticSupported`.
    public static func classifyAppCompatibility(
        appIdentifier: String,
        windowClass: String? = nil,
        isElevated: Bool = false
    ) -> AppInputSupportTier {
        if isElevated {
            return .compatibleOnly
        }
        let appLower = appIdentifier.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let classLower = (windowClass ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()

        if !classLower.isEmpty && compatibleOnlyWindowClasses.contains(classLower) {
            return .compatibleOnly
        }

        let tokens = identifierTokens(appLower)
        if tokens.contains(where: { compatibleOnlyAppTokens.contains($0) }) || appLower.contains("final cut") {
            return .compatibleOnly
        }

        if tokens.contains(where: { backgroundExperimentalAppTokens.contains($0) })
            || (!classLower.isEmpty && backgroundExperimentalWindowClasses.contains(classLower))
        {
            return .backgroundExperimental
        }

        return .semanticSupported
    }

    /// Decides how a remote input event must be routed given the device's `DeviceInputMode`,
    /// the event category, the target app's compatibility tier, and whether the local host user
    /// is currently active.
    ///
    /// Guarantee: `.background` mode NEVER returns `.executeCompatibleGlobal` (zero silent downgrade).
    public static func decideInputDispatch(
        mode: DeviceInputMode,
        event: InputEventCategory,
        tier: AppInputSupportTier,
        localUserActive: Bool
    ) -> InputDispatchDecision {
        switch mode {
        case .readOnly:
            return .rejectReadOnly

        case .compatible:
            return localUserActive ? .yieldToLocalUser : .executeCompatibleGlobal

        case .background:
            switch event {
            case .semanticAction, .windowLifecycle:
                return .executeBackgroundSemantic
            case .plainText, .plainKey, .mouseClick, .scroll:
                return tier == .backgroundExperimental
                    ? .executeBackgroundTargeted
                    : .rejectUnsupportedInBackground
            case .modifierChord, .mouseDrag, .imeSwitch:
                return .rejectUnsupportedInBackground
            }
        }
    }

    /// Classifies a wire `InputEvent` into an `InputEventCategory` for 3-mode routing.
    public static func categorize(_ event: InputEvent) -> InputEventCategory {
        switch event {
        case .text:
            return .plainText
        case .mouseDown, .mouseUp, .mouseMove:
            return .mouseClick
        case .mouseDrag:
            return .mouseDrag
        case .scroll:
            return .scroll
        case .key(let keyCode, _, _, let modifiers):
            if isImeSwitchKeyCode(keyCode) {
                return .imeSwitch
            }
            if hasNonShiftModifier(modifiers) {
                return .modifierChord
            }
            return .plainKey
        case .flagsChanged(let keyCode, let modifiers):
            if isImeSwitchKeyCode(keyCode) {
                return .imeSwitch
            }
            // Shift (0x38 / 0x3C) and Caps Lock (0x39) accompany plain keys; Command/Control/Option form chords.
            if keyCode == 0x38 || keyCode == 0x3C || keyCode == 0x39 {
                return .plainKey
            }
            if hasNonShiftModifier(modifiers) || ModifierKey.mask(forKeyCode: keyCode) != nil {
                return .modifierChord
            }
            return .plainKey
        }
    }

    private static func isImeSwitchKeyCode(_ keyCode: UInt16) -> Bool {
        keyCode == JISKeyCode.eisu
            || keyCode == JISKeyCode.kana
            || keyCode == JISKeyCode.henkan
            || keyCode == JISKeyCode.muhenkan
            || keyCode == JISKeyCode.katakanaHiragana
            || keyCode == JISKeyCode.inputMethodToggle
    }

    private static func hasNonShiftModifier(_ modifiers: UInt64) -> Bool {
        // CGEventFlags: Control (1 << 18), Alternate/Option (1 << 19), Command (1 << 20).
        let chordMask: UInt64 = (1 << 18) | (1 << 19) | (1 << 20)
        return (modifiers & chordMask) != 0
    }

    private static func identifierTokens(_ lowercased: String) -> [String] {
        var result: [String] = []
        var current = ""
        for scalar in lowercased.unicodeScalars {
            let isAsciiAlnum = (scalar.value >= 0x30 && scalar.value <= 0x39)
                || (scalar.value >= 0x61 && scalar.value <= 0x7A)
            if isAsciiAlnum {
                current.unicodeScalars.append(scalar)
            } else if !current.isEmpty {
                result.append(current)
                current = ""
            }
        }
        if !current.isEmpty {
            result.append(current)
        }
        return result
    }
}

/// Pure, clock-injected cooldown tracker that distinguishes physical local-user host input
/// from our own recently injected remote events so Compatible mode yields cleanly without
/// cursor/keyboard tug-of-war.
public struct LocalActivityGuard: Sendable, Equatable {
    public static let defaultYieldWindowMs: UInt64 = 1500
    public static let defaultSelfInjectionToleranceMs: UInt64 = 120

    public let yieldWindowMs: UInt64
    public let selfInjectionToleranceMs: UInt64
    public private(set) var lastSelfInjectedMs: UInt64?
    public private(set) var lastLocalActivityMs: UInt64?

    public init(
        yieldWindowMs: UInt64 = defaultYieldWindowMs,
        selfInjectionToleranceMs: UInt64 = defaultSelfInjectionToleranceMs
    ) {
        self.yieldWindowMs = yieldWindowMs
        self.selfInjectionToleranceMs = selfInjectionToleranceMs
    }

    /// Records the timestamp (in monotonic milliseconds) of an event injected by the server itself.
    public mutating func recordSelfInjection(atMs nowMs: UInt64) {
        if let existing = lastSelfInjectedMs {
            lastSelfInjectedMs = max(existing, nowMs)
        } else {
            lastSelfInjectedMs = nowMs
        }
    }

    /// Explicitly marks external local user input (e.g. detected physical pointer jump).
    public mutating func recordLocalActivity(atMs nowMs: UInt64) {
        if let existing = lastLocalActivityMs {
            lastLocalActivityMs = max(existing, nowMs)
        } else {
            lastLocalActivityMs = nowMs
        }
    }

    /// Feeds the OS's reported timestamp of the most recent system input (`lastInputMs`) at `nowMs`.
    /// Ignores timestamps attributable to our own recent injection within `selfInjectionToleranceMs`.
    /// Returns `true` if the local user is currently active within `yieldWindowMs`.
    @discardableResult
    public mutating func observeSystemInput(lastInputMs: UInt64, nowMs: UInt64) -> Bool {
        let isOwnInjection: Bool
        if let selfMs = lastSelfInjectedMs {
            if lastInputMs <= selfMs {
                isOwnInjection = true
            } else {
                isOwnInjection = (lastInputMs - selfMs) <= selfInjectionToleranceMs
            }
        } else {
            isOwnInjection = false
        }

        if !isOwnInjection {
            recordLocalActivity(atMs: lastInputMs)
        }
        return isLocalUserActive(atMs: nowMs)
    }

    /// Whether remote Compatible-mode input should currently yield to the local host user.
    public func isLocalUserActive(atMs nowMs: UInt64) -> Bool {
        guard let localMs = lastLocalActivityMs else { return false }
        if nowMs < localMs { return true }
        return (nowMs - localMs) < yieldWindowMs
    }

    /// Milliseconds remaining in the active yield cooldown, or `0` when remote input may proceed.
    public func remainingYieldMs(atMs nowMs: UInt64) -> UInt64 {
        guard let localMs = lastLocalActivityMs else { return 0 }
        if nowMs < localMs { return yieldWindowMs }
        let elapsed = nowMs - localMs
        return elapsed < yieldWindowMs ? (yieldWindowMs - elapsed) : 0
    }
}
