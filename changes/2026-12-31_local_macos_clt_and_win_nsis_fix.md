# 2026-12-31 构建修复：支持本机 CLT 打包 macOS arm64 `.app` 与修复 Windows `makensis.exe` 路径分隔符

## 1. 修改目标与问题背景
1. **macOS 本机无 Xcode.app 构建能力**：此前仅安装 CommandLineTools 的 Apple Silicon Mac 上因 `DMClientUI` 使用 `@Entry` 宏（依赖 Xcode 独有的 `SwiftUIMacros` 插件）且构建脚本强依赖 `xcodebuild`，无法在本机直接编译打包 `DeskMeltServer.app` / `DeskMelt.app` / `DeskMeltProxy.app`；全量 Release 编译同时暴露出两处 Swift 6 编译期缺陷。
2. **GitHub Actions Windows `makensis.exe` 失败（Run `52934411226`）**：在 Windows 原生构建中，全部 1,399 项 Rust 测试与 4 个 Release `.exe` 均编译通过，但最后 `makensis.exe` 步骤报错 `File: "D:\a\DeskMelt\DeskMelt/packaging/windows/welcome-en-100.bmp" -> no files found.`。

## 2. 已确认的问题根因
1. **Swift CLT 构建阻塞与编译缺陷**：
   - `DMClientUI` 8 个视图文件使用 `@Entry` 宏（共 12 处），在仅装 CLT 的机器上缺少 `SwiftUIMacros` 插件；
   - `L10n.swift` 与 `BrandAppIcon.swift` 直接访问 `Bundle.module`，在非 Xcode 打包的 `.app` 中可能因资源路径位于 `Contents/Resources/` 而崩溃；
   - `AppUpdateController.swift` 无条件 `import Sparkle`，CLT 构建未链接 Sparkle；
   - `Apps/DeskMeltClient/RemoteContentView.swift:800` 的 `caretRectInView()` 为 `private`，导致 `LocalInputMethod.swift:118` 无法访问；
   - `Apps/DeskMeltServer/StreamPipeline.swift:103` 的 `perfAggregator` 在 `init` 闭包捕获前未初始化触发 SIL 确定性初始化报错。
2. **Windows 原生 `makensis.exe` 路径分隔符**：`packaging/windows/deskmelt.nsi` 为兼容 Linux/macOS POSIX `makensis` 书写了 `"${ROOT}/..."` 与 `"${FILES}/..."`；原生 Windows `makensis.exe` 仅按 `\` 切分 `File` 路径，导致把包含 `/` 的后缀误判为文件名。

## 3. 修改文件与核心改动
- `Packages/DeskMeltKit/Sources/DMClientUI/{AddServerView,AppControlsViews,HintCallout,KeyRemapSettingsView,KeyboardIdentificationView,MainView,OneTimeCodeField,WelcomeView}.swift`：将全部 12 处 `@Entry` 替换为 API 100% 等价的标准 Swift 6 `EnvironmentKey` + `EnvironmentValues` 属性。
- `Packages/DeskMeltKit/Sources/DMLocalization/L10n.swift`、`Packages/DeskMeltKit/Sources/DMTheme/BrandAppIcon.swift`：优先从 `Bundle.main.resourceURL` 解析 `.bundle`，找不到再回退 `Bundle.module`。
- `Apps/Shared/AppUpdateController.swift`：使用 `#if canImport(Sparkle)` 保护 Sparkle 依赖，Xcode 构建保持原样，CLT 构建优雅降级。
- `Apps/DeskMeltClient/RemoteContentView.swift`、`Apps/DeskMeltServer/StreamPipeline.swift`：修复上述 2 处真实 Swift 6 编译错误。
- `scripts/build-easyapp-macos.sh`：新增 CLT 自动探测与 `--clt` 模式，直接编译并链接 `DeskMeltKit` + `DeskMeltProxy` + `DeskMeltServer` + `DeskMelt`（支持 `arm64`/`x86_64`/`universal`），生成 `AppIcon.icns`、打包 `Info.plist` / `*.lproj` / 资源 bundle、内嵌 `DeskMeltProxy.app`、由内向外 `codesign --force --deep --sign -` 签名并产出 `.zip` 与 `SHA256SUMS.txt`。
- `scripts/build-easyapp-windows.ps1`：在临时工作目录生成一份将全部 13 处 `"${ROOT}/..."` 与 `"${FILES}/..."` 转为 `\` 且带 UTF-8 BOM 的 `deskmelt.nsi` 副本供原生 `makensis.exe` 使用（保留仓库原 `packaging/windows/deskmelt.nsi` 不动，确保 POSIX 交叉脚本继续兼容）。

## 4. 实际执行的验证命令及结果
1. `swift build --package-path Packages/DeskMeltKit`（含全部 12 个 target 及 `DMClientUI`）：**PASS**
2. `./scripts/build-easyapp-macos.sh --arch arm64`：**PASS**（生成 `dist/easyapp-macos/{DeskMeltServer.app,DeskMelt.app}`、`DeskMeltServer-0.9.3-macos-arm64.zip`、`DeskMelt-0.9.3-macos-arm64.zip`、`SHA256SUMS.txt`）
3. `codesign --verify --deep --strict --verbose=2`（`DeskMeltServer.app`、`DeskMelt.app` 及内嵌 `DeskMeltProxy.app`）：**PASS**（全部 `valid on disk` 且 `satisfies its Designated Requirement`）
4. `python3 scripts/check-logic-parity.py`：**PASS**（`82 entries, 0 errors, 0 warnings`）
5. `python3 scripts/check-android-strings.py`：**PASS**（退出码 0）
6. `bash -n scripts/build-easyapp-macos.sh scripts/build-easyapp-windows-cross.sh`：**PASS**

## 5. Git 状态
- 分支：`feat/easyapp`
- `dist/` 已被 `.gitignore` 忽略，不纳入版本控制；本提交推送至 `origin/feat/easyapp` 以触发 GitHub Actions CI 验证 Windows NSIS 安装器打包。
