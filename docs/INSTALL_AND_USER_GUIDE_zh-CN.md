# EasyApp 安装与用户使用指南（简体中文）

> **适用版本**：EasyApp（基于 DeskMelt `v0.9.3` MIT 衍生演进，分支 `feat/easyapp`）  
> **目标平台**：macOS 15+（Apple Silicon / Intel）与 Windows 10 Enterprise LTSC 2021（21H2, Build 19044）/ Windows 11（x64）

---

## 1. 系统与硬件最低要求

| 平台 | 角色 | 操作系统要求 | 图形与编解码能力 | 所需权限 |
|---|---|---|---|---|
| **macOS** | 服务端 (`DeskMeltServer.app`) | macOS 15.0 (Sequoia) 及以上 | 推荐 Apple Silicon（VideoToolbox HEVC 低延迟 Retina）；Intel 自动降级为 H.264 1x | **屏幕录制** + **辅助功能**（用于窗口捕获、AX 菜单与输入控制） |
| **macOS** | 客户端 (`DeskMelt.app`) | macOS 15.0 及以上 | VideoToolbox H.264 / HEVC 硬件解码 | 无需特殊系统权限；本地快捷 `.app` 代理使用 ad-hoc 签名 |
| **Windows** | 服务端 (`deskmelt-server.exe`) | **Windows 10 Enterprise LTSC 2021 (Build 19044)** / Win10 21H2+ / Win11 x64 | Direct3D 11 GPU；优先 NVENC / Intel QSV / AMD AMF 硬件编码（LTSC 默认无 Store HEVC 扩展时自动回退 H.264） | 普通用户即可运行；如需控制管理员窗口 / UAC，可选安装系统服务 `deskmelt-input-service` |
| **Windows** | 客户端 (`deskmelt.exe`) | **Windows 10 Enterprise LTSC 2021 (Build 19044)** / Win10 21H2+ / Win11 x64 | Direct3D 11 + Media Foundation H.264（HEVC 按本机 MFT 自动探测） | 无需管理员权限 |

---

## 2. 安装步骤

### 2.1 macOS（Mac mini / MacBook）
1. 从 GitHub Actions Release 产物或本地 Xcode 构建产物获取 `DeskMeltServer.app`（服务端）与 `DeskMelt.app`（客户端），拖入 `/Applications/`。
2. 首次启动 **服务端** 时，按向导在「系统设置 › 隐私与安全性」中授予：
   - **屏幕录制与系统录音**（Screen Recording）
   - **辅助功能**（Accessibility）
3. 服务端默认监听 TCP 端口 **`47800`**（可通过 `--port` 或设置页修改，并通过 `--bind` 绑定指定网卡 IP）。
4. 语言默认自动跟随 macOS 系统语言（支持 **简体中文 `zh-Hans`**、English、日本語），亦可在设置中切换。

### 2.2 Windows（Windows 10 Enterprise LTSC 2021 / Windows 11）
1. **安装包方式**：运行 NSIS 安装包（支持 **简体中文**、English、日本語安装向导），按需勾选服务端与客户端组件。
2. **绿色便携包方式**：解压便携 `.zip` 到任意目录（如 `C:\Program Files\EasyApp\`），包含：
   - `deskmelt-server.exe`（服务端，crate `deskmelt-server-win`，托盘运行）
   - `deskmelt.exe`（客户端，crate `deskmelt-client-win`）
   - `deskmelt-input-service.exe`（可选管理员输入辅助服务）
   - `deskmelt-mcp.exe`（可选 MCP 自动化客户端）
3. **防火墙放行**：仅需在 EasyTier 虚拟网卡或专网配置文件下放行 TCP **`47800`** 入站（切勿直接向公网暴露）。
4. **Windows 10 LTSC 2021 特别说明**：
   - 启动时 `SystemCapabilities` 会自动探测 GPU、H.264/HEVC MFT 与 WGC 支持；若系统未安装 Microsoft Store 的 HEVC 扩展，服务端与客户端会自动协商 **H.264**，无需手动干预。
   - 若 Build 19044 未启用进程级音频回环（`PROCESS_LOOPBACK`），服务端会自动降级至经典 WASAPI 默认输出设备回环，确保远程声音可用。
   - WGC 在 Windows 10 19044 上会显示系统默认的黄色窗口采集边框（无法像 Windows 11 通过 `SetIsBorderRequired` 隐藏），属于系统正常行为。

---

## 3. 首次配对与端到端加密信任流程

EasyApp 默认启用 **`EAPP\x01` 双向认证端到端加密通道**（`requireEncryption = true`），彻底替代早期明文 TCP：

1. **检查服务端网络模式**（服务端「设置 › 网络」）：
   - 默认为 **`easytier`**（EasyTier 虚拟网段 + 本机环回，可选同时兼容 Tailscale）。
   - 若使用 `easytier-gui` 普通模式（未开启 TCP RPC），请将你的 EasyTier 网段（如 `10.144.144.0/24` 或 `10.126.126.0/24`）填入 **允许的 CIDR**（`allowedCidrs`），或切换为 `lan` / `custom`。
2. **获取配对凭证**（服务端托盘/菜单栏 →「安全」）：
   - **6 位一次性配对码**（「用配对码配对…」）：每 60 秒轮换（10 秒宽限），最多 5 次错误锁定，展示 5 分钟自动关闭，配对成功后客户端自动换取并加密保存 16 位持久配对码。
   - **16 位持久配对码**（如 `7KQ2-M9XD-4R1F-ZB0C`）或 **配对二维码**（`deskmelt://pair?host=<IP>&port=47800&code=<CODE>&name=<NAME>`）。
3. **客户端添加服务器**：
   - 点击「添加服务器」，可从自动发现的 EasyTier / Tailscale 节点列表点选，或手动输入目标 **EasyTier 虚拟 IP**、端口（默认 `47800`）、自定义名称与备注。
   - 输入 6 位或 16 位配对码并连接。
4. **公钥固定与信任管理（防中间人攻击）**：
   - 首次握手时双方通过 Ed25519 设备身份签名确认身份，客户端将服务端的 `serverDeviceId` 与 `serverPublicKeyHex` 固定（Pin）到本地配置，密钥本身安全保存在 **macOS Keychain** 或 **Windows Credential Manager**。
   - 服务端将新配对的客户端登记到「信任设备列表（Trusted Devices）」，显示人类可读 16 位指纹（`XXXX-XXXX-XXXX-XXXX`）。
   - **即时吊销**：在服务端「信任设备」中点击撤销/删除某设备后，该设备当前活跃会话会**立即断开**，后续连接也会被拒绝。

---

## 4. 默认拒绝应用白名单与跨设备应用中心

### 4.1 服务端：先授权，再共享（Default-Deny）
出于最小暴露安全原则，服务端默认启用 **`whitelistOnly = true`** 且白名单为空——**未勾选的应用不会被客户端看到，也无法被远程启动或拉流**。

- **macOS 服务端**：`AppCatalog` 自动扫描 `/System/Applications`、`/Applications`、`~/Applications` 与 Dock 应用；也可手动添加自定义 `.app` 路径（`customAppPaths`）。
- **Windows 服务端（针对 Win10 LTSC 2021 深度优化）**：5 层顺序扫描：
  1. 开始菜单递归 `.lnk`（`%ProgramData%\Microsoft\Windows\Start Menu\Programs` 与 `%APPDATA%\...`）
  2. 桌面 `.lnk`（公共桌面 + 用户桌面）
  3. 注册表 `Uninstall` 与 `App Paths`（含 `WOW6432Node`，完整覆盖 AutoCAD / SolidWorks / Photoshop / Office 等 Win32 专业软件）
  4. 用户手动添加的自定义 `.exe` 路径（`customSharedApps`）
  5. 可选且失败不阻塞的 `shell:AppsFolder` / MSIX 枚举
- 你可以在服务端「应用共享」中按需勾选要共享的应用，并支持精细化指定每个应用仅允许哪些 `deviceId` 访问。

### 4.2 客户端：跨设备统一应用中心（App Center）
- 汇总全部已连接主机的已共享应用，支持按 **关键词搜索**、**应用分类**（设计/办公/开发/浏览器/影音通讯/工具/其他）、**所属主机** 与 **收藏/最近使用** 过滤。
- 点击任意远程应用卡片即可在服务端按需启动并自动弹出远程独立窗口。

---

## 5. 无缝本地启动器（像本地应用一样打开远程软件）

### 5.1 macOS：Spotlight / Launchpad 原生 `.app` 启动器
- 在客户端应用中心右键某个远程应用，选择 **「安装本地启动器」**，客户端将在 **`~/Applications/EasyApp/<应用名> (<主机名>).app`** 生成独立、带角标图标并经 ad-hoc 签名的代理应用。
- 此后可直接通过 **Spotlight (`⌘Space`)**、**Launchpad** 或 **Dock** 像本地软件一样启动该远程应用；客户端会在菜单栏静默完成连接、按需拉起远程进程并直接弹出目标窗口（不打扰主窗口列表）。
- 遗忘服务器或移除启动器时会自动清理对应 `.app` 并注销 LaunchServices 缓存。

### 5.2 Windows：开始菜单 / 桌面 `.lnk` 快捷方式
- 在 Windows 客户端中为远程应用创建桌面或开始菜单快捷方式（位于 `%APPDATA%\Microsoft\Windows\Start Menu\Programs\EasyApp\`），快捷方式目标指向：
  ```text
  "<path>\deskmelt.exe" --launch-app <UUID>
  ```
- 快捷方式仅包含不透明 UUID（绝不泄露配对码或临时窗口 ID），并写入独立 `System.AppUserModel.ID` 与缓存 `.ico` 图标，支持固定到 Windows 任务栏并按远程应用分组。

---

## 6. 诚实三模式输入隔离与本机共存保护

在服务端「信任设备」权限中，可为每台客户端独立指定输入模式（**零静默降级**）：

| 模式 | 配置值 | 行为说明 | 适用软件 |
|---|---|---|---|
| **只读观看** | `read_only` | 服务端严格拒绝所有键鼠/语义操作/解锁/菜单点击，仅允许观看实时窗口画面与收听音频。 | 任何需要零干扰监看/演示的场景 |
| **后台非侵入（Beta）** | `background` | 优先走无焦点抢占的 AX/UIA 语义动作（Layer 1A）；对经典原生记事本/计算器支持实验性定向后台投递（Layer 1B）。对不支持的事件（拖拽、组合快捷键、IME 切换、CAD/Office/Electron）**明确拒绝并提示原因，绝不悄悄退化成抢光标**。 | 原生简单窗体、语义表单、Notepad/TextEdit/Calculator |
| **兼容全局控制** | `compatible` | 使用系统级全局键鼠注入（macOS `.cghidEventTap` / Windows `SendInput`），兼容全部桌面软件。默认开启 **`yieldToLocalInput = true`**（1500 ms 本机活动保护窗）：当被控机前的本机用户移动鼠标或按键时，远程注入会自动礼让暂停，避免互抢光标。 | AutoCAD、SolidWorks、Photoshop、Office、Chrome/VS Code、Xcode、Final Cut Pro 等 |

---

## 7. 剪贴板隔离、文件传输与性能统计

- **多主机剪贴板隔离**：客户端维护 `ClipboardIsolationState` / `ClipboardIsolationGuard`——从主机 A 同步到本地的剪贴板内容**绝不会**被自动转发给主机 B 或主机 C，仅本机用户主动复制的新内容才会同步给已授权剪贴板的主机。
- **独立双总闸**：服务端提供独立的 **全局剪贴板开关**（`clipboardSharingEnabled`）与 **全局文件传输开关**（`allowsFileTransfer`），与单设备 RBAC 权限取交集（AND）生效。
- **文件冲突策略与断点续传元数据**：支持 `rename`（默认，自动编号并保护中文文件名及 `.tar.gz` 复合后缀）、`overwrite`、`skip` 三种冲突策略；接收端原子写入 `<文件名>.easyapp.part` 临时文件并维护续传检查点。
- **实时性能浮层**：展示基于实测采样计算的滚动 FPS、码率（Kbps）、丢包率、EWMA 编解码耗时与网络 RTT；无法非特权可靠读取的硬件指标（如单进程 GPU 占用率）诚实显示 `N/A`，绝不伪造数值。
