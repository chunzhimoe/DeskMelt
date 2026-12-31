import AppKit
@preconcurrency import ApplicationServices
import DMInput
import DMProtocol
import Foundation
import os
import Synchronization

/// Explicit outcome of a Layer 1A / Layer 1B background input attempt.
/// Background mode NEVER silently downgrades to `.cghidEventTap` or foreground activation.
enum BackgroundInputResult: Sendable, Equatable {
    case deliveredSemantic
    case deliveredTargeted
    case ignoredNoOp
    case unsupported(reason: String)
    case failed(reason: String)
}

/// Executes remote actions in **Background (Independent)** mode on macOS without stealing foreground
/// focus or moving the local user's hardware cursor:
/// - **Layer 1A**: Direct `AXUIElement` actions (`AXPress`, `AXValue`, menu actions) without
///   `AXWindowController.activate` / `activateAndRun`.
/// - **Layer 1B**: Targeted `CGEvent.postToPid(pid)` (plain text, plain keys, scroll) and
///   AX hit-test click (`AXUIElementCopyElementAtPosition` -> `kAXPressAction`) ONLY when
///   `InputIsolationPolicy.decideInputDispatch` returns `.executeBackgroundTargeted`.
///
/// Guarantee: NEVER posts to `.cghidEventTap` and NEVER activates/raises the target application.
final class BackgroundInputInjector: @unchecked Sendable {
    private static let logger = Logger(subsystem: "com.dmng.deskmelt.DeskMeltServer", category: "background-input")
    private static let axTimeoutSeconds: Float = 0.25

    /// Private event source so targeted events never disturb the local HID modifier/pointer state.
    private let source: CGEventSource?

    init() {
        source = CGEventSource(stateID: .privateState)
    }

    // MARK: - Layer 1A: Semantic Accessibility Actions (Zero Focus Steal)

    /// Executes an `ElementAction` directly on an `AXUIElement` without activating the app or window.
    static func performSemanticAction(_ action: ElementAction, on element: AXUIElement) -> String? {
        ElementTreeReader.perform(action, on: element)
    }

    /// Presses a remote app's menu item directly through Accessibility without activating the app.
    @discardableResult
    static func pressMenuItem(processID: pid_t, path: [MenuPathElement]) -> Bool {
        MenuBarExtractor.press(processID: processID, path: path)
    }

    // MARK: - Layer 1B: Targeted Background Delivery (Zero Silent Downgrade)

    /// Dispatches a wire `InputEvent` strictly under `.background` isolation rules.
    func handle(
        _ event: InputEvent,
        for target: InputInjector.Target,
        appIdentifier: String,
        isElevated: Bool = false
    ) -> BackgroundInputResult {
        if target.displayFrame != nil {
            return .unsupported(reason: "Whole-display streams require Compatible input mode (background mode cannot target a specific application).")
        }

        // Hover movement does not perform an action; ignoring it avoids cursor hijack and error spam.
        if case .mouseMove = event {
            return .ignoredNoOp
        }

        let tier = InputIsolationPolicy.classifyAppCompatibility(
            appIdentifier: appIdentifier,
            windowClass: nil,
            isElevated: isElevated
        )
        let category = InputIsolationPolicy.categorize(event)
        let decision = InputIsolationPolicy.decideInputDispatch(
            mode: .background,
            event: category,
            tier: tier,
            localUserActive: false
        )

        guard decision == .executeBackgroundTargeted else {
            let reason = "Event '\(category.rawValue)' is unsupported in Background mode for '\(appIdentifier.isEmpty ? "unknown" : appIdentifier)' (tier: \(tier.rawValue)); switch this device to Compatible mode for global input."
            Self.logger.notice("\(reason, privacy: .public)")
            return .unsupported(reason: reason)
        }

        switch event {
        case .text(let text):
            return postTargetedUnicode(text, to: target.processID)
        case .key(let keyCode, let isDown, let isRepeat, let modifiers):
            return postTargetedKey(keyCode, isDown: isDown, isRepeat: isRepeat, modifiers: modifiers, to: target.processID)
        case .flagsChanged(let keyCode, let modifiers):
            guard ModifierKey.mask(forKeyCode: keyCode) != nil else { return .ignoredNoOp }
            let isDown = ModifierKey.isDown(keyCode: keyCode, modifiers: modifiers)
            return postTargetedKey(keyCode, isDown: isDown, isRepeat: false, modifiers: modifiers, to: target.processID)
        case .mouseDown(let button, let position, _, _):
            return performBackgroundAXClick(button: button, at: position, for: target)
        case .mouseUp:
            // Click press was already delivered semantically via AX on mouseDown.
            return .ignoredNoOp
        case .scroll(let scroll):
            return postTargetedScroll(scroll, for: target)
        case .mouseMove:
            return .ignoredNoOp
        case .mouseDrag:
            return .unsupported(reason: "Mouse dragging requires Compatible input mode.")
        }
    }

    private func postTargetedUnicode(_ text: String, to pid: pid_t) -> BackgroundInputResult {
        for chunk in UnicodeTyping.chunks(of: text, maximumUnits: UnicodeTyping.maximumUnitsPerEvent) {
            let units = Array(chunk.utf16)
            for isDown in [true, false] {
                guard let cgEvent = CGEvent(keyboardEventSource: source, virtualKey: 0, keyDown: isDown) else {
                    return .failed(reason: "Failed to construct targeted CGEvent for Unicode text.")
                }
                cgEvent.keyboardSetUnicodeString(stringLength: units.count, unicodeString: units)
                SyntheticTextEvent.mark(cgEvent)
                cgEvent.postToPid(pid)
            }
            Thread.sleep(forTimeInterval: 0.005)
        }
        return .deliveredTargeted
    }

    private func postTargetedKey(
        _ keyCode: UInt16,
        isDown: Bool,
        isRepeat: Bool,
        modifiers: UInt64,
        to pid: pid_t
    ) -> BackgroundInputResult {
        guard let cgEvent = CGEvent(keyboardEventSource: source, virtualKey: keyCode, keyDown: isDown) else {
            return .failed(reason: "Failed to construct targeted keyboard CGEvent.")
        }
        // Only non-chord flags (e.g. Shift / CapsLock) reach this path after decideInputDispatch.
        cgEvent.flags = CGEventFlags(rawValue: modifiers)
        if isRepeat {
            cgEvent.setIntegerValueField(.keyboardEventAutorepeat, value: 1)
        }
        cgEvent.postToPid(pid)
        return .deliveredTargeted
    }

    private func postTargetedScroll(_ scroll: Scroll, for target: InputInjector.Target) -> BackgroundInputResult {
        guard let window = AXWindowController.element(
            windowID: target.windowID,
            processID: target.processID,
            frameHint: target.frameHint
        ),
            let frame = AXWindowController.frame(of: window)
        else {
            return .failed(reason: "Target window is unavailable in Accessibility for background scroll.")
        }
        let point = CoordinateMapper.globalPoint(scroll.position, in: frame)
        guard let cgEvent = CGEvent(
            scrollWheelEvent2Source: source,
            units: scroll.isContinuous ? .pixel : .line,
            wheelCount: 2,
            wheel1: scroll.deltaY,
            wheel2: scroll.deltaX,
            wheel3: 0
        ) else {
            return .failed(reason: "Failed to construct targeted scroll CGEvent.")
        }
        cgEvent.location = point
        cgEvent.flags = CGEventFlags(rawValue: scroll.modifiers)
        cgEvent.setIntegerValueField(.scrollWheelEventIsContinuous, value: scroll.isContinuous ? 1 : 0)
        cgEvent.setIntegerValueField(.scrollWheelEventScrollPhase, value: scroll.scrollPhase)
        cgEvent.setIntegerValueField(.scrollWheelEventMomentumPhase, value: scroll.momentumPhase)
        cgEvent.postToPid(target.processID)
        return .deliveredTargeted
    }

    /// Performs a hit-test click purely through Accessibility (`AXUIElementCopyElementAtPosition` ->
    /// `kAXPressAction` / `kAXShowMenuAction` / `kAXFocusedAttribute`) without moving the cursor or
    /// raising the target window. Never falls back to `.cghidEventTap`.
    private func performBackgroundAXClick(
        button: MouseButton,
        at position: NormalizedPoint,
        for target: InputInjector.Target
    ) -> BackgroundInputResult {
        guard AXWindowController.isTrusted else {
            return .failed(reason: "Accessibility permission is required for background AX clicks.")
        }
        guard let window = AXWindowController.element(
            windowID: target.windowID,
            processID: target.processID,
            frameHint: target.frameHint
        ),
            let frame = AXWindowController.frame(of: window)
        else {
            return .failed(reason: "Target window is no longer available in Accessibility.")
        }
        let point = CoordinateMapper.globalPoint(position, in: frame)
        let appElement = AXUIElementCreateApplication(target.processID)
        AXUIElementSetMessagingTimeout(appElement, Self.axTimeoutSeconds)

        var hitElement: AXUIElement?
        guard AXUIElementCopyElementAtPosition(appElement, Float(point.x), Float(point.y), &hitElement) == .success,
              let hitElement
        else {
            return .unsupported(reason: "No accessible UI element at the clicked position for background click; switch to Compatible mode for raw pointer input.")
        }
        AXUIElementSetMessagingTimeout(hitElement, Self.axTimeoutSeconds)

        switch button {
        case .left:
            if AXUIElementPerformAction(hitElement, kAXPressAction as CFString) == .success {
                return .deliveredSemantic
            }
            if AXUIElementSetAttributeValue(hitElement, kAXFocusedAttribute as CFString, kCFBooleanTrue) == .success {
                return .deliveredSemantic
            }
            return .unsupported(reason: "Target control does not support background AXPress/AXFocused; switch to Compatible mode for raw pointer input.")
        case .right:
            if AXUIElementPerformAction(hitElement, kAXShowMenuAction as CFString) == .success {
                return .deliveredSemantic
            }
            return .unsupported(reason: "Target control does not support background context menu (AXShowMenu); switch to Compatible mode.")
        case .other:
            return .unsupported(reason: "Middle/auxiliary mouse buttons are unsupported in Background mode; switch to Compatible mode.")
        }
    }
}

/// Detects physical local Mac user mouse/keyboard activity via `CGEventSource.secondsSinceLastEventType`
/// and physical cursor displacement, filtering out our own recently injected events through
/// `LocalActivityGuard` so Compatible mode yields cleanly without cursor tug-of-war.
final class LocalActivityMonitor: @unchecked Sendable {
    private static let logger = Logger(subsystem: "com.dmng.deskmelt.DeskMeltServer", category: "coexistence")
    private static let observedEventTypes: [CGEventType] = [
        .mouseMoved,
        .leftMouseDown,
        .rightMouseDown,
        .keyDown,
        .scrollWheel,
    ]
    private static let pointerJumpThresholdPoints: CGFloat = 12.0
    private static let pointerJumpWindowMs: UInt64 = 300

    private struct State: Sendable {
        var guardState: LocalActivityGuard
        var lastPostedPointer: (point: CGPoint, atMs: UInt64)?
        var lastYieldLogMs: UInt64 = 0
    }

    private let state: Mutex<State>

    init(
        yieldWindowMs: UInt64 = LocalActivityGuard.defaultYieldWindowMs,
        selfInjectionToleranceMs: UInt64 = LocalActivityGuard.defaultSelfInjectionToleranceMs
    ) {
        state = Mutex(State(guardState: LocalActivityGuard(
            yieldWindowMs: yieldWindowMs,
            selfInjectionToleranceMs: selfInjectionToleranceMs
        )))
    }

    /// Marks that the server itself just posted a global HID event (so we ignore our own event timestamp).
    func recordSelfInjection(pointer: CGPoint? = nil) {
        let now = Self.nowMs()
        state.withLock { state in
            state.guardState.recordSelfInjection(atMs: now)
            if let pointer {
                state.lastPostedPointer = (pointer, now)
            }
        }
    }

    /// Evaluates whether the local Mac user is actively using the physical mouse or keyboard.
    func isLocalUserActive() -> Bool {
        let now = Self.nowMs()
        let currentPointer = CGEvent(source: nil)?.location
        let minSeconds = Self.secondsSinceLastHIDEvent()

        let (isActive, shouldLogYield, remainingMs) = state.withLock { state -> (Bool, Bool, UInt64) in
            // Detect physical mouse movement even during high-frequency remote streaming.
            if let posted = state.lastPostedPointer,
               let currentPointer,
               now >= posted.atMs,
               (now - posted.atMs) <= Self.pointerJumpWindowMs
            {
                let distance = hypot(currentPointer.x - posted.point.x, currentPointer.y - posted.point.y)
                if distance > Self.pointerJumpThresholdPoints {
                    state.guardState.recordLocalActivity(atMs: now)
                    state.lastPostedPointer = nil
                }
            }

            if let minSeconds {
                let elapsedMs = UInt64(max(0, minSeconds) * 1000.0)
                let lastInputMs = now > elapsedMs ? (now - elapsedMs) : 0
                state.guardState.observeSystemInput(lastInputMs: lastInputMs, nowMs: now)
            }

            let active = state.guardState.isLocalUserActive(atMs: now)
            let remaining = state.guardState.remainingYieldMs(atMs: now)
            let shouldLog = active && (now >= state.lastYieldLogMs + 1500 || state.lastYieldLogMs == 0)
            if shouldLog {
                state.lastYieldLogMs = now
            }
            return (active, shouldLog, remaining)
        }

        if shouldLogYield {
            Self.logger.notice("compatible-mode coexistence guard active: yielding remote input to local Mac user (\(remainingMs) ms remaining)")
        }
        return isActive
    }

    func remainingYieldMs() -> UInt64 {
        let now = Self.nowMs()
        return state.withLock { $0.guardState.remainingYieldMs(atMs: now) }
    }

    private static func secondsSinceLastHIDEvent() -> CFTimeInterval? {
        var minimum: CFTimeInterval?
        for eventType in observedEventTypes {
            let seconds = CGEventSource.secondsSinceLastEventType(.hidSystemState, eventType: eventType)
            guard seconds.isFinite, seconds >= 0 else { continue }
            if let current = minimum {
                minimum = min(current, seconds)
            } else {
                minimum = seconds
            }
        }
        return minimum
    }

    private static func nowMs() -> UInt64 {
        UInt64(max(0, ProcessInfo.processInfo.systemUptime) * 1000.0)
    }
}
