# EasyApp 开发进度与断点恢复（PROGRESS）

- **总体目标**：基于 DeskMelt v0.9.3（MIT），分 9 个阶段（Phase 0–8）演进为 EasyTier 优先、端到端加密、细粒度应用白名单、无缝本地启动、全量简体中文、诚实三模式输入隔离的跨平台远程窗口与应用工作台 EasyApp。
- **当前分支**：`feat/easyapp`（上游基线 `59d5f2d3c381cebaba8fe1baf91ccaa173a2df4e`）
- **已完成阶段**：
  - `Phase 0` — `PASS`（仓库初始化、基线验证、深度源码审计、EasyTier v2.x 调研、macOS 非破坏性输入探针、全套 Phase 0 规划与架构文档）
  - `Phase 1` — `PASS`（双端 `P-network-policy` 与 `P-easytier-status` 共享夹具与实现、`EasyTierCLI`/Windows EasyTier 探测、复合 `PeerAuthorizer`/`NetworkAuthorizer`、多源 `PeerDiscovery` + RTT、服务端自定义监听/CIDR/QR 优先级与客户端手动连接 UI）
- **当前阶段及状态**：
  - `Phase 2`（设备身份、端到端加密与 RBAC）— `TODO`（待启动）
- **已验证内容（Phase 1 验收）**：
  - `python3 scripts/check-logic-parity.py`：PASS（`75 entries, 0 errors, 0 warnings`）
  - `python3 scripts/check-android-strings.py`：PASS（`401 shared and the same, 0 different, 0 missing ja`；Windows 客户端 0 差异）
  - `cargo +1.95-aarch64-apple-darwin test --manifest-path Apps/DeskMeltRust/Cargo.toml --locked --offline`：PASS（**1,361 passed, 0 failed, 0 ignored**）
  - `cargo +1.95-aarch64-apple-darwin check --manifest-path Apps/DeskMeltRust/Cargo.toml --workspace --target x86_64-pc-windows-msvc --locked --offline`：PASS（0 errors, 0 warnings）
  - `swift build --package-path Packages/DeskMeltKit --target DMClient` & `--target DMTheme`：PASS
  - `swiftc -parse -swift-version 6`（全部 15 个新增/修改 Swift App 与 `DMClientUI` 文件）：PASS
- **阻塞问题**：
  - 本地 Apple Silicon 仅安装 CommandLineTools（无完整 Xcode.app），`swift test`（缺 `_Testing_Foundation`）与 `DMClientUI`（缺 `SwiftUIMacros`）以及 `xcodebuild` 需完整 Xcode 或 GitHub Actions macOS Runner 验证。
  - Windows 运行时 Win32 测试及 MinGW `.exe`/NSIS 打包需 Windows 11 真机或 Ubuntu CI 验证（本地已通过 `x86_64-pc-windows-msvc` 目标完成全工作区 `cfg(windows)` 类型检查）。
  - `Apps/DeskMeltRust/Cargo.lock` 当前仅含 `getrandom`（尚无 TLS/Noise/AEAD/签名 crate），Phase 2 需选定并锁定跨平台密码学依赖（或纯标准/最小依赖协议实现）。
- **下一步操作**：
  1. 启动 Phase 2：设计并实现 Swift（CryptoKit）与 Rust 互操作的设备身份（Ed25519 + 指纹）、传输层端到端加密（Noise/AEAD 或 TLS 1.3 mTLS）、Keychain/Credential Manager 信任存储与服务端 RBAC 策略。
  2. 保持 `parity.json`、共享夹具与全量验证通过后归档并提交。
