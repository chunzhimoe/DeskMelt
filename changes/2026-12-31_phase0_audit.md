# 2026-12-31 Phase 0：仓库初始化、深度架构审计与可行性实证

## 1. 修改目标与背景
完成 EasyApp 演进前的 Phase 0 准备工作：初始化本地开发分支 `feat/easyapp`，验证上游 DeskMelt v0.9.3 基线构建与测试能力，完成全链路源码架构审计、EasyTier v2.x 协议/CLI/GUI 实证调研以及 macOS/Windows 独立输入可行性验证，并沉淀为结构化文档与变更归档。本次提交仅新增文档文件，**未修改任何生产源码**。

## 2. 已确认的关键根因与架构事实
1. **明文传输基线**：DeskMelt v0.9.3 线协议（`ProtocolVersion = 29`）当前使用明文 TCP（`NWParameters(tls: nil, tcp: tcp)` / `std::net::TcpStream`），安全性完全依赖 Tailscale WireGuard 隧道；且 Rust 客户端 `driver.rs` 与服务端 `session.rs` 依赖 `TcpStream::try_clone()` 拆分读写线程，Phase 2 引入端到端加密（Noise 或 TLS 1.3 mTLS）时需重构为加密双工传输层。
2. **Tailscale 耦合全景**：覆盖 IP 白名单（`P-remote-address`）、CLI/状态解析（`P-tailscale-status`）、服务端授权（`TailnetAuthorizer` / `win/tailscale.rs`）、客户端发现（`PeerDiscovery`）、配对二维码与设置 UI。
3. **EasyTier v2.x 关键实证**：
   - 无固定保留网段（DHCP 回退 `10.126.126.0/24`，可动态采纳任意私网 CIDR）；
   - `easytier-core` 默认 RPC 为 `15888`，而 `easytier-gui`（含本机 `/Applications/easytier-gui.app` v2.5.0）Service Mode/TCP RPC 默认为 **`15999`**、Normal Mode 默认使用进程内 Ring 通道且 GUI 不自带 `easytier-cli`；
   - `easytier-cli -o json peer` 在 v2.3–v2.6 与 v2.7+ 间存在 `cidr`/`ipv4` 格式差异及多实例数组包装差异，且含 `cost=="Local"` 与 `PublicServer_*` 公共中继条目。
4. **独立输入隔离物理边界**：双平台视频采集均已支持后台窗口隔离，但现网输入注入均为全局抢焦点（`.cghidEventTap` / `SendInput`）；单桌面会话下双光标并发操控受 OS 限制（`[OS-BLOCKED]`），必须以“Mode 3 只读 / Mode 1 后台非侵入尽力 Beta / Mode 2 兼容全局+本机共存守护”三模式诚实落地。
5. **本地化缺陷定位**：`dm-core/src/localization.rs:choose()` 当前未针对 `zh-CN`/`zh-SG` 到 `zh-hans` 做归一化，Phase 5 必须修复；`Apps/DeskMeltProxy/main.swift:145` 存在硬编码 `en`/`ja` 弹窗。

## 3. 新增文件
- `PROJECT_PLAN.md`：Phase 0–8 路线图、4 设备 EasyTier 拓扑、硬件/OS 最低要求与能力探测计划。
- `ARCHITECTURE.md`：DeskMelt v0.9.3 基线架构、MIT 合规、`parity.json` 机制、Phase 1–8 精确挂接点。
- `DEVELOPMENT_PROGRESS.md`：阶段状态面板与本地/CI 工具链基线实测记录。
- `docs/INPUT_ISOLATION_FEASIBILITY.md`：独立输入隔离架构审计、macOS 26.2 非破坏性探针实测与诚实三模式兼容性矩阵。
- `changes/INDEX.md`、`changes/PROGRESS.md`、`changes/2026-12-31_phase0_audit.md`：变更归档与断点恢复文件。

## 4. 修改前后行为差异
仅新增规划、架构与实证审计文档，生产代码与构建产物行为无任何变更。

## 5. 实际执行的基线测试与结果
- `python3 scripts/check-logic-parity.py`：PASS（`73 entries, 0 errors, 0 warnings`）
- `python3 scripts/check-android-strings.py`：PASS（`401 shared and the same, 0 different, 0 missing ja`）
- `cargo +1.95-aarch64-apple-darwin test --locked`（`Apps/DeskMeltRust`）：PASS（`1,340 passed, 0 failed, 0 ignored`）
- `cargo +1.95-aarch64-apple-darwin check --workspace --target x86_64-pc-windows-msvc --locked --offline`：PASS（退出码 0）
- `swift build --package-path Packages/DeskMeltKit --target DMClient`：PASS
- `swift test --package-path Packages/DeskMeltKit`：本地无完整 Xcode（缺少 `_Testing_Foundation` / `SwiftUIMacros`），延后至 Xcode / GitHub Actions macOS Runner 验证。

## 6. 未验证事项与已知风险
- 完整 Apple App Bundle 构建、Swift Testing 与 Windows MinGW `.exe` + NSIS 打包尚未在本机执行（受本地工具链限制）。
- 本机沙箱无 macOS TCC Accessibility/PostEvent 权限，跨进程授权态 `CGEvent.postToPid` 需在真实桌面授权环境或 Phase 6 验证。

## 7. 下一阶段依赖与后续工作
- 进入 Phase 1：实施网络层解耦与 EasyTier 优先适配（保留 Tailscale 向后兼容与 `parity.json` 一致性）。

## 8. Git 状态
- 分支：`feat/easyapp`
- 提交与推送状态：随本次 Phase 0 文档提交一并记录于 `feat/easyapp` 本地提交，暂不推送远程。
