# EasyApp 开发进度与断点恢复（PROGRESS）

- **总体目标**：基于 DeskMelt v0.9.3（MIT），分 9 个阶段（Phase 0–8）演进为 EasyTier 优先、端到端加密、细粒度应用白名单、无缝本地启动、全量简体中文、诚实三模式输入隔离的跨平台远程窗口与应用工作台 EasyApp。
- **当前分支**：`feat/easyapp`（上游基线 `59d5f2d3c381cebaba8fe1baf91ccaa173a2df4e`）
- **已完成阶段**：
  - `Phase 0` — `PASS`（仓库初始化、基线验证、深度源码审计、EasyTier v2.x 调研、macOS 非破坏性输入探针、全套 Phase 0 规划与架构文档）
- **当前阶段及状态**：
  - `Phase 1`（网络层解耦与 EasyTier 优先适配）— `TODO`（待启动）
- **已验证内容**：
  - `python3 scripts/check-logic-parity.py`：PASS（73 entries, 0 errors, 0 warnings）
  - `python3 scripts/check-android-strings.py`：PASS（401 shared, 0 diff）
  - `cargo +1.95-aarch64-apple-darwin test --locked`（`Apps/DeskMeltRust`）：PASS（1,340 passed, 0 failed）
  - `cargo +1.95-aarch64-apple-darwin check --workspace --target x86_64-pc-windows-msvc --locked --offline`：PASS
  - `swift build --package-path Packages/DeskMeltKit --target DMClient`：PASS
- **阻塞问题**：
  - 本地 Apple Silicon 仅安装 CommandLineTools（无完整 Xcode.app），`swift test`（缺 `_Testing_Foundation`）与 `DMClientUI`（缺 `SwiftUIMacros`）以及 `xcodebuild` 需完整 Xcode 或 GitHub Actions macOS Runner 验证。
  - Windows MinGW 完整 `.exe` 链接需 `x86_64-w64-mingw32-windres`（Ubuntu CI 已具备），本地已通过 `x86_64-pc-windows-msvc` 目标完成全工作区 `cfg(windows)` 类型检查。
- **下一步操作**：
  1. 启动 Phase 1：设计并实现 Swift/Rust 双端 `NetworkPolicy`（扩展 `P-remote-address`）、`EasyTierStatus`（新增 `P-easytier-status` 与共享夹具 `transport/easytier-status.json`）、`OverlayProvider` / `EasyTierCLI`（探测 `15888` & `15999` + GUI 兜底）、复合 `PeerAuthorizer` 与多源 `PeerDiscovery`/`PairingQR`。
  2. 每完成一个 Phase 1 子闭环即运行 Rust tests + Windows MSVC check + Swift `DMClient` build + `check-logic-parity.py`，验收通过后归档并提交。
