# 2026-12-31 Phase 4：无缝本地启动器、Windows 原生快捷方式与静默启动流程

## 1. 修改目标与问题背景
在 Phase 3 完成统一 App Center 与默认拒绝共享白名单后，用户希望像启动本地软件一样直接通过 macOS Spotlight / Launchpad / Dock 或 Windows 桌面 / 开始菜单 / 任务栏打开远端应用，并且在不弹出管理主窗的前提下自动连接已授权加密主机并呈现独立远端窗口。Phase 4 在 macOS（Swift）与 Windows（Rust，兼容 Windows 10 Enterprise LTSC 2021 Build 19044）双端打通本地启动器生成、静默连接启动管线与可操作错误提示。

## 2. 关键设计与实现机制
1. **macOS 可被 Spotlight 检索的本地 `.app` 启动器**：
   - 将原仅生成在 `Proxies.noindex` 中的代理应用扩展为安装至 `~/Applications/EasyApp/<AppName> (<ServerName>).app`（可被 Spotlight / Launchpad 检索且支持固定至 Dock），写入缓存远端 `.icns` 图标、`DMProxyLaunchKey` UUID、唯一 `CFBundleIdentifier`、ad-hoc 签名并调用 `LSRegisterURL` / `lsregister -f` 即刻注册。
   - 新增菜单栏 `MenuBarExtra("EasyApp")` 与 `applicationShouldTerminateAfterLastWindowClosed -> false`，关闭主窗口后客户端留在后台待命；遗忘服务器时自动清理对应本地 `.app` 启动器。
2. **Windows 原生桌面 / 开始菜单 `.lnk` 快捷方式**：
   - 纯跨平台文件名清洗与路径生成（过滤 `<>:"/\|?*`、控制字符、尾随点/空格、避让 `CON`/`PRN`/`AUX`/`NUL`/`COM1..9`/`LPT1..9`、长度上限 120），生成桌面 `%USERPROFILE%\Desktop\<App> (<Server>).lnk` 与开始菜单 `%APPDATA%\Microsoft\Windows\Start Menu\Programs\EasyApp\<App> (<Server>).lnk`。
   - 通过 COM `IShellLinkW` + `IPropertyStore`（`PKEY_AppUserModel_ID` = `DeskMelt.<uuid>`，与 `viewer/taskbar.rs` 一致实现任务栏分组融合）+ `IPersistFile` 写入指向 `--launch-app <uuid>` 的快捷方式与按需编码的 `.ico` 图标，并在遗忘服务器时自动清理。
3. **双端无打扰静默启动状态机**：
   - macOS `deskmelt://launch/<uuid>` 与 Windows `--launch-app <uuid>`（冷启动与单实例 IPC 交接）均不再弹出管理主窗：查表 → 自动建立已授权加密连接（15s 超时）→ 若目标应用窗口已开则直接附着否则发送 `LaunchApp` → 直接弹出独立远端视图窗口；设备离线、鉴权失败或超时时弹出明确的原生告警（`NSAlert` / `MessageBoxW`），绝不静默失败。

## 3. 修改文件与核心符号

### A. macOS / Swift（`Packages/DeskMeltKit` + `Apps/DeskMeltClient` + `Apps/DeskMeltProxy`）
- **新增**：
  - `Packages/DeskMeltKit/Sources/DMClient/LocalLauncherSupport.swift`（`LocalLauncherNaming`、`LocalLauncherBridge`、`SilentLaunchResult`）
  - `Apps/DeskMeltClient/LocalLauncherManager.swift`（`installLauncher`、`revealLauncher`、`removeLauncher`、`isLauncherInstalled`、`launcherURL`、`removeAllLaunchers(forServerKey:)`）
- **修改**：
  - `Packages/DeskMeltKit/Sources/DMClient/{ClientPlatform.swift,HostConnection.swift,ConnectionManager.swift}`：`presentLaunchError(title:message:)`、`iconPNG(for:)`、已开窗口直连、15s `silentLaunchTimeout` 与遗忘服务器自动清理。
  - `Packages/DeskMeltKit/Sources/DMClientUI/MainView.swift`：`@Entry localLauncherBridge` 与右键菜单（创建 / 在 Finder 中显示 / 移除本地启动器）。
  - `Apps/DeskMeltClient/{DockProxyManager.swift,MacClientPlatform.swift,DeskMeltClientApp.swift}`：静默启动免弹主窗、`NSAlert` 错误提示、`MenuBarExtra("EasyApp")` 后台常驻。
  - `Apps/DeskMeltProxy/main.swift`：`BootstrapDelegate` 客户端缺失/启动失败时展示 `en`/`ja`/`zh-Hans` 明确告警。

### B. Windows / Rust（`Apps/DeskMeltRust`）
- **新增**：
  - `crates/deskmelt-client-win/src/shortcuts.rs`（跨平台文件名清洗、`ShortcutRegistry`、3 个单测，以及 `#[cfg(windows)]` `IShellLinkW`/`IPropertyStore`/`IPersistFile` 实现）
- **修改**：
  - `crates/dm-client-core/src/app_launch.rs`：`Store::find_by_app`、`DEFAULT_LAUNCH_TIMEOUT_MS`、`SilentLaunchFailure`/`Phase`/`Action`/`SilentLaunchTracker` 状态机及单测。
  - `crates/dm-client-core/src/main_view.rs`、`resources/locales/ja.json`：`AppCommand::{CreateDesktopShortcut, CreateStartMenuShortcut, RemoveShortcuts}`、`silent_launch_error_message` 与日文文案同步。
  - `crates/deskmelt-client-win/src/{main.rs,viewer/mod.rs,store.rs,app.rs,main_window.rs}`：按需 `.ico` 编码、遗忘服务器自动删快捷方式、冷启动与单实例 IPC 静默 `--launch-app`、15s 超时与 `MessageBoxW` 告警、App Center 右键菜单集成。

## 4. 修改前后行为差异
- **修改前**：macOS 代理应用藏在不可检索的 `Proxies.noindex` 且仅在打开窗口后生成；Windows 仅支持任务栏固定重连而不支持直接从 App Center 生成桌面/开始菜单 `.lnk`；触发快捷方式时可能弹出管理窗或静默超时。
- **修改后**：用户可在首次启动前即在 App Center 右键生成 macOS `~/Applications/EasyApp/*.app` 或 Windows 桌面/开始菜单 `.lnk`；双击即在后台静默连接加密主机并直接弹出远端独立窗口，异常时给出清晰可操作提示。

## 5. 实际执行的测试命令及结果
1. `python3 scripts/check-logic-parity.py`：**PASS**（`79 entries, 0 errors, 0 warnings`）
2. `python3 scripts/check-android-strings.py`：**PASS**（`401 shared and the same, 0 different, 0 missing ja`；Windows 客户端 0 差异）
3. `CARGO_TARGET_DIR=/tmp/deskmelt-cargo-target cargo +1.95-aarch64-apple-darwin test --manifest-path Apps/DeskMeltRust/Cargo.toml --workspace --locked --offline`：**PASS**（**1,388 passed, 0 failed, 0 ignored**，含新增 3 个 `deskmelt-client-win::shortcuts` 单测与 2 个 `dm-client-core::app_launch` 静默启动状态机单测）
4. `CARGO_TARGET_DIR=/tmp/deskmelt-cargo-target cargo +1.95-aarch64-apple-darwin check --manifest-path Apps/DeskMeltRust/Cargo.toml --workspace --tests --target x86_64-pc-windows-msvc --locked --offline`：**PASS**（0 errors, 0 warnings）
5. `CLANG_MODULE_CACHE_PATH=/tmp/clang-module-cache SWIFT_MODULECACHE_PATH=/tmp/clang-module-cache TMPDIR=/tmp swift build --package-path Packages/DeskMeltKit --disable-sandbox --scratch-path /tmp/deskmelt-swift-build --cache-path /tmp/swiftpm-cache --target DMClient` & `--target DMTheme`：**PASS**
6. `swiftc -parse -swift-version 6`（全部 6 个修改/新增 Swift App 与 `DMClientUI` 文件）：**PASS**

## 6. 未验证事项与已知风险
- **macOS 完整 App / Spotlight 实测**：本机无完整 `/Applications/Xcode.app`，`DeskMelt.app`/`DeskMeltProxy.app` 打包、真实 Spotlight 检索与菜单栏交互待完整 Xcode 或 GitHub Actions macOS Runner + 真机验证。
- **Windows COM / 任务栏分组实测**：`IShellLinkW` / `IPersistFile` 生成真实 `.lnk` 及 Win10 Enterprise LTSC 2021 任务栏图标分组待 Windows 真机验证。

## 7. 下一阶段依赖与后续工作
- 进入 **Phase 5（简体中文 `zh-Hans` 全平台本地化）**：修复 `dm-core/src/localization.rs:choose()` 对 `zh-CN`/`zh-SG`/`zh-Hans-*` 的归一化匹配，补齐 Apple `zh-Hans.lproj`（`Localizable.strings` + `stringsdict` + `InfoPlist.strings`）、Rust 服务端与客户端 `zh-Hans.json` 及 Phase 1–4 全部新增界面文案（中/英/日），并保持 `check-android-strings.py` 全绿。

## 8. Git 状态
- 分支：`feat/easyapp`
- 提交与推送状态：随本归档一并提交至本地 `feat/easyapp` 分支（暂不推送远程）。
