# EasyApp 开发与构建指南（简体中文）

> 本文档面向参与 EasyApp 二次开发、维护与跨平台构建的开发者，说明代码组织、跨语言逻辑一致性规则（`parity.json`）、本地与 CI 构建测试命令，以及 Windows 10 Enterprise LTSC 2021 适配约定。

---

## 1. 仓库结构速览

```text
/
├── Packages/DeskMeltKit/           # Swift 6 Package (macOS 15 / iOS 18, 零第三方 SwiftPM 依赖)
│   ├── Sources/
│   │   ├── DMProtocol/             # 线协议 v29 编解码、控制消息、能力矩阵
│   │   ├── DMTransport/            # NetworkPolicy, EasyTierStatus, DeviceIdentity, SecureChannel,
│   │   │                           # DevicePermissions, AppSharingPolicy, MessageConnection, Pairing*
│   │   ├── DMInput/                # InputIsolationPolicy, 键位重映射, 键盘识别, IME 规则
│   │   ├── DMFileTransfer/         # TransferPolicy (.easyapp.part 续传/冲突), FileStaging
│   │   ├── DMVideo/                # StreamPerfStats, BitrateController, CaptureScaleController
│   │   ├── DMAudio/                # AudioJitterPolicy
│   │   ├── DMLocalization/         # L10n + Resources/{en,ja,zh-Hans}.lproj (799 键)
│   │   ├── DMClient/               # HostConnection, ConnectionManager, AppCenterStore, LocalLauncherSupport
│   │   └── DMClientUI/             # SwiftUI 共享客户端界面
│   └── Tests/Fixtures/             # 跨语言黄金夹具 + parity.json (82 条规则)
├── Apps/
│   ├── Shared/                     # EasyTierCLI.swift, TailscaleCLI.swift, PasteboardBridge.swift
│   ├── DeskMeltServer/             # macOS 服务端 (PeerAuthorizer, AppCatalog, BackgroundInputInjector, SystemCapabilities)
│   ├── DeskMeltClient/             # macOS 客户端 (PeerDiscovery, DockProxyManager, LocalLauncherManager)
│   ├── DeskMeltProxy/ & ProxyShared/ # 独立代理 .app 模板与 Unix Socket IPC
│   └── DeskMeltRust/               # Rust 2024 Workspace (9 crates)
│       └── crates/
│           ├── dm-protocol/        # 线协议 Rust 实现 + golden.rs
│           ├── dm-core/            # 纯 Rust 跨平台核心 (含纯 Rust 加密、所有 P-* 规则实现与夹具单测)
│           ├── dm-client-core/     # 无 I/O 客户端状态机 + driver.rs 加密双工驱动 + zh-Hans.json
│           ├── dm-win/             # Win32 封装 (easytier.rs, credential.rs, input.rs, theme.rs, system_info.rs)
│           ├── deskmelt-server-win/# Windows 服务端 (Win10 LTSC 2021 兼容)
│           ├── deskmelt-client-win/# Windows 客户端 (shortcuts.rs .lnk 生成, taskbar.rs, viewer/)
│           ├── deskmelt-input-service/ # 可选 SYSTEM 提权/UAC 输入服务
│           ├── deskmelt-mcp/       # MCP 自动化客户端
│           └── dm-android/         # Android UniFFI 绑定
├── tools/input-probe-macos/        # macOS 非破坏性独立输入探针 (probe.swift)
├── scripts/                        # 一致性检查 + macOS/Windows 构建与打包脚本
├── packaging/windows/deskmelt.nsi  # Windows NSIS 安装脚本 (含 SimpChinese)
└── .github/workflows/              # 自动化测试与跨平台发布工作流
```

---

## 2. 开发环境与工具链要求

### 2.1 Rust 工具链（macOS / Linux / Windows 均可）
- **Rust**：`1.95`（Edition `2024`）
- 推荐安装 Windows 交叉检查目标（在 macOS/Linux 上即可完整类型检查全部 `cfg(windows)` 源码与测试）：
  ```bash
  rustup target add x86_64-pc-windows-msvc
  ```
- **纯 Rust 零 C/C++ 加密依赖原则**：Phase 2 选用 `ed25519-dalek`、`x25519-dalek`、`chacha20poly1305`、`sha2`、`hkdf`、`zeroize`，避免引入依赖 C 编译器/Perl/NASM 的 `ring` 或 `aws-lc-sys`，确保 `x86_64-pc-windows-msvc`、`x86_64-pc-windows-gnu`、`aarch64-apple-darwin`、`aarch64-linux-android` 均可无缝交叉编译。

### 2.2 macOS Swift 工具链
- **完整构建/签名/打包与 `swift test`**：需完整 `/Applications/Xcode.app`（Swift 6+，含 `_Testing_Foundation` 与 `SwiftUIMacros`）+ `xcodegen`（`brew install xcodegen`）。
- **仅 CommandLineTools（无完整 Xcode）环境边界**：
  - 可运行：`swift build --package-path Packages/DeskMeltKit --target DMClient`、`--target DMTheme`、`swiftc -parse`/`-typecheck`、`plutil -lint`。
  - 不可运行：`swift test`（缺少 `_Testing_Foundation`）、`DMClientUI` 编译（缺少 `SwiftUIMacros`）、`xcodebuild` App 打包（需完整 Xcode 或 GitHub Actions `macos-15` Runner）。

### 2.3 Windows 原生与交叉构建工具
- **Windows 原生构建（推荐，支持 Win10 LTSC 2021 x64）**：Rust `x86_64-pc-windows-msvc` + Visual Studio C++ Build Tools + NSIS（`choco install nsis`），运行 `scripts/build-easyapp-windows.ps1`。
- **Linux/macOS MinGW 交叉构建**：`x86_64-w64-mingw32-gcc` + `x86_64-w64-mingw32-windres` + `makensis` + `rustup target add x86_64-pc-windows-gnu`，运行 `scripts/build-easyapp-windows-cross.sh`。

---

## 3. 跨语言逻辑一致性规则（`parity.json`）

EasyApp 继承并扩展了 DeskMelt 的双端一致性保障体系，当前共 **82 条 `P-*` 规则**（其中 9 条为 EasyApp 新增核心规则）：

| Parity ID | Swift 实现 | Rust 实现 | 共享夹具 (`Packages/DeskMeltKit/Tests/Fixtures/`) |
|---|---|---|---|
| `P-network-policy` | `DMTransport/NetworkPolicy.swift` (`isAllowed`) | `dm-core/src/network_policy.rs` (`is_allowed`) | `transport/network-policy.json` |
| `P-easytier-status` | `DMTransport/EasyTierStatus.swift` (`parsePeers`) | `dm-core/src/easytier.rs` (`parse_peers_json`) | `transport/easytier-status.json` |
| `P-device-identity` | `DMTransport/DeviceIdentity.swift` (`deriveDeviceID`) | `dm-core/src/device_identity.rs` (`derive_device_id`) | `transport/secure-channel.json` |
| `P-secure-channel` | `DMTransport/SecureChannel.swift` (`deriveSessionKeys`) | `dm-core/src/secure_channel.rs` (`derive_session_keys`) | `transport/secure-channel.json` |
| `P-device-permissions` | `DMTransport/DevicePermissions.swift` (`permitsAction`) | `dm-core/src/device_permissions.rs` (`permits_action`) | `transport/device-permissions.json` |
| `P-app-sharing-policy` | `DMTransport/AppSharingPolicy.swift` (`isAppAllowed`) | `dm-core/src/app_sharing_policy.rs` (`is_app_allowed`) | `transport/app-sharing-policy.json` |
| `P-input-isolation` | `DMInput/InputIsolationPolicy.swift` (`decideInputDispatch`) | `dm-core/src/input_isolation.rs` (`decide_input_dispatch`) | `input/input-isolation.json` |
| `P-transfer-resume` | `DMFileTransfer/TransferPolicy.swift` (`resolveConflictFilename`) | `dm-core/src/transfer_policy.rs` (`resolve_conflict_filename`) | `transfer/transfer-policy.json` |
| `P-perf-stats` | `DMVideo/StreamPerfStats.swift` (`computeSnapshot`) | `dm-core/src/perf_stats.rs` (`compute_snapshot`) | `video/perf-stats.json` |

### 强制开发纪律
1. 修改任意 `P-*` 规则时，**必须在同一次提交中**同时更新 Swift、Rust 与对应 JSON fixture。
2. 每个注册源文件必须在对应符号附近保留 `// parity: P-<id>` 注释，且 `parity.json` 中 `symbol` 使用纯标识符名以通过 `scripts/check-logic-parity.py` 的正则校验。
3. 修改文案时必须同步维护三语词库：
   - Apple：`Packages/DeskMeltKit/Sources/DMLocalization/Resources/{en,ja,zh-Hans}.lproj/Localizable.strings`
   - Rust 服务端：`Apps/DeskMeltRust/crates/deskmelt-server-win/resources/locales/{en,ja,zh-Hans}.json`
   - Rust 客户端：`Apps/DeskMeltRust/crates/dm-client-core/resources/locales/{ja,zh-Hans}.json`

---

## 4. 常用本地验证与构建命令

```bash
# 1. 跨语言一致性与文案校验
python3 scripts/check-logic-parity.py
python3 scripts/check-android-strings.py

# 2. Apple 词库语法校验 (macOS)
plutil -lint \
  Packages/DeskMeltKit/Sources/DMLocalization/Resources/en.lproj/Localizable.strings \
  Packages/DeskMeltKit/Sources/DMLocalization/Resources/ja.lproj/Localizable.strings \
  Packages/DeskMeltKit/Sources/DMLocalization/Resources/zh-Hans.lproj/Localizable.strings

# 3. Rust 全工作区测试（含 9 个 crate、1,399 项单测与全部黄金夹具）
cargo test --manifest-path Apps/DeskMeltRust/Cargo.toml --workspace --locked

# 4. Windows 全工作区及测试目标交叉类型检查（在 macOS/Linux 上离线可用）
cargo check --manifest-path Apps/DeskMeltRust/Cargo.toml --workspace --tests \
  --target x86_64-pc-windows-msvc --locked --offline

# 5. SwiftPM 核心库构建（无需完整 Xcode）
swift build --package-path Packages/DeskMeltKit --target DMClient
swift build --package-path Packages/DeskMeltKit --target DMTheme

# 6. 完整 macOS 构建打包（需完整 Xcode）
./scripts/build-easyapp-macos.sh --arch universal

# 7. Windows 原生构建打包（在 Windows PowerShell 中执行）
.\scripts\build-easyapp-windows.ps1
```

---

## 5. 开发约定与安全红线
- **禁止静默降级**：Mode 1（`background`）输入路径遇到不支持的事件或应用时，必须明确返回 `rejectUnsupportedInBackground`，严禁隐式回退到全局焦点抢占。
- **禁止虚假硬件指标**：无法非特权获取的系统指标（如单进程 GPU 占用率）必须保持 `nil` / `None`，不得返回估算假值。
- **Windows 10 LTSC 2021 (Build 19044) 兼容底线**：任何新增 Win11 专属 WinRT/DWM/WASAPI API（Build ≥ 20348 / 22000）必须具备运行期错误捕获与优雅降级路径，不得导致 Build 19044 启动失败或核心功能（采集、编码、音频、应用列表）不可用。
- **变更归档**：每个实质性阶段完成后在 `changes/` 新增归档文件并同步更新 `changes/INDEX.md`、`changes/PROGRESS.md` 与 `DEVELOPMENT_PROGRESS.md`。
