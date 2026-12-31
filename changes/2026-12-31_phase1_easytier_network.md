# 2026-12-31 Phase 1：网络层解耦与 EasyTier 优先适配

## 1. 修改目标与问题背景
DeskMelt v0.9.3 的服务端地址访问控制（`RemoteAddressPolicy` / `dm_core::address`）、客户端发现（`PeerDiscovery`）、服务端 `hello` 身份校验（`TailnetAuthorizer` / `win/tailscale.rs`）与配对二维码均强绑定 Tailscale。Phase 1 的目标是在不破坏既有 Tailscale 兼容性和 `ProtocolVersion = 29` 线协议的前提下，实现 **EasyTier 优先、多网络提供者共存（EasyTier / Tailscale / LAN / Custom CIDR / 手动 IP）** 的跨平台（macOS Swift + Windows Rust）网络抽象与发现能力。

## 2. 已确认的问题根因与设计约束
1. **无固定子网的 EasyTier**：EasyTier v2.x 允许任意私网 CIDR（默认 DHCP 回退 `10.126.126.0/24`），且 `easytier-gui` v2.5.0 常将 RPC 端口运行在 `127.0.0.1:15999`（CLI 默认 `15888`），因此无法写死单一网段或单一 RPC 端口。
2. **多版本 JSON 差异**：`easytier-cli -o json peer` 在 v2.3–v2.6（`ipv4` 含 CIDR）与 v2.7+（`cidr` + 裸 `ipv4`、多实例数组包装）存在字段差异，且包含 `cost == "Local"`、`PublicServer_*` 与空 IP 条目，必须在双端统一过滤并由共享夹具锁定一致行为。
3. **明文传输安全边界**：当前线协议仍为明文 TCP（端到端加密在 Phase 2 引入），因此 `EasyTier` 模式默认仅放行回环 + EasyTier 动态探测子网（或回退 RFC1918 私网），`LAN` 模式作为显式选项，且保留 `allowsOtherTailscaleUsers` 与 `RemoteAddressPolicy` 原有语义。

## 3. 修改文件与核心符号

### A. 共享契约与逻辑一致性夹具（Swift + Rust 双端锁定）
- `Packages/DeskMeltKit/Tests/Fixtures/parity.json`：新增 `P-network-policy` 与 `P-easytier-status`（总计 75 条）。
- `Packages/DeskMeltKit/Tests/Fixtures/transport/network-policy.json`：15 组 CIDR 解析用例 + 67 组策略判定用例。
- `Packages/DeskMeltKit/Tests/Fixtures/transport/easytier-status.json`：3 组 peer 解析套件 + 3 组 node 解析套件（覆盖 v2.3–v2.6、v2.7+ 与多实例包装）。

### B. macOS / Swift（`Packages/DeskMeltKit` + `Apps/Shared` + `Apps/DeskMeltServer` + `Apps/DeskMeltClient`）
- **新增**：
  - `Packages/DeskMeltKit/Sources/DMTransport/NetworkPolicy.swift`（`// parity: P-network-policy`：`NetworkAccessMode`、`CIDRPrefix`、`NetworkPolicy.isAllowed`）
  - `Packages/DeskMeltKit/Sources/DMTransport/EasyTierStatus.swift`（`// parity: P-easytier-status`：`EasyTierPeer`、`EasyTierNodeInfo`、`EasyTierPeerList`、`EasyTierStatus.parsePeers`、`parseNode`）
  - `Packages/DeskMeltKit/Tests/DMTransportTests/{NetworkPolicyFixtureTests.swift,EasyTierStatusFixtureTests.swift}`
  - `Apps/Shared/EasyTierCLI.swift`（`EasyTierCLI`：二进制路径发现、探测 `127.0.0.1:15888`/`15999`、5s 超时与 4 MiB 输出上限、`LocalNetworkAddress` 私有网卡回退）
  - `Apps/DeskMeltServer/PeerAuthorizer.swift`（复合授权器：整合 `NetworkPolicy` + `EasyTierCLI` + `TailnetAuthorizer`；地址解析顺序 `bind -> EasyTier -> Tailscale -> 本地私网 NIC`）
- **修改**：
  - `Packages/DeskMeltKit/Sources/DMClient/{SavedServerStore.swift,ClientPlatform.swift,HostConnection.swift,ConnectionManager.swift}`：向后兼容的可选 `notes` / `networkMode` 持久化；新增 `NetworkSource`（`.easytier`/`.tailscale`/`.lan`）与 `DiscoveredPeer` 延迟/连接类型；基于 ping/pong 的实时 `latencyMs` 追踪。
  - `Packages/DeskMeltKit/Sources/DMClientUI/{AddServerView.swift,MainView.swift,ClientSettingsView.swift,ServerDetailView.swift}` 与 `DMTheme/AboutSystemInfoView.swift`：支持手动添加 EasyTier/LAN/Tailscale 主机与备注、多源节点展示、实时 RTT 与 EasyTier 状态探测行。
  - `Apps/DeskMeltServer/{ServerInstanceConfig.swift,ServerSettings.swift,ServerListener.swift,ClientSession.swift,DeskMeltServerApp.swift,PairingQRView.swift,ServerSettingsView.swift}`：新增 `networkAccessMode`（默认 `.easytier`）、`allowedCidrs`、`bindAddress`（`--bind`）、`listenPort`（默认 `47800`）、`easyTierRpcPortal`、`easyTierCliPath`、`allowTailscaleAlongside`；接收端执行 `NetworkPolicy` 与 `PeerAuthorizer`；二维码主机优先级与网络设置 UI。
  - `Apps/DeskMeltClient/{PeerDiscovery.swift,DeskMeltClientApp.swift}`：并发 EasyTier + Tailscale 节点发现（缺任意工具均静默跳过不报错）、TCP RTT 探测与按 IP/Host 去重。

### C. Windows / Rust（`Apps/DeskMeltRust`）
- **新增**：
  - `Apps/DeskMeltRust/crates/dm-core/src/network_policy.rs`（`// parity: P-network-policy`：`NetworkAccessMode`、`Cidr`、`NetworkPolicy::is_allowed`）
  - `Apps/DeskMeltRust/crates/dm-core/src/easytier.rs`（`// parity: P-easytier-status`：`EasyTierConnectionKind`、`EasyTierPeer`、`EasyTierStatus`、`EasyTierNodeInfo`、`parse_peers_json`、`parse_node_json`）
  - `Apps/DeskMeltRust/crates/dm-core/tests/{network_policy.rs,easytier_status.rs}`（读取共享夹具验证）
  - `Apps/DeskMeltRust/crates/dm-win/src/easytier.rs`（Windows `easytier-cli.exe` 多路径探测、双 RPC 端口探测、无安装/未运行降级与私有网卡回退）
  - `Apps/DeskMeltRust/crates/deskmelt-server-win/src/win/network_auth.rs`（`NetworkAuthorizer`：封装 `NetworkPolicy` + 缓存 EasyTier 子网 + `win::tailscale::Authorizer` 及二维码地址解析）
- **修改**：
  - `Apps/DeskMeltRust/crates/dm-core/src/lib.rs`、`crates/dm-win/src/lib.rs`：导出新模块（保留 `address::is_allowed` 向后兼容）。
  - `Apps/DeskMeltRust/crates/deskmelt-server-win/src/{config.rs,settings_form.rs,server/{mod.rs,listener.rs,session.rs},win/{mod.rs,pairing_qr.rs,settings_window.rs}}` 与 `resources/locales/{en,ja}.json`：网络访问模式、CIDR 白名单、`--bind` 监听地址、`NetworkAuthorizer`、`PairingQR` 优先级与设置面板 UI。
  - `Apps/DeskMeltRust/crates/dm-client-core/src/{saved_servers.rs,peer_discovery.rs,main_view.rs}` 与 `resources/locales/ja.json`：可选 `notes`/`network_mode` 序列化、多源发现与 `probe_peer_rtt` 合并。
  - `Apps/DeskMeltRust/crates/deskmelt-client-win/src/{peer_discovery.rs,add_server.rs,app.rs,main_window.rs}`：Windows 客户端多源并发发现、手动添加表单（主机/端口/名称/备注/网络模式）与来源/RTT 展示。

## 4. 修改前后行为差异
- **修改前**：服务端仅接受回环与 Tailscale CGNAT/ULA 地址并在 `hello` 强校验 `tailscale whois`；客户端仅依赖 `tailscale status --json` 发现节点。
- **修改后**：默认以 `EasyTier` 模式启动，无需安装 Tailscale 即可在 EasyTier 虚拟网、LAN 或自定义 CIDR 中完成发现、配对二维码生成与连接；同时通过 `allowTailscaleAlongside` 或切换回 `Tailscale` 模式完整保留既有 Tailscale 行为与旧配置反序列化兼容。

## 5. 实际执行的测试命令及结果
1. `python3 scripts/check-logic-parity.py`：**PASS**（`75 entries, 0 errors, 0 warnings`）
2. `python3 scripts/check-android-strings.py`：**PASS**（`401 shared and the same, 0 different, 0 missing ja`；Windows 客户端 0 差异）
3. `CARGO_TARGET_DIR=/tmp/deskmelt-cargo-target cargo +1.95-aarch64-apple-darwin test --manifest-path Apps/DeskMeltRust/Cargo.toml --locked --offline`：**PASS**（**1,361 passed, 0 failed, 0 ignored**，含新增 `dm-core` `network_policy` 与 `easytier_status` 共享夹具测试）
4. `CARGO_TARGET_DIR=/tmp/deskmelt-cargo-target cargo +1.95-aarch64-apple-darwin check --manifest-path Apps/DeskMeltRust/Cargo.toml --workspace --target x86_64-pc-windows-msvc --locked --offline`：**PASS**（0 errors, 0 warnings，覆盖全部 9 个 crate 及 `cfg(windows)` 源码）
5. `CLANG_MODULE_CACHE_PATH=/tmp/clang-module-cache SWIFT_MODULECACHE_PATH=/tmp/clang-module-cache TMPDIR=/tmp swift build --package-path Packages/DeskMeltKit --disable-sandbox --scratch-path /tmp/deskmelt-swift-build --cache-path /tmp/swiftpm-cache --target DMClient` & `--target DMTheme`：**PASS**
6. `swiftc -parse -swift-version 6`（全部 15 个新增/修改的 Swift App 与 `DMClientUI` 文件）：**PASS**

## 6. 未验证事项与已知风险
- **macOS 完整 App 构建与 Swift Testing**：本机无 `/Applications/Xcode.app`（仅 CommandLineTools），`swift test`（缺少 `_Testing_Foundation.swiftmodule`）、`DMClientUI` SwiftUI `@Entry` 宏以及 `xcodebuild` App 打包待完整 Xcode 或 GitHub Actions macOS Runner 验证。
- **Windows 真机运行验证**：`cfg(windows)` 运行时测试与 Win32 UI 交互需在 Windows 11 真机上实测。
- **明文 TCP 过渡期风险**：Phase 1 未引入应用层加密，在 LAN / 非加密自定义网段中使用时仍为明文传输，需在 Phase 2 引入跨平台端到端加密与设备身份认证后消除。

## 7. 下一阶段依赖与后续工作
- 进入 **Phase 2（设备身份、端到端加密与 RBAC）**：注意当前 `Apps/DeskMeltRust/Cargo.lock` 仅含 `getrandom`（尚无 TLS/Noise/AEAD/签名 crate），需规划 Swift（Apple CryptoKit / Network.framework）与 Rust 共享的可互操作密码学原语与依赖策略。

## 8. Git 状态
- 分支：`feat/easyapp`
- 提交与推送状态：随本归档一并提交至本地 `feat/easyapp` 分支（暂不推送远程）。
