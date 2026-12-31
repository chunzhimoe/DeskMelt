# 2026-12-31 Phase 3：应用目录扫描、默认拒绝白名单与跨设备统一 App Center

## 1. 修改目标与问题背景
DeskMelt v0.9.3 原生仅向客户端暴露 Dock / 任务栏固定项与当前已打开窗口所属应用，缺少完整的已安装应用目录、默认拒绝的共享白名单策略，以及面向多台主机聚合的统一应用启动中心（App Center）。Phase 3 在保持现有协议 `ProtocolVersion = 29` 兼容的前提下，于 macOS（Swift）与 Windows 10 Enterprise LTSC 2021（Rust）双端落地：
1. **默认拒绝（default-deny）应用共享白名单策略（`P-app-sharing-policy`）**；
2. **双平台已安装应用目录扫描**（Windows 针对无 Microsoft Store 的 LTSC 2021 实现 5 层优先扫描）；
3. **服务端严格策略拦截与仅服务端路径解析启动**；
4. **客户端跨设备统一 App Center（收藏、最近使用、分类、搜索、运行状态、一键启动与远端退出二次确认）**。

## 2. 关键设计与安全边界
- **默认拒绝与交集授权（`P-app-sharing-policy`）**：`AppSharingPolicy` 默认 `whitelistOnly = true` 且白名单为空；服务端仅接受通过 `isValidAppIdentifier` / `is_valid_app_identifier`（禁止 `/`, `\`, `..`, NUL 及控制字符）的标识符，并强制执行 `AppSharingPolicy`（含 `allowedDeviceIds`）与 `DevicePermissions`（`allowView` / `allowLaunch` / `allowedAppIds`）的双重交集。
- **防路径注入**：客户端仅发送逻辑 `appId`（macOS Bundle ID 或 Windows `win.<stem>.<hash8>`），服务端仅从本地 `AppCatalog` 映射解析真实 `.app` / `.exe` 路径，绝不信任客户端传来的文件系统路径。
- **Windows 10 Enterprise LTSC 2021 优先扫描顺序**：`(1)` 开始菜单 `.lnk` 递归（`%ProgramData%` + `%APPDATA%`）→ `(2)` 桌面 `.lnk`（`%PUBLIC%\Desktop` + `%USERPROFILE%\Desktop`）→ `(3)` 注册表 `Uninstall` + `App Paths`（含 `WOW6432Node`，覆盖 AutoCAD / SolidWorks / Photoshop / Office）→ `(4)` 用户手动添加的自定义 `.exe` → `(5)` 可选非失败的任务栏 / `shell:AppsFolder` 与运行中窗口；自动过滤卸载程序与自身进程并按优先级去重。
- **零未授权窗口泄露**：白名单模式下，`WindowCatalog` / `server/session.rs` 统一过滤 `listApps`、`launchApp`、`listWindows`、`requestThumbnail`、`openStream`、`closeRemoteWindow`、`quitApp`、`appIcon`、`openNotification`，并在 `whitelistOnly == true` 时隐藏整屏捕获项。

## 3. 修改文件与核心符号

### A. 共享契约与一致性夹具（`Packages/DeskMeltKit/Tests/Fixtures/`）
- `parity.json`：注册 `P-app-sharing-policy`（`AppSharingPolicy.swift` / `isAppAllowed` ↔ `app_sharing_policy.rs` / `is_app_allowed`，总计 79 条）。
- `transport/app-sharing-policy.json`：14 条标识符校验用例 + 7 个套件共 15 条白名单与启动策略用例。

### B. macOS / Swift（`Packages/DeskMeltKit` + `Apps/DeskMeltServer`）
- **新增**：
  - `Packages/DeskMeltKit/Sources/DMTransport/AppSharingPolicy.swift`（`// parity: P-app-sharing-policy`：`SharedAppEntry`、`AppSharingPolicy`、`isValidAppIdentifier`、`isAppAllowed`、`isLaunchAllowed`）
  - `Packages/DeskMeltKit/Tests/DMTransportTests/AppSharingPolicyFixtureTests.swift`
  - `Apps/DeskMeltServer/AppCatalog.swift`（扫描 `/System/Applications`、`/Applications`、`~/Applications`、运行中常规应用与用户自定义 `.app`，推断分类并提供严格服务端 `bundleURL` 解析）
  - `Packages/DeskMeltKit/Sources/DMClient/AppCenterStore.swift`（持久化多设备收藏、带时间戳最近启动、自定义排序、多主机聚合 `AppCenterItem`、分类/筛选/搜索与 `forget(serverKey:)`）
- **修改**：
  - `Apps/DeskMeltServer/{ServerSettings.swift,AppLauncher.swift,WindowCatalog.swift,ClientSession.swift,ServerSettingsView.swift}`：持久化默认拒绝 `appSharingPolicy` 与 `customAppPaths`；服务端全链路拦截与白名单过滤；新增 `App Sharing` 设置页（白名单开关、搜索、应用勾选、设备限制展示与 `+ Add .app…` 选择器）。
  - `Packages/DeskMeltKit/Sources/DMClient/ConnectionManager.swift`、`DMClientUI/MainView.swift`：暴露 `AppCenterStore` 与 `launchApp(serverKey:appId:)`；升级双栏统一 App Center（`All Apps`/`Favorites`/`Recent`/`Running`/`My Devices`/`Network`、分类筛选、收藏条、设备在线与 RTT 徽章、右键菜单含远端退出二次确认）。

### C. Windows / Rust（`Apps/DeskMeltRust`）
- **新增**：
  - `crates/dm-core/src/app_sharing_policy.rs`（`// parity: P-app-sharing-policy`：`is_valid_app_identifier`、`windows_app_id_from_path`、`infer_app_category`、`SharedAppEntry`、`AppSharingPolicy`、`is_app_allowed`、`is_launch_allowed`）
  - `crates/dm-core/tests/app_sharing_policy.rs`（验证共享夹具 `transport/app-sharing-policy.json`）
  - `crates/deskmelt-server-win/src/app_catalog.rs`（`AppDiscoverySource`、`CatalogApp`、注册表 `.exe` 提取、卸载程序过滤、优先级去重及单测）
  - `crates/dm-client-core/src/app_center.rs`（持久化 `AppCenterStore`、多主机 `AppCenterEntry` 聚合、过滤/分类/搜索与 `forget_server` 及单测）
- **修改**：
  - `crates/dm-core/src/lib.rs`、`crates/deskmelt-server-win/src/lib.rs`、`crates/dm-client-core/src/lib.rs`：导出新模块。
  - `crates/deskmelt-server-win/src/{config.rs,win/app.rs,win/apps.rs,server/{mod.rs,session.rs,stream.rs},win/settings_window.rs}` 与 `resources/locales/{en,ja}.json`：统一 `windows_app_id_from_path` 标识、Win10 LTSC 2021 5 层扫描器、服务端全接口白名单强制校验与 **App Sharing** 设置页（白名单开关、应用勾选、`+ Add Executable…` `IFileOpenDialog`、刷新）。
  - `crates/dm-client-core/src/main_view.rs`、`resources/locales/ja.json`、`crates/deskmelt-client-win/src/{store.rs,app.rs,main_window.rs}`：持久化 `app_center.json`、统一多设备 App Center 侧栏与网格、一键自动连接启动、收藏切换、停止查看及 Win32 `MessageBoxW` 远端退出二次确认。

## 4. 修改前后行为差异
- **修改前**：客户端仅按单台服务器展示 Dock/任务栏应用与当前窗口，服务端无默认拒绝应用白名单，且无法按完整已安装目录选择共享应用。
- **修改后**：服务端默认启用 `whitelistOnly = true`（默认不暴露任何未授权应用或整屏），用户可在 macOS / Windows 服务端 **App Sharing** 页勾选已安装应用或自定义 `.app`/`.exe`；客户端提供跨主机统一 **App Center** 进行搜索、分类、收藏与一键启动。

## 5. 实际执行的测试命令及结果
1. `python3 scripts/check-logic-parity.py`：**PASS**（`79 entries, 0 errors, 0 warnings`）
2. `python3 scripts/check-android-strings.py`：**PASS**（`401 shared and the same, 0 different, 0 missing ja`；Windows 客户端 0 差异）
3. `CARGO_TARGET_DIR=/tmp/deskmelt-cargo-target cargo +1.95-aarch64-apple-darwin test --manifest-path Apps/DeskMeltRust/Cargo.toml --workspace --locked --offline`：**PASS**（**1,383 passed, 0 failed, 0 ignored**，含新增 `dm-core/tests/app_sharing_policy.rs`、`app_catalog` 与 `app_center` 单测）
4. `CARGO_TARGET_DIR=/tmp/deskmelt-cargo-target cargo +1.95-aarch64-apple-darwin check --manifest-path Apps/DeskMeltRust/Cargo.toml --workspace --tests --target x86_64-pc-windows-msvc --locked --offline`：**PASS**（0 errors, 0 warnings，覆盖全部 9 个 crate 及其 Windows 测试目标）
5. `CLANG_MODULE_CACHE_PATH=/tmp/clang-module-cache SWIFT_MODULECACHE_PATH=/tmp/clang-module-cache TMPDIR=/tmp swift build --package-path Packages/DeskMeltKit --disable-sandbox --scratch-path /tmp/deskmelt-swift-build --cache-path /tmp/swiftpm-cache --target DMClient` & `--target DMTheme`：**PASS**
6. `swiftc -parse -swift-version 6`（全部 7 个修改/新增 Swift App 与 `DMClientUI` 文件）：**PASS**

## 6. 未验证事项与已知风险
- **macOS 完整 App 构建与 Swift Testing**：本机无完整 `/Applications/Xcode.app`（仅 CommandLineTools），`swift test` 与 `xcodebuild` 待完整 Xcode 或 GitHub Actions macOS Runner 验证。
- **Windows 10 LTSC 2021 真机运行时**：COM `.lnk` 解析、注册表扫描、`IFileOpenDialog` 与 Win32 App Center UI 待 Windows 10 Enterprise LTSC 2021 真机实测。

## 7. 下一阶段依赖与后续工作
- 进入 **Phase 4（无缝本地启动与代理应用）**：macOS 将生成的代理 `.app` 显式安装/同步至 `~/Applications/EasyApp/<App>.app`（可被 Spotlight / Launchpad 检索，忘却服务器时自动清理）；Windows 生成开始菜单（`%APPDATA%\Microsoft\Windows\Start Menu\Programs\EasyApp\`）与桌面 `.lnk` 快捷方式指向 `--launch-app <uuid>` 并完善单实例 IPC 交接。

## 8. Git 状态
- 分支：`feat/easyapp`
- 提交与推送状态：随本归档一并提交至本地 `feat/easyapp` 分支（暂不推送远程）。
