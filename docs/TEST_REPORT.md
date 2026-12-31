# EasyApp 功能测试与验证报告（Test Report）

> **分支 / Branch**：`feat/easyapp`（基于 DeskMelt v0.9.3 `59d5f2d3c381cebaba8fe1baf91ccaa173a2df4e`）  
> **最新已验提交 / Verified Head**：`07e5a45`（Phase 0 – Phase 7 全部完成并逐段验收归档）  
> **测试宿主机环境**：Apple Silicon Mac mini，macOS 26.2 (Build 25C56, `arm64`, 10 cores)，Apple Swift 6.2.3（CommandLineTools，无完整 `/Applications/Xcode.app`），Rust `1.95-aarch64-apple-darwin`（`cargo 1.95.0`，含 `x86_64-pc-windows-msvc` 与 `x86_64-pc-windows-gnu` 目标）。  
> **诚实声明**：本报告严格区分**已在本机实际执行并通过的测试**与**受本地工具链/多机物理条件限制、需在 GitHub Actions CI 或 4 设备实机完成的验收项**；绝不伪造未执行的测试结果，也绝不将编译检查或文档推导冒充实机运行测试。

---

## 1. 验证总览（Phase 0 – Phase 7 逐段实测台账）

| 阶段 | Git Commit | 逻辑一致性 (`check-logic-parity.py`) | 多端文案 (`check-android-strings.py` / `plutil`) | Rust 全工作区单测 (`cargo test --workspace`) | Windows MSVC 交叉检查 (`--target x86_64-pc-windows-msvc`) | SwiftPM / `swiftc` 校验 | 阶段状态 |
|---|---|---|---|---|---|---|---|
| **Phase 0**（审计与基线） | `9c9417c` | `73 entries, 0 err/warn` | `401 shared, 0 diff` | `1,340 passed, 0 failed` | `PASS` (0 err/warn) | `DMClient` build PASS | **PASS** |
| **Phase 1**（EasyTier 网络解耦） | `ab5a3c1` | `75 entries, 0 err/warn` | `401 shared, 0 diff` | `1,361 passed, 0 failed` | `PASS` (0 err/warn) | `DMClient`/`DMTheme` + 15 文件 `swiftc -parse` PASS | **PASS** |
| **Phase 2**（身份/E2E加密/RBAC） | `9807370` | `78 entries, 0 err/warn` | `401 shared, 0 diff` | `1,373 passed, 0 failed` | `PASS` (0 err/warn) | `DMClient`/`DMTheme` + 6 文件 `swiftc -parse` PASS | **PASS** |
| **Phase 3**（应用目录/白名单/App Center） | `abae6f6` | `79 entries, 0 err/warn` | `401 shared, 0 diff` | `1,383 passed, 0 failed` | `PASS` (`--tests`, 0 err/warn) | `DMClient`/`DMTheme` + 7 文件 `swiftc -parse` PASS | **PASS** |
| **Phase 4**（无缝本地启动器） | `4bb7197` | `79 entries, 0 err/warn` | `401 shared, 0 diff` | `1,388 passed, 0 failed` | `PASS` (`--tests`, 0 err/warn) | `DMClient`/`DMTheme` + 6 文件 `swiftc -parse` PASS | **PASS** |
| **Phase 5**（`zh-Hans` 全平台本地化） | `aecc419` | `79 entries, 0 err/warn` | `401 shared, 0 diff` + 7 `.strings/.stringsdict` `plutil` OK | `1,388 passed, 0 failed` | `PASS` (`--tests`, 0 err/warn) | `DMClient`/`DMTheme` + 独立 785 键三语测试 PASS | **PASS** |
| **Phase 6**（诚实三模式输入隔离） | `8b08fc7` | `80 entries, 0 err/warn` | `401 shared, 0 diff` + `plutil` OK (793 键) | `1,392 passed, 0 failed` | `PASS` (`--tests`, 0 err/warn) | `DMClient`/`DMTheme` + 5 文件 + `probe.swift` PASS | **PASS** |
| **Phase 7**（音频回退/剪贴板/续传/遥测） | `07e5a45` | **`82 entries, 0 err/warn`** | **`401 shared, 0 diff` + `plutil` OK (799 键)** | **`1,399 passed, 0 failed, 0 ignored`** | **`PASS` (`--tests`, 0 err/warn)** | **`DMClient`/`DMTheme`/`DMSettingsPictures` + 服务端校验 PASS** | **PASS** |

---

## 2. 已实测通过项详述（Evidence-Backed Results）

### 2.1 Rust 全工作区单元测试（9 个 Crate，1,399 项全部通过）
执行命令：
```bash
cargo +1.95-aarch64-apple-darwin test --manifest-path Apps/DeskMeltRust/Cargo.toml --workspace --locked --offline
```
结果：**`1,399 passed, 0 failed, 0 ignored`**（覆盖 `dm-protocol`、`dm-core`、`dm-client-core`、`dm-win`、`deskmelt-server-win`、`deskmelt-client-win`、`deskmelt-input-service`、`deskmelt-mcp`、`dm-android`）。

核心新增验证覆盖：
- **网络解耦与 EasyTier (`P-network-policy`, `P-easytier-status`)**：`dm-core/tests/network_policy.rs`（15 组 CIDR + 67 组策略判定）与 `dm-core/tests/easytier_status.rs`（EasyTier v2.3–v2.6 / v2.7+ / 多实例数组 JSON 解析及 `Local` / `PublicServer_*` 过滤）。
- **端到端加密与防 MITM (`P-device-identity`, `P-secure-channel`, `P-device-permissions`)**：
  - `dm-core/tests/secure_channel.rs`：加载由 Swift `CryptoKit` 生成的黄金夹具 `Packages/DeskMeltKit/Tests/Fixtures/transport/secure-channel.json`，验证 Ed25519 `device_id`、X25519 双向握手 `transcript_1`/`transcript_2`、HKDF-SHA256 `c2s`/`s2c` 密钥及 3 条 ChaCha20-Poly1305 密文记录与 Swift **按位完全一致**。
  - `dm-client-core/tests/driver.rs`：实时 TCP 加密握手、`DriverEvent::PeerVerified` 及篡改服务端公钥后的 **MITM 公钥固定拒绝**集成测试。
  - `dm-core/tests/device_permissions.rs`：5 组 RBAC 与白名单动作授权校验。
- **应用目录与共享白名单 (`P-app-sharing-policy`)**：`dm-core/tests/app_sharing_policy.rs`、`app_catalog`、`app_center`（默认拒绝策略、路径规范化、跨主机合并）。
- **本地启动器与静默启动状态机**：`deskmelt-client-win::shortcuts`（3 项）与 `dm-client-core::app_launch`（15s 超时静默启动状态机 2 项）。
- **简体中文本地化与 Locale 归一化**：`dm-core::localization`（`zh-CN` / `zh-Hans-CN` / `zh-SG` → `zh-hans`，`zh-TW`/`zh-Hant*` 隔离）、`deskmelt-server-win::localization`（208+ 键三语 100% 键与占位符一致）、`dm-client-core::localized`（430+ 键 `ja.json` 与 `zh-Hans.json` 100% 覆盖校验）。
- **诚实三模式输入隔离 (`P-input-isolation`)**：`dm-core/tests/input_isolation.rs` 验证 `input/input-isolation.json`（28 条应用分级 + 18 条分发决策，确认 `background` 模式零静默降级至全局输入 + 2 组 `LocalActivityGuard` 1500 ms 礼让时序场景）。
- **传输策略、多主机剪贴板隔离、性能遥测与能力评估 (`P-transfer-resume`, `P-perf-stats`)**：`transfer_policy`（12 条中文/复合后缀文件名冲突 + 5 条 `.easyapp.part` 断点检查点）、`perf_stats`（3 组 FPS/码率/丢包/RTT 遥测）、`clipboard_isolation_guard_*`（防 Server A → Server B 剪贴板串流）、`capabilities`（NVENC/QSV/AMF 分类及 Win10 LTSC 2021 Build 19044 WASAPI Process Loopback 不可用回退判定）。

### 2.2 Windows 目标交叉编译与测试代码类型检查
执行命令：
```bash
cargo +1.95-aarch64-apple-darwin check --manifest-path Apps/DeskMeltRust/Cargo.toml --workspace --tests --target x86_64-pc-windows-msvc --locked --offline
```
结果：**PASS（0 errors, 0 warnings）**，完整类型检查全部 9 个 crate 的 `#[cfg(windows)]` 生产代码与 Windows 平台测试（含 WGC、经典 WASAPI 设备回环回退、COM `IShellLinkW`、`PostMessageW`、`GetLastInputInfo`、`Credential Manager`、DXGI 能力探测、DirectWrite `zh-cn`、UIA 等）。

### 2.3 SwiftPM 库编译、`swiftc` 检查与词库校验（macOS 26.2 arm64 CLT）
- `swift build --package-path Packages/DeskMeltKit --disable-sandbox --scratch-path /tmp/deskmelt-swift-build --target DMClient` & `--target DMTheme` & `--target DMSettingsPictures`：**PASS**（覆盖 `DMProtocol`, `DMTransport`, `DMInput`, `DMFileTransfer`, `DMVideo`, `DMAudio`, `DMAudioObjC`, `DMGamepad`, `DMLocalization`, `DMClient`, `DMTheme`, `DMSettingsPictures`）。
- 服务端核心 Swift 源码静态类型/语法检查：51 个 `Apps/DeskMeltServer/*.swift` 核心文件经 `swiftc -typecheck` / `-parse -swift-version 6` 校验通过（0 errors）。
- Apple 本地化词库校验：`plutil -lint` 校验 `en.lproj` / `ja.lproj` / `zh-Hans.lproj` 的 `Localizable.strings`（799 键三语 100% 键与格式符一致）、`Localizable.stringsdict` 与 3 个 App 的 `InfoPlist.strings`：**全部 OK**。
- 独立 `swiftc` 夹具验证套件（在无 Xcode 的 CLT 环境下执行）：`NetworkPolicy`、`EasyTierStatus`、`SecureChannel`、`DevicePermissions`、`AppSharingPolicy`、`InputIsolationPolicy`（含 54 组合零静默降级穷举）、`TransferPolicy`、`StreamPerfStats`、`L10n` 运行时查找全部 **PASS**。

### 2.4 跨语言逻辑一致性与多端文案脚本
- `python3 scripts/check-logic-parity.py`：**PASS**（**`82 entries, 0 errors, 0 warnings`**，含全部 9 项新增 EasyApp 跨端规则：`P-network-policy`、`P-easytier-status`、`P-device-identity`、`P-secure-channel`、`P-device-permissions`、`P-app-sharing-policy`、`P-input-isolation`、`P-transfer-resume`、`P-perf-stats`）。
- `python3 scripts/check-android-strings.py`：**PASS**（退出码 0；`401 shared and the same, 0 different, 0 missing ja`）。

### 2.5 本机 macOS 26.2 实机探针实测
1. **非破坏性独立输入探针（`tools/input-probe-macos/probe.swift`）**：
   - 环境：`Version 26.2 (Build 25C56)`，`uid=501`，沙箱内 TCC 全为 `false`（`AXIsProcessTrusted=false`, `CGPreflightPostEventAccess=false`, `CGPreflightListenEventAccess=false`, `CGPreflightScreenCaptureAccess=false`）。
   - **后台非活跃 AppKit AX 验证**：`AX kAXWindowsAttribute err = 0`；`AXPress` 触发按钮回调（`actionFired=true, clicks=1`）；`AXValue` 成功更新文本框（`"before" -> "ax_bg_verified"`, `err=0`）；**`focusUnchanged=true, cursorUnmoved=true, targetActive=false, targetKey=false` → `Self-probe invariants = PASS`**。
   - **无 TCC 时 `postToPid` 诚实丢弃验证**：`selfPostToPidKeyEvents=0, selfPostToPidScrollEvents=0`；`--pid 1 --ax --post-key` 安全跳过（`skipped_tcc_accessibility_not_granted` / `skipped_tcc_post_event_not_granted`）。
2. **硬件能力探测（`Apps/DeskMeltServer/SystemCapabilities.swift` `SystemCapabilities.detect()`）**：
   - 本机实测返回：`macOS 26.2.0`、`arm64`、`10 cores`、`ScreenCaptureKit` 可用、Metal/VideoToolbox 探测与最低配置评估通过（**PASS**）。

---

## 3. 未在本机执行项说明（诚实边界）

以下测试因本机工具链或物理设备边界**尚未在本机执行**，已纳入第 4 节 CI 与 4 设备实机验收清单：
1. **`[CI构建待执行]`** Apple `swift test --package-path Packages/DeskMeltKit`（Swift Testing `_Testing_Foundation`）与 `xcodebuild` 完整构建 `DeskMeltServer.app` / `DeskMeltClient.app` / `DeskMeltProxy.app` 及通用 `.dmg`（本机仅装 CommandLineTools，无 `/Applications/Xcode.app`）。
2. **`[CI构建待执行]`** Windows x64 Release 二进制（`.exe`）编译与 NSIS 简体中文安装程序（`packaging/windows/deskmelt.nsi`）打包（本机无 `mingw-w64` / `makensis` / Windows MSVC 链接器）。
3. **`[待实机验收]`** 3× Windows 10 Enterprise LTSC 2021（Build 19044）+ 1× Mac mini 真实 EasyTier 4 节点联调、真机中文拼音 IME 候选框定位、经典 WASAPI 设备回环音频、DXGI/MFT 硬编与 UIPI 提权窗口控制。

---

## 4. 4 设备实机与 CI 端到端验收清单（A-1 – A-14）

对应项目 14 项核心交付验收标准，面向用户的 **3 台 Windows 10 Enterprise LTSC 2021 PC + 1 台 Apple Silicon Mac mini** 通过 **EasyTier** 组网环境：

| 验收编号 | 验收维度 | 具体测试场景与通过判据 | 当前状态 |
|---|---|---|---|
| **A-1** | **CI 跨平台可安装产物** | 运行 `.github/workflows/easyapp-ci-release.yml`（或 `scripts/build-easyapp-macos.sh` / `scripts/build-easyapp-windows.ps1`），产出 macOS Universal `.dmg` 与 Windows x64 `.zip` + NSIS 简体中文安装程序 `.exe`，4 台设备均可零报错安装启动。 | `[CI构建待执行]` |
| **A-2** | **零 Tailscale EasyTier 组网发现** | 4 台设备均不安装 Tailscale，仅运行 EasyTier；验证 EasyTier 自动发现（CLI/RPC `15888`/`15999`）、手动 IP+端口连接、扫码配对、自定义 CIDR 白名单及实时延迟显示。 | `[待实机验收]` |
| **A-3** | **端到端加密与防 MITM** | 抓包确认流量以 `EAPP\x01` 握手并全量加密（无明文控制/按键/密码/剪贴板）；更换服务端 Ed25519 密钥后重连，客户端必须拒绝连接并提示公钥变更告警。 | `[已单测通过]` / `[待实机验收]` |
| **A-4** | **设备身份、RBAC 与即时吊销** | 为客户端分配细粒度权限（查看/启动/控制/剪贴板/文件/音频/应用白名单）；在服务端撤销该信任设备，活跃会话必须在秒级内立即断开且无法重连。 | `[已单测通过]` / `[待实机验收]` |
| **A-5** | **应用目录扫描与默认拒绝白名单** | Win10 LTSC 2021（无 Store）扫描到开始菜单/桌面/注册表安装的专业软件（AutoCAD/SolidWorks/Office/Chrome）；macOS 扫描 `/Applications`；未加入白名单的应用在 `listApps`、`launchApp`、`listWindows`、`openStream` 四处全部不可见且不可启动。 | `[已单测通过]` / `[待实机验收]` |
| **A-6** | **跨主机统一 App Center** | Mac mini 客户端同时连接 3 台 Win10 宿主机，App Center 聚合显示全部已发布远程应用、真实图标、所属主机标签、搜索筛选与分组视图。 | `[待实机验收]` |
| **A-7** | **无缝本地启动器（macOS & Windows）** | macOS 导出代理至 `~/Applications/EasyApp/*.app`，经 Spotlight / Dock 一键静默拉起远端窗口；Windows 生成开始菜单/桌面 `.lnk`（含 `.ico` 与 `AppUserModelID`），双击静默拉起；目标离线时弹出友好中文错误提示，15s 超时可恢复。 | `[待实机验收]` |
| **A-8** | **全平台简体中文（`zh-Hans`）体验** | macOS 服务端/客户端/代理弹窗、Windows 服务端/客户端/DirectWrite 渲染与 NSIS 安装向导均完整显示自然简体中文，无残余未翻译英文或日文汉字异体字形；支持切换 `zh-Hans`/`en`/`ja`。 | `[已词库校验]` / `[待实机验收]` |
| **A-9** | **中文拼音 IME 与 `⌘↔Ctrl` 快捷键** | Mac ↔ Win10 双向测试中文拼音输入（含 macOS Caps Lock 切换不泄漏至远端、候选框紧跟远端光标、不出现乱码）及 `⌘C`/`⌘V`/`⌘A`/`⌘Z`/`⌘S` ↔ `Ctrl+C/V/A/Z/S` 自动映射与中文文件名。 | `[待实机验收]` |
| **A-10** | **模式三（只读）与模式一（独立操作，零静默降级）** | ① `readOnly` 模式下后台遮挡窗口流畅观看且全部输入被服务端硬拒；② `background` 模式下原生控件 AX/UIA 动作与经典记事本键入不抢焦点不动光标；③ `background` 模式下向 AutoCAD/SolidWorks/Office/Chrome 发键鼠或组合键必须明确提示不支持，**绝不静默抢焦点**。 | `[macOS自探针通过]` / `[待实机验收]` |
| **A-11** | **模式二（兼容）专业软件与本机共存守护** | `compatible` 模式下流畅操作 AutoCAD、SolidWorks、Photoshop、Office、Chrome、VS Code；宿主机人类用户手动移动物理鼠标或按键时，`LocalActivityGuard`（1500 ms）立即礼让，避免光标拉锯。 | `[已单测通过]` / `[待实机验收]` |
| **A-12** | **多主机剪贴板隔离与文件断点/冲突策略** | 同时连 3 台 Win10：主机 A 复制的内容同步到 Mac 后**绝不自动转发给主机 B/C**；测试中文文件名拖拽上传/下载、冲突策略（重命名/覆盖/跳过）及中断后 `.easyapp.part` 校验与续传。 | `[已单测通过]` / `[待实机验收]` |
| **A-13** | **Win10 LTSC 2021 音频回退与硬件编解码** | Win10 LTSC 2021（Build 19044）上自动检测并平滑回退经典 WASAPI 设备回环输出声音；无 HEVC 扩展时自动回退 H.264 编码；启动日志与设置页展示真实 GPU/编码器与能力警告。 | `[已单测通过]` / `[待实机验收]` |
| **A-14** | **真实性能遥测与长时间稳定运行** | 4 设备经 EasyTier 连续运行 ≥ 30 分钟：查看真实 FPS、码率、RTT、丢包率、编解码耗时与进程 CPU 占用（无法获取的 GPU% 诚实显示 `N/A`），网络抖动断线后自动重连且不卡死、不遗留粘滞按键。 | `[待实机验收]` |
