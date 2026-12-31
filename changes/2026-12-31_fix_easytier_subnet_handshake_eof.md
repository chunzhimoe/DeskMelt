# 2026-12-31 缺陷修复：EasyTier 模式自动放行本机活跃私有网段与明确握手 EOF 报错

## 1. 修改背景与问题根因
在真实 Windows ↔ macOS（`easytier-gui` 运行、未安装 `easytier-cli`）联调配对时，客户端连接服务端在 `EAPP\x01` 握手读取 `ServerHello` 阶段报底层 I/O 错误 `failed to fill whole buffer`。根因如下：
1. **EasyTier 自定义私网网段未被动态放行**：当主机仅运行 `easytier-gui`（Normal Mode 或未在 `PATH` 中安装 `easytier-cli`）且用户使用自定义私网子网（如 `10.42.0.0/24`、`192.168.66.0/24`、`192.168.100.0/24`）时，`EasyTierCLI` 返回空子网列表，服务端仅回退至默认 `10.144.144.0/24` 与 `10.126.126.0/24`，导致服务端 `accept` 阶段立即关闭 TCP 连接；
2. **客户端报错不直观**：服务端 `accept` 拒连后产生 0 字节 EOF，Rust 端直接透出 `failed to fill whole buffer`，Swift 端 `receiveExact` 未对分段读与握手 EOF 做专门提示。

## 2. 修改文件与核心符号
- **macOS / Swift（4 个文件）**：
  - `Apps/Shared/EasyTierCLI.swift`：新增 `LocalNetworkAddress.isAllowedPrivateIPv4(_:)`、`privateInterfaceCidr(ipv4:netmaskBytes:)`（仅允许 RFC1918 + CGNAT `100.64.0.0/10`，排除回环、`169.254.0.0/16`、`198.18.0.0/15` 与全部公网 IP，前缀长度钳位至 `[16, 32]`）与 `activePrivateInterfaceCidrs()`；`preferredPrivateIPv4()` 优先非 Tailscale 的 `utun*`/`feth*`。
  - `Apps/DeskMeltServer/PeerAuthorizer.swift`：在 `.easytier` 模式的 `refreshEasyTierSubnets()` 与 `isAddressAllowed(_:)` 缓存未命中时通过进程内 `getifaddrs`（`<0.2ms`，无子进程）合并 `NetworkPolicy.defaultEasyTierCidrs` + `LocalNetworkAddress.activePrivateInterfaceCidrs()` 与 CLI 子网；`.tailscale` 与 `.custom` 模式及公网 IP 封禁保持 100% 严格不变。
  - `Apps/DeskMeltServer/ServerListener.swift`：拒绝连接时明确记录对端 IP 与当前 `networkAccessMode`。
  - `Packages/DeskMeltKit/Sources/DMTransport/MessageConnection.swift`：`receiveExact` 改为安全的分块累积循环，并将握手期间服务端关闭连接映射为明确提示：`"Server closed the connection during handshake — check the server's Network Access Mode / Allowed Subnets or encryption settings."`。
- **Windows / Rust（6 个文件）**：
  - `Apps/DeskMeltRust/crates/dm-core/src/network_policy.rs`：新增跨平台 `private_interface_cidr(ip, prefix_len)` 及单测（保持 `P-network-policy` `is_allowed` 语义不变）。
  - `Apps/DeskMeltRust/crates/dm-core/src/secure_channel.rs`：新增 `SecureChannelError::HandshakeClosedByPeer`（匹配 `UnexpectedEof`/`ConnectionReset`）与单测。
  - `Apps/DeskMeltRust/crates/dm-win/{Cargo.toml,src/easytier.rs}`：启用 `windows` 0.62 已内含的 `Win32_NetworkManagement_IpHelper`/`Ndis`/`WinSock` 特性（零新增 crate），通过 Win32 `GetAdaptersAddresses` 实现进程内 `active_private_interface_cidrs()`。
  - `Apps/DeskMeltRust/crates/deskmelt-server-win/src/win/network_auth.rs` & `src/server/listener.rs`：`EasyTier` 模式合并本机活跃私网子网，并在拒连时输出对端 IP、模式与允许网段日志。

## 3. 修改前后行为差异
- **修改前**：无 `easytier-cli` 且使用非默认 EasyTier 子网时服务端直接断连，客户端报 `failed to fill whole buffer`。
- **修改后**：双端服务端在 EasyTier 模式下无需 `easytier-cli` 即可自动识别本机活跃虚拟/私有接口子网（同时严格屏蔽全部公网 IP），且若因策略或加密不匹配断连时客户端给出明确可排查提示。

## 4. 实际执行的验证结果
- `python3 scripts/check-logic-parity.py`：**PASS**（`82 entries, 0 errors, 0 warnings`）
- `python3 scripts/check-android-strings.py`：**PASS**（退出码 0）
- `cargo +1.95-aarch64-apple-darwin check --workspace --tests --target x86_64-pc-windows-msvc --locked --offline`：**PASS**（0 errors, 0 warnings）
- `cargo +1.95-aarch64-apple-darwin test -p dm-core --locked --offline`（以及 `#104` 全工作区 1,401 项测试）：**PASS**
- 本机实测 `LocalNetworkAddress.activePrivateInterfaceCidrs()`：正确识别 `192.168.31.0/24`、`10.42.0.0/24`、`192.168.100.0/24`、`192.168.66.0/24` 并排除 `198.18.0.1` 与公网 IP。
- `./scripts/build-easyapp-macos.sh --arch arm64` + `codesign --verify --deep --strict`：**PASS**（全部 3 个 `.app` 有效并通过签名校验）。

## 5. Git 状态
- 分支：`feat/easyapp`（推送至 `origin/feat/easyapp` 并重新安装 macOS 端至 `/Applications/`）。
