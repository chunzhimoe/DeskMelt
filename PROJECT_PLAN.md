# EasyApp 项目规划与路线图（基于 DeskMelt v0.9.3）

> **项目定位**：基于开源 MIT 项目 [DeskMelt](https://github.com/Nihondo/DeskMelt)（`v0.9.3`, commit `59d5f2d`）进行深度演进，打造面向跨平台多设备（Windows + macOS）的 **EasyTier 优先、端到端加密、细粒度应用发布、无缝本地启动、全量简体中文** 的远程窗口与应用流式工作台 **EasyApp**。  
> **许可证合规**：完整保留上游 MIT License（`Copyright (c) 2026 Nihondo`）与 `THIRD_PARTY_NOTICES.md`，所有衍生模块在 MIT 许可边界内演进。

---

## 1. 目标拓扑与典型部署场景

### 1.1 4 设备 EasyTier 组网拓扑

```text
                         EasyTier 虚拟专网 (P2P 优先 / Relay 兜底)
            ┌──────────────────────────────────────────────────────────────┐
            │                                                              │
   ┌────────┴────────┐      ┌────────────────┐      ┌────────────────┐     │
   │  Windows Host A │      │ Windows Host B │      │ Windows Host C │     │
   │  主力开发/办公机  │      │ GPU/专业软件主机 │      │  便携笔记本/客户端 │     │
   │ Server + Client │      │     Server     │      │     Client     │     │
   │ (WGC + NVENC/   │      │ (WGC + D3D11 + │      │ (D3D11 解码 +   │     │
   │  QSV + EasyTier)│      │  App Whitelist)│      │  开始菜单快捷启动)│     │
   └────────┬────────┘      └───────┬────────┘      └───────┬────────┘     │
            │                       │                       │              │
            └───────────────────────┼───────────────────────┘              │
                                    │                                      │
                           ┌────────┴────────┐                             │
                           │  Mac mini (arm64)│────────────────────────────┘
                           │ Server + Client  │
                           │ (ScreenCaptureKit│
                           │  + VideoToolbox  │
                           │  + Dock/Spotlight│
                           │  Proxy Apps)     │
                           └──────────────────┘
```

### 1.2 核心网络特性约束（Phase 0 实证结论）
1. **EasyTier 无固定保留网段**：DHCP 引导默认回退为 `10.126.126.0/24`（IPv6 `fd6b:8c2d:91e4::/64`），但支持动态采纳同网段或任意静态私网 CIDR（如 `10.144.144.0/24`、`10.42.0.0/24`、`192.168.x.0/24`、`100.64.x.0/10`）。
2. **`easytier-gui` 默认 RPC 差异**：`easytier-core` 默认 RPC 端口为 `15888`（15888..15900），而 `easytier-gui` Service Mode / 开启 TCP RPC 时默认为 **`127.0.0.1:15999`**，Normal Mode 默认使用进程内 Ring 通道（不监听 TCP 端口），且 GUI 安装包**不自带 `easytier-cli`**。因此 EasyApp 必须支持多端口探测（`15888` & `15999`）、自定义 RPC 地址、以及无 CLI 时的本地网卡/手动 IP 兜底。
3. **明文风险红线**：DeskMelt v0.9.3 的 TCP 协议当前为**零应用层加密**（依赖 Tailscale WireGuard 隧道）。因此在 Phase 1 放开非 Tailscale 网络时，必须区分安全边界（默认仅允许本机 + 受信 Overlay/指定 CIDR，LAN 模式显式提示），并在 Phase 2 将端到端加密作为跨公网/不可信 LAN 的硬前提。

---

## 2. 硬件与操作系统最低要求及能力自动检测计划

### 2.1 最低硬件与系统要求

| 平台 | 角色 | 最低系统版本 | 硬件与编码/解码要求 | 必需权限 / 驱动 |
|---|---|---|---|---|
| **macOS** | Server | macOS 15.0+（Sequoia） | 推荐 Apple Silicon（HEVC 低延迟 Retina）；Intel Mac 自动降级为 H.264 1x | 屏幕录制（Screen Recording）、辅助功能（Accessibility） |
| **macOS** | Client | macOS 15.0+（Sequoia） | 支持 VideoToolbox H.264/HEVC 硬件解码 | 无需特殊权限（本地代理 `.app` 需 ad-hoc 签名） |
| **Windows** | Server | **Windows 10 Enterprise LTSC 2021 (21H2, Build 19044)** / Windows 10 21H2+ / Windows 11 (x64) | Direct3D 11 GPU；优先 NVENC / Intel QSV / AMD AMF 硬件 H.264（LTSC 默认无 Store HEVC 扩展时自动回退 H.264） | 可选管理员服务 `deskmelt-input-service`（仅 UAC / 管理员窗口） |
| **Windows** | Client | **Windows 10 Enterprise LTSC 2021 (21H2, Build 19044)** / Windows 10 21H2+ / Windows 11 (x64) | Direct3D 11 + Media Foundation H.264 解码（HEVC 按本机 MFT 探测可选启用） | 无需管理员权限 |

> **Windows 10 Enterprise LTSC 2021（Build 19044）已确认目标基线说明**：
> - **默认无 Microsoft Store / MSIX 生态**：应用发现以 Start Menu `.lnk`、桌面 `.lnk`、Uninstall/App Paths 注册表与自定义 `.exe` 路径为第一优先级；Store/MSIX 扫描作为可选非阻塞扩展。
> - **音视频兼容边界**：LTSC 默认通常不含 Store 版 HEVC 扩展，客户端/服务端启动探测会自动协商至 H.264；WASAPI 进程级回环（`PROCESS_LOOPBACK`，官方最低声明 Build 20348）在 Build 19044 上不保证全量可用，需在 Phase 7 为整机音频增加经典 WASAPI 设备回环（`GetDefaultAudioEndpoint` + `AUDCLNT_STREAMFLAGS_LOOPBACK`）兜底。
> - **WGC 与 DWM 降级**：Build 19044 支持 `CreateFreeThreaded` 与 `SetIsCursorCaptureEnabled(false)`，不支持隐藏采集黄框（`IsBorderRequired` 为 Win11+）及 Mica/圆角，所有 Win11 专属 WGC/DWM 调用均已核实具备安全降级。

### 2.2 能力自动检测计划（启动时与设置页诊断）
1. **网络后端探测**：依次探测 EasyTier CLI（`127.0.0.1:15888`、`127.0.0.1:15999`、自定义端口）、本地虚拟 TUN 网卡（macOS `utun*` / Windows Wintun `et_*`）、Tailscale CLI（`tailscale status --json`）、本地私网 IPv4 接口。
2. **音视频编解码能力探测**：复用现有 macOS 架构判定（arm64 HEVC / x86_64 H.264）与 Windows `encoding::Capabilities`（GPU 名称、H.264/HEVC 硬件编码器可用性、4 像素对齐约束），在设置页“系统信息”中结构化展示。
3. **输入与权限能力探测**：
   - macOS：`CGPreflightScreenCaptureAccess()`、`AXIsProcessTrusted()`、`CGPreflightPostEventAccess()`。
   - Windows：UIPI 完整性级别检测、`deskmelt-input-service` 可用性检测、ViGEmBus 可用性检测。
4. **单机本地安全自检**：拒绝未授权公网暴露，自动给出网络模式与加密状态指示灯。

---

## 3. 分阶段演进路线图（Phase 0 – Phase 8）

### Phase 0：仓库初始化、深度架构审计与可行性验证（✅ 已完成）
- **目标**：初始化分支 `feat/easyapp`；完成 DeskMelt 全链路代码审计、EasyTier v2.x 实证调研、macOS/Windows 独立输入可行性验证与基线测试。
- **交付物**：`PROJECT_PLAN.md`、`ARCHITECTURE.md`、`DEVELOPMENT_PROGRESS.md`、`docs/INPUT_ISOLATION_FEASIBILITY.md`、`changes/` 归档。
- **验收标准**：
  - 基线测试全部记录且诚实披露本地工具链边界（Rust 1,340 tests PASS；Windows MSVC `cargo check --workspace` PASS；`check-logic-parity.py` 73 entries 0 errors；SwiftPM `DMClient` 编译 PASS，Swift Testing 需完整 Xcode/CI）。

### Phase 1：网络层解耦与 EasyTier 优先适配（多网络后端）
- **目标**：彻底解除 Tailscale 硬绑定，支持 **EasyTier（优先） / Tailscale（向后兼容） / 私有局域网 LAN / 手动 IP**，保持 Swift/Rust 逻辑一致性（`parity.json`）与协议零破坏（仍为 v29）。
- **核心任务**：
  1. 策略化 `RemoteAddressPolicy` / `dm_core::address`（`NetworkAccessPolicy` + CIDR 匹配器 + 动态 EasyTier 网段支持），保留 `TailscaleOnly` 预设兼容全部既有夹具测试。
  2. 新增 `P-easytier-status` 解析模块（Swift `DMTransport/EasyTierStatus.swift` + Rust `dm-core/src/easytier.rs` + 共享夹具 `transport/easytier-status.json`），兼容 EasyTier v2.3–v2.7+（`cidr`/`ipv4` 规范化、多实例 wrapper 展开、过滤 `cost=="Local"` 与 `PublicServer_*` 中继节点）。
  3. 引入统一 `OverlayProvider` / `NetworkBackend` 抽象与多端口 `EasyTierCLI`（自动探测 `15888` & `15999` + 可配置路径/端口 + GUI Normal Mode 无 CLI 兜底）。
  4. 泛化 `PeerAuthorizer`（替代直接硬调 `TailnetAuthorizer`），实现多后端 `PeerDiscovery` 合并与优先级 `PairingQR` 地址选择（EasyTier IP → Tailscale → LAN → 手动）。
- **验收标准**：
  - `check-logic-parity.py` 0 error；Rust 单元测试与新增 EasyTier/AddressPolicy 共享夹具全绿；Windows MSVC `cargo check --workspace` PASS；Swift `DMTransport`/`DMClient` 编译 PASS；不安装 Tailscale 时可通过 EasyTier IP 或手动 IP 完成配对与发现。

### Phase 2：设备身份、端到端加密与 RBAC 权限控制
- **目标**：消除 DeskMelt 原始明文 TCP 风险，建立设备级加密身份、端到端传输加密与最小权限访问控制。
- **核心任务**：
  1. **设备身份密钥**：每台设备生成持久化加密身份密钥对（macOS Keychain / Windows Credential Manager 存储），保存服务器公钥指纹（TOFU + 变更告警）。
  2. **端到端传输加密**：在 `MessageConnection`（Swift）与 `driver.rs` / `server/session.rs`（Rust，重构 `try_clone()` 为加密双工通道）引入加密传输层（推荐方案二选一并在 Phase 2 设计评审拍板：**Noise_XX/IK（CryptoKit + snow/ed25519）** 或 **TLS 1.3 mTLS（NWProtocolTLS + rustls, ECDSA P-256）**）。
  3. **服务端 RBAC 与设备管理**：支持已配对设备列表、单设备吊销、角色分级（`Admin` / `Standard` / `ViewOnly`），在服务端 `ClientSession.swift` 与 `server/session.rs` 强制拦截输入、剪贴板、文件、解锁、应用启停、日志与窗口可见性。
- **验收标准**：
  - 抓包验证所有控制/视频/音频/文件帧均为密文；伪造密钥或吊销设备连接被服务端拒绝；`ViewOnly` 角色服务端拒绝任何 `InputEvent`/`Clipboard`/`OfferFiles`/`LaunchApp`；协议升级（v30 或 ALPN 协商）通过双端 golden 测试。

### Phase 3：应用目录、白名单策略与客户端应用中心（App Center）
- **目标**：从“仅 Dock/任务栏”升级为“可控的全量已安装应用发布中心”。
- **核心任务**：
  1. **macOS 服务端**：将 `InstalledAppIndex.swift` 升级为完整 `AppCatalog`（扫描 `/System/Applications`、`/Applications`、`~/Applications`），接入 `ServerSettings` 的应用发布模式（`dockOnly` / `whitelist` / `allInstalled`）与白名单。
  2. **Windows 服务端（针对 Windows 10 Enterprise LTSC 2021 优化）**：因 LTSC 默认无 Microsoft Store，扩展 `win/apps.rs` 时优先支持 **Start Menu 递归 `.lnk`**（`%ProgramData%` & `%APPDATA%`）、**桌面 `.lnk`**、**Uninstall / App Paths 注册表**（覆盖 AutoCAD / SolidWorks / Photoshop / Office 等专业桌面软件）以及**手动添加自定义 `.exe` 路径**；`shell:AppsFolder` / MSIX 扫描作为可选、失败不阻断的补充来源，统一接入 `config.rs` 白名单配置。
  3. **强制访问过滤**：在 `listApps`、`launchApp` 以及 `WindowCatalog`（`list()`/`window()`/`is_offered`）统一执行白名单过滤，防止未授权应用被列表暴露或绕过拉流。
  4. **客户端 App Center UI**：在 `DMClientUI/MainView.swift` 与 `deskmelt-client-win/src/main_window.rs` 提供搜索、分组（按主机/运行状态/收藏）、一键启动与图标缓存刷新。
- **验收标准**：
  - 非白名单应用既不出现在 `appList` 也不出现在 `windowList`，直接 `openStream`/`launchApp` 被服务端拒绝；客户端可搜索并启动远程已发布应用。

### Phase 4：无缝本地启动与代理应用（Seamless Local Launch / Proxy Apps）
- **目标**：让远程应用像本地应用一样出现在 Spotlight / Launchpad / 开始菜单 / 桌面 / Dock / 任务栏。
- **核心任务**：
  1. **macOS 代理应用增强**：基于现有 `DeskMeltProxy` + `ProxyBundleBuilder` + `AppLaunchStore`，新增从 App Center 一键安装/同步到 `~/Applications/EasyApp/<App>.app`（允许 Spotlight 索引，区别于内部 `Proxies.noindex`），支持未打开窗口前直接生成快捷代理包、服务器遗忘时自动清理、`BootstrapDelegate` 多语言化。
  2. **Windows 原生快捷方式与单实例拉起**：基于现有 `app_launch::Store`、`--launch-app <uuid>` 与 `viewer/taskbar.rs`（`AppUserModelID` + `.ico` 缓存），新增开始菜单（`%APPDATA%\Microsoft\Windows\Start Menu\Programs\EasyApp\`）与桌面 `.lnk` 生成（`IShellLinkW` + `IPersistFile` + `System.AppUserModel.ID`），完善已运行客户端的单实例 IPC 转发。
- **验收标准**：
  - 在 macOS Spotlight 搜索并回车可直接唤起远程应用窗口；在 Windows 开始菜单点击 `.lnk` 可单实例复用或拉起远程应用窗口并带有正确角标图标。

### Phase 5：全平台简体中文（`zh-Hans`）本地化
- **目标**：覆盖 macOS Server/Client/Proxy、Windows Server/Client、共享库与错误消息的高质量简体中文化。
- **核心任务**：
  1. **修复 `dm-core/src/localization.rs:choose()` 区域码匹配缺陷**：支持 `zh-CN` / `zh-SG` / `zh-Hans-*` 正确命中 `zh-hans` 目录，同时保持 `zh-TW`/`zh-HK` 合理回退策略。
  2. **Apple 目录**：新增 `Packages/DeskMeltKit/Sources/DMLocalization/Resources/zh-Hans.lproj/{Localizable.strings,Localizable.stringsdict}`、`Apps/*/zh-Hans.lproj/InfoPlist.strings`，并移除 `Apps/DeskMeltProxy/main.swift:145` 的 `en`/`ja` 硬编码。
  3. **Rust 目录**：新增 `deskmelt-server-win/resources/locales/zh-Hans.json`、`dm-client-core/resources/locales/zh-Hans.json`，将 `dm-client-core/src/overlay.rs:Language` 扩展为包含 `SimplifiedChinese`，并纳入自动化 key 完整性单测。
- **验收标准**：
  - 所有 Rust/Swift 本地化一致性测试通过，无缺失 key、无占位符不匹配、无残余未翻译主路径英文/日文字符串。

### Phase 6：诚实三模式输入隔离（Honest 3-Mode Input Isolation）
- **目标**：基于 Phase 0 实证结论（详见 `docs/INPUT_ISOLATION_FEASIBILITY.md`），绝不虚假宣称单桌面双光标完全隔离，而是工程化交付清晰、诚实、可切换的三模式体系：
  - **Mode 3：只读观看（Read-Only）** — 零干扰后台窗口流式观看，服务端强制拦截一切输入。
  - **Mode 1：后台非侵入尽力模式（Background Best-Effort, Beta）** — 1A 语义通道（AX/UIA 动作跳过 `activateAndRun`/`bring_to_front`）+ 1B 定向后台事件（macOS `postToPid` 仅文本键 / Windows `PostMessageW` 子窗口），遇到 Electron/CAD/Office/IME/UIPI 等不支持场景主动反馈并支持一键升格到 Mode 2。
  - **Mode 2：兼容全局控制模式（Compatible Global, 显式提示）** — 沿用并加固 DeskMelt 现有 `.cghidEventTap` / `SendInput` 引擎，增加**双端显式受控横幅**与**本机用户操作优先让步保护（Local-User Activity Guard）**，避免与本机用户抢光标。
- **验收标准**：
  - Mode 3 服务端 100% 拦截输入；Mode 1A 对原生控件操作不抢焦点/不移光标；Mode 2 在本机用户移动鼠标/按键时自动暂停或显式提醒，且文档与 UI 诚实标注每个模式的适用边界。

### Phase 7：剪贴板、文件传输与音视频性能调优
- **目标**：针对 EasyTier P2P 与 Relay 混合网络（延迟抖动、NAT 转发）优化传输体验。
- **核心任务**：
  1. 剪贴板与大文件传输：结合 Phase 2 权限控制支持策略开关、断点续传/大文件限速与传输进度体验优化。
  2. 视频与音频自适应：评估 EasyTier Relay 场景下的 `BitrateController`、`CaptureScaleController`、`AudioJitterPolicy` 阈值，增加网络模式（P2P / Relay + RTT）诊断展示；**针对 Windows 10 LTSC 2021（Build 19044）补齐经典 WASAPI 设备回环兜底**（当 `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK` 在 19044 上不可用时自动降级，避免整机音频中断）。
- **验收标准**：
  - 模拟高延迟/抖动（50ms–150ms, 1% 丢包）下视频帧率平滑降级、音频无持续卡顿，文件拖放稳定完成且不阻塞控制心跳。

### Phase 8：CI/CD、跨平台构建、签名与安装包发布
- **目标**：建立完整可复现的 macOS + Windows 自动化测试与发布流水线。
- **核心任务**：
  1. GitHub Actions：macOS Runner 运行完整 Xcode `swift test` + `xcodebuild`（Universal DMG 打包）；Ubuntu/Windows Runner 运行 Rust tests + MinGW/MSVC 编译 + NSIS 安装包（`packaging/windows/deskmelt.nsi`）+ `check-logic-parity.py`。
  2. 更新品牌资源、安装包元数据、升级通道配置、开源合规文件（MIT 声明 + 变更日志）。
- **验收标准**：
  - CI 全绿产出可安装的 macOS `.dmg` 与 Windows `.exe` 安装包，经过 4 设备 EasyTier 端到端联调验收。
