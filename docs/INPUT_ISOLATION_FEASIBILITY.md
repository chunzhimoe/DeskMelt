# 独立输入隔离可行性审计与初步兼容性矩阵（Phase 0 实证报告）

> **核心原则**：诚实标注每项结论的证据来源，绝不将理论推测冒充实测结果，也绝不在 OS / 应用架构禁止的场景下做出“完全无干扰隔离”的虚假承诺。  
> **证据标签定义**：
> - **`[EMPIRICAL]`**：在本机（macOS 26.2 Build 25C56, arm64）直接编译运行的非破坏性探针实测结果，或 DeskMelt 上游源码中已验证的生产/实验记录。
> - **`[API-DOC]`**：基于 Apple / Microsoft 官方 OS API 机制与窗口系统架构文档的严谨技术分析。
> - **`[OS-BLOCKED]`**：在单一操作系统图形登录会话（macOS Aqua 单会话 / Windows `WinSta0\Default` 单会话）下，受限于操作系统核心设计而结构性无法突破的硬边界。

---

## 1. DeskMelt 现有采集与输入架构审计（源码核实）

### 1.1 视频采集在双平台均已实现后台窗口隔离 `[EMPIRICAL]`
- **macOS (`Apps/DeskMeltServer/WindowCaptureSession.swift`)**：使用 `ScreenCaptureKit`（`SCStream`）按窗口过滤采集（`SCContentFilter(display:including:related, exceptingWindows:excepted)` / `windowAndSheets`）。被其他前台应用遮挡的窗口仍可独立采集；仅最小化、隐藏或切换至其他 Space 时暂停过滤器刷新。
- **Windows (`Apps/DeskMeltRust/crates/deskmelt-server-win/src/server/stream.rs`, `win/thumbnail.rs`)**：使用 `Windows.Graphics.Capture`（`IGraphicsCaptureItemInterop::CreateForWindow` → `Direct3D11CaptureFramePool`）。被其他前台窗口遮挡的 HWND 仍可稳定采集独立 GPU 表面；仅最小化或虚拟桌面 cloaked 窗口会暂停帧更新。
- **结论**：**画面显示与采集的后台隔离已经解决**；妨碍“后台无干扰操控”的全部瓶颈在于**输入注入与窗口激活机制**。

### 1.2 现有输入注入在双平台均为 100% 全局抢焦点模式 `[EMPIRICAL]`
- **macOS (`Apps/DeskMeltServer/InputInjector.swift`, `AXWindowController.swift`, `ClientSession.swift`)**：
  - 全部鼠标/滚轮/按键/文本事件均发送至全局 `.cghidEventTap`（`InputInjector.swift:318,430,441,449`，使用 `CGEventSource(stateID: .hidSystemState)`），会直接**移动本机物理光标、篡改全局修饰键状态并抢占前台焦点**。
  - `activateIfNeeded`（`InputInjector.swift:324-337`）会在点击、按键、文本、聚焦、拖放乃至 **`performElementAction`**（`ClientSession.swift:1181` 调用 `injector.activateAndRun`）前主动激活目标应用并置顶窗口（`NSRunningApplication.activate()` + `kAXFrontmostAttribute` + `kAXRaiseAction` + `kAXMainAttribute`）。
  - `InputInjector.swift:10` 明确记录了 DeskMelt 上游 Phase 0 S3 实测结论：`postToPid` 可触达后台应用，但 Kana/Eisu 无法切换输入法（IME）。
  - 仅 `MenuBarExtractor.swift` 通过 `AXUIElement` 访问菜单栏。
- **Windows (`Apps/DeskMeltRust/crates/dm-win/src/input.rs`, `deskmelt-server-win/src/server/input.rs`, `win/elements.rs`, `deskmelt-input-service/src/inject.rs`)**：
  - 全部鼠标/滚轮/按键/文本事件均使用全局 `SendInput`（`dm-win/src/input.rs:237`），移动真实光标并执行三段式置顶（`SetForegroundWindow` → `AltTap` → `AttachThreadInput`, `dm-win/src/input.rs:267-305`）。
  - 目前仅 `clear_nonclient_hover`（`PostMessageW(WM_NCMOUSELEAVE)`）、`window::close`（`PostMessageW(WM_SYSCOMMAND, SC_CLOSE)`）及被动 `RequestMenuBar` 不触发全局输入。
  - 连 UI Automation 语义动作（`win/elements.rs` `Invoke`/`Toggle`/`SetValue`/`Select`）目前也在 `server/input.rs:344-347` 之前不必要地调用了 `bring_to_front`。
  - **UIPI 与安全桌面**：非提权进程无法向管理员进程注入输入（无论是 `SendInput`、`PostMessage` 还是 UIA 写操作）；`deskmelt-input-service` 以 SYSTEM 权限辅助提权窗口与 UAC 安全桌面（仅 `consent.exe` 可见时）。

---

## 2. macOS 非破坏性实证探针结果（macOS 26.2 Build 25C56, arm64）

在隔离临时目录编译并运行了 4 个无害 Swift 探针（`perm_check.swift`、`probe_target.swift`、`probe_runner.swift`、`self_probe.swift`），全程未扰动宿主前台窗口与物理光标（光标 `(442.7, 555.6)` 与前台应用全程未变化）。

### 2.1 当前沙箱会话权限快照 `[EMPIRICAL]`
- `AXIsProcessTrusted()` = `false`
- `CGPreflightPostEventAccess()` = `false`
- `CGPreflightListenEventAccess()` = `false`
- `CGPreflightScreenCaptureAccess()` = `false`
- Seatbelt 沙箱同时拦截跨进程 `com.apple.hiservices-xpcservice` 与 `com.apple.view-bridge` Mach IPC。

### 2.2 实测观察结果 `[EMPIRICAL]`
1. **无 PostEvent TCC 时的 `CGEvent.postToPid`（跨进程及同进程自投递）**：
   - `CGEvent.postToPid` 返回 `Void`（不抛错），但系统静默丢弃 **100%** 键鼠滚轮事件（`keyEvents=0, mouseEvents=0, scrollEvents=0, clicks=0`），即便对 `getpid()` 自身也是如此。
2. **无 Accessibility TCC / 沙箱内的跨进程 `AXUIElement`**：
   - `AXUIElementCopyAttributeValue(appEl, kAXWindowsAttribute)` 返回 `AXError = -25204`（`kAXErrorCannotComplete`）。
3. **非活跃后台窗口的同进程 `AXUIElement` 操作（`isActive=false, isKey=false`，无需跨进程 TCC）**：
   - `AXUIElementSetAttributeValue(textField, kAXValueAttribute, "ax_bg_text")` → 返回 `err=0 (.success)`，后台 `NSTextField.stringValue` 成功由 `"before"` 变为 `"ax_bg_text"`，**光标未动、焦点未抢**。
   - `AXUIElementPerformAction(button, kAXPressAction)` → 后台 `NSButton` 目标动作**实际触发（`clicks=1`）**，**光标未动、焦点未抢**。
   - *macOS 26.2 细节发现*：`AXUIElementPerformAction` 在后台非活跃沙箱窗口上返回了 `-25200`（`kAXErrorFailure`），但按钮回调实际已执行——说明上层调用不应在未核验状态时盲目将非零 `AXError` 等同于未执行。

### 2.3 本次未直接复测范围与 macOS WindowServer 架构硬边界
- 由于当前无头沙箱会话无 TCC 授权（且严禁绕过系统安全策略），**已获 TCC 授权下的跨进程 `CGEvent.postToPid` 未在本次会话中直接复测**；以下结合 DeskMelt 已有 S3 实测与 Apple WindowServer 架构得出客观边界：
  - **键盘 `CGEvent.postToPid(pid)`**（`[EMPIRICAL]` S3 + `[API-DOC]`）：获 TCC 授权后可向部分原生后台应用发送普通按键而不抢焦点，但 **(a)** 仅能寻址 PID 而非具体 `CGWindowID`（多窗口应用存在歧义）；**(b)** TIS 输入法/Kana-Eisu 切换失效（输入法跟随前台进程）；**(c)** 轮询 `NSEvent.modifierFlags` / HID 键态的应用（游戏、Metal/SDL、虚拟机、密码框 Secure Event Input）会忽略或误读。
  - **鼠标 `CGEvent.postToPid(pid)`**（`[API-DOC]` / `[OS-BLOCKED]`）：对通用 GUI 操控不可靠。WindowServer 的命中测试、`NSTrackingArea`、拖放、菜单与 Chromium/Electron 合成器高度依赖全局光标与活跃状态；单会话下不存在第二个独立系统光标。
  - **语义 `AXUIElement`**（`[EMPIRICAL]` 本进程验证 + `[API-DOC]` 跨进程 TCC）：对标准 AppKit/SwiftUI 控件可在后台无干扰生效，但无法覆盖自由画布点击、CAD 视口、游戏、拖放及未暴露语义树的自绘控件。

---

## 3. Windows 独立输入机制技术分析 `[API-DOC]`

Windows 单用户会话（`WinSta0\Default`）仅有**唯一前台窗口**、**唯一物理光标**与**唯一全局异步键态表（`GetAsyncKeyState`）**：

| 机制 | 后台/光标隔离性 | 主要架构失效面与应用怪癖 |
|---|---|---|
| **`PostMessageW` / `SendMessageW`** (`WM_CHAR`, `WM_KEYDOWN/UP`, `WM_LBUTTONDOWN/UP`, `WM_MOUSEWHEEL`) | 高（按子 `HWND` 投递，不移动光标、不强抢前台） | • **修饰键失效**：不更新 `GetKeyState`/`GetAsyncKeyState`，`Ctrl+C`、`Shift+Click` 等组合键在绝大多数应用中失败。<br>• **非客户区绕过**：跳过 `WM_NCHITTEST`（标题栏、边框缩放）。<br>• **现代框架失效**：Electron/Chromium/WebView2（`Chrome_RenderWidgetHostHWND`）、WinUI 3/UWP（`CoreInput`/`InputSite`）、Office、复杂 Qt/WPF 控件大量依赖焦点与 `GetKeyState`，常忽略或自激活。<br>• **CAD/3D/游戏（Raw Input `WM_INPUT` / DirectInput）**：100% 不可见。<br>• **UIPI**：对管理员窗口静默失败。 |
| **Windows UI Automation (`IUIAutomation`)**（`win/elements.rs` 已实现 `Invoke`/`Value`/`Toggle`/`Select`） | 高（**前提：跳过 `bring_to_front`**） | • 对 Win32/WPF/WinForms/WinUI/资源管理器等语义控件后台可靠生效。<br>• 无法进行像素坐标自由点击、画布/CAD/游戏操作与增量 IME 输入；部分控件内部会自调用 `SetForegroundWindow`；受 UIPI 限制。 |
| **`SendInput`**（DeskMelt 现网引擎 `dm-win/src/input.rs`） | 无（移动光标、抢焦点、改全局键态） | • **几乎 100% 兼容**全部桌面框架、IME、拖放、CAD 及（经 `deskmelt-input-service`）提权/UAC 窗口。<br>• 无法与本机人类用户同时并发操控同一桌面。 |
| **OS 会话级隔离（虚拟桌面 / `CreateDesktopW` / RDS / VM）** | • 虚拟桌面与 `CreateDesktopW` 均**不能**实现单会话双人并发输入 `[OS-BLOCKED]`。<br>• 真多用户并发隔离仅能通过 **Windows Server Multi-Session RDS** 或 **VM/Sandbox** 实现，超出单会话桌面软件边界。 | macOS 同理：单 Aqua 会话无第二硬件光标 API，真多用户隔离需独立虚拟机或独立登录会话 `[OS-BLOCKED]`。 |

---

## 4. 诚实三模式可行性与兼容性矩阵

| 模式 | 实现机制（macOS / Windows） | 对本机光标与焦点的影响 | 适用场景与有效范围 | 明确限制与失效场景 | 验证级别 |
|---|---|---|---|---|---|
| **Mode 1：后台非侵入尽力模式（Background Best-Effort, Beta）** | **1A 语义层**：macOS `AXUIElement`（跳过 `activateAndRun`） / Windows `IUIAutomation`（跳过 `bring_to_front`）+ 菜单/窗口控制消息。<br>**1B 定向事件层（可选实验）**：macOS `CGEvent.postToPid`（仅普通键入） / Windows `PostMessageW`（`ChildWindowFromPointEx` + 客户区坐标）。 | **不劫持本机光标、不强抢前台焦点**（目标应用自身触发激活的个别控件除外）。 | • **1A**：原生表单按钮、开关、文本框赋值、菜单项点击。<br>• **1B**：经典 Win32 单窗口文本/简单点击（Notepad、PuTTY、简单 MFC/WinForms），macOS 单窗口纯 ASCII 键入。 | • macOS：IME 切换失效、鼠标点击/拖拽/菜单失效、多窗口 PID 歧义、强依赖 TCC。<br>• Windows：组合快捷键、Electron/VS Code、UWP/WinUI 3、Office、CAD/游戏、拖拽、IME 均不可靠或失效。<br>• **严禁宣称通用双光标并发 `[OS-BLOCKED]`**。 | **1A**: `[EMPIRICAL]` (macOS self-AX) + `[API-DOC]` (跨进程 TCC & Win UIA)<br>**1B**: `[EMPIRICAL]` (macOS TCC 丢弃 & S3) + `[API-DOC]` (Win32) |
| **Mode 2：兼容全局控制模式（Compatible Global，显式警告）** | DeskMelt 现网 `.cghidEventTap` / `SendInput`（+ Windows 可选提权服务），叠加 EasyApp **双端显式受控横幅**与**本机用户输入优先让步保护**（`CGEventSource.secondsSinceLastEventType` / `GetLastInputInfo` + `dwExtraInfo`）。 | 远程交互期间**会占用本机光标与前台焦点**（显式提示，本机用户操作时立即让步/告警，避免互抢）。 | **全量通用兼容**：原生应用、Electron/Chrome/VS Code、Office、Qt、WPF、WinUI、CAD/3D、完整中日韩 IME、修饰组合键、拖放、窗口缩放、菜单、锁屏解锁、UAC/提权窗口。 | 不可与本机人类用户在同会话内无感知并发使用 `[OS-BLOCKED]`；需要显式主机知情与一键紧急接管。 | **`[EMPIRICAL]`**（DeskMelt 双平台生产引擎） |
| **Mode 3：只读观看模式（Read-Only / View-Only）** | macOS `ScreenCaptureKit` / Windows `WGC` 独立窗口采集；服务端 RBAC/会话模式强制丢弃一切 `InputEvent`、`PerformElementAction`、`PressMenuItem`、`OfferFiles`、`UnlockScreen`。 | **零干扰**（不移动光标、不抢焦点、零输入注入）。 | 后台/被遮挡窗口的实时音视频流式观看、状态监控、日志/构建/渲染进度监看，本机用户可完全不受打扰地处理其他工作。 | 纯观看不可交互；目标窗口最小化或被虚拟桌面隐藏时会暂停画面刷新。 | **`[EMPIRICAL]`**（双平台采集隔离已从源码核实） |

---

## 5. Phase 6 落地工程建议

1. **产品诚实呈现**：UI 与文档必须清晰标示三种模式（**只读观看** / **后台非侵入 Beta** / **兼容全局控制（占用本机键鼠）**），并对 Electron、Office、CAD、游戏类窗口自动给出“推荐 Mode 2”提示。
2. **低风险先落 Mode 3 与 Mode 1A**：
   - 在 `ClientSession.swift:1181` 与 `deskmelt-server-win/src/server/input.rs:344` 增加 `InputMode` 门控：Mode 3 服务端强拒输入；Mode 1 下执行 `ElementAction` / `MenuBar` 时跳过 `activateAndRun` / `bring_to_front`。
3. **Mode 1B 附带显式回退提示**：遇到不支持事件（拖拽、组合快捷键、IME、`Chrome_WidgetWin_1` / `ApplicationFrameWindow` / UIPI 提权窗口）向客户端上报受限原因，允许用户一键升格至 Mode 2。
4. **Mode 2 增加本机共存守护（Local-User Activity Guard）**：服务端通过 `CGEventSource.secondsSinceLastEventType`（macOS）与 `GetLastInputInfo` + `dwExtraInfo`（Windows）区分本机物理操作与远程注入操作，本机用户动鼠标/按键时立即让步并显示受控指示条。
