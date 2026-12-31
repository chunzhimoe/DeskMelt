# EasyApp 应用兼容性矩阵与三模式输入隔离说明 / Application Compatibility Matrix

> **文档定位 / Scope**：本文档是 EasyApp（基于 DeskMelt v0.9.3）Phase 6 独立输入隔离与兼容性交付件（Deliverable #14），与 Phase 0 实证审计报告 [INPUT_ISOLATION_FEASIBILITY.md](./INPUT_ISOLATION_FEASIBILITY.md) 及共享策略夹具 `Packages/DeskMeltKit/Tests/Fixtures/input/input-isolation.json`（`P-input-isolation`）严格对齐。
>
> **诚实工程原则 / Honesty Guarantee**：
> 1. **零静默降级（Zero Silent Degradation）**：在“独立操作模式（Background）”下，任何不受支持的事件（如组合快捷键、拖拽、IME 切换，或针对 CAD/Office/Chromium/提权窗口的原始键鼠事件）都会被明确拒绝并返回原因，**绝不静默回退到全局抢焦点/抢光标注入**（`CGEvent.post(.cghidEventTap)` / `SendInput`）。
> 2. **严格区分证据级别**：每项结论均附带明确证据标签，绝不将 API 文档推导冒充实机实测，也绝不在单会话 OS 架构禁止的场景下做出“完全双光标独立操作”的虚假承诺。

### 证据标签定义 / Evidence Tags

| 标签 / Tag | 含义 / Meaning |
|---|---|
| **`[实测-macOS 26.2]`** | 在本机 Apple Silicon Mac mini（macOS 26.2 Build 25C56）通过 `tools/input-probe-macos/probe.swift` 直接实测验证，或已在 DeskMelt 上游源码中验证记录的真实行为。 |
| **`[API规范-Win10 LTSC 2021]`** | 基于 Microsoft Win32 / UI Automation / WGC / UIPI 官方规范及 `deskmelt-server-win` 真实源码（`dm-win/src/input.rs`、`win/background_input.rs`、`win/elements.rs`、`deskmelt-input-service`）的技术判定。 |
| **`[OS机制限制]`** | 受限于单一图形登录会话（macOS Aqua 单会话 / Windows `WinSta0\Default` 单会话）的操作系统内核与窗口合成器架构，无用户态 API 可突破的硬边界。 |
| **`[待Win10实机验证]`** | 已完成 Rust/Windows 目标编译与单元测试，尚需在用户的 3 台 Windows 10 Enterprise LTSC 2021 实机上按第 5 节步骤执行端到端真机复核。 |

---

## 1. 三种透明输入模式总览 / The Three Transparent Input Modes

画面采集侧在双平台均已实现**真正的后台无遮挡独立采集**（macOS `ScreenCaptureKit` 独立窗口过滤器；Windows `Windows.Graphics.Capture` 单 `HWND` 采集，`[实测-macOS 26.2]` + `[API规范-Win10 LTSC 2021]`）。三模式差异完全集中在**输入控制与焦点/光标影响边界**：

| 模式 / Mode | 协议标识 (`DeviceInputMode`) | 底层机制（macOS / Windows） | 本机光标与前台焦点影响 | 零静默降级保证 | 适用场景 |
|---|---|---|---|---|---|
| **模式一：独立操作模式**<br>*(Background / Best-Effort)* | `background` | **1A 语义层**：macOS `AXUIElement`（跳过 `activateAndRun`） / Windows `IUIAutomation`（跳过 `bring_to_front`）+ 原生菜单/窗口消息。<br>**1B 定向事件层（仅实验白名单应用）**：macOS `CGEvent.postToPid(pid)` / Windows `PostMessageW`（`ChildWindowFromPointEx` + 客户区坐标）。 | **不劫持本机物理光标，不强抢前台焦点**（个别应用点击按钮后自身调用激活 API 的情况除外）。 | **100% 强制执行**：策略函数 `decideInputDispatch` / `decide_input_dispatch` 在 `background` 模式下**永不返回** `executeCompatibleGlobal`。遇到不支持应用或事件类型（组合键/拖拽/IME）直接返回 `rejectUnsupportedInBackground` 并提示用户手动切换模式二。 | 原生表单按钮、开关、文本框赋值、菜单项操作；经典 Win32 记事本/macOS TextEdit 简单后台键入。 |
| **模式二：兼容操作模式**<br>*(Compatible / Global)* | `compatible` | macOS `AXWindowController.activate` + `.cghidEventTap`；Windows `bring_to_front` + `SendInput`（管理员/UAC 窗口经可选 `deskmelt-input-service`）。<br>**叠加本机共存守护**：`LocalActivityGuard`（默认让步窗口 **1500 ms**，配置项 `yieldToLocalInput` / `yield_to_local_input`，默认开启）。 | **远程交互期间会占用本机光标与前台焦点**；客户端与服务端显式展示受控提示；当本机物理键鼠有操作时，守护器立即返回 `yieldToLocalUser` 暂停远程注入，避免与本机用户互抢光标。 | 显式授权后启用，主机端与客户端均可感知当前处于全局共享输入模式。 | **通用全兼容**：Chrome/Edge/Safari、Office、AutoCAD、SolidWorks、Photoshop、VS Code/Electron、Xcode、Final Cut Pro、完整中文拼音 IME、组合快捷键、拖放、提权/UAC 窗口。 |
| **模式三：只读模式**<br>*(Read-Only / View-Only)* | `readOnly` | 仅传输窗口实时音视频流；**服务端强制拒绝**全部 `InputEvent`、`PerformElementAction`、菜单点击、文件拖放、锁屏解锁与手柄输入（永不信任客户端单侧限制）。 | **零干扰**：不移动光标、不抢焦点、零输入注入，主机用户可完全不受打扰地在前台处理其他工作。 | 服务端 RBAC + `decideInputDispatch` 一律返回 `rejectReadOnly`。 | 实时监看后台渲染/编译/仿真/CAD 出图/股票图表/日志窗口，或向协作者只读演示单个应用窗口。 |

---

## 2. 应用分类器与决策矩阵（对应 `P-input-isolation`）

EasyApp 在 Swift（`Packages/DeskMeltKit/Sources/DMInput/InputIsolationPolicy.swift`）与 Rust（`Apps/DeskMeltRust/crates/dm-core/src/input_isolation.rs`）中采用完全一致的确定性分级器 `classifyAppCompatibility`：

1. **`backgroundExperimental`**（实验性后台定向事件）：经典单窗口轻量原生应用（如 Classic Notepad、macOS TextEdit、Calculator）。允许 1A 语义动作 + 1B 定向单字符/点击/滚轮（仍拒绝组合快捷键、拖拽、IME 切换）。
2. **`semanticSupported`**（默认未知普通应用）：允许 1A 语义 AX/UIA 动作与窗口生命周期控制；原始坐标点击、键盘输入、拖拽、组合键在模式一下明确拒绝，需显式切至模式二。
3. **`compatibleOnly`**（强依赖全局焦点/合成器/Raw Input/提权）：明确禁止 1B 后台事件注入；管理员/UIPI 窗口同时禁止非提权语义写入；UI 自动提示“推荐使用模式二（兼容操作模式）”。

---

## 3. 逐应用兼容性矩阵 / Detailed App-by-App Compatibility Matrix

| 应用类别 / Application | 平台 | 分类器层级 (`AppInputSupportTier`) | 模式三：只读观看 (`readOnly`) | 模式一：独立操作 (`background`) | 模式二：兼容操作 (`compatible`) | 核心技术原因与证据标签 |
|---|---|---|---|---|---|---|
| **Windows 记事本 (Classic Win32 Notepad)** (`notepad.exe`, Win10 LTSC 2021) | Win10 | `backgroundExperimental` | **完全支持**（后台遮挡仍可 WGC 采集） | **部分支持（1A+1B）**：`WM_CHAR`/基础按键/简单点击/滚轮/UIA `SetValue` 可后台生效；组合键（`Ctrl+S`/`Ctrl+A`）、拖拽、拼音 IME 候选框拒绝。 | **完全支持**（含中文拼音 IME、组合键、拖放） | Classic Win32 `Edit` 控件直接响应 `WM_CHAR` 与 UIA，但 `PostMessage` 不更新 `GetKeyState` 导致组合键失效。`[API规范-Win10 LTSC 2021]` `[待Win10实机验证]` |
| **Windows 新版记事本 (Win11 / Store WinUI)** | Win11 | `compatibleOnly` *(若宿主为 `ApplicationFrameWindow`)* / `semanticSupported` | **完全支持** | **仅限 1A 语义**：WinUI/XAML `CoreInput` 忽略顶层 `PostMessage` 键鼠，仅部分 UIA 按钮/菜单可用。 | **完全支持** | WinUI 3 / XAML Islands 独立输入线程忽略传统 `PostMessage`。`[API规范-Win10 LTSC 2021]` |
| **浏览器 (Chrome / Edge / Firefox)** (`Chrome_WidgetWin_1`) | Win / macOS | `compatibleOnly` | **完全支持**（注意：部分浏览器开启硬件 DRM 受保护视频会黑屏） | **不支持原始键鼠**：网页点击、打字、滚轮、快捷键在后台全部不可靠（模式一下明确拒绝，不静默降级）；仅少量原生顶层按钮/UIA/AX 节点可能响应。 | **完全支持**（含多标签、网页表单、拼音输入、DevTools、拖放） | Chromium Aura/Compositor 与 Gecko 强依赖前台焦点、`GetKeyState` 及真实光标命中测试；macOS 需 `AXEnhancedUserInterface` 且仅暴露部分树。`[API规范-Win10 LTSC 2021]` `[OS机制限制]` `[待Win10实机验证]` |
| **Safari** (`com.apple.Safari`) | macOS | `compatibleOnly` | **完全支持** | **不支持原始键鼠**：仅部分标准工具栏 AX 按钮可在后台响应；网页内容交互需模式二。 | **完全支持** | WebKit 内容进程与 WindowServer 命中测试绑定全局活跃态与光标。`[API规范-Win10 LTSC 2021]` `[OS机制限制]` |
| **Microsoft Office (Word / Excel / PowerPoint)** (`WINWORD` / `EXCEL` / `POWERPNT`) | Win / macOS | `compatibleOnly` | **完全支持** | **不支持日常编辑**：文档画布/表格单元格输入、公式编辑、Ribbon 快捷键、选区拖拽在后台均不可靠（模式一下明确拒绝）；仅少量标准对话框按钮可走 1A 语义。 | **完全支持**（含中文拼音排版、单元格快捷键、复制粘贴、剪贴板 UTF-16/UTF-8） | Office 深度依赖前台焦点、`GetAsyncKeyState`、OLE/COM 选区与 Ribbon 激活状态；未聚焦文档投递 `WM_CHAR` 易丢字或破坏选区。`[API规范-Win10 LTSC 2021]` `[OS机制限制]` `[待Win10实机验证]` |
| **AutoCAD** (`acad.exe`) | Win | `compatibleOnly` | **完全支持**（后台出图/建模监看零干扰） | **不可用（严格拒绝 1B）**：CAD 视口绘图、命令行快捷键、中键平移/滚轮缩放、捕捉光标均依赖实时物理坐标与底层输入管线。 | **完全支持**（推荐开启 `yieldToLocalInput` 防止与主机操作冲突） | AutoCAD 视口基于 DirectX/OpenGL + 实时光标跟踪 + 全局快捷键状态，单会话下无法拥有第二独立光标。`[API规范-Win10 LTSC 2021]` `[OS机制限制]` `[待Win10实机验证]` |
| **SolidWorks** (`SLDWORKS.exe`) | Win | `compatibleOnly` | **完全支持**（后台装配体/仿真进度监看零干扰） | **不可用（严格拒绝 1B）**：3D 旋转/缩放、鼠标手势、特征树拖拽与快捷键均强依赖 OpenGL 视口焦点与全局异步键态。 | **完全支持**（含中键旋转、快捷键；需本机独占键鼠时段） | SolidWorks 3D 视口大量轮询 `GetAsyncKeyState` 与真实光标位置，对 `PostMessage` 完全失明。`[API规范-Win10 LTSC 2021]` `[OS机制限制]` `[待Win10实机验证]` |
| **Adobe Photoshop** | Win / macOS | `compatibleOnly` | **完全支持** | **不可用（严格拒绝 1B）**：画布笔刷、选区、图层拖拽、空格抓手与 `Ctrl/Cmd` 修饰键在后台全部失效。 | **完全支持**（注：专业压感数位板特性不在标准鼠标协议范围内） | 自绘 GPU 画布 + 实时修饰键轮询 + 全局焦点依赖，无标准 AX/UIA 画布语义。`[API规范-Win10 LTSC 2021]` `[OS机制限制]` `[待Win10实机验证]` |
| **VS Code / Electron 应用** | Win / macOS | `compatibleOnly` | **完全支持** | **不支持原始键鼠**：编辑器光标、命令面板、快捷键、终端面板在后台均不可靠（模式一下明确拒绝）。 | **完全支持**（DeskMelt 已针对 Electron 实施 `minimumKeyHold = 20ms` 防止瞬时按键丢帧） | 底层为 Chromium (`Chrome_WidgetWin_1` / Electron) 渲染器，依赖窗口激活与全局修饰键；macOS 上瞬时按键过短会被 Electron 忽略。`[实测-macOS 26.2]`（源码确认 `InputInjector.swift:44`） `[API规范-Win10 LTSC 2021]` `[待Win10实机验证]` |
| **Xcode** (`com.apple.dt.Xcode`) | macOS | `compatibleOnly` | **完全支持**（后台编译/构建日志监看零干扰） | **不支持原始键鼠**：仅少量原生工具栏/弹窗按钮可走 1A AX；代码编辑、调试快捷键、Simulator 交互需模式二。 | **完全支持** | 复杂多面板编辑器、全局快捷键与活跃文档上下文绑定前台应用。`[OS机制限制]` |
| **Final Cut Pro** (`com.apple.FinalCut`) | macOS | `compatibleOnly` | **完全支持**（后台导出/渲染监看零干扰） | **不可用（严格拒绝 1B）**：时间线拖动、J/K/L 穿梭、Metal 预览视口均需前台激活与全局 HID 事件。 | **完全支持** | Metal 专业非线性剪辑视口 + 全局键盘穿梭控制，无后台独立光标机制。`[OS机制限制]` |
| **macOS 文本编辑 (TextEdit) / 计算器 (Calculator)** | macOS | `backgroundExperimental` | **完全支持** | **1A 语义已实证有效；1B 键盘受限**：<br>• 1A `AXPress` / `AXValue` 可在**非活跃后台窗口**无干扰执行，**光标不动、焦点不抢**。<br>• 1B `CGEvent.postToPid`（需授予 PostEvent TCC）可发送普通 ASCII 按键，但 **IME/Kana-Eisu 切换失效**、**多窗口 PID 存在歧义**、**鼠标点击/拖拽不可靠**；无 TCC 时静默丢弃。 | **完全支持**（含中文拼音 IME、菜单、拖放） | 本机探针实测非活跃 AppKit 窗口 `AXPress` 触发且 `AXValue` 成功更新、光标/焦点零变化；无 TCC 时 `postToPid` 100% 丢弃；DeskMelt Phase 0 S3 实测 `postToPid` 导致 IME 失效。`[实测-macOS 26.2]` |
| **终端 (macOS Terminal / Windows Terminal / Classic ConHost)** | Win / macOS | `semanticSupported`（默认保守） | **完全支持**（后台日志/SSH 监控极佳） | **受限**：终端无完整 UIA/AX 字符网格语义；经典 ConHost 仅能接收极简 `WM_CHAR`，组合键（`Ctrl+C` 中断！）依赖全局键态，为避免误操作默认要求模式二。 | **完全支持**（含 `Ctrl+C`、复制粘贴、中文输出） | 终端组合控制键（`Ctrl+C`/`Ctrl+D`/`Ctrl+Z`）依赖真实修饰键状态；Windows Terminal 为 UWP/WinUI 宿主（`PseudoConsoleWindow`）。`[API规范-Win10 LTSC 2021]` `[待Win10实机验证]` |
| **提权 / 管理员窗口与 UAC 安全桌面** (Elevated / UIPI / `consent.exe`) | Win | `compatibleOnly`（强制） | **普通提权窗口可采集**；UAC 安全桌面需配合提权辅助服务 | **100% 不可用**：Windows UIPI（用户界面特权隔离）阻止非提权进程向管理员进程发送 `PostMessage`、`SendMessage`、UIA 写入及 `SendInput`。 | **支持（需显式安装并启用 `deskmelt-input-service` + 会话双方同意）** | Windows 内核 UIPI 安全边界；DeskMelt 通过可选 SYSTEM 服务在管理员显式授权后中继 `SendInput`（含 UAC `consent.exe` 安全桌面）。`[API规范-Win10 LTSC 2021]` `[OS机制限制]` `[待Win10实机验证]` |

---

## 4. 为什么单会话操作系统无法实现 CAD / Office 的真正后台双光标操控？`[OS机制限制]`

无论是 **Windows 10 Enterprise LTSC 2021** 还是 **macOS 26**，标准桌面登录会话（Windows `WinSta0\Default`、macOS Aqua WindowServer）都围绕以下三条内核/合成器单实例假设构建：

1. **单一硬件光标与命中测试管线**：系统仅维护一个全局指针坐标（`GetCursorPos` / `CGEvent.location`）。悬停高亮（`NSTrackingArea` / `WM_MOUSEMOVE`）、右键菜单、下拉弹窗、OLE/AppKit 拖放（`DoDragDrop` / `NSDraggingSession`）以及 Chromium/DirectX/OpenGL 视口拾取均直接读取该全局坐标。
2. **单一前景焦点与输入法上下文**：操作系统仅允许一个进程拥有前景键盘焦点（`GetForegroundWindow` / `frontmostApplication`），输入法引擎（Windows IMM32/TSF、macOS TIS）与全局键盘状态表（`GetAsyncKeyState` / `NSEvent.modifierFlags`）严格绑定到前台活动窗口。
3. **虚拟桌面 ≠ 多路独立输入**：
   - Windows 虚拟桌面（`IVirtualDesktopManager`）只是对窗口设置 `DWMWA_CLOAKED`，所有桌面仍共用同一光标与同一前景队列，且 WGC 会暂停采集 cloaked 窗口。
   - Windows `CreateDesktopW` 同一时刻仅允许一个活动输入桌面接受硬件合成与正常交互。
   - **真正的多人并发完全隔离**在架构上只能通过 **OS 会话级虚拟化** 实现：例如 Windows Server Multi-Session RDS、Hyper-V / Windows Sandbox 独立轻量虚机，或 macOS `Virtualization.framework` 独立虚拟机。这属于虚拟化/多会话层能力，而非单会话桌面软件可通过 API 绕过的限制。

**EasyApp 的诚实工程解法**：
- **后台看画面（零打扰）** → **模式三（只读模式）**，利用 ScreenCaptureKit / WGC 实现真正后台无遮挡采集；
- **轻量原生表单/控件（零打扰）** → **模式一（独立操作模式）**，利用 AX/UIA 语义层 + 严格白名单定向投递，**拒绝静默降级**；
- **专业软件全兼容操控（CAD/SolidWorks/Office/PS/IDE）** → **模式二（兼容操作模式）**，通过明确 UI 标识 + **本机用户输入优先让步守护（1500 ms `LocalActivityGuard`）**，做到安全、可控、透明、不互抢。

---

## 5. 可复现的实机验证手册（1× Mac mini + 3× Win10 LTSC 2021）

### 5.1 Mac mini（macOS 26.2）可复现验证步骤 `[实测-macOS 26.2]`

```bash
# 1. 编译非破坏性输入探针到 /tmp（不污染代码仓库）
swiftc -module-cache-path /tmp/swift-module-cache \
  tools/input-probe-macos/probe.swift \
  -o /tmp/easyapp-input-probe

# 2. 运行默认回归验证（TCC 状态 + 后台非活跃 AppKit AX 验证）
/tmp/easyapp-input-probe
# 验收标准：输出 `Self-probe invariants = PASS`，`focusUnchanged:true`，`cursorUnmoved:true`，退出码 0。

# 3. （可选，仅在 Terminal 已获“辅助功能”TCC 授权的交互桌面下）
# 打开一个空白 TextEdit 窗口，保持 Terminal 处于前台，再执行：
TEXTEDIT_PID=$(pgrep -x TextEdit | head -n 1)
/tmp/easyapp-input-probe --pid "$TEXTEDIT_PID" --ax --post-key
# 验收标准：检查 TextEdit 是否收到 'a' 且 Terminal 焦点与光标均未变化；同时观察中文拼音 IME 切换在后台无法生效（复现 Phase 0 S3 边界）。
```

### 5.2 3× Windows 10 Enterprise LTSC 2021 实机验收矩阵 `[待Win10实机验证]`

在每台 Win10 LTSC 2021 宿主机部署 `deskmelt-server-win` 并从 Mac mini（`DeskMeltClient`）经 EasyTier 组网连接后，按以下 6 项逐一勾选验收：

| 序号 | 测试用例 | 宿主机状态与操作 | 预期通过标准 |
|---|---|---|---|
| **W-1** | **模式三（只读）后台无遮挡采集** | 将 SolidWorks / AutoCAD / Word / Chrome 置于后台，本机前台打开其他窗口持续打字移动鼠标；客户端以 `readOnly` 连接。 | 客户端画面流畅更新无遮挡；客户端任意点击/按键/菜单操作均被服务端拒绝，宿主机光标与焦点零抖动。 |
| **W-2** | **模式一（1A 语义）后台操控原生控件** | 将客户端设备权限设为 `background`；打开宿主机一个含按钮/文本框的原生 Win32 或资源管理器窗口置于后台，调用 UIA `ElementAction`（`Press`/`SetValue`）。 | 控件动作生效；宿主机前台窗口不被切走，物理光标不移动。 |
| **W-3** | **模式一（1B 定向）经典记事本与零静默降级** | 保持 `background` 模式：(a) 向后台 Classic `notepad.exe` 输入纯文本 `hello`；(b) 向后台 Chrome / Word / AutoCAD 发送鼠标点击或 `Ctrl+S`。 | (a) 记事本后台收到文本且不抢焦点；(b) Chrome/Word/AutoCAD 及组合键被明确拒绝并记录/提示 `unsupported in background`，**绝不触发 `SendInput` 抢焦点或动光标**。 |
| **W-4** | **模式二（兼容）全量专业软件验证** | 切换为 `compatible` 模式；远程操作 Chrome、Office（Word/Excel）、VS Code、AutoCAD、SolidWorks、Photoshop，测试中文拼音输入与 `⌘C`/`⌘V` ↔ `Ctrl+C`/`Ctrl+V`。 | 画面、鼠标、滚轮、组合快捷键、中文拼音候选框定位与剪贴板全部正常。 |
| **W-5** | **模式二本机共存让步守护（`yield_to_local_input`）** | 保持 `compatible` 模式（默认开启 `yield_to_local_input = true`）；远程持续移动鼠标/打字期间，宿主本机人员手动晃动物理鼠标或按键。 | 服务端 `LocalActivityDetector` 立即在 1500 ms 窗口内让步暂停远程注入，主机物理操作优先，不出现光标剧烈拉扯。 |
| **W-6** | **管理员窗口（UIPI）边界验证** | 在宿主机以管理员身份运行一个控制台/工具窗口：(a) 未安装/未开启 `deskmelt-input-service`；(b) 显式开启并双端同意提权控制。 | (a) 模式一/二均诚实受 UIPI 阻断（不假报成功）；(b) 模式二经 `deskmelt-input-service` 可正常操作管理员窗口及 UAC 提示。 |
