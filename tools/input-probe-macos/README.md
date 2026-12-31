# macOS Independent-Input Feasibility & Regression Probe (`tools/input-probe-macos`)

A standalone, non-destructive Swift diagnostic tool for verifying macOS background input capabilities, TCC permission status, and focus/cursor isolation invariants without modifying DeskMelt server state or disturbing user windows.

> **Security & Safety Guarantee**
> - Never prompts for or attempts to bypass macOS TCC (Accessibility / Screen Recording / PostEvent) permissions.
> - Never calls `NSApp.activate()` or steals focus from your active desktop window.
> - Never posts global HID events (`.cghidEventTap`) or moves the physical system cursor.
> - Cross-process probes run **only** when you explicitly pass `--pid <PID>` and the required TCC permission is already granted.

---

## Quick Start

Compile to `/tmp` (keep the repository tree clean of compiled binaries):

```bash
swiftc -module-cache-path /tmp/swift-module-cache \
  tools/input-probe-macos/probe.swift \
  -o /tmp/easyapp-input-probe
```

### 1. Default Mode: TCC Snapshot + In-Process Background AppKit AX Regression Check

```bash
/tmp/easyapp-input-probe
# or machine-readable JSON:
/tmp/easyapp-input-probe --json
```

What it verifies:
1. Current macOS version, `CGSession` console/lock status, and TCC preflight state (`AXIsProcessTrusted`, `CGPreflightPostEventAccess`, `CGPreflightListenEventAccess`, `CGPreflightScreenCaptureAccess`).
2. Spawns an in-process `.accessory` AppKit window behind all windows (`window.orderBack(nil)`) without activating it (`isActive == false`, `isKeyWindow == false`).
3. Executes `AXUIElementPerformAction(button, kAXPressAction)` and `AXUIElementSetAttributeValue(textField, kAXValueAttribute, "ax_bg_verified")` from a background queue (mirroring DeskMeltServer's `BackgroundInputInjector` / `ElementTreeReader`).
4. Verifies invariants:
   - `buttonActionFired == true` (`clicks == 1`)
   - `textFieldUpdated == true` (`"before"` → `"ax_bg_verified"`)
   - `focusUnchanged == true` (foreground app untouched, probe window remained inactive/non-key)
   - `cursorUnmoved == true` (system cursor coordinates unchanged)
5. Tests `CGEvent.postToPid(getpid())` and reports honestly whether events were received or dropped (expected `0` when `CGPreflightPostEventAccess() == false`).

### 2. Optional Cross-Process Probe (Interactive Mac with TCC Granted)

When running from a Terminal (e.g., Terminal.app / iTerm2) that you have **explicitly granted Accessibility permission** in **System Settings → Privacy & Security → Accessibility**:

1. Open a harmless scratch window such as **TextEdit** (keep your Terminal focused so TextEdit stays in the background).
2. Find TextEdit's PID (`pgrep -x TextEdit`).
3. Run the probe targeting ONLY that PID:

```bash
# Read-only AX window query in background:
/tmp/easyapp-input-probe --pid <TEXTEDIT_PID> --ax

# Optional background keystroke ('a') test via CGEvent.postToPid:
/tmp/easyapp-input-probe --pid <TEXTEDIT_PID> --ax --post-key
```

If TCC permission is not granted, `--ax` and `--post-key` safely skip with `skipped_tcc_accessibility_not_granted` / `skipped_tcc_post_event_not_granted` and exit cleanly.

---

## Reference Output (macOS 26.2 Build 25C56, Apple Silicon, Sandboxed)

- `AXIsProcessTrusted() == false`, `CGPreflightPostEventAccess() == false`
- In-process background AX: `buttonActionFired = true`, `textFieldUpdated = true`, `focusUnchanged = true`, `cursorUnmoved = true` (`invariantsPassed = true`)
- Note: On macOS 26.2 inside a restricted sandbox, `AXUIElementPerformAction(kAXPressAction)` may return `AXError = -25200` (`kAXErrorFailure`) even though the `NSButton` target/action fires cleanly; see [docs/APP_COMPATIBILITY_MATRIX.md](../../docs/APP_COMPATIBILITY_MATRIX.md) and [docs/INPUT_ISOLATION_FEASIBILITY.md](../../docs/INPUT_ISOLATION_FEASIBILITY.md) for full analysis.
