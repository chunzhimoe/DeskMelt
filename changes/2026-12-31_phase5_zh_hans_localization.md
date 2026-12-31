# 2026-12-31 Phase 5：简体中文（`zh-Hans`）全平台本地化、NSIS 简体中文与中英输入法修复

## 1. 修改目标与问题背景
DeskMelt v0.9.3 原生仅提供英文（`en`）与日文（`ja`）界面，且 Rust 端的语言匹配函数 `dm-core/src/localization.rs:choose()` 无法将 Windows 系统返回的 `zh-CN` / `zh-SG` / `zh-Hans-CN` 正确归一化到 `zh-hans` 目录。Phase 5 在 Apple（macOS / iOS）、Windows（Rust 服务端与客户端）及 NSIS 安装器实现完整的 **简体中文（`zh-Hans`）** 覆盖（保留英文与日文 100% 键一致），并完成中英拼音输入法、DirectWrite 简体中文字体与 `Command ↔ Ctrl` 快捷键审计修复。

## 2. 关键根因与修复要点
1. **Rust BCP-47 / Windows 语言标签归一化缺陷（`dm-core/src/localization.rs`）**：原 `choose()` 将 `zh-CN` 拆分为 `zh`，会错过注册为 `zh-hans` 的简体中文词库；已修复为把 `zh`、`zh-CN`、`zh_CN`、`zh-SG`、`zh-Hans*`、`zh-CHS` 统一归一化到 `zh-hans`，同时保持繁体中文标签（`zh-TW`/`zh-HK`/`zh-MO`/`zh-Hant*`）脚本隔离为 `zh-hant`，并新增 `choose_with_override()` 支持语言覆盖。
2. **Windows DirectWrite 简体中文字体选择**：在 `main_window.rs`、`widget_panel.rs`、`settings_d2d.rs` 中将 `Language::SimplifiedChinese` 显式映射为 `w!("zh-cn")`，确保 Windows DirectWrite 选用简体中文字形回退（如 Microsoft YaHei UI）而非日文 JIS 异体字形。
3. **macOS 中文拼音输入法两项真实缺陷修复**：
   - `Apps/DeskMeltClient/KeyboardForwarder.swift`：本地输入法模式启用时，按下 **Caps Lock**（`0x39`，macOS 默认中英切换键）此前仍向远端泄漏 `.flagsChanged`，导致远端误切大写锁定；已改为当 `localInputTakes(0x39, modifiers)` 为真时抑制转发。
   - `Apps/DeskMeltClient/LocalInputMethod.swift`：`firstRect(forCharacterRange:)` 在 `markedTextView.isHidden == true` 时此前返回 `.zero`，导致拼音候选框初始错位；已修复为回退使用 `caretRectInView()`。
4. **Windows 中文输入法与剪贴板审计确认**：`viewer/ime.rs` 使用纯 Unicode IMM32（`ImmGetCompositionStringW` + `CFS_EXCLUDE`/`CFS_POINT`），`dm-win/src/clipboard.rs` 支持无损 UTF-16LE ↔ UTF-8，且默认 `Ctrl ↔ Command` 映射与 `Shift` / `CapsLock` 本地拼音切换行为正常。

## 3. 修改文件与核心符号

### A. Apple / Swift（`Packages/DeskMeltKit` + `Apps/` + `project.yml`）
- **新增**：
  - `Packages/DeskMeltKit/Sources/DMLocalization/Resources/zh-Hans.lproj/Localizable.strings`（785 条完整简体中文词条，涵盖 668 条上游词条 + 117 条 Phase 1–4 EasyApp 新增词条，占位符原样一致）
  - `Packages/DeskMeltKit/Sources/DMLocalization/Resources/zh-Hans.lproj/Localizable.stringsdict`（简体中文复数规则）
  - `Apps/{DeskMeltServer,DeskMeltClient,DeskMeltiOS}/zh-Hans.lproj/InfoPlist.strings`（本地网络、音频采集与相机权限说明）
- **修改**：
  - `Packages/DeskMeltKit/Sources/DMLocalization/Resources/{en,ja}.lproj/Localizable.strings`：补齐 117 条 Phase 1–4 词条，实现 `en`/`ja`/`zh-Hans` 785 键 100% 对齐。
  - `Packages/DeskMeltKit/Sources/DMLocalization/L10n.swift`：新增 `supportedLanguages`、`languageOverride`（`EasyAppPreferredLanguage` + 线程安全 `Mutex`）与 `normalizeLanguageTag(_:)`。
  - `Packages/DeskMeltKit/Tests/DMLocalizationTests/LocalizationTests.swift`：新增 `zh-Hans`/`zh-CN`/`zh-Hans-CN` 与 App Center 断言。
  - `project.yml`：在 `knownRegions` 及三端 `CFBundleLocalizations` 中加入 `zh-Hans`。
  - `Apps/DeskMeltClient/{KeyboardForwarder.swift,LocalInputMethod.swift}`：修复 Caps Lock 泄漏与拼音候选框定位。

### B. Rust / Windows & NSIS（`Apps/DeskMeltRust` + `packaging/windows/`）
- **新增**：
  - `Apps/DeskMeltRust/crates/deskmelt-server-win/resources/locales/zh-Hans.json`（208 条，与 `en.json`/`ja.json` 100% 键与 `{placeholder}` 一致）
  - `Apps/DeskMeltRust/crates/dm-client-core/resources/locales/zh-Hans.json`（430 条，与 `ja.json` 100% 键与 `{placeholder}` 一致）
- **修改**：
  - `crates/dm-core/src/localization.rs`：修复 `choose()` 简体中文归一化，新增 `choose_with_override()` 与 `Localizer::choosing_with_override()`。
  - `crates/deskmelt-server-win/src/{localization.rs,config.rs,main.rs}`：注册 `"zh-hans"` 词库、支持可选 `language` 配置覆盖及三语一致性测试。
  - `crates/dm-client-core/src/{overlay.rs,localized.rs,settings.rs}`：新增 `Language::SimplifiedChinese`、`Language::choosing_with_override`、`ClientSettings.language`，并强制单测覆盖 `ja.json` 与 `zh-Hans.json` 100% 键与占位符。
  - `crates/deskmelt-client-win/src/{store.rs,main_window.rs,widget_panel.rs,settings_d2d.rs}`：接入语言覆盖与 DirectWrite `w!("zh-cn")` 字体回退。
  - `packaging/windows/deskmelt.nsi`：新增 `!insertmacro MUI_LANGUAGE "SimpChinese"` 及全部 9 条 `LANG_SIMPCHINESE` 安装器与服务词条。

## 4. 修改前后行为差异
- **修改前**：简体中文系统默认回退英文；Windows 缺少 `zh-Hans` 词库且 `choose()` 无法命中 `zh-CN`；macOS 本地拼音按 Caps Lock 会误触发远端大写锁定且候选框初始定位异常。
- **修改后**：macOS、Windows 服务端/客户端及 Windows NSIS 安装器均原生支持简体中文自动识别与手动语言覆盖，中文字形与拼音输入体验显著提升，且英文/日文完整保留。

## 5. 实际执行的测试命令及结果
1. `python3 scripts/check-logic-parity.py`：**PASS**（`79 entries, 0 errors, 0 warnings`）
2. `python3 scripts/check-android-strings.py`：**PASS**（退出码 0；`401 shared and the same, 0 different, 0 missing ja`；苹果词库 785 条英文；注：`main_view.rs` 单测样例字符串 `window_tip("Notes", "Shopping")` 触发 2 条良性 `WARN`）
3. `plutil -lint`（全部 7 个 `.strings` / `.stringsdict` 文件）：**PASS（全部 OK）**
4. `CARGO_TARGET_DIR=/tmp/deskmelt-cargo-target cargo +1.95-aarch64-apple-darwin test --manifest-path Apps/DeskMeltRust/Cargo.toml --workspace --locked --offline`：**PASS**（**1,388 passed, 0 failed, 0 ignored**，含服务端与客户端 `zh-Hans.json` 100% 键与占位符覆盖测试及 `choose()` 归一化单测）
5. `CARGO_TARGET_DIR=/tmp/deskmelt-cargo-target cargo +1.95-aarch64-apple-darwin check --manifest-path Apps/DeskMeltRust/Cargo.toml --workspace --tests --target x86_64-pc-windows-msvc --locked --offline`：**PASS**（0 errors, 0 warnings）
6. `CLANG_MODULE_CACHE_PATH=/tmp/clang-module-cache SWIFT_MODULECACHE_PATH=/tmp/clang-module-cache TMPDIR=/tmp swift build --package-path Packages/DeskMeltKit --disable-sandbox --scratch-path /tmp/deskmelt-swift-build --cache-path /tmp/swiftpm-cache --target DMClient` & `--target DMTheme`：**PASS**
7. `swiftc -parse -swift-version 6`（`KeyboardForwarder.swift`、`LocalInputMethod.swift`）：**PASS**

## 6. 未验证事项与已知风险
- **macOS 实机拼音输入与完整 App 打包**：本机无完整 `/Applications/Xcode.app`，真实拼音候选框与 `xcodebuild` 打包待完整 Xcode 或 GitHub Actions macOS Runner + 真机验证。
- **Windows 10 Enterprise LTSC 2021 实机 UI 与 NSIS 编译**：DirectWrite 微软雅黑字形、微软拼音候选定位与 `makensis` 简体中文安装器编译待 Windows 真机或 Ubuntu CI 验证。

## 7. 下一阶段依赖与后续工作
- 进入 **Phase 6（诚实三模式输入隔离）**：依据 `docs/INPUT_ISOLATION_FEASIBILITY.md` 落地 Mode 3（Read-Only 服务端强制）、Mode 1A/1B（Background Best-Effort 非抢焦点 AX/UIA + 靶向投递与自动提示升格）、Mode 2（Compatible Global 显式指示条 + 本机操作自动礼让守护）。

## 8. Git 状态
- 分支：`feat/easyapp`
- 提交与推送状态：随本归档一并提交至本地 `feat/easyapp` 分支（暂不推送远程）。
