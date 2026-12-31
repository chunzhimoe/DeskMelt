# 2026-12-31 Phase 6：诚实三模式输入隔离、本机共存守护与应用兼容性矩阵

## 1. 修改目标与问题背景
DeskMelt v0.9.3 双端视频采集（macOS `ScreenCaptureKit` / Windows `Windows.Graphics.Capture`）天然支持后台窗口隔离，但原有输入注入（macOS `.cghidEventTap` + `AXWindowController.activate`；Windows `SendInput` + `bring_to_front`）全部会抢占本机焦点与真实光标。受单桌面会话 OS 物理限制，不能虚假宣称对任意应用（如 CAD/Office/Electron）都能无干扰并发双光标操控。Phase 6 落地 **诚实三模式输入架构（`P-input-isolation`）**、**严格零静默降级不变量**、**本机操作自动礼让守护（`LocalActivityGuard`）**、**非破坏性 macOS 探针工具** 以及 **完整中英应用兼容性矩阵**。

## 2. 核心架构与不变量（Swift ↔ Rust 双端共享夹具锁定）
1. **统一策略与分类器（`P-input-isolation`）**：
   - `AppInputSupportTier`：`semanticSupported` / `backgroundExperimental` / `compatibleOnly`（准确识别提权/UIPI 窗口、Chromium/Electron/VS Code、AutoCAD、SolidWorks、Photoshop、Office、Xcode、Final Cut、Firefox/Safari 为 `compatibleOnly`；识别经典 Notepad/TextEdit/Calculator 为 `backgroundExperimental`）。
   - `decideInputDispatch` / `decide_input_dispatch`：
     - **Mode 3（`readOnly`）**：服务端硬拒绝全部输入、菜单点击、元素操作与解锁请求（仅视频+音频只读观看，零宿主干扰）。
     - **Mode 1（`background` — 后台实验性，零静默降级）**：语义动作（`AXUIElement` / UI Automation `ElementAction`、`MenuPress`）跳过 `activateAndRun`/`bring_to_front` 在后台执行；基础键入/点击/滚轮仅对 `backgroundExperimental` 级应用执行靶向后台投递（macOS `CGEvent.postToPid` + AX 命中点击；Windows `PostMessageW` + `ChildWindowFromPointEx`），其余应用或复杂操作（组合键/拖拽/IME 切换）明确返回不支持提示，**绝不静默降级为抢焦点的全局注入**。
     - **Mode 2（`compatible` — 兼容全局 + 本机共存守护）**：完整支持全部应用与复杂交互；默认开启 `yieldToLocalInput = true`（`LocalActivityGuard` 1500 ms 礼让窗口 + 120 ms 自注入回声容差），本机用户动鼠标/敲键盘时自动避让，防止光标拉锯。
2. **独立复测工具与文档**：
   - `tools/input-probe-macos/probe.swift`（+ `README.md`）：独立无害的 macOS 探针，实测本机 AX 后台点击/改值、TCC 状态及无 PostEvent 权限时 `postToPid` 诚实丢弃行为，不绕过任何 OS 权限。
   - `docs/APP_COMPATIBILITY_MATRIX.md`：按应用分类列出三模式支持度、证据标签（`[实测-macOS 26.2]` / `[API规范-Win10 LTSC 2021]` / `[OS机制限制]` / `[待Win10实机验证]`）及 4 设备实机回归清单。

## 3. 修改文件与核心符号

### A. 共享契约与一致性夹具（`Packages/DeskMeltKit/Tests/Fixtures/`）
- `parity.json`：注册 `P-input-isolation`（`InputIsolationPolicy.swift` / `decideInputDispatch` ↔ `dm-core/src/input_isolation.rs` / `decide_input_dispatch`，总计 80 条）。
- `input/input-isolation.json`：28 条应用分级用例 + 18 条三模式分发用例 + 2 组多步 `LocalActivityGuard` 时序场景。

### B. macOS / Swift（`Packages/DeskMeltKit` + `Apps/DeskMeltServer` + `tools/input-probe-macos`）
- **新增**：
  - `Packages/DeskMeltKit/Sources/DMInput/InputIsolationPolicy.swift`（`// parity: P-input-isolation`：`DeviceInputMode`、`AppInputSupportTier`、`InputEventCategory`、`InputDispatchDecision`、`classifyAppCompatibility`、`decideInputDispatch`、`LocalActivityGuard`）
  - `Packages/DeskMeltKit/Tests/DMInputTests/InputIsolationFixtureTests.swift`（夹具测试 + 54 组合零静默降级穷举断言）
  - `Apps/DeskMeltServer/BackgroundInputInjector.swift`（Layer 1A 无激活 AX 语义动作/菜单、Layer 1B `CGEvent.postToPid` + AX 命中点击、`LocalActivityMonitor`）
  - `tools/input-probe-macos/{probe.swift,README.md}`
- **修改**：
  - `Packages/DeskMeltKit/Package.swift`、`DMTransport/DevicePermissions.swift`（`DMTransport` 依赖 `DMInput` 并 re-export `DeviceInputMode`）
  - `Apps/DeskMeltServer/{InputInjector.swift,ClientSession.swift,ServerSettings.swift,ServerSettingsView.swift}`（三模式路由、自注入标记、`yieldToLocalInput` 设置与安全页三模式说明）
  - `Packages/DeskMeltKit/Sources/DMLocalization/Resources/{en,ja,zh-Hans}.lproj/Localizable.strings`（三语同步新增 8 条，共 793 条）

### C. Windows / Rust（`Apps/DeskMeltRust`）
- **新增**：
  - `crates/dm-core/src/input_isolation.rs`（`// parity: P-input-isolation`：`classify_app_compatibility`、`decide_input_dispatch`、`LocalActivityGuard` 及单测）
  - `crates/dm-core/tests/input_isolation.rs`（验证共享夹具 `input/input-isolation.json` 全部用例）
  - `crates/deskmelt-server-win/src/win/background_input.rs`（`BackgroundInjector`：`PostMessageW` 子窗口投递；`LocalActivityDetector`：`GetLastInputInfo` + 32 位 tick 回绕保护）
- **修改**：
  - `crates/dm-core/src/lib.rs`、`crates/deskmelt-server-win/src/win/mod.rs`：导出新模块。
  - `crates/deskmelt-server-win/src/{config.rs,settings_form.rs,server/input.rs,server/session.rs,win/settings_window.rs}` 与 `resources/locales/{en,ja,zh-Hans}.json`：三模式执行引擎（`Background` 跳过 UIA `bring_to_front`、零静默降级至 `SendInput`）、`yield_to_local_input` 配置与三语设置项。

### D. 兼容性矩阵文档
- `docs/APP_COMPATIBILITY_MATRIX.md`：中英对照完整应用兼容性矩阵与 4 设备验证步骤。

## 4. 修改前后行为差异
- **修改前**：即使仅执行语义 UIA/AX 动作也会强制激活远端窗口；客户端输入与本机用户共享桌面时易发生光标争夺；缺少应用分级与诚实模式边界说明。
- **修改后**：服务端严格区分 Read-Only / Background（零静默降级） / Compatible Global（本机操作 1500 ms 自动礼让）；提供可复现 macOS 探针与诚实兼容性矩阵。

## 5. 实际执行的测试命令及结果
1. `python3 scripts/check-logic-parity.py`：**PASS**（`80 entries, 0 errors, 0 warnings`）
2. `python3 scripts/check-android-strings.py`：**PASS**（退出码 0；`401 shared and the same, 0 different, 0 missing ja`；苹果 793 英文词条）
3. `plutil -lint`（`en`/`ja`/`zh-Hans` `Localizable.strings`）：**PASS（全部 OK）**
4. `CARGO_TARGET_DIR=/tmp/deskmelt-cargo-target cargo +1.95-aarch64-apple-darwin test --manifest-path Apps/DeskMeltRust/Cargo.toml --workspace --locked --offline`：**PASS**（**1,392 passed, 0 failed, 0 ignored**，含 `dm-core/tests/input_isolation.rs` 验证 Swift 共享夹具）
5. `CARGO_TARGET_DIR=/tmp/deskmelt-cargo-target cargo +1.95-aarch64-apple-darwin check --manifest-path Apps/DeskMeltRust/Cargo.toml --workspace --tests --target x86_64-pc-windows-msvc --locked --offline`：**PASS**（0 errors, 0 warnings）
6. `CLANG_MODULE_CACHE_PATH=/tmp/clang-module-cache SWIFT_MODULECACHE_PATH=/tmp/clang-module-cache TMPDIR=/tmp swift build --package-path Packages/DeskMeltKit --disable-sandbox --scratch-path /tmp/deskmelt-swift-build --cache-path /tmp/swiftpm-cache --target DMClient` & `--target DMTheme`：**PASS**
7. `swiftc -parse -swift-version 6`（全部 5 个服务端 Swift 文件与独立 `tools/input-probe-macos/probe.swift`）：**PASS**

## 6. 未验证事项与已知风险
- **macOS 跨进程 TCC 实机测试**：本机无完整 Xcode 及桌面 TCC Accessibility/PostEvent 授权，完整 App 打包及授权态跨进程 `postToPid` / 本机鼠标共存实测需在真实授权桌面执行。
- **Windows 10 Enterprise LTSC 2021 真机测试**：`PostMessageW` 投递 Notepad 与 `GetLastInputInfo` 物理共存实测待 Windows 10 真机按 `docs/APP_COMPATIBILITY_MATRIX.md` 清单验证。

## 7. 下一阶段依赖与后续工作
- 进入 **Phase 7（剪贴板、文件传输、Win10 LTSC 音频回退与 EasyTier 性能调优）**：落地 Win10 LTSC 2021 Build 19044 经典 WASAPI 设备回环回退（修复 `win/loopback.rs` 仅支持 Win11+ Process Loopback 的兼容性缺口）及传输/弱网体验调优。

## 8. Git 状态
- 分支：`feat/easyapp`
- 提交与推送状态：随本归档一并提交至本地 `feat/easyapp` 分支（暂不推送远程）。
