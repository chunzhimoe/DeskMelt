# 2026-12-31 Phase 7：Win10 LTSC 音频回退、多主机剪贴板隔离、文件传输策略与真实性能遥测

## 1. 修改目标与问题背景
在 Phase 2 审计 Windows 10 Enterprise LTSC 2021（Build 19044）时，我们发现原 `deskmelt-server-win/src/win/loopback.rs` 仅使用 Windows 11（Build 20348+）引入的 `VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK`，在 LTSC 2021 上可能激活失败且无降级路径；同时，多主机并行连接场景需要防止主机 A 推来的剪贴板内容向外泄漏至主机 B，文件传输需要支持冲突策略（重命名/覆盖/跳过）与 `.easyapp.part` 断点续传状态，且需要基于真实测量（绝不虚构硬件占用率）的流媒体性能遥测与硬件能力探测。

## 2. 关键设计与实现要点
1. **Windows 10 Enterprise LTSC 2021（Build 19044）WASAPI 音频回环回退**：
   - `deskmelt-server-win/src/win/loopback.rs` 优先尝试 `activate_process_loopback`（带 `EVENTCALLBACK`）；在 Build < 20348 或激活失败时记录日志并自动回退至经典的 `IMMDeviceEnumerator::GetDefaultAudioEndpoint(eRender, eConsole)` + 共享模式 `AUDCLNT_STREAMFLAGS_LOOPBACK`（10 ms 轮询，不依赖 `EVENTCALLBACK`），保障 Win10 LTSC 2021 音频可用。
2. **文件冲突策略与断点续传基础（`P-transfer-resume`）**：
   - 双端共享 `FileConflictPolicy`（`rename` / `overwrite` / `skip`）、`resolveConflictFilename` / `resolve_conflict_filename`（支持中文/Unicode 文件名、`.tar.*` 复合后缀与点文件）以及 `TransferCheckpoint`（`<name>.easyapp.part` 原子落盘与 `canResume`）。
3. **多主机剪贴板隔离与独立全局开关**：
   - macOS（`ConnectionManager.ClipboardIsolationState`）与 Windows（`dm-core::clipboard::ClipboardIsolationGuard` + `deskmelt-client-win/src/clipboard.rs`）共同保证从 Server A 同步到本地的剪贴板内容**绝不回环外泄给 Server B/C**，而用户本机新复制的内容正常双向同步；服务端与客户端均增加独立的全局 `clipboardSharingEnabled` 与文件传输开关，叠加在每设备 RBAC 之上。
4. **诚实性能遥测与硬件能力探测（`P-perf-stats` + `SystemCapabilities`）**：
   - 双端共享 `StreamPerfSnapshot` 与 `PerfStatsAggregator`（滚动窗口 FPS、`bitrateKbps`、基于序号缺口的 `packetLossPercent`、EWMA 编码/解码耗时与 RTT）；无法真实读取的硬件指标严格返回 `nil`/`None`（不伪造百分比）。
   - macOS 新增 `SystemCapabilities.detect()`（OS 版本、架构、核心数、Metal 默认 GPU、VideoToolbox H.264/HEVC/低延迟能力、ScreenCaptureKit）与 Mach `task_info` 进程 CPU 采样 `ProcessCPUMonitor`；Windows 新增 `capabilities.rs` / `win/capabilities.rs`（DXGI GPU 厂商识别 NVENC/QSV/AMF、Win10 LTSC 2021 Build 19044 评估与启动日志）。

## 3. 修改文件与核心符号

### A. 共享契约与一致性夹具（`Packages/DeskMeltKit/Tests/Fixtures/`）
- `parity.json`：注册 `P-transfer-resume`（`resolveConflictFilename` ↔ `resolve_conflict_filename`）与 `P-perf-stats`（`computeSnapshot` ↔ `compute_snapshot`），总计 82 条。
- `transfer/transfer-policy.json`：12 条冲突文件名用例 + 5 条断点检查点用例。
- `video/perf-stats.json`：3 组多采样/空闲降频/亚秒窗口遥测场景。

### B. macOS / Swift（`Packages/DeskMeltKit` + `Apps/DeskMeltServer`）
- **新增**：
  - `Packages/DeskMeltKit/Sources/DMFileTransfer/TransferPolicy.swift`（`// parity: P-transfer-resume`）
  - `Packages/DeskMeltKit/Sources/DMVideo/StreamPerfStats.swift`（`// parity: P-perf-stats`）
  - `Packages/DeskMeltKit/Tests/DMFileTransferTests/TransferPolicyFixtureTests.swift`、`Tests/DMVideoTests/StreamPerfStatsFixtureTests.swift`
  - `Apps/DeskMeltServer/SystemCapabilities.swift`（`SystemCapabilities.detect()`、`ProcessCPUMonitor`）
- **修改**：
  - `Packages/DeskMeltKit/Sources/DMFileTransfer/{FileStaging.swift,FileTransferReceiver.swift}`、`Apps/DeskMeltServer/FileDelivery.swift`（冲突策略与 `.easyapp.part` 暂存）
  - `Packages/DeskMeltKit/Sources/DMClient/{ConnectionManager.swift,HostConnection.swift,StreamRenderer.swift}`（`ClipboardIsolationState`、独立剪贴板/文件开关、真实解码耗时与丢包统计）
  - `Apps/DeskMeltServer/{ServerSettings.swift,ServerClipboard.swift,ClientSession.swift,ServerSettingsView.swift,StreamPipeline.swift}`（全局开关、冲突策略、编码与 Mach CPU 遥测、设置页 GPU 展示）
  - `Packages/DeskMeltKit/Sources/DMLocalization/Resources/{en,ja,zh-Hans}.lproj/Localizable.strings`（三语同步新增 6 条，共 799 条）

### C. Windows / Rust（`Apps/DeskMeltRust`）
- **新增**：
  - `crates/dm-core/src/{transfer_policy.rs,perf_stats.rs}` 与 `crates/dm-core/tests/{transfer_policy.rs,perf_stats.rs}`
  - `crates/deskmelt-server-win/src/{capabilities.rs,win/capabilities.rs}`
- **修改**：
  - `crates/deskmelt-server-win/src/win/loopback.rs`（Win10 LTSC 2021 经典 WASAPI 设备回环自动回退）
  - `crates/dm-core/src/{lib.rs,clipboard.rs}`、`crates/deskmelt-client-win/src/clipboard.rs`（`ClipboardIsolationGuard` 多主机剪贴板隔离）
  - `crates/deskmelt-server-win/src/{lib.rs,main.rs,config.rs,settings_form.rs,server/{session.rs,stream.rs,transfer.rs},win/{mod.rs,settings_window.rs}}`、`resources/locales/{en,ja,zh-Hans}.json`、`crates/deskmelt-client-win/src/viewer/decoder.rs`（全局剪贴板开关、冲突策略、能力探测启动日志与真实编解码遥测）

## 4. 修改前后行为差异
- **修改前**：Win10 LTSC 2021 上音频捕获无回退机制；多主机同时连接时远端剪贴板可能串流；文件传输无可选冲突策略与 `.easyapp.part` 断点标记；缺少跨端一致的实时编解码/丢包遥测与硬件能力探测。
- **修改后**：Win10 LTSC 2021 自动回退经典 WASAPI 设备回环；多主机剪贴板严格防串流且支持独立全局开关；文件接收支持重命名/覆盖/跳过与原子 `.easyapp.part`；双端输出基于真实测量的性能遥测与本机 GPU/OS 能力探测。

## 5. 实际执行的测试命令及结果
1. `python3 scripts/check-logic-parity.py`：**PASS**（`82 entries, 0 errors, 0 warnings`）
2. `python3 scripts/check-android-strings.py`：**PASS**（退出码 0；`401 shared and the same, 0 different, 0 missing ja`；苹果 799 英文词条）
3. `plutil -lint`（`en`/`ja`/`zh-Hans` `Localizable.strings`）：**PASS（全部 OK）**
4. `CARGO_TARGET_DIR=/tmp/deskmelt-cargo-target cargo +1.95-aarch64-apple-darwin test --manifest-path Apps/DeskMeltRust/Cargo.toml --workspace --locked --offline`：**PASS**（**1,399 passed, 0 failed, 0 ignored**，含新增 `transfer_policy`、`perf_stats`、`clipboard_isolation_guard_*`、`capabilities` 与三语一致测试）
5. `CARGO_TARGET_DIR=/tmp/deskmelt-cargo-target cargo +1.95-aarch64-apple-darwin check --manifest-path Apps/DeskMeltRust/Cargo.toml --workspace --tests --target x86_64-pc-windows-msvc --locked --offline`：**PASS**（0 errors, 0 warnings）
6. `CLANG_MODULE_CACHE_PATH=/tmp/clang-module-cache SWIFT_MODULECACHE_PATH=/tmp/clang-module-cache TMPDIR=/tmp swift build --package-path Packages/DeskMeltKit --disable-sandbox --scratch-path /tmp/deskmelt-swift-build --cache-path /tmp/swiftpm-cache --target DMClient` & `--target DMTheme`：**PASS**
7. `swiftc -parse -swift-version 6`（全部 7 个修改/新增服务端 Swift 文件）：**PASS**

## 6. 未验证事项与已知风险
- **Windows 10 Enterprise LTSC 2021 真机音频与 DXGI 探测**：经典 WASAPI 设备回环真实音频流与 DXGI/MFT 编码器探测需在 Windows 10 Enterprise LTSC 2021 真机验证。
- **macOS 完整 App 构建与多主机 GUI 联调**：本机无完整 `/Applications/Xcode.app`，完整 App 打包与 4 设备真实 EasyTier 联调安排在 Phase 8 / 真机验收。

## 7. 下一阶段依赖与后续工作
- 进入最终 **Phase 8（CI/CD、跨平台打包、用户文档、MIT 合规核验与 4 设备联调清单）**。

## 8. Git 状态
- 分支：`feat/easyapp`
- 提交与推送状态：随本归档一并提交至本地 `feat/easyapp` 分支（暂不推送远程）。
