# EasyTier 跨平台组网配置指南（4 设备实战，简体中文）

> 本文档面向 **3 台 Windows 10 Enterprise LTSC 2021（Build 19044）+ 1 台 macOS（Mac mini）** 的典型 4 设备 EasyTier 虚拟专网场景，基于 EasyTier `v2.3–v2.7+` 源码实证与 EasyApp Phase 1/2 实现编写。

---

## 1. 推荐 4 设备拓扑与 IP 规划

EasyTier 没有类似 Tailscale `100.64.0.0/10` 的固定保留网段（DHCP 引导回退网段为 `10.126.126.0/24`，IPv6 为 `fd6b:8c2d:91e4::/64`，也常使用 `10.144.144.0/24`）。为便于 4 设备长期稳定互连，建议统一使用同一虚拟子网（下文以 `10.144.144.0/24` 为例，你也可改为 `10.126.126.0/24` 或其他 RFC1918 私网段）：

| 设备角色 | 操作系统 | 建议虚拟 IP | 主机名建议 | EasyApp 角色 |
|---|---|---|---|---|
| **Windows Host A** | Win10 Enterprise LTSC 2021 x64 | `10.144.144.1/24` | `win-workstation-a` | Server + Client |
| **Windows Host B** | Win10 Enterprise LTSC 2021 x64 | `10.144.144.2/24` | `win-cad-gpu-b` | Server（发布 CAD/SolidWorks/Photoshop） |
| **Windows Host C** | Win10 Enterprise LTSC 2021 x64 | `10.144.144.3/24` | `win-laptop-c` | Client（便携终端） |
| **Mac mini** | macOS 15+ (Apple Silicon) | `10.144.144.4/24` | `mac-mini` | Server + Client |

> **安全提醒**：EasyTier 虚拟网内的 `network-name` 和 `network-secret` 决定虚拟网隔离边界，请务必设置高强度随机 `network-secret`，并保留 EasyTier 默认隧道加密（**切勿**开启 `--disable-encryption`）。即使在 EasyTier 隧道之上，EasyApp 默认仍强制开启 `EAPP\x01` 端到端双向认证加密，提供双重纵深防御。

---

## 2. 安装与启动 EasyTier（两种推荐模式）

### 方式 A：`easytier-core` + `easytier-cli`（推荐，支持完整自动节点发现）

从 [EasyTier Releases](https://github.com/EasyTier/EasyTier/releases) 下载对应架构压缩包（需 **v2.3.0 及以上**，因 `-o json` 输出参数自 v2.3.0 引入）：
- macOS Apple Silicon：`easytier-macos-aarch64-v*.zip`（建议将 `easytier-cli` 放入 `/usr/local/bin/` 或 `/opt/homebrew/bin/`）
- Windows x64：`easytier-windows-x86_64-v*.zip`（含 `easytier-core.exe`、`easytier-cli.exe`、`wintun.dll`，建议放入 `C:\Program Files\EasyTier\` 并加入系统 `PATH`）

以静态 IP 启动示例（或将 `-i 10.144.144.x/24` 换为 `-d` 启用 DHCP 自动分配）：

```bash
# macOS (Mac mini, 需 sudo 创建 utun)
sudo easytier-core \
  --hostname mac-mini \
  --network-name my-easyapp-net \
  --network-secret "<高强度随机密钥>" \
  -i 10.144.144.4/24 \
  -p tcp://public.easytier.top:11010 \
  --rpc-portal 127.0.0.1:15888
```

```powershell
# Windows 10 Enterprise LTSC 2021 (以管理员运行，自动创建 Wintun 网卡 et_1)
easytier-core.exe `
  --hostname win-workstation-a `
  --network-name my-easyapp-net `
  --network-secret "<高强度随机密钥>" `
  -i 10.144.144.1/24 `
  -p tcp://public.easytier.top:11010 `
  --rpc-portal 127.0.0.1:15888
```

### 方式 B：`easytier-gui` 桌面客户端（关键注意事项！）

EasyApp Phase 0 实证发现 `easytier-gui`（macOS `/Applications/easytier-gui.app` 及 Windows NSIS 安装包）有两个极易踩坑的特性：
1. **GUI 安装包不捆绑 `easytier-cli`**：若希望 EasyApp 客户端自动列出 EasyTier 节点和链路延迟（P2P / Relay + RTT），需额外下载 `easytier-cli` 放到系统 `PATH` 或在 EasyApp 设置中指定 `easytierCliPath`。
2. **RPC 端口差异（`15999` vs `15888`）**：
   - `easytier-gui` **Normal Mode（默认）** 使用进程内 Ring 通道，**不会监听任何 TCP RPC 端口**；需在 GUI 设置中开启 **「Enable RPC TCP Listen」**（默认端口 **`15999`**）或切换为 **Service Mode**（默认监听 **`127.0.0.1:15999`**）。
   - EasyApp 的 `EasyTierCLI`（macOS `Apps/Shared/EasyTierCLI.swift` 与 Windows `dm-win/src/easytier.rs`）会自动按顺序探测：
     1. 用户配置的自定义 `easytierRpcPortal`
     2. `127.0.0.1:15888`（`easytier-core` 默认端口）
     3. `127.0.0.1:15999`（`easytier-gui` Service Mode / TCP RPC 默认端口）
3. **不安装 `easytier-cli` 也能 100% 正常使用 EasyApp**：
   - 服务端：`networkAccessMode` 保持 `easytier` 并把虚拟网段（例如 `10.144.144.0/24`）加入 `allowedCidrs`（也可通过 `bindAddress` 绑定本机虚拟 IP）。
   - 客户端：在「添加服务器」中直接手动输入对方 EasyTier 虚拟 IP（如 `10.144.144.2`）、端口 `47800` 与配对码即可连接，完全不依赖 CLI。

---

## 3. 验证 EasyTier 连通性与 CLI 输出

在安装了 `easytier-cli` 的机器上运行以下命令核查组网状态：

```bash
# 若使用 easytier-core 默认端口 15888：
easytier-cli -p 127.0.0.1:15888 -o json node
easytier-cli -p 127.0.0.1:15888 -o json peer

# 若使用 easytier-gui Service Mode 默认端口 15999：
easytier-cli -p 127.0.0.1:15999 -o json node
easytier-cli -p 127.0.0.1:15999 -o json peer
```

确认以下关键点：
1. `node` 输出中 `ipv4_addr` 非空（如 `"10.144.144.4/24"`），证明虚拟 TUN 网卡已就绪（非 `--no-tun`）。
2. `peer` 输出中能看到其他 3 台设备的 `ipv4` / `cidr` 与 `hostname`：
   - `cost: "p2p"` 表示已直连打洞（推荐，延迟最低，画面最流畅）。
   - `cost: "relay(1)"` 表示经中继转发（EasyApp 完全支持连接，并在节点列表显示中继跳数与 RTT，但高分辨率 60fps 建议在服务端/客户端调低优先级或使用 `lowQuality`）。
   - EasyApp 解析器（`P-easytier-status`）会自动过滤 `cost == "Local"`、空 IP 项与 `PublicServer_*` 公共中继节点，并同时兼容 v2.3–v2.6、v2.7+ 与多实例包装 JSON。
3. 使用 `ping 10.144.144.1` 确认 ICMP 互通，并测试 TCP `47800` 端口未被 Windows Defender 防火墙拦截。

---

## 4. EasyApp 服务端网络配置参考

### Windows 服务端配置（`%APPDATA%\DeskMelt\default\settings.json`）
```json
{
  "port": 47800,
  "listenPort": 47800,
  "networkAccessMode": "easytier",
  "allowedCidrs": ["10.144.144.0/24"],
  "allowTailscaleAlongside": false,
  "bindAddress": "10.144.144.1",
  "easytierRpcPortal": "127.0.0.1:15999",
  "easytierCliPath": "C:\\Program Files\\EasyTier\\easytier-cli.exe",
  "requireEncryption": true,
  "allowLegacyPlaintextOnTailscale": false
}
```
> 命令行覆盖示例：`deskmelt-server.exe --bind 10.144.144.1 --port 47800`

### macOS 服务端对应设置项（`ServerSettings` / 设置 › 网络）
- **网络访问模式 (`networkAccessMode`)**：`easytier`（支持 `easytier` / `tailscale` / `lan` / `custom`）
- **允许的 CIDR (`allowedCidrs`)**：`["10.144.144.0/24"]`
- **绑定地址 (`bindAddress`)**：可选指定本机 EasyTier IP（如 `10.144.144.4`），留空则双栈监听并由 `NetworkPolicy` 在 accept 层过滤
- **EasyTier RPC Portal (`easyTierRpcPortal`)**：留空自动探测 `15888` / `15999`，或显式填 `127.0.0.1:15999`
- **EasyTier CLI 路径 (`easyTierCliPath`)**：留空自动检索 `PATH`、`/opt/homebrew/bin`、`/usr/local/bin`、`/opt/easytier`
- **强制端到端加密 (`requireEncryption`)**：保持 `true`

---

## 5. 常见组网排错清单

| 现象 | 常见原因 | 解决方案 |
|---|---|---|
| 客户端发现列表显示 EasyTier “未运行” 或为空 | 运行的是 `easytier-gui` Normal Mode（无 TCP RPC）或未安装 `easytier-cli` | 在 `easytier-gui` 开启 RPC TCP Listen（15999）并安装 `easytier-cli`；或直接在 EasyApp 手动输入目标 IP 连接 |
| 连接立即被服务端断开（未弹配对码错误） | 目标 IP 不在服务端 `NetworkPolicy` 允许的 CIDR 范围内 | 将 EasyTier 实际子网（如 `10.144.144.0/24` 或 `10.126.126.0/24`）加入服务端 `allowedCidrs` |
| 客户端提示 `Server identity key changed` | 服务端重装/重新生成了 Ed25519 密钥，或发生中间人攻击 | 核对服务端「安全」页显示的 16 位设备指纹；确认无误后在客户端遗忘旧服务器并重新配对 |
| 画面延迟高或码率波动大 | EasyTier 处于 `relay(n)` 转发模式而非 `p2p` | 检查路由器 NAT 类型、开启 UDP 端口映射/STUN，或在客户端流优先级选择「低画质 (1x)」 |
| Windows 防火墙拦截 47800 | Wintun 虚拟网卡默认被 Windows 识别为「公用网络」 | 为 `deskmelt-server.exe` 添加 TCP 47800 入站规则，仅限定远程 IP 为 EasyTier 子网 `10.144.144.0/24` |
