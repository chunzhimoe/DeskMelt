# EasyApp 系统架构设计文档（Phase 0–7 实装全景）

> **文档基线**：基于开源 MIT 项目 DeskMelt `v0.9.3`（`59d5f2d`，`Copyright (c) 2026 Nihondo`）在分支 `feat/easyapp` 完成 Phase 0–7 全量演进（截至 commit `07e5a45`）。  
> **目标运行环境**：macOS 15+（Apple Silicon / Intel）与 **Windows 10 Enterprise LTSC 2021（21H2, Build 19044）** / Windows 11 x64。

---

## 1. 总体分层架构与代码映射

| 架构层 | Apple / Swift 6 (`Packages/DeskMeltKit` & `Apps/`) | Windows / 跨平台 Rust 2024 (`Apps/DeskMeltRust/crates/`) | 职责 |
|---|---|---|---|
| **线协议层 (`P-protocol`)** | `DMProtocol/{ProtocolVersion,FrameCodec,ControlMessage,*Packet}.swift` | `dm-protocol/src/{lib,frame,control,packets,files,gamepad,input}.rs` | 5 字节大端帧头 + JSON 控制消息 + 二进制音视频/文件/手柄包（v29） |
| **网络策略与覆盖网层** | `DMTransport/{RemoteAddressPolicy,NetworkPolicy,EasyTierStatus,TailscaleStatus}.swift`、`Apps/Shared/{EasyTierCLI,TailscaleCLI}.swift` | `dm-core/src/{address,network_policy,easytier,tailnet}.rs`、`dm-win/src/{easytier,tailscale}.rs` | 4 模式 CIDR 访问控制、EasyTier `15888`/`15999` 多端口 CLI 与私网 NIC 兜底、Tailscale 向后兼容 |
| **加密传输与身份权限层** | `DMTransport/{DeviceIdentity,SecureChannel,DevicePermissions,MessageConnection,Pairing*}.swift` | `dm-core/src/{device_identity,secure_channel,device_permissions,pairing*}.rs`、`dm-win/src/credential.rs` | Ed25519 设备身份、Keychain/CredMan 密钥保管、`EAPP\x01` 双向认证加密（X25519+HKDF-SHA256+ChaCha20-Poly1305）、公钥固定、服务端 RBAC |
| **应用共享与启动层** | `DMTransport/AppSharingPolicy.swift`、`DeskMeltServer/{AppCatalog,AppLauncher,WindowCatalog}.swift`、`DMClient/{AppCenterStore,LocalLauncherSupport}.swift`、`DeskMeltClient/{LocalLauncherManager,DockProxyManager,ProxyBundleBuilder}.swift`、`DeskMeltProxy/` | `dm-core/src/app_sharing_policy.rs`、`deskmelt-server-win/src/win/{apps,app,catalog}.rs`、`dm-client-core/src/{app_center,app_launch}.rs`、`deskmelt-client-win/src/{shortcuts,viewer/taskbar,cli}.rs` | 默认拒绝白名单、macOS/Win10 LTSC 5 层应用扫描、跨设备 App Center、macOS `~/Applications/EasyApp/*.app` 与 Windows 开始菜单/桌面 `.lnk` 无缝静默启动 |
| **三模式输入隔离层** | `DMInput/InputIsolationPolicy.swift`、`DeskMeltServer/{InputInjector,BackgroundInputInjector,AXWindowController}.swift` | `dm-core/src/input_isolation.rs`、`deskmelt-server-win/src/{server/input,win/background_input}.rs`、`dm-win/src/input.rs`、`deskmelt-input-service/` | 诚实三模式（`read_only`/`background`/`compatible`，零静默降级）、1500 ms `LocalActivityGuard` 本机共存保护 |
| **传输、剪贴板、音视频与能力探测层** | `DMFileTransfer/{TransferPolicy,FileStaging,FileTransferReceiver}.swift`、`DMVideo/{StreamPerfStats,BitrateController,CaptureScaleController}.swift`、`DMClient/{ConnectionManager,HostConnection,StreamRenderer}.swift`、`DeskMeltServer/{FileDelivery,ServerClipboard,StreamPipeline,SystemCapabilities}.swift` | `dm-core/src/{transfer_policy,perf_stats,clipboard,flow,scale}.rs`、`deskmelt-server-win/src/{capabilities,win/capabilities,win/loopback,server/transfer,server/stream}.rs`、`deskmelt-client-win/src/{clipboard,viewer/decoder}.rs` | 冲突重命名与 `.easyapp.part` 续传检查点、多主机剪贴板隔离、Win10 LTSC WASAPI 经典设备回环兜底、实测性能遥测、硬件/OS 自动能力探测 |
| **全平台本地化层** | `DMLocalization/L10n.swift` + `Resources/{en,ja,zh-Hans}.lproj/`（799 键）+ `Apps/*/zh-Hans.lproj/` | `dm-core/src/localization.rs`、`deskmelt-server-win/resources/locales/{en,ja,zh-Hans}.json`、`dm-client-core/resources/locales/{ja,zh-Hans}.json`、`packaging/windows/deskmelt.nsi` | `en`/`ja`/`zh-Hans` 全量覆盖、`zh-CN`/`zh-SG` 区域归一化、DirectWrite 中文渲染、macOS 拼音 IME 修复 |

---

## 2. 跨语言逻辑一致性体系（`parity.json`：82 条规则）

`Packages/DeskMeltKit/Tests/Fixtures/parity.json` 与 `scripts/check-logic-parity.py` 强制约束 Swift 与 Rust 在核心逻辑上保持按位一致。EasyApp 在上游 73 条基础上新增 **9 条**核心一致性规则（总计 **82 条，0 error，0 warning**）：

1. **`P-network-policy`** (`NetworkPolicy.swift:isAllowed` ↔ `network_policy.rs:is_allowed`, `transport/network-policy.json`)
2. **`P-easytier-status`** (`EasyTierStatus.swift:parsePeers` ↔ `easytier.rs:parse_peers_json`, `transport/easytier-status.json`)
3. **`P-device-identity`** (`DeviceIdentity.swift:deriveDeviceID` ↔ `device_identity.rs:derive_device_id`, `transport/secure-channel.json`)
4. **`P-secure-channel`** (`SecureChannel.swift:deriveSessionKeys` ↔ `secure_channel.rs:derive_session_keys`, `transport/secure-channel.json`)
5. **`P-device-permissions`** (`DevicePermissions.swift:permitsAction` ↔ `device_permissions.rs:permits_action`, `transport/device-permissions.json`)
6. **`P-app-sharing-policy`** (`AppSharingPolicy.swift:isAppAllowed` ↔ `app_sharing_policy.rs:is_app_allowed`, `transport/app-sharing-policy.json`)
7. **`P-input-isolation`** (`InputIsolationPolicy.swift:decideInputDispatch` ↔ `input_isolation.rs:decide_input_dispatch`, `input/input-isolation.json`)
8. **`P-transfer-resume`** (`TransferPolicy.swift:resolveConflictFilename` ↔ `transfer_policy.rs:resolve_conflict_filename`, `transfer/transfer-policy.json`)
9. **`P-perf-stats`** (`StreamPerfStats.swift:computeSnapshot` ↔ `perf_stats.rs:compute_snapshot`, `video/perf-stats.json`)

---

## 3. 各阶段实装架构详述

### 3.1 Phase 1：EasyTier 优先网络抽象与多源发现
- **IP 访问控制**：`NetworkAccessMode`（`easytier` / `tailscale` / `lan` / `custom`）+ `CIDRPrefix`/`Cidr` 解析与 IPv4-mapped IPv6 归一化；既有 `RemoteAddressPolicy` / `address::is_allowed` 完整保留兼容。
- **EasyTier 适配**：
  - `Apps/Shared/EasyTierCLI.swift` 与 `dm-win/src/easytier.rs` 实现 CLI 自动发现、多端口顺序探测（自定义 → `127.0.0.1:15888` → `127.0.0.1:15999`）、5 秒超时、4 MiB 输出上限，以及无 CLI / `easytier-gui` Normal Mode 下的私网 NIC 零发包兜底。
  - `EasyTierStatus` / `easytier.rs` 兼容 v2.3–v2.6、v2.7+ 与多实例包装 JSON，剥离 `/prefix` 并过滤 `Local`、空 IP 及 `PublicServer_*` 公共中继节点。
- **复合授权与多源发现**：`PeerAuthorizer.swift` 与 `win/network_auth.rs` 在 EasyTier/LAN/Custom 模式下完全不依赖 Tailscale，同时保留 Tailscale 模式下的 `tailscale whois` 校验；客户端 `PeerDiscovery` 并发查询 EasyTier + Tailscale 并测量实时 TCP 连通延迟，QR 地址按 `bindAddress → EasyTier → Tailscale → 本地私网 NIC` 优先级解析。

### 3.2 Phase 2：设备身份、端到端加密通道与服务端 RBAC
- **纯原生/零 C 依赖加密栈**：Apple 侧采用系统内置 `CryptoKit`（零第三方 Swift 依赖）；Rust 侧采用纯 Rust crates（`ed25519-dalek` 2.2.0、`x25519-dalek` 2.0.1、`chacha20poly1305` 0.10.1、`sha2` 0.10.9、`hkdf` 0.12.4、`zeroize` 1.9.2），确保 macOS/Windows MSVC/MinGW/Android 零障碍交叉编译。
- **安全通道 (`EAPP\x01`)**：
  - 三步双向认证握手（`ClientHelloSecure` 85B → `ServerHelloSecure` 149B → `ClientFinishSecure` 64B），域分离前缀 `EasyApp-DeviceID-v1:`、`EasyApp-Handshake-v1:`、`EasyApp-c2s-v1`、`EasyApp-s2c-v1`；拒绝全零弱 X25519 共享密钥。
  - 加密记录采用 `ChaCha20-Poly1305`（Nonce `[0,0,0,0] || counter_u64_be`，AAD `counter_u64_be || plaintext_len_u32_be`，上限 `32 MiB + 16`），Rust 端通过 `EncryptedReader`/`EncryptedWriter` + `TransportReader`/`TransportWriter` 解决原 `TcpStream::try_clone()` 限制，保持全双工无死锁。
- **公钥固定与即时吊销**：`SavedServer` 固定 `serverDeviceId` 与 `serverPublicKeyHex` 阻止 MITM；服务端按 `peerDeviceID` 查验 `TrustedDeviceStore`，撤销设备时立即断开活跃 `ClientSession` / Rust 会话，并在服务端严格执行 `DevicePermissions` 6 项 `DeviceAction` 门控。

### 3.3 Phase 3：默认拒绝应用白名单与统一应用中心
- **默认拒绝 (`AppSharingPolicy`)**：默认 `whitelistOnly = true`、空列表，杜绝未授权软件暴露；Windows 本地 `.exe` 路径通过 `SHA256("EasyApp-WinAppID-v1:" || normalized_path)` 映射为路径安全的不透明 ID `win.<stem>.<hash8>`。
- **双端应用发现**：macOS `AppCatalog.swift` 扫描系统与用户 Applications 目录 + 自定义 `.app`；Windows `win/apps.rs` 按 Win10 LTSC 2021 优先顺序扫描 Start Menu `.lnk` → 桌面 `.lnk` → `Uninstall`/`App Paths` 注册表 → 自定义 `.exe` → 可选 `shell:AppsFolder`。
- **服务端三重过滤**：`listApps`、`launchApp`、`WindowCatalog` / `win/catalog.rs` 统一叠加 `AppSharingPolicy` 与 `DevicePermissions`；客户端通过 `AppCenterStore` / `dm-client-core/src/app_center.rs` 聚合多主机应用，支持搜索、分类与收藏。

### 3.4 Phase 4：无缝本地启动器与静默拉起
- **macOS**：`LocalLauncherManager.swift` 在 `~/Applications/EasyApp/<App> (<Server>).app` 生成可被 Spotlight / Launchpad 索引的 ad-hoc 签名代理包（含 `DMProxyLaunchKey` 与 `deskmelt://launch/<uuid>` 引导），配合菜单栏驻留与静默拉起，避免主界面喧宾夺主。
- **Windows**：`deskmelt-client-win/src/shortcuts.rs` 使用 `IShellLinkW` + `IPropertyStore`（`PKEY_AppUserModel_ID`）+ `IPersistFile` 在桌面与开始菜单生成安全命名的 `.lnk` 快捷方式，调用 `deskmelt.exe --launch-app <UUID>` 并缓存 `.ico` 图标。

### 3.5 Phase 5：简体中文（`zh-Hans`）本地化与 CJK 输入法修复
- Apple 词库（`en`/`ja`/`zh-Hans`，各 799 键）、Rust 服务端（`en`/`ja`/`zh-Hans`）、Rust 客户端（`ja`/`zh-Hans` + `Language::SimplifiedChinese`）、`DeskMeltProxy` 引导弹窗与 NSIS `SimpChinese` 安装界面全量同步。
- 修复 `dm-core/src/localization.rs:choose()` 对 `zh-CN` / `zh-SG` / `zh-Hans-*` 的归一化匹配；Windows DirectWrite 文本布局支持 `zh-cn` 区域回退；macOS 客户端修复拼音 IME 候选组合与输入法切换边界问题。

### 3.6 Phase 6：诚实三模式输入隔离与本机共存守护
- 详见 [`docs/INPUT_ISOLATION_FEASIBILITY.md`](docs/INPUT_ISOLATION_FEASIBILITY.md) 与 [`docs/APP_COMPATIBILITY_MATRIX.md`](docs/APP_COMPATIBILITY_MATRIX.md)。
- `InputIsolationPolicy`（`P-input-isolation`）确定性分类应用兼容性（`semantic_supported` / `background_experimental` / `compatible_only`）并路由全部输入请求，坚持**零静默降级**。
- `LocalActivityGuard`（默认 1500 ms 窗口，受 `yieldToLocalInput` 控制）在 Mode 2 全局控制下检测本机物理操作，立即暂停远程注入避免抢鼠标；并提供独立 macOS 探针 `tools/input-probe-macos/probe.swift`。

### 3.7 Phase 7：Win10 LTSC 音频回退、剪贴板隔离、文件策略与真实遥测
- **Windows 10 Enterprise LTSC 2021 (Build 19044) 音频兜底 (`deskmelt-server-win/src/win/loopback.rs`)**：先尝试 `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`（官方最低 Build 20348）；失败时自动记录日志并降级至经典 WASAPI `IMMDeviceEnumerator::GetDefaultAudioEndpoint(eRender, eConsole)` + 共享 `AUDCLNT_STREAMFLAGS_LOOPBACK`（10 ms 轮询，支持 Vista 至 Win10 19044 全系）。
- **多主机剪贴板隔离**：Swift `ClipboardIsolationState` 与 Rust `ClipboardIsolationGuard` 阻止主机 A 的剪贴板入站内容转发至主机 B/C；叠加服务端全局开关 `clipboardSharingEnabled` 与 `allowsFileTransfer`。
- **文件传输策略 (`P-transfer-resume`)**：支持 `rename` / `overwrite` / `skip` 冲突处理（完整保留中文文件名及 `.tar.*` 复合扩展名）与 `<文件名>.easyapp.part` 原子暂存/检查点。
- **真实性能遥测 (`P-perf-stats`) 与能力探测**：双端 `PerfStatsAggregator` 聚合真实编码/解码耗时、滚动 FPS、码率、序列丢包与 RTT（不伪造 GPU%）；macOS `SystemCapabilities.swift`（含 Mach `task_info` 进程 CPU 监测）与 Windows `capabilities.rs` / `win/capabilities.rs` 在启动与设置页报告真实 OS/GPU/编解码与最低要求满足状态。

---

## 4. Windows 10 Enterprise LTSC 2021（Build 19044）兼容性总表

| 子系统 / API | 源码位置 | Build 19044 状态 | 处理策略 |
|---|---|---|---|
| WGC 核心采集 (`CreateFreeThreaded`, `SetIsCursorCaptureEnabled`) | `server/stream.rs`, `win/thumbnail.rs` | 原生支持 (18362+/19041+) | 直接可用；未调用 Win11 `SetIsBorderRequired`（保留系统默认黄框，无报错） |
| WGC Win11 扩展 (`SetIncludeSecondaryWindows`, `SetDirtyRegionMode`, `SetMinUpdateInterval`, `DirtyRegions`) | `server/stream.rs`, `win/thumbnail.rs` | 安全降级 | 全部忽略 `E_NOINTERFACE`/错误；`DirtyRegions()` 回退 `1.0` |
| DWM 暗色标题栏与边框 (`DWMWA_USE_IMMERSIVE_DARK_MODE`, `DWMWA_EXTENDED_FRAME_BOUNDS`) | `dm-win/src/theme.rs`, `win/window.rs` | 原生支持 (19041+) | 正常工作 |
| DWM Win11 Mica / 圆角 (`DWMWA_SYSTEMBACKDROP_TYPE`, `DWMWA_WINDOW_CORNER_PREFERENCE`) | `main_window.rs`, `tray_panel.rs`, `viewer/mod.rs` | 安全降级 | 自动回退不透明背景与直角 (`0.0`) |
| WASAPI 音频回环 (`PROCESS_LOOPBACK` → 默认渲染设备回环) | `deskmelt-server-win/src/win/loopback.rs` | **Phase 7 已加兜底** | 进程回环失败时自动降级经典 WASAPI 默认输出设备回环 |
| Media Foundation H.264 / HEVC MFT | `win/encoder.rs`, `viewer/decoder.rs` | 自动协商 H.264 | LTSC 无 Store HEVC 扩展时自动回退 H.264 |
| Credential Manager / DPI / Shell `.lnk` / Taskbar AUMID | `dm-win/src/credential.rs`, `shortcuts.rs`, `viewer/taskbar.rs` | 100% 兼容 | 全系 Win10 1607–21H2 基础 API |
| 应用目录发现（无 Microsoft Store） | `deskmelt-server-win/src/win/apps.rs` | **Phase 3 针对优化** | Start Menu `.lnk` → Desktop `.lnk` → Uninstall/App Paths 注册表 → 自定义 `.exe` → 可选 `shell:AppsFolder` |

---

## 5. 版权与合规说明
- 完整保留上游 DeskMelt 的 MIT License（`LICENSE`）与 `THIRD_PARTY_NOTICES.md` 中的全部第三方开源声明，并在 `THIRD_PARTY_NOTICES.md` 中补充 EasyTier 外部工具致谢与 Phase 2 新增的纯 Rust 加密依赖声明。
