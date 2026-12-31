# EasyApp 系统架构设计文档

> **文档基线**：DeskMelt `v0.9.3`（commit `59d5f2d3c381cebaba8fe1baf91ccaa173a2df4e`，MIT License `Copyright (c) 2026 Nihondo`）。  
> **审计性质**：所有基线事实均来自 Phase 0 直接源码审计、本地工具链测试与 EasyTier v2.x 上游源码核查，无凭空推测。

---

## 1. 基线仓库与跨语言共享架构

### 1.1 代码库分层

| 层级 | Apple (Swift 6, macOS 15 / iOS 18) | Windows / 跨平台 (Rust 2024, v0.9.3) | 职责 |
|---|---|---|---|
| **协议与编解码** | `Packages/DeskMeltKit/Sources/DMProtocol/` | `Apps/DeskMeltRust/crates/dm-protocol/` | 5 字节大端帧头、JSON 控制消息、二进制媒体/文件/手柄包 |
| **核心策略与传输** | `Packages/DeskMeltKit/Sources/DMTransport/`, `DMVideo/`, `DMAudio/`, `DMInput/`, `DMFileTransfer/` | `Apps/DeskMeltRust/crates/dm-core/` | 地址白名单、网络状态解析、配对码/链接、码率/帧率/重连/流控/本地化规则 |
| **客户端核心状态机** | `Packages/DeskMeltKit/Sources/DMClient/` | `Apps/DeskMeltRust/crates/dm-client-core/` | 无 I/O 或隔离驱动的连接状态机、窗口生命周期、历史、图标缓存、代理启动表 |
| **平台系统封装** | `Apps/Shared/TailscaleCLI.swift`, `PasteboardBridge.swift` | `Apps/DeskMeltRust/crates/dm-win/` | CLI 执行、剪贴板、输入、Credential Manager、区域语言 |
| **服务端宿主** | `Apps/DeskMeltServer/` (`ScreenCaptureKit` + `VideoToolbox` + `AXUIElement`) | `Apps/DeskMeltRust/crates/deskmelt-server-win/` (`WGC` + `D3D11/MFT` + `IUIAutomation`) + `deskmelt-input-service` | 监听、鉴权、窗口/应用目录、采集编码、输入注入、通知与文件落地 |
| **客户端宿主** | `Apps/DeskMeltClient/` + `DMClientUI/` + `Apps/DeskMeltProxy/` + `Apps/ProxyShared/` | `Apps/DeskMeltRust/crates/deskmelt-client-win/` | UI、解码渲染、本地快捷启动与 Dock/任务栏代理 |
| **逻辑一致性守护** | `Packages/DeskMeltKit/Tests/Fixtures/parity.json` + `scripts/check-logic-parity.py` | 共享 `Packages/DeskMeltKit/Tests/Fixtures/*` | 强制 Swift/Rust 同提交同步修改（当前共 73 条 `P-*` 规则） |

### 1.2 许可证与上游归属
- 上游仓库 `https://github.com/Nihondo/DeskMelt` 采用 **MIT License**（`LICENSE`, `THIRD_PARTY_NOTICES.md`）。
- 本项目保留原始 `LICENSE` 与版权声明，所有新增文件与架构改动遵守 MIT 兼容许可；`scripts/check-logic-parity.py` 约束继续有效：凡修改 `P-*` 注册项，必须同步更新 Swift、Rust 与对应 JSON fixture。

---

## 2. 现有线协议（v29）、安全模型与 Parity 机制

### 2.1 传输与帧格式
- **默认端口**：TCP `47800`（`TransportDefaults.serverPort` / `dm_protocol::DEFAULT_SERVER_PORT`）。
- **Socket 参数**：`TCP_NODELAY = true`，开启 TCP Keepalive（`P-tcp-keepalive`），服务端读/写静音超时 `ServerSilence.limit = 10s`（`P-server-silence`）。
- **当前加密状态**：**明文 TCP**（Swift `MessageConnection.swift:14` 为 `NWParameters(tls: nil, tcp: tcp)`；Rust `listener.rs`/`driver.rs` 为裸 `std::net::TcpStream`）。当前机密性完全依赖底层 Tailscale WireGuard 隧道或 `localhost`。
- **帧结构**（`FrameCodec.swift` / `dm-protocol/src/frame.rs`）：
  ```text
  +--------------------+----------+------------------------------+
  | payload_len (u32BE)| kind (u8)| payload (<= 32 MiB)          |
  +--------------------+----------+------------------------------+
  kind: 1=Control(JSON), 2=Video(bin), 3=Audio(bin), 4=File(bin), 5=Gamepad(bin)
  ```
- **版本兼容规则（`P-protocol`, `PROTOCOL_VERSION = 29`）**：
  - 服务端在 `hello` 时执行严格版本相等校验（`hello.protocolVersion == 29`）。
  - `ControlMessage` 为 Swift 合成 `Codable` 风格的 JSON 枚举；未知 enum variant 会导致解码失败并断开连接。
  - 既有结构体新增可选字段（`Option<T>` + `default, skip_serializing_if = "Option::is_none"`）可向后兼容而不触发版本冲突。

### 2.2 现有鉴权与配对流程
```text
Client TCP Connect
   │
   ▼
[1. IP 接入闸门] RemoteAddressPolicy.isAllowed / dm_core::address::is_allowed
   │  仅放行 127.0.0.0/8, 100.64.0.0/10, ::1, fd7a:115c:a1e0::/48 及 IPv4-mapped
   ▼
[2. Hello 握手] protocolVersion == 29 + pairingCode (16位持久码 或 6位一次性码)
   │
   ├─ 若为 6 位一次性码 (P-one-time-pairing-code: 60s周期+10s宽限, 5次锁定, 300s展示):
   │     先验 Tailnet 用户 → 再消费一次性码 → HelloAck.pairingCode 下发 16 位持久码
   └─ 若为 16 位持久码 (P-pairing-code: Crockford Base32 80-bit, 常量时间比对):
         先验持久码 → 再验 Tailnet 用户 (TailnetAuthorizer / win::tailscale::Authorizer)
   ▼
[3. 密钥存储] macOS KeychainStore / Windows Credential Manager (dm_win::credential)
   └─ 二维码链接 (P-pairing-link): deskmelt://pair?host=<host>&port=<port>&code=<code>[&name=<name>]
```

---

## 3. Phase 1 架构设计：网络层抽象与 EasyTier 适配

### 3.1 Tailscale 耦合点全景（已通过全仓 grep 确认）
1. **IP 白名单（`P-remote-address`）**：`DMTransport/RemoteAddressPolicy.swift`、`dm-core/src/address.rs`、`Tests/Fixtures/transport/pairing.json`。
2. **CLI 执行与状态解析（`P-tailscale-status`）**：`DMTransport/TailscaleStatus.swift`、`Apps/Shared/TailscaleCLI.swift`、`dm-core/src/tailnet.rs`、`dm-win/src/tailscale.rs`、`Tests/Fixtures/transport/tailscale-status.json`。
3. **服务端对端授权**：`Apps/DeskMeltServer/TailnetAuthorizer.swift`、`ClientSession.swift:450`、`ServerSettings.swift`；`deskmelt-server-win/src/win/tailscale.rs`、`server/mod.rs`、`server/session.rs`、`config.rs`。
4. **客户端节点发现**：`DMClient/ClientPlatform.swift`（`PeerProvider`/`DiscoveredPeer`）、`Apps/DeskMeltClient/PeerDiscovery.swift`、`dm-client-core/src/peer_discovery.rs`、`deskmelt-client-win/src/peer_discovery.rs`。
5. **本机地址 / 配对二维码 / UI 文案**：`PairingQRView.swift`、`win/pairing_qr.rs`、`AboutSystemInfoView.swift`、`ServerSettingsView.swift`、`SetupView.swift`、`DMClientUI/{MainView,AddServerView,ClientSettingsView,WelcomeView}.swift`、`deskmelt-client-win/src/{main_window,add_server,settings_window}.rs`。

### 3.2 Phase 1 解耦抽象设计（零协议破坏，完全保留向后兼容）

```text
                    ┌──────────────────────────────────────────┐
                    │      NetworkPolicy & AddressMatcher       │
                    │  (P-remote-address 扩展, 保留默认预设兼容)  │
                    │  - OverlayOnly (默认: Loopback + EasyTier │
                    │    动态网段 + Tailscale + 自定义 CIDR)      │
                    │  - PrivateLan (附加 RFC1918 + ULA, 显式告警)│
                    │  - CustomCidrs (用户指定 CIDR 列表)         │
                    └────────────────────┬─────────────────────┘
                                         │
              ┌──────────────────────────┼──────────────────────────┐
              ▼                          ▼                          ▼
   ┌────────────────────┐    ┌────────────────────┐    ┌────────────────────┐
   │  EasyTierProvider  │    │ TailscaleProvider  │    │ Lan / ManualProvider│
   │ (第一优先级)        │    │ (完整向后兼容)      │    │ (兜底 / 手动输入)    │
   │ • easytier-cli     │    │ • tailscale status │    │ • 本机私网 IP 枚举   │
   │   -p 15888 / 15999 │    │ • tailscale whois  │    │ • 无 CLI 时支持      │
   │ • -o json node/peer│    │ • MagicDNS + IPv4  │    │   easytier-gui     │
   │ • TUN 网卡兜底探测  │    │                    │    │   Normal Mode      │
   └────────────────────┘    └────────────────────┘    └────────────────────┘
```

#### 关键设计细节
1. **EasyTier CLI 探测与 GUI 兜底（源于 Phase 0 实证）**：
   - `easytier-cli` 候选路径：
     - macOS：`PATH`、`/opt/homebrew/bin/easytier-cli`、`/usr/local/bin/easytier-cli`、`/opt/easytier/easytier-cli`、用户自定义路径。
     - Windows：`PATH`、`%USERPROFILE%\scoop\shims\easytier-cli.exe`、`%ProgramFiles%\EasyTier\easytier-cli.exe`、`C:\easytier\easytier-cli.exe`、用户自定义路径。
   - **RPC 端口顺序探测**：优先用户配置端口 → `127.0.0.1:15888`（`easytier-core` 默认）→ `127.0.0.1:15999`（`easytier-gui` Service Mode / TCP RPC 默认）。
   - **GUI Normal Mode 兜底**：因为 `/Applications/easytier-gui.app` 及 Windows GUI 安装包均**不捆绑 `easytier-cli`**，且 Normal Mode 使用进程内 Ring 通道不监听 TCP，EasyApp 在 CLI 不可用时必须支持：
     - 本地虚拟网卡/私网 IPv4 枚举供二维码展示；
     - 允许用户配置允许网段（CIDR）或开启 Private LAN 模式；
     - 客户端支持直接手动输入 EasyTier IP / 粘贴 `deskmelt://pair?...` 连接。
2. **EasyTier JSON 解析器（新增 `P-easytier-status` 跨语言一致性项）**：
   - Swift `Packages/DeskMeltKit/Sources/DMTransport/EasyTierStatus.swift` + Rust `Apps/DeskMeltRust/crates/dm-core/src/easytier.rs` + 共享夹具 `Packages/DeskMeltKit/Tests/Fixtures/transport/easytier-status.json`。
   - **必须处理的边界**：
     - v2.7+ 多实例 wrapper（`[{"instance_id": ..., "result": ...}]`）与单实例直出 JSON 双形态兼容；
     - v2.3–v2.6（无 `cidr` 字段，`ipv4` 为 `"10.126.126.2/24"`）与 v2.7+（`cidr` 含前缀，`ipv4` 为裸 IP）统一剥离 `/prefix` 规范化；
     - `lat_ms`/`loss_rate`/`rx_bytes`/`tx_bytes`/`id` 均为 JSON 字符串（本机节点为 `"-"`）；
     - 过滤本机节点（`cost == "Local"`）、空 IP 节点以及公共中继节点（`hostname` 前缀 `"PublicServer_"`）；
     - `peer_id` 是重启即变的临时 `u32`，仅用于运行期展示，**严禁**当作持久化设备身份。
3. **复合 `PeerAuthorizer`**：
   - Loopback → 放行；
   - 对端 IP 命中 EasyTier 活跃节点表或动态检测到的 EasyTier 本地子网 → 放行（Phase 2 叠加加密设备身份校验）；
   - 对端 IP 命中 Tailscale 网段（`100.64.0.0/10`, `fd7a:115c:a1e0::/48`）→ 走既有 `tailscale whois` 校验并尊重 `allowsOtherTailscaleUsers`；
   - 对端 IP 命中用户显式启用的 LAN / 自定义 CIDR → 网络层放行，仍须通过配对码校验（并在 Phase 2 升级为强制加密）。
4. **多源 `PeerDiscovery` 与 `PairingQR`**：
   - `DiscoveredPeer` / `Peer` 增加 `source: NetworkSource`（`easyTier` / `tailscale` / `lan`）与可选链路属性（`cost`: P2P/Relay, `latencyMs`）。
   - `PairingQRView` / `pairing_qr.rs` 按优先级获取本机地址（EasyTier IP → Tailscale MagicDNS/IP → 启用的 LAN IP → 手动输入），不再在无 Tailscale 时直接报错阻断。

---

## 4. Phase 2–8 核心架构挂接点

### 4.1 Phase 2：设备身份、端到端加密与 RBAC
- **关键传输层重构点（Swift & Rust）**：
  - Swift：`MessageConnection.swift`（当前 `NWParameters(tls: nil, tcp: tcp)`）与 `ServerListener.swift`。
  - Rust Server：`deskmelt-server-win/src/server/session.rs:serve()` 当前依赖 `stream.try_clone()` 拆分读写线程与 `Outbox { stream: Arc<Mutex<TcpStream>> }`；Rust Client：`dm-client-core/src/driver.rs:200-220` 同样两次 `try_clone()`。由于加密流（`rustls` 或 Noise 密码态）**不可 `try_clone()`**，必须抽象双工帧传输层（如独立的加密读写状态 + mpsc 写入通道，或基于 `Noise` 的每帧 AEAD 编解码器）。
  - **加密方案选型建议**：
    - **方案 A（推荐）：Noise_XX / Noise_IK + Ed25519 设备身份** — Apple 原生 `CryptoKit`（`Curve25519` + `Ed25519` + `ChaChaPoly`）与 Rust `snow` + `ed25519-dalek` 跨平台完全对称，规避 macOS `NWProtocolTLS` 导入自签名 Ed25519 证书 / Keychain `SecIdentity` 弹窗的复杂坑点，且对 5 字节长度前缀帧天然适配。
    - **方案 B：TLS 1.3 mTLS（ECDSA P-256）** — Apple `NWProtocolTLS` + Rust `rustls`，标准协议栈但需管理 P-256 自签名 X.509 证书与自定义指纹验证回调。
- **密钥与信任库**：扩展 `KeychainStore`、`dm_win::credential`、`SavedServerStore`（`P-saved-servers` 增加 `serverPublicKey` / `fingerprint`）。
- **RBAC 强制执行点**：
  - 协议：`Hello` / `HelloAck` 扩展设备公钥、签名与 `grantedRole`（`admin` / `standard` / `viewOnly`）及 `allowedBundleIDs`（升级 `ProtocolVersion` 至 30 或通过传输层协议头协商）。
  - macOS：`ClientSession.swift` 鉴权通过后（约 line 478）绑定 `SessionPolicy`，在 `handle(_ message: ControlMessage)` 统一拦截受限操作。
  - Windows：`deskmelt-server-win/src/server/session.rs` 绑定策略到 `Streams`，在主循环与 `start_worker` 中双重拦截。

### 4.2 Phase 3：应用目录、白名单与 App Center
- **macOS 挂接点**：复用并升级 `Apps/DeskMeltServer/InstalledAppIndex.swift`（已实现扫描 `/System/Applications`、`/Applications`、`~/Applications`），替换仅读 Dock 的 `DockApps.swift` 单一来源；在 `ServerSettings.swift` 增加 `appPublishMode` + `allowedAppBundleIDs`，在 `DockApps.list()`、`AppLauncher.launch()`、`WindowCatalog.isShareable()` 三处强制执行。
- **Windows 挂接点（Windows 10 Enterprise LTSC 2021 优先策略）**：
  - LTSC 2021 默认不含 Microsoft Store，实际目标多为 Win32 专业软件（AutoCAD、SolidWorks、Photoshop、Office 等）。
  - 扩展 `deskmelt-server-win/src/win/apps.rs` 的多来源发现优先级：**(1)** Start Menu `.lnk` 递归扫描（`%ProgramData%\Microsoft\Windows\Start Menu\Programs` + `%APPDATA%\Microsoft\Windows\Start Menu\Programs`）→ **(2)** 桌面 `.lnk`（`%PUBLIC%\Desktop` + `%USERPROFILE%\Desktop`）→ **(3)** `Uninstall` / `App Paths` 注册表（含 `WOW6432Node`）→ **(4)** 用户手动注册的自定义 `.exe` 路径 → **(5)** 可选、非阻塞的 `shell:AppsFolder` / MSIX 枚举（失败静默跳过）。
  - 在 `config.rs` 增加白名单与自定义应用条目，在 `win/catalog.rs:is_offered`、`win/apps.rs:list`、`session.rs:LaunchApp` 三处强制执行。
- **客户端 App Center**：基于现有 `LaunchableApp` + `requestAppIcon`/`appIcon` + `AppIconCache`，扩展 `DMClientUI/MainView.swift` 与 `deskmelt-client-win/src/main_window.rs`。

### 4.3 Phase 4：无缝本地启动与代理应用
- **macOS（已有 80% 基础设施）**：
  - 现有 `Apps/DeskMeltProxy/` + `Apps/ProxyShared/` + `DockProxyManager.swift` + `ProxyBundleBuilder.swift` + `AppLaunchStore.swift` 已能构建 ad-hoc 签名 `.app`、角标 `.icns`、`deskmelt://launch/<uuid>` 拉起、Unix Socket 菜单同步。
  - 扩展点：支持从 App Center 直接将代理 `.app` 安装至 `~/Applications/EasyApp/<App>.app`（可被 Spotlight/Launchpad 索引，区别于默认 `Proxies.noindex`），并做好更新/卸载清理；修复 `Apps/DeskMeltProxy/main.swift:145` 的 `en`/`ja` 硬编码弹窗。
- **Windows（已有基础设施）**：
  - 现有 `dm-client-core/src/app_launch.rs`、`deskmelt-client-win/src/cli.rs`（`--launch-app <uuid>`）、`viewer/taskbar.rs`（`AppUserModelID`、`RELAUNCH_COMMAND`、`.ico` 缓存、任务栏角标）均已就绪。
  - 扩展点：使用 `IShellLinkW` + `IPersistFile` 在开始菜单与桌面生成带 `.ico` 和 `AppUserModelID` 的 `.lnk` 快捷方式，并确保单实例进程间 IPC 转发 `--launch-app`。

### 4.4 Phase 5：简体中文（`zh-Hans`）本地化
- **Apple**：`DMLocalization/L10n.swift` 已动态使用 `Bundle.preferredLocalizations`，只需新增 `zh-Hans.lproj/{Localizable.strings (~704行), Localizable.stringsdict}` 及各 App `InfoPlist.strings`。
- **Rust Windows Server**：新增 `deskmelt-server-win/resources/locales/zh-Hans.json`（~174行），注册至 `src/localization.rs:CATALOGS`。
- **Rust Client Core**：扩展 `dm-client-core/src/overlay.rs:Language`（新增 `SimplifiedChinese`），新增 `dm-client-core/resources/locales/zh-Hans.json`（~404行），同步扩展 `localized.rs` 全量 key 校验单测。
- **关键缺陷修复**：`dm-core/src/localization.rs:choose()` 当前仅做全名或 `-` 前主语言匹配，Windows 返回的 `zh-CN` / `zh-SG` / `zh-Hans-CN` 拆主语言为 `zh` 后无法命中 `"zh-hans"`。必须在 Phase 5 修复区域归一化规则并补充单测。

### 4.5 Phase 6：诚实三模式输入隔离
- 详见 [`docs/INPUT_ISOLATION_FEASIBILITY.md`](docs/INPUT_ISOLATION_FEASIBILITY.md)。核心架构是在 `InputInjector.swift`（macOS）与 `deskmelt-server-win/src/server/input.rs`（Windows）前置策略路由器 `InputMode`（`readOnly` / `backgroundBestEffort` / `compatibleGlobal`），并将 Mode 2 的本机用户活动探测（`CGEventSource.secondsSinceLastEventType` / `GetLastInputInfo` + `dwExtraInfo`）作为冲突保护层。

### 4.6 Phase 7 & Phase 8：性能调优、Win10 LTSC 2021 兼容基线与 CI/打包

#### Windows 10 Enterprise LTSC 2021（21H2, Build 19044）API 兼容性审计结论
经逐文件核查 `Apps/DeskMeltRust/crates/{dm-win,deskmelt-server-win,deskmelt-client-win,deskmelt-input-service}`：

| 子系统 / API | 源码位置 | Build 19044 兼容性 | 当前行为与所需保护 |
|---|---|---|---|
| **WGC 核心采集** (`CreateFreeThreaded`, `SetIsCursorCaptureEnabled`) | `server/stream.rs:628-630`, `win/thumbnail.rs:58-65` | **原生支持**（18362+ / 19041+） | 直接可用；未调用 Win11 `SetIsBorderRequired`（不报错，19044 将显示系统默认黄色采集框） |
| **WGC Win11 扩展** (`SetIncludeSecondaryWindows`, `SetDirtyRegionMode`, `SetMinUpdateInterval`, `DirtyRegions`) | `server/stream.rs:633-636,1046,1900`, `win/thumbnail.rs:66` | **Win11 专属，已安全降级** | 全部使用 `let _ = ...` 或 `Err` 日志忽略；`DirtyRegions()` 失败回退 `1.0`；弹出菜单由子窗口流跟踪兜底 |
| **DWM 属性** (`DWMWA_USE_IMMERSIVE_DARK_MODE`, `DWMWA_CLOAKED`, `DWMWA_EXTENDED_FRAME_BOUNDS`) | `dm-win/src/theme.rs:47`, `win/window.rs:88,188` | **原生支持**（19041+ / Win8+） | 暗色标题栏（值 20）与可见边框在 19044 正常工作 |
| **DWM Win11 视觉** (`DWMWA_SYSTEMBACKDROP_TYPE` Mica, `DWMWA_WINDOW_CORNER_PREFERENCE`, `DWMWA_USE_HOSTBACKDROPBRUSH`) | `main_window.rs:738`, `tray_panel.rs:293`, `onboarding.rs:538`, `viewer/mod.rs:2449-2514` | **Win11 专属，已安全降级** | 失败时自动回退为不透明纯色背景、圆角半径 `0.0`、实体遮挡判定 |
| **WASAPI 进程回环** (`VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK`, `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`) | `deskmelt-server-win/src/win/loopback.rs:106,133` | **⚠️ 高风险边界（官方最低 Build 20348）** | 当前无兜底：若 19044 激活失败直接发 `AudioEnded` 导致静音。**需在 Phase 7 增加经典 WASAPI 设备回环**（`GetDefaultAudioEndpoint` + `AUDCLNT_STREAMFLAGS_LOOPBACK`）作为 `EntireMac` 与不支持进程回环时的自动降级 |
| **Media Foundation 编解码** (H.264 / HEVC MFT) | `win/encoder.rs`, `viewer/decoder.rs` | **安全降级至 H.264** | LTSC 无 Store 版 HEVC 扩展时，`probe_capabilities` 自动标记 HEVC 不可用并协商 H.264 |
| **Credential Manager / DPI / Shell / Taskbar** (`CredReadW/WriteW`, `GetDpiForWindow`, `IsWow64Process2`, `SHGetPropertyStoreForWindow`) | `dm-win/src/{credential,system_info}.rs`, `viewer/taskbar.rs` | **100% 兼容** | 全部属于 Vista / Win7 / Win10 1607–1709 基础 API |
| **Toast 通知转发** (`UserNotificationListener`, `NormalToastView`) | `win/notifications.rs` | **兼容（带回退）** | `UserNotificationListener` 支持 1607+；Win11 `NormalToastView` 点击匹配失败时自动回退为唤起目标应用窗口 |

- **性能**：复用 `P-bitrate`、`P-capture-scale`、`P-audio-jitter`、`P-stream-activity` 一致性模块，针对 EasyTier Relay 延迟特征微调参数并保留夹具验证。
- **CI/打包**：
  - 本地 Apple Silicon（仅 CommandLineTools）可验证：`cargo test --locked`、`cargo check --workspace --target x86_64-pc-windows-msvc --locked --offline`、`swift build --package-path Packages/DeskMeltKit --target DMClient`、`check-logic-parity.py`、`check-android-strings.py`。
  - 完整 Xcode 构建/Swift Testing 与 Windows MinGW `.exe` + NSIS 打包依托 `.github/workflows/{automated-tests.yml,windows-server.yml}` 执行。
