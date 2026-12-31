import AppKit
import ApplicationServices
import CoreGraphics
import Foundation

// EasyApp / DeskMelt macOS Independent-Input Feasibility & Regression Probe
//
// Non-destructive, honest diagnostic tool that:
// 1. Inspects macOS TCC permissions (Accessibility, PostEvent, ListenEvent, ScreenCapture)
//    without ever prompting or attempting to bypass OS security.
// 2. Runs a self-contained in-process background AppKit window probe (`.accessory`, `orderBack(nil)`)
//    to verify that AXUIElement (`AXPress`, `AXValue`) executes on an inactive/unfocused window
//    without moving the host cursor or stealing foreground focus, and measures `CGEvent.postToPid(getpid())`.
// 3. Optionally tests cross-process read-only AX inspection (`--pid <PID> --ax`) and/or targeted
//    background keystroke delivery (`--pid <PID> --post-key`) ONLY when the user explicitly names
//    a target PID AND the corresponding TCC permission is already granted.

struct ProbeOptions {
    var json = false
    var skipSelf = false
    var targetPid: pid_t? = nil
    var testTargetAX = false
    var testTargetPostKey = false
    var showHelp = false
}

func parseArgs(_ args: [String]) -> ProbeOptions {
    var opts = ProbeOptions()
    var i = 1
    while i < args.count {
        switch args[i] {
        case "-h", "--help":
            opts.showHelp = true
        case "--json":
            opts.json = true
        case "--skip-self":
            opts.skipSelf = true
        case "--ax":
            opts.testTargetAX = true
        case "--post-key":
            opts.testTargetPostKey = true
        case "--pid":
            if i + 1 < args.count, let pid = pid_t(args[i + 1]), pid > 0 {
                opts.targetPid = pid
                i += 1
            } else {
                fputs("error: --pid requires a positive integer PID\n", stderr)
                exit(2)
            }
        default:
            fputs("error: unknown argument '\(args[i])' (try --help)\n", stderr)
            exit(2)
        }
        i += 1
    }
    return opts
}

func printHelp() {
    print("""
    EasyApp macOS Independent-Input Probe (non-destructive)

    Usage:
      swiftc tools/input-probe-macos/probe.swift -o /tmp/easyapp-input-probe
      /tmp/easyapp-input-probe [options]

    Options:
      --json             Emit structured JSON report to stdout
      --skip-self        Skip the in-process background AppKit AX/postToPid self-probe
      --pid <PID>        Explicitly specify a harmless target PID (e.g. a scratch TextEdit instance)
      --ax               With --pid: read-only AX window count query (requires Accessibility TCC)
      --post-key         With --pid: send one background key 'a' via CGEvent.postToPid (requires PostEvent TCC)
      -h, --help         Show this help message

    Safety guarantees:
      - Never calls NSApp.activate() or steals focus from your active windows.
      - Never posts global HID events (.cghidEventTap) or moves the system cursor.
      - Never prompts for or bypasses TCC / Accessibility permissions.
    """)
}

struct PointSnapshot: Codable {
    var x: Double
    var y: Double
}

struct FrontmostSnapshot: Codable {
    var name: String
    var bundleID: String
    var pid: Int32
}

struct PermissionsSnapshot: Codable {
    var accessibilityTrusted: Bool
    var postEventAccess: Bool
    var listenEventAccess: Bool
    var screenCaptureAccess: Bool
}

struct SessionSnapshot: Codable {
    var onConsole: Bool?
    var loginDone: Bool?
    var screenLocked: Bool?
}

struct SelfProbeReport: Codable {
    var axWindowsError: Int32
    var axPressError: Int32?
    var axSetValueError: Int32?
    var buttonActionFired: Bool
    var buttonClicks: Int
    var textFieldBefore: String
    var textFieldAfter: String
    var textFieldUpdated: Bool
    var selfPostToPidKeyEvents: Int
    var selfPostToPidScrollEvents: Int
    var targetWasActiveDuringProbe: Bool
    var targetWasKeyDuringProbe: Bool
    var focusUnchanged: Bool
    var cursorUnmoved: Bool
    var invariantsPassed: Bool
}

struct TargetProbeReport: Codable {
    var targetPid: Int32
    var axStatus: String
    var axError: Int32?
    var axWindowCount: Int?
    var postKeyStatus: String
    var focusUnchanged: Bool
    var cursorUnmoved: Bool
}

struct FullReport: Codable {
    var osVersion: String
    var uid: UInt32
    var pid: Int32
    var permissions: PermissionsSnapshot
    var session: SessionSnapshot
    var frontmostBefore: FrontmostSnapshot?
    var cursorBefore: PointSnapshot?
    var selfProbe: SelfProbeReport?
    var targetProbe: TargetProbeReport?
}

func captureFrontmost() -> FrontmostSnapshot? {
    guard let app = NSWorkspace.shared.frontmostApplication else { return nil }
    return FrontmostSnapshot(
        name: app.localizedName ?? "unknown",
        bundleID: app.bundleIdentifier ?? "unknown",
        pid: app.processIdentifier
    )
}

func captureCursor() -> PointSnapshot? {
    guard let pt = CGEvent(source: nil)?.location else { return nil }
    return PointSnapshot(x: Double(pt.x), y: Double(pt.y))
}

func sameCursor(_ a: PointSnapshot?, _ b: PointSnapshot?) -> Bool {
    guard let a, let b else { return a == nil && b == nil }
    return abs(a.x - b.x) < 0.5 && abs(a.y - b.y) < 0.5
}

func captureSession() -> SessionSnapshot {
    guard let dict = CGSessionCopyCurrentDictionary() as? [String: Any] else {
        return SessionSnapshot(onConsole: nil, loginDone: nil, screenLocked: nil)
    }
    func boolVal(_ key: String) -> Bool? {
        if let b = dict[key] as? Bool { return b }
        if let n = dict[key] as? NSNumber { return n.boolValue }
        return nil
    }
    return SessionSnapshot(
        onConsole: boolVal("kCGSSessionOnConsoleKey"),
        loginDone: boolVal("kCGSSessionLoginDoneKey"),
        screenLocked: boolVal("CGSSessionScreenIsLocked")
    )
}

func axChildren(of el: AXUIElement) -> [AXUIElement] {
    var val: AnyObject?
    guard AXUIElementCopyAttributeValue(el, kAXChildrenAttribute as CFString, &val) == .success,
          let arr = val as? [AXUIElement] else { return [] }
    return arr
}

func axString(_ el: AXUIElement, _ attr: String) -> String? {
    var val: AnyObject?
    guard AXUIElementCopyAttributeValue(el, attr as CFString, &val) == .success else { return nil }
    return val as? String
}

func findAX(root: AXUIElement, role wantedRole: String) -> AXUIElement? {
    var queue: [AXUIElement] = [root]
    var idx = 0
    while idx < queue.count && idx < 150 {
        let cur = queue[idx]
        idx += 1
        if axString(cur, kAXRoleAttribute) == wantedRole { return cur }
        queue.append(contentsOf: axChildren(of: cur))
    }
    return nil
}

func runTargetProbe(pid: pid_t, opts: ProbeOptions, perms: PermissionsSnapshot) -> TargetProbeReport {
    let frontBefore = captureFrontmost()
    let cursorBefore = captureCursor()

    var axStatus = "not_requested"
    var axErrCode: Int32? = nil
    var axWinCount: Int? = nil

    if opts.testTargetAX {
        if !perms.accessibilityTrusted {
            axStatus = "skipped_tcc_accessibility_not_granted"
        } else {
            let appEl = AXUIElementCreateApplication(pid)
            AXUIElementSetMessagingTimeout(appEl, 1.0)
            var winsObj: AnyObject?
            let err = AXUIElementCopyAttributeValue(appEl, kAXWindowsAttribute as CFString, &winsObj)
            axErrCode = err.rawValue
            if err == .success, let wins = winsObj as? [AXUIElement] {
                axStatus = "success"
                axWinCount = wins.count
            } else {
                axStatus = "failed_ax_error_\(err.rawValue)"
            }
        }
    }

    var postKeyStatus = "not_requested"
    if opts.testTargetPostKey {
        if !perms.postEventAccess {
            postKeyStatus = "skipped_tcc_post_event_not_granted"
        } else {
            let src = CGEventSource(stateID: .privateState)
            if let down = CGEvent(keyboardEventSource: src, virtualKey: 0x00, keyDown: true),
               let up = CGEvent(keyboardEventSource: src, virtualKey: 0x00, keyDown: false) {
                down.postToPid(pid)
                usleep(25_000)
                up.postToPid(pid)
                postKeyStatus = "posted_key_a_to_pid_\(pid)"
            } else {
                postKeyStatus = "failed_create_cgevent"
            }
        }
    }

    usleep(150_000)
    let frontAfter = captureFrontmost()
    let cursorAfter = captureCursor()

    return TargetProbeReport(
        targetPid: pid,
        axStatus: axStatus,
        axError: axErrCode,
        axWindowCount: axWinCount,
        postKeyStatus: postKeyStatus,
        focusUnchanged: frontBefore?.pid == frontAfter?.pid,
        cursorUnmoved: sameCursor(cursorBefore, cursorAfter)
    )
}

final class SelfProbeView: NSView {
    var keyEvents = 0
    var scrollEvents = 0

    override var acceptsFirstResponder: Bool { true }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    override func keyDown(with event: NSEvent) {
        keyEvents += 1
    }

    override func scrollWheel(with event: NSEvent) {
        scrollEvents += 1
    }
}

final class SelfProbeDelegate: NSObject, NSApplicationDelegate {
    let frontBefore: FrontmostSnapshot?
    let cursorBefore: PointSnapshot?
    var result: SelfProbeReport?

    private var window: NSWindow!
    private var view: SelfProbeView!
    private var textField: NSTextField!
    private var button: NSButton!
    private var clicks = 0
    private var sawActive = false
    private var sawKey = false

    init(frontBefore: FrontmostSnapshot?, cursorBefore: PointSnapshot?) {
        self.frontBefore = frontBefore
        self.cursorBefore = cursorBefore
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        window = NSWindow(
            contentRect: NSRect(x: 140, y: 140, width: 320, height: 180),
            styleMask: [.titled, .closable],
            backing: .buffered,
            defer: false
        )
        window.title = "EasyAppInputProbeSelfWindow"
        window.isReleasedWhenClosed = false

        view = SelfProbeView(frame: NSRect(x: 0, y: 0, width: 320, height: 180))
        window.contentView = view

        textField = NSTextField(frame: NSRect(x: 20, y: 120, width: 280, height: 26))
        textField.stringValue = "before"
        view.addSubview(textField)

        button = NSButton(frame: NSRect(x: 20, y: 68, width: 120, height: 32))
        button.title = "ProbeBtn"
        button.target = self
        button.action = #selector(buttonPressed)
        view.addSubview(button)

        // Order behind all windows without activating the app so we never disturb the user.
        window.orderBack(nil)

        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) {
            if NSApp.isActive { self.sawActive = true }
            if self.window.isKeyWindow { self.sawKey = true }

            let screenH = NSScreen.screens.first?.frame.height ?? 1080
            let viewScreen = self.window.convertToScreen(NSRect(x: 220, y: 30, width: 10, height: 10))
            let cgViewPt = CGPoint(x: viewScreen.midX, y: screenH - viewScreen.midY)

            DispatchQueue.global(qos: .userInteractive).async {
                let selfApp = AXUIElementCreateApplication(getpid())
                AXUIElementSetMessagingTimeout(selfApp, 1.0)
                var winsVal: AnyObject?
                let winsErr = AXUIElementCopyAttributeValue(selfApp, kAXWindowsAttribute as CFString, &winsVal)

                var pressErr: Int32? = nil
                var setValErr: Int32? = nil
                if winsErr == .success, let wins = winsVal as? [AXUIElement], let win = wins.first {
                    if let btn = findAX(root: win, role: kAXButtonRole) {
                        pressErr = AXUIElementPerformAction(btn, kAXPressAction as CFString).rawValue
                    }
                    if let fld = findAX(root: win, role: kAXTextFieldRole) {
                        setValErr = AXUIElementSetAttributeValue(
                            fld,
                            kAXValueAttribute as CFString,
                            "ax_bg_verified" as CFString
                        ).rawValue
                    }
                }

                // Also test self-targeted CGEvent.postToPid(getpid()) (expected to be dropped if PostEvent TCC is false)
                let src = CGEventSource(stateID: .privateState)
                if let kd = CGEvent(keyboardEventSource: src, virtualKey: 0x00, keyDown: true),
                   let ku = CGEvent(keyboardEventSource: src, virtualKey: 0x00, keyDown: false) {
                    kd.postToPid(getpid())
                    usleep(20_000)
                    ku.postToPid(getpid())
                }
                if let sc = CGEvent(scrollWheelEvent2Source: src, units: .line, wheelCount: 2, wheel1: -2, wheel2: 0, wheel3: 0) {
                    sc.location = cgViewPt
                    sc.postToPid(getpid())
                }

                DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) {
                    if NSApp.isActive { self.sawActive = true }
                    if self.window.isKeyWindow { self.sawKey = true }

                    let frontAfter = captureFrontmost()
                    let cursorAfter = captureCursor()
                    let focusUnchanged = (self.frontBefore?.pid == frontAfter?.pid) && !self.sawActive && !self.sawKey
                    let cursorUnmoved = sameCursor(self.cursorBefore, cursorAfter)
                    let textAfter = self.textField.stringValue
                    let textUpdated = (textAfter == "ax_bg_verified")
                    let btnFired = (self.clicks == 1)

                    self.result = SelfProbeReport(
                        axWindowsError: winsErr.rawValue,
                        axPressError: pressErr,
                        axSetValueError: setValErr,
                        buttonActionFired: btnFired,
                        buttonClicks: self.clicks,
                        textFieldBefore: "before",
                        textFieldAfter: textAfter,
                        textFieldUpdated: textUpdated,
                        selfPostToPidKeyEvents: self.view.keyEvents,
                        selfPostToPidScrollEvents: self.view.scrollEvents,
                        targetWasActiveDuringProbe: self.sawActive,
                        targetWasKeyDuringProbe: self.sawKey,
                        focusUnchanged: focusUnchanged,
                        cursorUnmoved: cursorUnmoved,
                        invariantsPassed: focusUnchanged && cursorUnmoved && btnFired && textUpdated
                    )
                    NSApp.stop(nil)
                    // Post a dummy application-defined event to wake the runloop immediately after stop().
                    if let wake = NSEvent.otherEvent(
                        with: .applicationDefined,
                        location: .zero,
                        modifierFlags: [],
                        timestamp: 0,
                        windowNumber: 0,
                        context: nil,
                        subtype: 0,
                        data1: 0,
                        data2: 0
                    ) {
                        NSApp.postEvent(wake, atStart: true)
                    }
                }
            }
        }
    }

    @objc private func buttonPressed() {
        if NSApp.isActive { sawActive = true }
        if window.isKeyWindow { sawKey = true }
        clicks += 1
    }
}

func runSelfProbe(frontBefore: FrontmostSnapshot?, cursorBefore: PointSnapshot?) -> SelfProbeReport? {
    let app = NSApplication.shared
    app.setActivationPolicy(.accessory)
    let delegate = SelfProbeDelegate(frontBefore: frontBefore, cursorBefore: cursorBefore)
    app.delegate = delegate
    app.run()
    return delegate.result
}

func printHumanReport(_ report: FullReport) {
    print("=== EasyApp macOS Independent-Input Feasibility & Regression Probe ===")
    print("OS: \(report.osVersion)")
    print("Process: uid=\(report.uid) pid=\(report.pid)")
    print("Permissions (TCC):")
    print("  AXIsProcessTrusted()            = \(report.permissions.accessibilityTrusted)")
    print("  CGPreflightPostEventAccess()    = \(report.permissions.postEventAccess)")
    print("  CGPreflightListenEventAccess()  = \(report.permissions.listenEventAccess)")
    print("  CGPreflightScreenCaptureAccess()= \(report.permissions.screenCaptureAccess)")
    print("CGSession: onConsole=\(String(describing: report.session.onConsole)) loginDone=\(String(describing: report.session.loginDone)) screenLocked=\(String(describing: report.session.screenLocked))")
    if let f = report.frontmostBefore {
        print("Frontmost before: \(f.name) (\(f.bundleID), pid=\(f.pid))")
    }
    if let c = report.cursorBefore {
        print("Cursor before: (\(String(format: "%.1f", c.x)), \(String(format: "%.1f", c.y)))")
    }
    if let s = report.selfProbe {
        print("\n--- In-Process Background AppKit AX & Self-postToPid Probe ---")
        print("  AX kAXWindowsAttribute err      = \(s.axWindowsError)")
        print("  AX kAXPressAction err           = \(String(describing: s.axPressError)) (actionFired=\(s.buttonActionFired), clicks=\(s.buttonClicks))")
        print("  AX kAXValueAttribute err        = \(String(describing: s.axSetValueError)) (\"\(s.textFieldBefore)\" -> \"\(s.textFieldAfter)\", updated=\(s.textFieldUpdated))")
        print("  Self CGEvent.postToPid received = key:\(s.selfPostToPidKeyEvents), scroll:\(s.selfPostToPidScrollEvents)")
        print("  Background isolation checks     = focusUnchanged:\(s.focusUnchanged), cursorUnmoved:\(s.cursorUnmoved), targetActive:\(s.targetWasActiveDuringProbe), targetKey:\(s.targetWasKeyDuringProbe)")
        print("  Self-probe invariants           = \(s.invariantsPassed ? "PASS" : "FAIL")")
    }
    if let t = report.targetProbe {
        print("\n--- Cross-Process Target PID Probe (pid=\(t.targetPid)) ---")
        print("  AX query status   = \(t.axStatus) (err=\(String(describing: t.axError)), windows=\(String(describing: t.axWindowCount)))")
        print("  postToPid status  = \(t.postKeyStatus)")
        print("  Isolation checks  = focusUnchanged:\(t.focusUnchanged), cursorUnmoved:\(t.cursorUnmoved)")
    }
}

let options = parseArgs(CommandLine.arguments)
if options.showHelp {
    printHelp()
    exit(0)
}

let perms = PermissionsSnapshot(
    accessibilityTrusted: AXIsProcessTrusted(),
    postEventAccess: CGPreflightPostEventAccess(),
    listenEventAccess: CGPreflightListenEventAccess(),
    screenCaptureAccess: CGPreflightScreenCaptureAccess()
)
let session = captureSession()
let frontBefore = captureFrontmost()
let cursorBefore = captureCursor()

let targetReport = options.targetPid.map { runTargetProbe(pid: $0, opts: options, perms: perms) }
let selfReport = options.skipSelf ? nil : runSelfProbe(frontBefore: frontBefore, cursorBefore: cursorBefore)

let report = FullReport(
    osVersion: ProcessInfo.processInfo.operatingSystemVersionString,
    uid: getuid(),
    pid: getpid(),
    permissions: perms,
    session: session,
    frontmostBefore: frontBefore,
    cursorBefore: cursorBefore,
    selfProbe: selfReport,
    targetProbe: targetReport
)

if options.json {
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
    if let data = try? encoder.encode(report), let str = String(data: data, encoding: .utf8) {
        print(str)
    }
} else {
    printHumanReport(report)
}

if let s = selfReport, !s.invariantsPassed {
    exit(1)
}
