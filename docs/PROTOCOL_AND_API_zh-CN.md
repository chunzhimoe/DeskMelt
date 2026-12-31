# EasyApp 通信协议与加密传输规范（简体中文）

> 本文档完整描述 EasyApp 的两层网络协议栈：外层 **`EAPP\x01` 双向认证端到端加密通道**（Phase 2 新增，Swift `CryptoKit` ↔ Rust 纯加密库按位一致）与内层 **DeskMelt 线协议 v29**（控制 JSON + 二进制媒体/文件/手柄帧），以及 URL Scheme 与 CLI 接口规范。

---

## 1. 传输层与端口约定

- **默认监听端口**：TCP `47800`（`TransportDefaults.serverPort` / `dm_protocol::DEFAULT_SERVER_PORT`）。
- **Socket 选项**：`TCP_NODELAY = true`、TCP Keepalive（`P-tcp-keepalive`）、服务端读/写静音超时 `ServerSilence.limit = 10s`（`P-server-silence`）。
- **服务端接入闸门（`P-remote-address` + `P-network-policy`）**：
  - `NetworkAccessMode`：`easytier`（默认）、`tailscale`、`lan`、`custom`。
  - 所有模式下本机环回（`127.0.0.0/8`、`::1`、`::ffff:127.0.0.0/104`）均放行；IPv4-mapped IPv6（`::ffff:a.b.c.d`）先归一化为 IPv4 再进行 CIDR 匹配。
  - `easytier` 模式允许动态探测到的 EasyTier 本地子网 + 配置的 `allowedCidrs` + 可选 `allowTailscaleAlongside`。

---

## 2. 外层安全通道规范（`EAPP\x01`, `P-device-identity` & `P-secure-channel`）

### 2.1 设备身份标识（`P-device-identity`）
- 每台设备持有一个 32 字节持久化 **Ed25519** 私钥种子，存储位置：
  - macOS Keychain：service `com.dmng.deskmelt.EasyApp.deviceIdentity`（按服务端/客户端账号区分）
  - Windows Credential Manager：target `EasyApp/<instance>/deviceIdentity` 与 `EasyAppClient/deviceIdentity`
- **设备 ID 派生（32 字符小写十六进制）**：
  ```text
  device_id = lowercase_hex(SHA256("EasyApp-DeviceID-v1:" || ed25519_public_key_32bytes)[0..16])
  ```
- **人类可读指纹（`formatFingerprint` / `format_fingerprint`）**：取 `device_id` 前 16 位十六进制，转大写按 4 位短横线分组：`XXXX-XXXX-XXXX-XXXX`。

### 2.2 三步双向认证握手（X25519 + Ed25519 + HKDF-SHA256）
- **魔数（5 字节）**：`EAPP\x01`（`[0x45, 0x41, 0x50, 0x50, 0x01]`）。服务端通过前 5 字节自动识别安全通道；当 `requireEncryption == true`（默认）且收到非 `EAPP\x01` 明文时直接拒绝连接（仅当显式开启 `allowLegacyPlaintextOnTailscale == true` 且对端位于 Tailscale/loopback 时兼容旧明文）。

```text
Client (id_c, eph_c)                                        Server (id_s, eph_s)
  │                                                                   │
  │  1. ClientHelloSecure (85 bytes):                                 │
  │     magic(5) || c_eph_x25519_pub(32)                              │
  │     || c_id_ed25519_pub(32) || c_nonce(16)                        │
  ├──────────────────────────────────────────────────────────────────▶│
  │                                                                   │
  │     transcript_1 = SHA256("EasyApp-Handshake-v1:"                 │
  │                    || c_eph_pub || c_id_pub || c_nonce            │
  │                    || s_eph_pub || s_id_pub || s_nonce) [32 B]    │
  │     s_sig = Ed25519.Sign(s_id_priv, transcript_1)       [64 B]    │
  │                                                                   │
  │  2. ServerHelloSecure (149 bytes):                                │
  │     magic(5) || s_eph_x25519_pub(32)                              │
  │     || s_id_ed25519_pub(32) || s_nonce(16) || s_sig(64)           │
  │◀──────────────────────────────────────────────────────────────────┤
  │                                                                   │
  │  [Client 验证 s_sig 与已固定 serverPublicKeyHex (防 MITM)]          │
  │     transcript_2 = SHA256(transcript_1 || s_sig)        [32 B]    │
  │     c_sig = Ed25519.Sign(c_id_priv, transcript_2)       [64 B]    │
  │                                                                   │
  │  3. ClientFinishSecure (64 bytes):                                │
  │     c_sig(64)                                                     │
  ├──────────────────────────────────────────────────────────────────▶│
  │                                                                   │
  │  [Server 验证 c_sig，获得可信 peerDeviceID]                         │
  ▼                                                                   ▼
```

### 2.3 会话密钥派生与安全校验
- **ECDH 共享密钥**：`shared = X25519(my_eph_priv, peer_eph_pub)`（必须拒绝全零弱共享密钥 `weakSharedSecret`）。
- **方向分离对称密钥（HKDF-SHA256）**：
  ```text
  c2s_key = HKDF-SHA256(ikm = shared, salt = transcript_2, info = "EasyApp-c2s-v1", len = 32)
  s2c_key = HKDF-SHA256(ikm = shared, salt = transcript_2, info = "EasyApp-s2c-v1", len = 32)
  ```
- **跨语言黄金测试向量**：固定种子与随机数向量固化于 `Packages/DeskMeltKit/Tests/Fixtures/transport/secure-channel.json`，由 Swift `CryptoKit` 与 Rust `dm-core/tests/secure_channel.rs` 按位双向校验。

### 2.4 加密记录帧格式（ChaCha20-Poly1305）
握手完成后，后续所有业务帧均封装为加密记录：

```text
+-------------------------------+------------------------------------------+
| ciphertext_len (u32 BE)       | ChaCha20-Poly1305(plaintext) || tag(16B) |
+-------------------------------+------------------------------------------+
```
- **上限**：`ciphertext_len` 包含 16 字节 Poly1305 Tag，最小 `16`，最大 `32 MiB + 16`（`33,554,448` 字节）。
- **Nonce（12 字节）**：`[0, 0, 0, 0] || counter_u64_be`（双向各自独立从 `0` 单调递增；溢出直接终止连接）。
- **AAD（12 字节）**：`counter_u64_be || plaintext_len_u32_be`（防重排、防截断、防重放）。

---

## 3. 内层业务线协议（`PROTOCOL_VERSION = 29`, `P-protocol`）

解密后的明文载荷为标准的 DeskMelt v29 帧：

```text
+--------------------+----------+------------------------------+
| payload_len (u32BE)| kind (u8)| payload (<= 32 MiB)          |
+--------------------+----------+------------------------------+
```

| `kind` | 名称 | 编码格式 | 用途 |
|---|---|---|---|
| `1` | `control` | UTF-8 JSON（Swift 合成 `Codable` 驼峰结构） | 握手、窗口/应用列表、流控制、输入、剪贴板、菜单、通知、元素树、日志、心跳 |
| `2` | `video` | 大端二进制 (`VideoPacket`) | H.264 / HEVC Annex-B/长度前缀视频帧与参数集 |
| `3` | `audio` | 大端二进制 (`AudioPacket`) | 48 kHz 立体声 Opus 音频包（含 `sendTime`） |
| `4` | `file` | 大端二进制 (`FilePacket`) | 分块文件传输数据载荷 |
| `5` | `gamepad` | 大端二进制 (`GamepadPacket`) | 虚拟游戏手柄状态帧 |

### 3.1 应用层握手与 RBAC / 白名单鉴权顺序
1. 客户端发送首条控制帧 `Hello`（`protocolVersion == 29`、`pairingCode`、`deviceName`、`appVersion` 等）。
2. 服务端按以下顺序执行多重校验：
   - **协议版本**：严格等于 `29`；
   - **传输层设备身份**：已通过 `EAPP\x01` 握手获得 `peerDeviceID`，若在 `TrustedDeviceStore` 中已吊销则立即拒绝；
   - **配对凭证**：未受信任设备须提供有效 16 位持久配对码（`P-pairing-code`）或 6 位一次性码（`P-one-time-pairing-code`），验证通过后写入 `TrustedDeviceStore`；若用 6 位一次性码，`HelloAck.pairingCode` 返回持久配对码；
   - **权限上下文绑定**：将 `DevicePermissions`（`P-device-permissions`）与 `AppSharingPolicy`（`P-app-sharing-policy`）绑定至该会话。
3. **服务端强制 RBAC 映射（`DeviceAction`）**：

| `DeviceAction` | 受控消息 / 操作 | 判定公式 |
|---|---|---|
| `view` | `listWindows`, `openStream`, `requestThumbnail`, `requestScreenshot` | `allowView == true` |
| `launch` | `launchApp` | `allowLaunch == true` 且命中 `AppSharingPolicy` 白名单 |
| `control` | `input`, `performElementAction`, `pressMenuItem`, `closeWindow`, `closeRemoteWindow`, `quitApp`, `unlockScreen`, `setElevatedInput`, `GamepadPacket` | `allowControl == true && inputMode != read_only`（再过 `P-input-isolation` 路由） |
| `file_transfer` | `offerFiles`, `probeDragOut`, `requestDragOut`, `FilePacket` | `server.allowsFileTransfer && device.allowFileTransfer` |
| `clipboard` | `clipboard`（入站与出站） | `server.clipboardSharingEnabled && device.allowClipboard` |
| `audio` | `setAudio` 与音频推送 | `allowAudio == true` |

### 3.2 应用白名单与 Windows 透明 AppID 规范（`P-app-sharing-policy`）
- `app_id` 必须通过 `is_valid_app_identifier` 校验（禁止 `/`、`\`、`..`、NUL 与控制字符），杜绝客户端路径穿越。
- Windows 非打包 `.exe` 路径不直接暴露本地路径，而是通过确定性哈希生成不透明 ID：
  ```text
  win.<sanitized_stem_max_32>.<lowercase_hex(SHA256("EasyApp-WinAppID-v1:" || lower_backslash_path)[0..4])>
  ```
- 默认 `whitelistOnly = true` 且 `entries = []`（零默认暴露）。

### 3.3 诚实三模式输入调度决策（`P-input-isolation`）
`decideInputDispatch(mode, appTier, eventCategory, localUserActive)` 返回 6 种确定性结果之一：
- `reject_read_only`
- `reject_unsupported_in_background`（**零静默降级**）
- `execute_background_semantic`（Layer 1A：AX/UIA 语义动作、窗口生命周期）
- `execute_background_targeted`（Layer 1B：白名单经典应用的纯文本/普通键/基础点击/滚轮）
- `yield_to_local_user`（Mode 2 下本机 1500 ms 活动保护窗口内自动礼让）
- `execute_compatible_global`（Mode 2 全局键鼠注入）

---

## 4. 外部接口：URL Scheme、CLI 与 EasyTier RPC

### 4.1 URL Scheme
- **配对链接（`P-pairing-link`）**：
  ```text
  deskmelt://pair?host=<host>&port=<port>&code=<code>[&name=<percent_encoded_name>]
  ```
- **本地代理应用启动链接（macOS）**：
  ```text
  deskmelt://launch/<launch_key_uuid_lowercase>
  ```

### 4.2 命令行参数
- **服务端（macOS & Windows）**：
  - `--instance <NAME>`：多实例隔离配置与凭据命名空间
  - `--port <PORT>`：覆盖监听端口（默认 `47800`）
  - `--bind <IP>`：显式绑定指定 IPv4/IPv6 地址
  - `-DMNoWelcome`：跳过首次引导页
- **Windows 客户端（`deskmelt.exe`，crate `deskmelt-client-win`）**：
  - `--launch-app <UUID>`：静默启动指定已注册远程应用（与自动化参数互斥）
  - `--host <HOST> [--port 47800] [--code <CODE>] [--open-id <ID> | --open <TEXT>] [--exit-after <SEC>]`

### 4.3 EasyTier CLI 接口约定（`P-easytier-status`）
- 调用命令：`easytier-cli -p <portal> -o json peer` 与 `easytier-cli -p <portal> -o json node`（超时 5 秒，标准输出上限 4 MiB）。
- 自动探测端口：`custom` → `127.0.0.1:15888` → `127.0.0.1:15999`。
- 兼容单实例直出与 v2.7+ 多实例包装数组 `[{"instance_id": "...", "result": ...}]`，自动剥离 `ipv4`/`cidr` 的 `/prefix` 并过滤 `cost == "Local"` 与 `PublicServer_*`。
