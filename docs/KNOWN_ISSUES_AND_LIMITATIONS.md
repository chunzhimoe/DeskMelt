# EasyApp 已知问题、操作系统边界与局限说明（Known Issues & Limitations）

> 本文档诚实记录 EasyApp（基于 DeskMelt v0.9.3）在当前架构、目标操作系统（macOS 26 / Windows 10 Enterprise LTSC 2021 Build 19044）与构建环境下的**真实技术边界、已知限制与推荐缓解方案**。所有条目均以源码核实或实机探针测量为依据，不做隐瞒或过度承诺。

---

## 1. 单会话操作系统下的独立输入物理限制（`[OS机制限制]`）

### 现象与根因
- 无论是 **macOS Aqua 单图形会话** 还是 **Windows `WinSta0\Default` 单登录会话**，操作系统均只维护**唯一物理光标**、**唯一前台焦点窗口**、**唯一全局异步键态表（`GetAsyncKeyState` / `NSEvent.modifierFlags`）**与**唯一前台输入法上下文**。
- Windows 虚拟桌面（`IVirtualDesktopManager`）与 `CreateDesktopW` 均**不能**在同一会话中提供第二路独立硬件光标或并发交互输入。
- 因此，**AutoCAD、SolidWorks、Adobe Photoshop、Microsoft Office（Word/Excel/PowerPoint）、Chrome/Edge/Firefox/Safari、VS Code / Electron、Xcode、Final Cut Pro** 以及任何依赖 OpenGL/DirectX/Metal 视口、Raw Input（`WM_INPUT`）、DirectInput 或全局修饰键轮询的专业应用，**无法在单会话内实现“后台无焦点、不抢光标的完整键鼠操控”**。

### EasyApp 的诚实处理与缓解
1. **严格零静默降级**：在 **模式一（独立操作模式 / `background`）** 下，`P-input-isolation` 策略层明确将上述应用归类为 `compatibleOnly`；遇到不受支持的原始键鼠事件、组合快捷键、拖拽或 IME 切换时，服务端明确拒绝并向用户提示原因，**绝不静默回退到全局抢焦点注入**。
2. **后台仅看画面用模式三**：视频采集（ScreenCaptureKit / WGC）天然支持后台无遮挡采集，监看 CAD 出图、渲染、编译或图表请使用 **模式三（只读模式 / `readOnly`）**，对宿主机零干扰。
3. **专业软件操控用模式二 + 本机共存守护**：使用 **模式二（兼容操作模式 / `compatible`）**，默认开启 `yieldToLocalInput` / `yield_to_local_input = true`（`LocalActivityGuard` 1500 ms 礼让窗口），宿主机用户一旦移动本机物理鼠标或敲击键盘，远程注入立即自动让步。
4. **真正的双人同机并发替代方案**：如需对 CAD / Office 实现完全独立的双用户并发交互，必须依赖操作系统级会话隔离（如 Windows Server Multi-Session RDS、Hyper-V / Windows Sandbox 独立轻量虚拟机，或 macOS `Virtualization.framework` 虚拟机），超出单会话远程应用软件边界。
5. **macOS 26.2 后台 AX 返回码细节**：本机 `tools/input-probe-macos/probe.swift` 实测发现，macOS 26.2 下对非活跃后台窗口执行 `AXUIElementPerformAction(kAXPressAction)` 时按钮动作可成功触发且不抢焦点，但在受限沙箱环境下 API 可能返回 `AXError = -25200`（`kAXErrorFailure`）。详见 [docs/APP_COMPATIBILITY_MATRIX.md](./APP_COMPATIBILITY_MATRIX.md)。

---

## 2. Windows 10 Enterprise LTSC 2021（21H2，Build 19044）平台特性与限制

针对用户 3 台 Windows 10 Enterprise LTSC 2021 宿主机的专门审计与适配中，存在以下 OS 版本固有差异：

| 差异点 | 底层原因 | EasyApp 当前行为与缓解 |
|---|---|---|
| **WGC 采集窗口出现黄色采集边框** | `GraphicsCaptureSession::SetIsBorderRequired(false)` 仅在 Windows 11 / Build 20348+ 提供；Build 19044 不支持隐藏黄色边框。 | EasyApp 通过运行期接口查询安全跳过该调用，不会崩溃；**黄色边框属 Win10 LTSC 2021 系统强制隐私指示，无法在用户态安全消除**。 |
| **系统默认未预装 Microsoft Store HEVC 扩展** | Windows 10 Enterprise LTSC 2021 精简了 Microsoft Store 与 HEVC Video Extensions，MFT 硬件 HEVC 编码/解码器可能缺失。 | `win/encoder.rs` 与 `win/capabilities.rs` 自动检测可用编码器，缺失 HEVC 时无缝回退至 **硬件 H.264（NVENC / QSV / AMF）或软件 H.264**，并在启动日志/能力评估中给出明确提示。 |
| **音频采集回退为系统级默认输出回环** | 单进程音频回环（`VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK`）要求 Windows 11 / Build 20348+，在 Build 19044 上不可用。 | Phase 7 在 `deskmelt-server-win/src/win/loopback.rs` 实现了自动降级：优先尝试 Process Loopback，在 Build 19044 或激活失败时自动回退至经典 **WASAPI 默认渲染设备回环（`eRender`/`eConsole` + `AUDCLNT_STREAMFLAGS_LOOPBACK`）**。**已知限制**：回退模式下采集的是宿主机默认声卡的全部混音输出，而非单个隔离进程的音频。 |
| **无 Microsoft Store / UWP 应用清单差异** | LTSC 2021 默认无 Store，`shell:AppsFolder` 条目较少。 | Phase 3 实现了 5 层应用扫描策略（开始菜单 `.lnk` → 桌面 `.lnk` → 注册表 `Uninstall`/`App Paths` → 自定义 `.exe` → 非阻塞 `AppsFolder`），确保所有传统 Win32 专业软件可被发现并发布。 |

---

## 3. `easytier-gui` Normal 模式与 `easytier-cli` 探测限制

### 现象与根因（Phase 0 实机实证）
1. **`easytier-gui` Normal Mode 不开放 TCP RPC**：`easytier-gui` v2.5.0 在默认 Normal Mode 下使用进程内 Ring 通道通信，**不会监听 `127.0.0.1:15999` TCP 端口**（仅 Service Mode 或显式开启 RPC TCP 监听时监听 `15999`；而命令行 `easytier-core` 默认监听 `127.0.0.1:15888`）。
2. **`easytier-gui.app` 未内置 `easytier-cli`**：在本机 `/Applications/easytier-gui.app` 中未捆绑 `easytier-cli` 二进制文件，导致仅安装 GUI 时 EasyApp 无法自动调用 `easytier-cli -o json peer` 获取对端节点列表。

### 缓解与推荐用法
- EasyApp **不强依赖** `easytier-cli` 或自动发现：即使未安装 `easytier-cli` 或 `easytier-gui` 运行于 Normal Mode，程序也会静默降级而不报错。
- **推荐做法**：
  - 方案 A（零配置立即可用）：在客户端使用 **“手动添加主机”** 输入目标 EasyTier 虚拟 IP（如 `10.126.126.x:47800`）或扫描服务端配对二维码，同时在服务端网络设置中确认网段已放行（默认 EasyTier 模式或自定义 CIDR 白名单）。
  - 方案 B（启用自动节点发现）：单独安装同版本 `easytier-cli` 到 `PATH`（或在设置中指定 `easyTierCliPath`），并将 `easytier-gui` 切换至 Service Mode / 开启 `127.0.0.1:15999`（或 `15888`）RPC 监听。

---

## 4. 本地开发机构建工具链限制（macOS CLT-only 环境）

- 当前开发机（Apple Silicon Mac mini, macOS 26.2）仅安装了 `/Library/Developer/CommandLineTools`，**未安装完整 `/Applications/Xcode.app`**，亦未安装 `mingw-w64` 与 `makensis`：
  - 本机可直接完成：全部 Rust 9 个 crate 的单元测试（1,399 项）、Windows `x86_64-pc-windows-msvc` 全工作区与 `--tests` 交叉类型检查、SwiftPM 核心库（`DMProtocol`/`DMTransport`/`DMClient`/`DMTheme` 等）编译、`plutil -lint` 与 `check-logic-parity.py`。
  - 本机**无法直接产出**最终安装包：macOS `DeskMeltServer.app` / `DeskMeltClient.app` / `.dmg`（需完整 Xcode）与 Windows Release `.exe` / NSIS 简体中文安装程序（需 Windows MSVC 或 Linux MinGW-w64 + NSIS）。
- **解决方案**：Phase 8 已提供完整的跨平台构建脚本与 CI 工作流，可在以下环境一键产出真实安装包：
  - GitHub Actions：`.github/workflows/easyapp-ci-release.yml`（`macos-15` 构建 Universal `.dmg` + `windows-latest` 构建 x64 `.zip` 与 NSIS `.exe`）。
  - 含完整 Xcode 的 Mac：`scripts/build-easyapp-macos.sh`。
  - 任意 Windows 10/11 PC（安装 Rust + 可选 NSIS）：`scripts/build-easyapp-windows.ps1`。
  - Linux 交叉构建机（安装 `mingw-w64` + `makensis`）：`scripts/build-easyapp-windows-cross.sh`。

---

## 5. 硬件 GPU 占用率遥测（`gpuUsagePercent`）诚实返回 `N/A`

- 在 macOS 与 Windows 上，获取准确的单进程 GPU 硬件占用率通常依赖特权接口、私有 IOKit/PDH 性能计数器或驱动厂商私有 SDK（NVML / IGCL / ADLX），在不同显卡与权限下兼容性差异极大。
- 遵循“绝不伪造监控指标”的工程原则，`P-perf-stats`（`StreamPerfSnapshot`）在无法真实采样 GPU 占用率时**严格返回 `nil` / `None`（UI 显示 `N/A`）**，而对可真实测量的指标提供精确值：滚动窗口 FPS、实时码率（kbps）、基于帧序号缺口的丢包率、EWMA 编码/解码耗时（ms）、RTT（ms）以及 macOS Mach `task_info` 进程 CPU 占用率。

---

## 6. 其他已知运行边界与注意事项

1. **最小化或隐藏窗口暂停画面刷新**：无论是 macOS `ScreenCaptureKit`（窗口最小化或切到其他 Space）还是 Windows `WGC`（窗口最小化或位于其他虚拟桌面 `DWMWA_CLOAKED`），系统合成器均会停止产出新帧；打开流时 EasyApp 会自动尝试恢复最小化窗口，但不会强制切走其他工作流。
2. **受 DRM 保护的内容显示黑屏**：浏览器播放开启硬件 DRM（Widevine L1 / FairPlay / PlayReady）的受保护流媒体内容时，系统合成器出于版权保护会自动遮黑输出帧。
3. **Windows 管理员/提权窗口与 UAC 安全桌面（UIPI）**：普通权限的 `deskmelt-server-win` 受 Windows UIPI 阻断，无法向以管理员身份运行的窗口发送任何输入（无论模式一或模式二）。如需控制提权窗口或 UAC 提示，必须显式安装并启用可选的 `deskmelt-input-service` 且在宿主机与客户端双端明确同意。
4. **旧版明文客户端兼容边界**：EasyApp 默认强制启用 `EAPP\x01` 端到端加密（`requireEncryption = true`），拒绝未加密的上游 DeskMelt v0.9.3 明文客户端；仅当用户显式开启“仅在 Tailscale 内允许旧版明文兼容”选项时才接受明文回退，LAN / EasyTier / 公网默认永不降级为明文。
5. **macOS TCC 权限约束**：macOS 服务端需要用户在“系统设置 → 隐私与安全性”中手动授予 **屏幕录制**（用于 ScreenCaptureKit 窗口采集）与 **辅助功能**（用于模式一 AX 语义动作与模式二输入控制）；若仅授予屏幕录制而未授予辅助功能，仍可完整使用 **模式三（只读观看）**。
