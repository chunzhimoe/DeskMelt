# EasyApp 开发进度与断点恢复（PROGRESS）

- **总体目标**：基于 DeskMelt v0.9.3（MIT），分 9 个阶段（Phase 0–8）演进为 EasyTier 优先、端到端加密、细粒度应用白名单、无缝本地启动、全量简体中文、诚实三模式输入隔离的跨平台远程窗口与应用工作台 EasyApp。
- **当前分支**：`feat/easyapp`（上游基线 `59d5f2d3c381cebaba8fe1baf91ccaa173a2df4e`）
- **已完成阶段**：
  - `Phase 0` — `PASS`（仓库初始化、基线验证、深度源码审计、EasyTier v2.x 调研、macOS 非破坏性输入探针、全套 Phase 0 规划与架构文档）
  - `Phase 1` — `PASS`（双端 `P-network-policy` 与 `P-easytier-status` 共享夹具与实现、`EasyTierCLI`/Windows EasyTier 探测、复合 `PeerAuthorizer`/`NetworkAuthorizer`、多源 `PeerDiscovery` + RTT、服务端自定义监听/CIDR/QR 优先级与客户端手动连接 UI）
  - `Phase 2` — `PASS`（双端 `P-device-identity`、`P-secure-channel`、`P-device-permissions` 与 Swift `CryptoKit`↔Rust 按位黄金向量测试、默认强制 `EAPP\x01` X25519+Ed25519+HKDF+ChaCha20-Poly1305 加密通道、Keychain/CredMan 持久化身份与防 MITM 公钥固定、服务端 RBAC 与即时吊销断开，以及 Win10 LTSC 2021 兼容性审计文档更新）
- **当前阶段及状态**：
  - `Phase 3`（应用目录、白名单与 App Center）— `TODO`（待启动）
- **已验证内容（Phase 2 验收）**：
  - `python3 scripts/check-logic-parity.py`：PASS（`78 entries, 0 errors, 0 warnings`）
  - `python3 scripts/check-android-strings.py`：PASS（`401 shared and the same, 0 different, 0 missing ja`；Windows 客户端 0 差异）
  - `cargo +1.95-aarch64-apple-darwin test --manifest-path Apps/DeskMeltRust/Cargo.toml --locked --offline`：PASS（**1,373 passed, 0 failed, 0 ignored**，含 Swift↔Rust 按位密码学黄金测试与加密握手/MITM 集成测试）
  - `cargo +1.95-aarch64-apple-darwin check --manifest-path Apps/DeskMeltRust/Cargo.toml --workspace --target x86_64-pc-windows-msvc --locked --offline`：PASS（0 errors, 0 warnings）
  - `swift build --package-path Packages/DeskMeltKit --target DMClient` & `--target DMTheme`：PASS
  - `swiftc -parse -swift-version 6`（全部 6 个修改的 macOS App Swift 文件）：PASS
- **阻塞问题**：
  - 本地 Apple Silicon 仅安装 CommandLineTools（无完整 Xcode.app），`swift test`（缺 `_Testing_Foundation`）与 `DMClientUI`（缺 `SwiftUIMacros`）以及 `xcodebuild` 需完整 Xcode 或 GitHub Actions macOS Runner 验证。
  - Windows 运行时 Win32 测试与 Win10 Enterprise LTSC 2021（Build 19044）真机验证待真机或 Ubuntu/Windows CI 执行（本地已通过 `x86_64-pc-windows-msvc` 完成全工作区 `cfg(windows)` 类型检查）。
- **下一步操作**：
  1. 启动 Phase 3：实现 macOS（基于 `InstalledAppIndex`）与 Windows（LTSC 2021 优先：开始菜单/桌面 `.lnk` + 注册表 `Uninstall`/`App Paths` + 自定义 `.exe`）完整应用目录扫描、服务端白名单策略与客户端 App Center UI。
  2. 保持 `parity.json`、共享夹具与全量验证通过后归档并提交。
