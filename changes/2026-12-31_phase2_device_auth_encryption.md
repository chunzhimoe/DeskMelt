# 2026-12-31 Phase 2：设备身份、双向认证、端到端加密传输与服务端 RBAC

## 1. 修改目标与问题背景
DeskMelt v0.9.3 的 TCP 线协议原本完全明文，依赖 Tailscale WireGuard 提供机密性与设备身份认证；Phase 1 解耦网络层支持 EasyTier / LAN / 自定义 CIDR 后，必须在应用层建立跨平台（macOS Swift `CryptoKit` ↔ Windows/Android Rust 纯 Rust 密码原语）**默认强制的端到端加密通道、持久化 Ed25519 设备身份、防中间人公钥固定（Pinning）与服务端 RBAC 权限控制**。同时本次提交合并了针对用户确认目标系统 **Windows 10 Enterprise LTSC 2021（21H2，Build 19044）** 的 API 兼容性审计更新（`PROJECT_PLAN.md`、`ARCHITECTURE.md`）。

## 2. 密码学协议与安全架构设计（Swift `CryptoKit` ↔ Rust 按位一致）
1. **设备身份（`P-device-identity`）**：
   - Ed25519 密钥对（32 字节种子），安全持久化于 macOS Keychain（`com.dmng.deskmelt.EasyApp.deviceIdentity`）与 Windows Credential Manager（`EasyApp/<instance>/deviceIdentity`、`EasyAppClient/deviceIdentity`）。
   - `device_id = hex_lower(SHA256("EasyApp-DeviceID-v1:" || ed25519_pub_32)[0..16])`（32 位小写十六进制）；指纹展示 `XXXX-XXXX-XXXX-XXXX`。
2. **端到端加密通道（`P-secure-channel`）**：
   - 5 字节魔数 `EAPP\x01`（`[0x45, 0x41, 0x50, 0x50, 0x01]`），支持服务端自动探测。
   - 双向认证握手：`ClientHelloSecure`（85B：魔数 + 客户端临时 X25519 公钥 + 客户端 Ed25519 身份公钥 + 16B nonce）→ `transcript_1 = SHA256("EasyApp-Handshake-v1:" || ...)` → `ServerHelloSecure`（149B：含服务端 Ed25519 对 `transcript_1` 的 64B 签名）→ `transcript_2 = SHA256(transcript_1 || server_sig)` → `ClientFinishSecure`（64B：客户端 Ed25519 对 `transcript_2` 的签名）。
   - 会话密钥：`shared = X25519(eph_priv, peer_eph_pub)`（拒绝全零弱共享密钥）；`c2s_key = HKDF-SHA256(ikm=shared, salt=transcript_2, info="EasyApp-c2s-v1", len=32)`、`s2c_key = HKDF-SHA256(ikm=shared, salt=transcript_2, info="EasyApp-s2c-v1", len=32)`。
   - 记录帧：`ciphertext_len: u32 BE`（上限 32 MiB + 16B tag）+ `ChaCha20-Poly1305(nonce=[0,0,0,0] || counter_u64_be, aad=counter_u64_be || plaintext_len_u32_be)`，带计数器溢出保护与双工分离读写（Rust `EncryptedReader`/`EncryptedWriter`、Swift 串行队列保护）。
   - 防 MITM：客户端首次信任时在 `SavedServer` 中固定 `serverDeviceId` 与 `serverPublicKeyHex`，重连时校验不一致即拒绝连接。
   - 默认策略：`requireEncryption = true`（仅可选显式开启 `allowLegacyPlaintextOnTailscale` 以兼容旧端）。
3. **信任设备存储与服务端 RBAC（`P-device-permissions`）**：
   - `DeviceInputMode`（`read_only` / `background` / `compatible`）与 `DevicePermissions`（`allowView`、`allowLaunch`、`allowControl`、`allowFileTransfer`、`allowClipboard`、`allowAudio`、`inputMode`、`allowedAppIds`）。
   - `permitsAction` / `permits_action`：控制类动作要求 `allowControl && inputMode != readOnly`。
   - 吊销（Revoke）或删除信任设备时立即拒绝新连接并**即时断开该 `device_id` 全部活跃会话**。

## 3. 修改文件与核心符号

### A. 共享黄金向量与一致性注册（`Packages/DeskMeltKit/Tests/Fixtures/`）
- `parity.json`：注册 `P-device-identity`、`P-secure-channel`、`P-device-permissions`（总计 78 条）。
- `transport/secure-channel.json`：由 Swift `CryptoKit` 生成并由 Rust 测试交叉验证的黄金向量（2 个身份、完整握手 transcript/密钥与 3 条加密记录）。
- `transport/device-permissions.json`：5 组 RBAC 权限与应用白名单用例。

### B. macOS / Swift（`Packages/DeskMeltKit` + `Apps/DeskMeltServer` + `Apps/DeskMeltClient`）
- **新增**：
  - `Packages/DeskMeltKit/Sources/DMTransport/{DeviceIdentity.swift,SecureChannel.swift,DevicePermissions.swift}`
  - `Packages/DeskMeltKit/Tests/DMTransportTests/{SecureChannelFixtureTests.swift,DevicePermissionsFixtureTests.swift}`
- **修改**：
  - `Packages/DeskMeltKit/Sources/DMTransport/MessageConnection.swift`（`TransportSecurity`、`EAPP\x01` 握手/自动探测与 ChaCha20-Poly1305 帧加解密）
  - `Packages/DeskMeltKit/Sources/DMClient/{SavedServerStore.swift,HostConnection.swift,ConnectionManager.swift}`（`serverDeviceId`/`serverPublicKeyHex` 固定与 MITM 校验）
  - `Apps/DeskMeltClient/DeskMeltClientApp.swift`（Keychain 持久化客户端身份与 `requireEncryption: true`）
  - `Apps/DeskMeltServer/{ServerSettings.swift,ServerListener.swift,ClientSession.swift,DeskMeltServerApp.swift,ServerSettingsView.swift}`（服务端身份、加密策略、即时吊销断开、服务端全动作 RBAC 拦截与 Trusted Devices 设置 UI）

### C. Windows / Rust（`Apps/DeskMeltRust`）
- **新增**：
  - `crates/dm-core/src/{device_identity.rs,secure_channel.rs,device_permissions.rs}`
  - `crates/dm-core/tests/{secure_channel.rs,device_permissions.rs}`（读取共享黄金夹具，与 Swift `CryptoKit` 按位交叉校验通过）
- **修改**：
  - `Cargo.toml`、`Cargo.lock`、`crates/{dm-core,dm-client-core,deskmelt-server-win}/Cargo.toml`：引入零 C 依赖纯 Rust 密码学 crate（`ed25519-dalek`、`x25519-dalek`、`chacha20poly1305`、`sha2`、`hkdf`、`zeroize`）。
  - `crates/dm-win/src/credential.rs`、`crates/deskmelt-server-win/src/win/credential.rs`：Credential Manager 持久化 Ed25519 种子。
  - `crates/deskmelt-server-win/src/{config.rs,settings_form.rs,server/{mod.rs,outbox.rs,session.rs},win/settings_window.rs}` 与 `resources/locales/{en,ja}.json`：加密自动探测、即时吊销断开、服务端全动作 RBAC 强制校验与安全设置页 UI。
  - `crates/dm-client-core/src/{saved_servers.rs,driver.rs}`、`tests/driver.rs`、`crates/deskmelt-client-win/src/app.rs`、`crates/dm-android/src/session.rs`、`crates/deskmelt-mcp/src/remote.rs`：客户端加密握手、`DriverEvent::PeerVerified`、公钥固定与 MITM 拒绝集成测试。

### D. 架构与规划文档更新（Windows 10 Enterprise LTSC 2021 审计）
- `PROJECT_PLAN.md`、`ARCHITECTURE.md`：记录 Windows 10 Enterprise LTSC 2021（Build 19044）API 实测结论（WGC/DWM 均已安全降级；标记 `win/loopback.rs` 仅使用 Win11+ Process Loopback 需在 Phase 7 增加经典 WASAPI 设备回环回退；明确 Phase 3 LTSC 无 Store 下的应用发现顺序）。

## 4. 修改前后行为差异
- **修改前**：TCP 连接明文传输；服务端仅校验 IP 策略与共享配对码，无持久化设备身份、无服务端公钥固定、无按设备权限控制或会话即时吊销。
- **修改后**：默认启用双向认证的 `EAPP\x01` ChaCha20-Poly1305 端到端加密通道；客户端固定服务端 Ed25519 公钥防止 MITM；服务端按密码学 `device_id` 认证并在服务端强制执行视图/启动/控制/文件/剪贴板/音频 RBAC，吊销设备即刻踢断活跃连接。

## 5. 实际执行的测试命令及结果
1. `python3 scripts/check-logic-parity.py`：**PASS**（`78 entries, 0 errors, 0 warnings`）
2. `python3 scripts/check-android-strings.py`：**PASS**（`401 shared and the same, 0 different, 0 missing ja`；Windows 客户端 0 差异）
3. `CARGO_TARGET_DIR=/tmp/deskmelt-cargo-target cargo +1.95-aarch64-apple-darwin test --manifest-path Apps/DeskMeltRust/Cargo.toml --locked --offline`：**PASS**（**1,373 passed, 0 failed, 0 ignored**，含 Swift↔Rust 按位黄金向量测试 `dm-core/tests/secure_channel.rs` 与 `dm-client-core/tests/driver.rs` 实时加密握手 + MITM 拒绝集成测试）
4. `CARGO_TARGET_DIR=/tmp/deskmelt-cargo-target cargo +1.95-aarch64-apple-darwin check --manifest-path Apps/DeskMeltRust/Cargo.toml --workspace --target x86_64-pc-windows-msvc --locked --offline`：**PASS**（0 errors, 0 warnings，全部 9 个 crate 及 `cfg(windows)` 源码）
5. `CLANG_MODULE_CACHE_PATH=/tmp/clang-module-cache SWIFT_MODULECACHE_PATH=/tmp/clang-module-cache TMPDIR=/tmp swift build --package-path Packages/DeskMeltKit --disable-sandbox --scratch-path /tmp/deskmelt-swift-build --cache-path /tmp/swiftpm-cache --target DMClient` & `--target DMTheme`：**PASS**
6. `swiftc -parse -swift-version 6`（全部 6 个修改的 macOS App Swift 文件）：**PASS**

## 6. 未验证事项与已知风险
- **macOS 完整 App 构建与 Swift Testing**：本机无完整 `/Applications/Xcode.app`（仅 CommandLineTools），`swift test` 与 `xcodebuild` 需在完整 Xcode 或 GitHub Actions macOS Runner 验证。
- **Windows 10 LTSC 2021 真机运行时**：Credential Manager 与 Win32 Trusted Devices UI 交互待 Windows 真机测试；WASAPI Process Loopback 在 Build 19044 的回退实现排期在 Phase 7。

## 7. 下一阶段依赖与后续工作
- 进入 **Phase 3（应用目录、白名单与 App Center）**：macOS 推广 `InstalledAppIndex` 为完整 `AppCatalog`，Windows 按 LTSC 2021 顺序（开始菜单 `.lnk` → 桌面 `.lnk` → 注册表 `Uninstall`/`App Paths` → 自定义 `.exe` → 可选非失败 `AppsFolder`）扫描已安装应用，并在服务端与客户端落地白名单与 App Center。

## 8. Git 状态
- 分支：`feat/easyapp`
- 提交与推送状态：随本归档一并提交至本地 `feat/easyapp` 分支（暂不推送远程）。
