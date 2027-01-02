# 修改归档索引（Changes Index）

| 日期 | 阶段 | 主题 | 归档文件 | Git 分支 |
|---|---|---|---|---|
| 2026-12-31 | Phase 0 | 仓库初始化、深度架构审计、EasyTier 调研与输入隔离可行性文档 | [2026-12-31_phase0_audit.md](2026-12-31_phase0_audit.md) | `feat/easyapp` |
| 2026-12-31 | Phase 1 | 网络层解耦、EasyTier 优先适配、CIDR 策略与多源节点发现 | [2026-12-31_phase1_easytier_network.md](2026-12-31_phase1_easytier_network.md) | `feat/easyapp` |
| 2026-12-31 | Phase 2 | 设备身份（Ed25519）、端到端加密通道（X25519+ChaCha20-Poly1305）与服务端 RBAC | [2026-12-31_phase2_device_auth_encryption.md](2026-12-31_phase2_device_auth_encryption.md) | `feat/easyapp` |
| 2026-12-31 | Phase 3 | 应用目录扫描（含 Win10 LTSC 2021）、默认拒绝白名单与跨设备统一 App Center | [2026-12-31_phase3_app_sharing_center.md](2026-12-31_phase3_app_sharing_center.md) | `feat/easyapp` |
| 2026-12-31 | Phase 4 | 无缝本地启动器（macOS `.app` / Windows `.lnk`）与静默启动流程 | [2026-12-31_phase4_local_launchers.md](2026-12-31_phase4_local_launchers.md) | `feat/easyapp` |
| 2026-12-31 | Phase 5 | 简体中文（`zh-Hans`）全平台本地化、NSIS 简体中文与中英输入法修复 | [2026-12-31_phase5_zh_hans_localization.md](2026-12-31_phase5_zh_hans_localization.md) | `feat/easyapp` |
| 2026-12-31 | Phase 6 | 诚实三模式输入隔离、本机共存守护、macOS 探针与应用兼容性矩阵 | [2026-12-31_phase6_input_isolation.md](2026-12-31_phase6_input_isolation.md) | `feat/easyapp` |
| 2026-12-31 | Phase 7 | Win10 LTSC 音频回退、多主机剪贴板隔离、文件冲突/续传策略与性能遥测 | [2026-12-31_phase7_transfer_audio_perf.md](2026-12-31_phase7_transfer_audio_perf.md) | `feat/easyapp` |
| 2026-12-31 | Phase 8 | 跨平台 CI/Release 工作流、打包脚本、全套交付文档、MIT 合规与测试报告 | [2026-12-31_phase8_ci_docs_release.md](2026-12-31_phase8_ci_docs_release.md) | `feat/easyapp` |
| 2026-12-31 | Build Fix | 支持本机 CLT 打包 macOS arm64 `.app` 与修复 Windows `makensis.exe` 路径分隔符 | [2026-12-31_local_macos_clt_and_win_nsis_fix.md](2026-12-31_local_macos_clt_and_win_nsis_fix.md) | `feat/easyapp` |
| 2026-12-31 | Hotfix | EasyTier 模式自动放行本机活跃私网子网并明确握手 EOF 报错 | [2026-12-31_fix_easytier_subnet_handshake_eof.md](2026-12-31_fix_easytier_subnet_handshake_eof.md) | `feat/easyapp` |
| 2027-01-02 | Build | 云端构建 macOS arm64 安装包（`macos-26` runner），不再本机打包 | [2027-01-02_云端构建macOS安装包.md](2027-01-02_云端构建macOS安装包.md) | `feat/easyapp` |
