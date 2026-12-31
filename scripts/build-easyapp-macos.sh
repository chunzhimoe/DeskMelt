#!/usr/bin/env bash
# Builds EasyApp / DeskMelt for macOS (DeskMeltServer.app and DeskMelt.app with embedded DeskMeltProxy.app),
# runs localization verification, and packages .zip and .dmg deliverables.
#
# Supports BOTH:
#   1. Full Xcode.app + xcodegen (when active developer dir points to Xcode.app)
#   2. Local Command Line Tools (CLT) mode (automatic fallback when Xcode.app is absent, or via --clt)
#
# Usage:
#   scripts/build-easyapp-macos.sh [options]
#
# Options:
#   --arch arm64|x86_64|universal   Target architecture (default: universal with Xcode, host arch with CLT)
#   --configuration Release|Debug   Build configuration (default: Release)
#   --output-dir <dir>              Output directory (default: dist/easyapp-macos)
#   --clt                           Force Command Line Tools build mode even if Xcode.app is installed
#   --skip-tests                    Skip SwiftPM unit tests (always skipped in CLT mode without XCTest/Testing)
#   --ci-skip-video-tests           Skip VideoToolbox hardware tests on virtual CI Macs
#   --with-mcp                      Build and embed deskmelt-mcp helper into DeskMelt.app
#   --sign-identity <identity>      Code signing identity (default: ad-hoc '-' in CLT mode, unsigned in Xcode mode)
#   -h, --help                      Show this help message

set -euo pipefail

SCRIPT_DIR="$(cd -P "$(dirname "$0")" >/dev/null 2>&1 && pwd)"
REPO_ROOT="$(cd -P "$SCRIPT_DIR/.." >/dev/null 2>&1 && pwd)"

ARCH=""
CONFIGURATION="Release"
OUTPUT_DIR="$REPO_ROOT/dist/easyapp-macos"
FORCE_CLT=0
SKIP_TESTS=0
CI_SKIP_VIDEO_TESTS=0
WITH_MCP=0
SIGN_IDENTITY=""

usage() {
  cat <<'EOF'
EasyApp / DeskMelt macOS Build Script

Usage:
  scripts/build-easyapp-macos.sh [options]

Options:
  --arch arm64|x86_64|universal   Target architecture (default: universal with Xcode, host arch with CLT)
  --configuration Release|Debug   Build configuration (default: Release)
  --output-dir <dir>              Output directory (default: dist/easyapp-macos)
  --clt                           Force Command Line Tools build mode (no Xcode.app required)
  --skip-tests                    Skip `swift test --package-path Packages/DeskMeltKit`
  --ci-skip-video-tests           Skip VideoRoundTripTests & WindowsEncoderFixtureTests (for virtual CI Macs)
  --with-mcp                      Build and embed deskmelt-mcp helper (requires Rust toolchain)
  --sign-identity <identity>      Optional Developer ID / Apple Development signing identity (default: '-' ad-hoc in CLT mode)
  -h, --help                      Show this help message

Requirements:
  - macOS 15+ with either:
      * Full Xcode.app + xcodegen, OR
      * Apple Command Line Tools (`xcode-select --install`, Swift 6.0+)
  - Built-in macOS tools: swift, swiftc, plutil, codesign, sips, iconutil, ditto, hdiutil, shasum
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --arch)
      [[ $# -ge 2 ]] || { echo "error: --arch requires a value" >&2; exit 2; }
      ARCH="$2"
      shift 2
      ;;
    --configuration)
      [[ $# -ge 2 ]] || { echo "error: --configuration requires a value" >&2; exit 2; }
      CONFIGURATION="$2"
      shift 2
      ;;
    --output-dir)
      [[ $# -ge 2 ]] || { echo "error: --output-dir requires a value" >&2; exit 2; }
      OUTPUT_DIR="$2"
      shift 2
      ;;
    --clt)
      FORCE_CLT=1
      shift
      ;;
    --skip-tests)
      SKIP_TESTS=1
      shift
      ;;
    --ci-skip-video-tests)
      CI_SKIP_VIDEO_TESTS=1
      shift
      ;;
    --with-mcp)
      WITH_MCP=1
      shift
      ;;
    --sign-identity)
      [[ $# -ge 2 ]] || { echo "error: --sign-identity requires a value" >&2; exit 2; }
      SIGN_IDENTITY="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

case "$CONFIGURATION" in
  Release|Debug) ;;
  *) echo "error: --configuration must be Release or Debug (got: $CONFIGURATION)" >&2; exit 2 ;;
esac

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "error: scripts/build-easyapp-macos.sh must be run on macOS." >&2
  exit 1
fi

HOST_ARCH="$(uname -m)"
DEVELOPER_DIR_ACTIVE="$(xcode-select -p 2>/dev/null || true)"
USE_CLT=0
if [[ "$FORCE_CLT" -eq 1 ]]; then
  USE_CLT=1
elif [[ -z "$DEVELOPER_DIR_ACTIVE" || "$DEVELOPER_DIR_ACTIVE" == "/Library/Developer/CommandLineTools"* ]]; then
  USE_CLT=1
elif ! xcodebuild -version >/dev/null 2>&1 || ! command -v xcodegen >/dev/null 2>&1; then
  USE_CLT=1
fi

if [[ -z "$ARCH" ]]; then
  if [[ "$USE_CLT" -eq 1 ]]; then
    ARCH="$HOST_ARCH"
  else
    ARCH="universal"
  fi
fi

case "$ARCH" in
  arm64|x86_64|universal) ;;
  *) echo "error: --arch must be arm64, x86_64, or universal (got: $ARCH)" >&2; exit 2 ;;
esac

echo "==> [1/6] Preflight checks..."
for tool in swift swiftc plutil codesign ditto shasum; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "error: required macOS tool not found: $tool" >&2
    exit 1
  fi
done

VERSION="$(sed -n 's/^ *MARKETING_VERSION: *\(.*\)$/\1/p' "$REPO_ROOT/project.yml" | head -n 1)"
BUILD_NUMBER="$(sed -n 's/^ *CURRENT_PROJECT_VERSION: *\(.*\)$/\1/p' "$REPO_ROOT/project.yml" | head -n 1)"
BUILD_NUMBER="${BUILD_NUMBER:-1}"
if [[ -z "$VERSION" ]]; then
  echo "error: MARKETING_VERSION not found in project.yml" >&2
  exit 1
fi

if [[ "$USE_CLT" -eq 1 ]]; then
  echo "    Mode: Command Line Tools (local CLT bundler)"
  echo "    Swift: $(swift --version | head -n 1)"
else
  echo "    Mode: Full Xcode ($(xcodebuild -version | tr '\n' ' '))"
fi
echo "    Version: $VERSION ($BUILD_NUMBER) | Arch: $ARCH | Configuration: $CONFIGURATION"

echo "==> [2/6] Validating localization catalogs (plutil -lint)..."
LOCALES_DIR="$REPO_ROOT/Packages/DeskMeltKit/Sources/DMLocalization/Resources"
for locale in en ja zh-Hans; do
  plutil -lint "$LOCALES_DIR/$locale.lproj/Localizable.strings"
done

WORK_DIR="${TMPDIR:-/tmp}/easyapp-macos-build-$$"
mkdir -p "$OUTPUT_DIR" "$WORK_DIR"
cleanup() {
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT

generate_icns() {
  local src_png="$1"
  local out_icns="$2"
  if command -v sips >/dev/null 2>&1 && [[ -f "$src_png" ]]; then
    sips -s format icns "$src_png" --out "$out_icns" >/dev/null
  fi
}

render_info_plist() {
  local src_plist="$1"
  local dst_plist="$2"
  local exec_name="$3"
  local bundle_id="$4"
  local product_name="$5"
  local include_icon="$6"

  sed \
    -e "s/\$(DEVELOPMENT_LANGUAGE)/en/g" \
    -e "s/\$(EXECUTABLE_NAME)/$exec_name/g" \
    -e "s/\$(PRODUCT_BUNDLE_IDENTIFIER)/$bundle_id/g" \
    -e "s/\$(PRODUCT_NAME)/$product_name/g" \
    -e "s/\$(MARKETING_VERSION)/$VERSION/g" \
    -e "s/\$(CURRENT_PROJECT_VERSION)/$BUILD_NUMBER/g" \
    "$src_plist" > "$dst_plist"

  /usr/libexec/PlistBuddy -c "Delete :LSMinimumSystemVersion" "$dst_plist" >/dev/null 2>&1 || true
  /usr/libexec/PlistBuddy -c "Add :LSMinimumSystemVersion string 15.0" "$dst_plist"

  if /usr/libexec/PlistBuddy -c "Print :CFBundleLocalizations" "$dst_plist" >/dev/null 2>&1; then
    /usr/libexec/PlistBuddy -c "Delete :CFBundleLocalizations" "$dst_plist"
    /usr/libexec/PlistBuddy -c "Add :CFBundleLocalizations array" "$dst_plist"
    /usr/libexec/PlistBuddy -c "Add :CFBundleLocalizations:0 string en" "$dst_plist"
    /usr/libexec/PlistBuddy -c "Add :CFBundleLocalizations:1 string ja" "$dst_plist"
    /usr/libexec/PlistBuddy -c "Add :CFBundleLocalizations:2 string zh-Hans" "$dst_plist"
  fi

  if [[ "$include_icon" -eq 1 ]]; then
    /usr/libexec/PlistBuddy -c "Delete :CFBundleIconFile" "$dst_plist" >/dev/null 2>&1 || true
    /usr/libexec/PlistBuddy -c "Add :CFBundleIconFile string AppIcon" "$dst_plist"
  fi

  plutil -lint "$dst_plist" >/dev/null
}

build_clt_slice() {
  local slice_arch="$1"
  local swift_cfg="release"
  local opt_flag="-O"
  if [[ "$CONFIGURATION" == "Debug" ]]; then
    swift_cfg="debug"
    opt_flag="-Onone"
  fi

  local scratch_dir="${EASYAPP_MACOS_SCRATCH_DIR:-${TMPDIR:-/tmp}/easyapp-macos-swiftpm-cache-$slice_arch}"
  local module_cache="${TMPDIR:-/tmp}/easyapp-clang-module-cache"
  mkdir -p "$scratch_dir" "$module_cache"

  echo "    [CLT/$slice_arch] Building DeskMeltKit ($swift_cfg)..."
  CLANG_MODULE_CACHE_PATH="$module_cache" TMPDIR="${TMPDIR:-/tmp}" \
    swift build \
      --package-path "$REPO_ROOT/Packages/DeskMeltKit" \
      --configuration "$swift_cfg" \
      --arch "$slice_arch" \
      --disable-sandbox \
      --scratch-path "$scratch_dir"

  local build_dir="$scratch_dir/${slice_arch}-apple-macosx/${swift_cfg}"
  local modules_dir="$build_dir/Modules"
  local objc_modulemap="$build_dir/DMAudioObjC.build/module.modulemap"
  local target_triple="${slice_arch}-apple-macosx15.0"
  local slice_bin_dir="$WORK_DIR/bin-$slice_arch"
  mkdir -p "$slice_bin_dir"

  # Collect object files for each DeskMeltKit module into static archives for fast, clean linking.
  local lib_dir="$WORK_DIR/libs-$slice_arch"
  mkdir -p "$lib_dir"
  for mod in DMInput DMProtocol DMTransport DMVideo DMAudio DMAudioObjC DMGamepad DMFileTransfer DMLocalization DMTheme DMSettingsPictures DMClient DMClientUI; do
    if ls "$build_dir/${mod}.build"/*.o >/dev/null 2>&1; then
      ar rcs "$lib_dir/lib${mod}.a" "$build_dir/${mod}.build"/*.o
    fi
  done

  echo "    [CLT/$slice_arch] Compiling DeskMeltProxy..."
  CLANG_MODULE_CACHE_PATH="$module_cache" \
    swiftc \
      -swift-version 6 \
      "$opt_flag" \
      -target "$target_triple" \
      -I "$modules_dir" \
      "$REPO_ROOT/Apps/DeskMeltProxy"/*.swift \
      "$REPO_ROOT/Apps/ProxyShared"/*.swift \
      "$lib_dir/libDMProtocol.a" \
      "$lib_dir/libDMInput.a" \
      -framework AppKit \
      -framework Foundation \
      -o "$slice_bin_dir/DeskMeltProxy"

  echo "    [CLT/$slice_arch] Compiling DeskMeltServer..."
  CLANG_MODULE_CACHE_PATH="$module_cache" \
    swiftc \
      -parse-as-library \
      -swift-version 6 \
      "$opt_flag" \
      -target "$target_triple" \
      -I "$modules_dir" \
      "$REPO_ROOT/Apps/DeskMeltServer"/*.swift \
      "$REPO_ROOT/Apps/Shared"/*.swift \
      "$lib_dir/libDMSettingsPictures.a" \
      "$lib_dir/libDMTheme.a" \
      "$lib_dir/libDMLocalization.a" \
      "$lib_dir/libDMFileTransfer.a" \
      "$lib_dir/libDMAudio.a" \
      "$lib_dir/libDMVideo.a" \
      "$lib_dir/libDMTransport.a" \
      "$lib_dir/libDMProtocol.a" \
      "$lib_dir/libDMInput.a" \
      -framework AppKit \
      -framework ApplicationServices \
      -framework AudioToolbox \
      -framework AVFoundation \
      -framework Carbon \
      -framework Combine \
      -framework CoreAudio \
      -framework CoreGraphics \
      -framework CoreImage \
      -framework CoreMedia \
      -framework CoreVideo \
      -framework Foundation \
      -framework ImageIO \
      -framework IOKit \
      -framework Metal \
      -framework Network \
      -framework ScreenCaptureKit \
      -framework Security \
      -framework ServiceManagement \
      -framework SwiftUI \
      -framework UniformTypeIdentifiers \
      -framework VideoToolbox \
      -o "$slice_bin_dir/DeskMeltServer"

  echo "    [CLT/$slice_arch] Compiling DeskMelt (Client)..."
  CLANG_MODULE_CACHE_PATH="$module_cache" \
    swiftc \
      -parse-as-library \
      -swift-version 6 \
      "$opt_flag" \
      -target "$target_triple" \
      -I "$modules_dir" \
      -Xcc -fmodule-map-file="$objc_modulemap" \
      "$REPO_ROOT/Apps/DeskMeltClient"/*.swift \
      "$REPO_ROOT/Apps/Shared"/*.swift \
      "$REPO_ROOT/Apps/ProxyShared"/*.swift \
      "$lib_dir/libDMClientUI.a" \
      "$lib_dir/libDMClient.a" \
      "$lib_dir/libDMSettingsPictures.a" \
      "$lib_dir/libDMTheme.a" \
      "$lib_dir/libDMLocalization.a" \
      "$lib_dir/libDMFileTransfer.a" \
      "$lib_dir/libDMGamepad.a" \
      "$lib_dir/libDMAudio.a" \
      "$lib_dir/libDMAudioObjC.a" \
      "$lib_dir/libDMVideo.a" \
      "$lib_dir/libDMTransport.a" \
      "$lib_dir/libDMProtocol.a" \
      "$lib_dir/libDMInput.a" \
      -framework AppKit \
      -framework ApplicationServices \
      -framework AudioToolbox \
      -framework AVFoundation \
      -framework Carbon \
      -framework Combine \
      -framework CoreAudio \
      -framework CoreGraphics \
      -framework CoreImage \
      -framework CoreMedia \
      -framework CoreVideo \
      -framework Foundation \
      -framework GameController \
      -framework ImageIO \
      -framework IOKit \
      -framework Metal \
      -framework Network \
      -framework QuartzCore \
      -framework Security \
      -framework SwiftUI \
      -framework UniformTypeIdentifiers \
      -framework UserNotifications \
      -framework VideoToolbox \
      -o "$slice_bin_dir/DeskMelt"

  # Record where SwiftPM placed the resource bundles (identical across slices).
  printf '%s\n' "$build_dir" > "$WORK_DIR/resource_build_dir.txt"
}

if [[ "$USE_CLT" -eq 1 ]]; then
  echo "==> [3/6] CLT mode: skipping XCTest/SwiftTesting (requires Xcode.app); DeskMeltKit compiles with Swift 6 strict checks."
  echo "==> [4/6] Building DeskMeltKit and native macOS executables ($ARCH, $CONFIGURATION)..."

  SLICES=()
  if [[ "$ARCH" == "universal" ]]; then
    SLICES=(arm64 x86_64)
  else
    SLICES=("$ARCH")
  fi

  for slice in "${SLICES[@]}"; do
    build_clt_slice "$slice"
  done

  FINAL_BIN_DIR="$WORK_DIR/bin-final"
  mkdir -p "$FINAL_BIN_DIR"
  for bin_name in DeskMeltProxy DeskMeltServer DeskMelt; do
    if [[ "${#SLICES[@]}" -eq 2 ]]; then
      lipo -create \
        "$WORK_DIR/bin-arm64/$bin_name" \
        "$WORK_DIR/bin-x86_64/$bin_name" \
        -output "$FINAL_BIN_DIR/$bin_name"
    else
      cp -f "$WORK_DIR/bin-${SLICES[0]}/$bin_name" "$FINAL_BIN_DIR/$bin_name"
    fi
    chmod +x "$FINAL_BIN_DIR/$bin_name"
  done

  RESOURCE_BUILD_DIR="$(cat "$WORK_DIR/resource_build_dir.txt")"
  ICON_PNG="$REPO_ROOT/images/deskmelt.icon/Assets/deskmelt.png"
  SQUARE_ICON_PNG="$REPO_ROOT/Packages/DeskMeltKit/Sources/DMTheme/Resources/BrandAppIcon.png"
  ICON_ICNS="$WORK_DIR/AppIcon.icns"
  if [[ -f "$SQUARE_ICON_PNG" ]]; then
    generate_icns "$SQUARE_ICON_PNG" "$ICON_ICNS"
  else
    generate_icns "$ICON_PNG" "$ICON_ICNS"
  fi

  echo "==> [5/6] Assembling and signing DeskMeltProxy.app, DeskMeltServer.app, and DeskMelt.app..."
  SIGN_ID="${SIGN_IDENTITY:--}"

  # 1) DeskMeltProxy.app (embedded inside DeskMelt.app/Contents/Library/Helpers)
  PROXY_APP="$WORK_DIR/DeskMeltProxy.app"
  rm -rf "$PROXY_APP"
  mkdir -p "$PROXY_APP/Contents/MacOS" "$PROXY_APP/Contents/Resources"
  cp -f "$FINAL_BIN_DIR/DeskMeltProxy" "$PROXY_APP/Contents/MacOS/DeskMeltProxy"
  printf 'APPL????' > "$PROXY_APP/Contents/PkgInfo"
  render_info_plist \
    "$REPO_ROOT/Apps/DeskMeltProxy/Info.plist" \
    "$PROXY_APP/Contents/Info.plist" \
    "DeskMeltProxy" \
    "com.dmng.deskmelt.DeskMeltProxy" \
    "DeskMelt Proxy" \
    0
  codesign --force --sign "$SIGN_ID" "$PROXY_APP"

  # 2) DeskMeltServer.app
  SERVER_APP="$OUTPUT_DIR/DeskMeltServer.app"
  rm -rf "$SERVER_APP"
  mkdir -p "$SERVER_APP/Contents/MacOS" "$SERVER_APP/Contents/Resources"
  cp -f "$FINAL_BIN_DIR/DeskMeltServer" "$SERVER_APP/Contents/MacOS/DeskMeltServer"
  printf 'APPL????' > "$SERVER_APP/Contents/PkgInfo"
  render_info_plist \
    "$REPO_ROOT/Apps/DeskMeltServer/Info.plist" \
    "$SERVER_APP/Contents/Info.plist" \
    "DeskMeltServer" \
    "com.dmng.deskmelt.DeskMeltServer" \
    "DeskMeltServer" \
    1
  [[ -f "$ICON_ICNS" ]] && cp -f "$ICON_ICNS" "$SERVER_APP/Contents/Resources/AppIcon.icns"
  for bundle_name in DeskMeltKit_DMLocalization.bundle DeskMeltKit_DMTheme.bundle; do
    if [[ -d "$RESOURCE_BUILD_DIR/$bundle_name" ]]; then
      ditto --norsrc "$RESOURCE_BUILD_DIR/$bundle_name" "$SERVER_APP/Contents/Resources/$bundle_name"
    fi
  done
  for lproj in en.lproj ja.lproj zh-Hans.lproj; do
    if [[ -d "$REPO_ROOT/Apps/DeskMeltServer/$lproj" ]]; then
      ditto --norsrc "$REPO_ROOT/Apps/DeskMeltServer/$lproj" "$SERVER_APP/Contents/Resources/$lproj"
    fi
  done
  codesign --force --deep --sign "$SIGN_ID" "$SERVER_APP"
  codesign --verify --deep --strict "$SERVER_APP"

  # 3) DeskMelt.app (Client) with embedded DeskMeltProxy.app
  CLIENT_APP="$OUTPUT_DIR/DeskMelt.app"
  rm -rf "$CLIENT_APP"
  mkdir -p "$CLIENT_APP/Contents/MacOS" "$CLIENT_APP/Contents/Resources" "$CLIENT_APP/Contents/Library/Helpers"
  cp -f "$FINAL_BIN_DIR/DeskMelt" "$CLIENT_APP/Contents/MacOS/DeskMelt"
  printf 'APPL????' > "$CLIENT_APP/Contents/PkgInfo"
  render_info_plist \
    "$REPO_ROOT/Apps/DeskMeltClient/Info.plist" \
    "$CLIENT_APP/Contents/Info.plist" \
    "DeskMelt" \
    "com.dmng.deskmelt.DeskMeltClient" \
    "DeskMelt" \
    1
  [[ -f "$ICON_ICNS" ]] && cp -f "$ICON_ICNS" "$CLIENT_APP/Contents/Resources/AppIcon.icns"
  [[ -f "$ICON_PNG" ]] && cp -f "$ICON_PNG" "$CLIENT_APP/Contents/Resources/ProxyBadge.png"
  for bundle_name in DeskMeltKit_DMLocalization.bundle DeskMeltKit_DMTheme.bundle; do
    if [[ -d "$RESOURCE_BUILD_DIR/$bundle_name" ]]; then
      ditto --norsrc "$RESOURCE_BUILD_DIR/$bundle_name" "$CLIENT_APP/Contents/Resources/$bundle_name"
    fi
  done
  for lproj in en.lproj ja.lproj zh-Hans.lproj; do
    if [[ -d "$REPO_ROOT/Apps/DeskMeltClient/$lproj" ]]; then
      ditto --norsrc "$REPO_ROOT/Apps/DeskMeltClient/$lproj" "$CLIENT_APP/Contents/Resources/$lproj"
    fi
  done
  ditto --norsrc "$PROXY_APP" "$CLIENT_APP/Contents/Library/Helpers/DeskMeltProxy.app"

  if [[ "$WITH_MCP" -eq 1 ]]; then
    echo "    Building deskmelt-mcp helper..."
    MCP_PROFILE="release"
    [[ "$CONFIGURATION" == "Debug" ]] && MCP_PROFILE="debug"
    DESKMELT_MCP_BINARY="$(zsh "$REPO_ROOT/scripts/build-mcp-mac.sh" "$MCP_PROFILE")"
    mkdir -p "$CLIENT_APP/Contents/Helpers"
    cp -f "$DESKMELT_MCP_BINARY" "$CLIENT_APP/Contents/Helpers/deskmelt-mcp"
    codesign --force --sign "$SIGN_ID" "$CLIENT_APP/Contents/Helpers/deskmelt-mcp"
  fi

  codesign --force --deep --sign "$SIGN_ID" "$CLIENT_APP"
  codesign --verify --deep --strict "$CLIENT_APP"
else
  if [[ "$SKIP_TESTS" -eq 0 ]]; then
    echo "==> [3/6] Running DeskMeltKit SwiftPM tests..."
    SWIFT_TEST_ARGS=(test --package-path "$REPO_ROOT/Packages/DeskMeltKit")
    if [[ "$CI_SKIP_VIDEO_TESTS" -eq 1 ]]; then
      SWIFT_TEST_ARGS+=(--skip VideoRoundTripTests --skip WindowsEncoderFixtureTests)
    fi
    swift "${SWIFT_TEST_ARGS[@]}"
  else
    echo "==> [3/6] Skipping SwiftPM tests (--skip-tests)."
  fi

  if [[ "$WITH_MCP" -eq 1 ]]; then
    echo "==> Building universal deskmelt-mcp helper..."
    MCP_PROFILE="release"
    [[ "$CONFIGURATION" == "Debug" ]] && MCP_PROFILE="debug"
    DESKMELT_MCP_BINARY="$(zsh "$REPO_ROOT/scripts/build-mcp-mac.sh" "$MCP_PROFILE")"
    export DESKMELT_MCP_BINARY
    echo "    Embedded MCP helper: $DESKMELT_MCP_BINARY"
  fi

  echo "==> [4/6] Generating DeskMelt.xcodeproj via xcodegen..."
  (cd "$REPO_ROOT" && xcodegen generate --spec "$REPO_ROOT/project.yml" --quiet)

  XCODE_ARCH_ARGS=()
  case "$ARCH" in
    universal) XCODE_ARCH_ARGS=(ONLY_ACTIVE_ARCH=NO ARCHS="arm64 x86_64") ;;
    arm64)     XCODE_ARCH_ARGS=(ONLY_ACTIVE_ARCH=NO ARCHS="arm64") ;;
    x86_64)    XCODE_ARCH_ARGS=(ONLY_ACTIVE_ARCH=NO ARCHS="x86_64") ;;
  esac

  XCODE_SIGN_ARGS=()
  if [[ -n "$SIGN_IDENTITY" ]]; then
    XCODE_SIGN_ARGS=(
      CODE_SIGN_STYLE=Manual
      CODE_SIGN_IDENTITY="$SIGN_IDENTITY"
      PROVISIONING_PROFILE_SPECIFIER=
      CODE_SIGN_INJECT_BASE_ENTITLEMENTS=NO
      OTHER_CODE_SIGN_FLAGS=--timestamp
    )
  else
    XCODE_SIGN_ARGS=(CODE_SIGNING_ALLOWED=NO)
  fi

  echo "==> [5/6] Building DeskMeltServer.app and DeskMelt.app via xcodebuild..."
  for pair in "DeskMeltServer:DeskMeltServer" "DeskMeltClient:DeskMelt"; do
    SCHEME="${pair%%:*}"
    PRODUCT="${pair##*:}"
    echo "    Building scheme $SCHEME -> $PRODUCT.app ($ARCH, $CONFIGURATION)..."
    xcodebuild \
      -project "$REPO_ROOT/DeskMelt.xcodeproj" \
      -scheme "$SCHEME" \
      -configuration "$CONFIGURATION" \
      -destination "generic/platform=macOS" \
      -derivedDataPath "$WORK_DIR/DerivedData" \
      "${XCODE_ARCH_ARGS[@]}" \
      "${XCODE_SIGN_ARGS[@]}" \
      build

    BUILT_APP="$WORK_DIR/DerivedData/Build/Products/$CONFIGURATION/$PRODUCT.app"
    if [[ ! -d "$BUILT_APP" ]]; then
      echo "error: expected built app not found: $BUILT_APP" >&2
      exit 1
    fi
    rm -rf "$OUTPUT_DIR/$PRODUCT.app"
    ditto --norsrc "$BUILT_APP" "$OUTPUT_DIR/$PRODUCT.app"
  done
fi

if [[ ! -d "$OUTPUT_DIR/DeskMelt.app/Contents/Library/Helpers/DeskMeltProxy.app" ]]; then
  echo "error: DeskMeltProxy.app was not embedded inside DeskMelt.app/Contents/Library/Helpers" >&2
  exit 1
fi

echo "==> [6/6] Packaging .zip and .dmg deliverables into $OUTPUT_DIR..."
PACKAGED_FILES=()
for PRODUCT in DeskMeltServer DeskMelt; do
  APP_PATH="$OUTPUT_DIR/$PRODUCT.app"
  ZIP_PATH="$OUTPUT_DIR/$PRODUCT-$VERSION-macos-$ARCH.zip"
  DMG_PATH="$OUTPUT_DIR/$PRODUCT-$VERSION-macos-$ARCH.dmg"

  rm -f "$ZIP_PATH" "$DMG_PATH"
  ditto -c -k --norsrc --keepParent "$APP_PATH" "$ZIP_PATH"
  PACKAGED_FILES+=("$(basename "$ZIP_PATH")")

  if command -v hdiutil >/dev/null 2>&1; then
    DMG_STAGE="$WORK_DIR/dmg-$PRODUCT"
    rm -rf "$DMG_STAGE"
    mkdir -p "$DMG_STAGE"
    ditto --norsrc "$APP_PATH" "$DMG_STAGE/$PRODUCT.app"
    ln -s /Applications "$DMG_STAGE/Applications"

    if hdiutil create \
      -volname "$PRODUCT $VERSION" \
      -srcfolder "$DMG_STAGE" \
      -ov \
      -format UDZO \
      "$DMG_PATH" >/dev/null 2>&1; then
      PACKAGED_FILES+=("$(basename "$DMG_PATH")")
    else
      echo "    warning: hdiutil could not create $DMG_PATH in this environment; .app and .zip are ready." >&2
      rm -f "$DMG_PATH"
    fi
  fi
done

(
  cd "$OUTPUT_DIR"
  shasum -a 256 -- "${PACKAGED_FILES[@]}" > SHA256SUMS.txt
)

echo "==> macOS build complete. Artifacts in $OUTPUT_DIR:"
ls -lh "$OUTPUT_DIR"
