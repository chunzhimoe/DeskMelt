#!/usr/bin/env bash
# Builds EasyApp / DeskMelt for macOS (DeskMeltServer.app and DeskMelt.app with embedded DeskMeltProxy.app),
# runs localization and SwiftPM verification, and packages .zip and .dmg deliverables.
#
# Usage:
#   scripts/build-easyapp-macos.sh [options]
#
# Options:
#   --arch arm64|x86_64|universal   Target architecture (default: universal)
#   --configuration Release|Debug   Xcode build configuration (default: Release)
#   --output-dir <dir>              Output directory (default: dist/easyapp-macos)
#   --skip-tests                    Skip SwiftPM unit tests
#   --ci-skip-video-tests           Skip VideoToolbox hardware tests on virtual CI Macs
#   --with-mcp                      Build and embed universal deskmelt-mcp helper into DeskMelt.app
#   --sign-identity <identity>      Code signing identity (default: unsigned / CODE_SIGNING_ALLOWED=NO)
#   -h, --help                      Show this help message

set -euo pipefail

SCRIPT_DIR="$(cd -P "$(dirname "$0")" >/dev/null 2>&1 && pwd)"
REPO_ROOT="$(cd -P "$SCRIPT_DIR/.." >/dev/null 2>&1 && pwd)"

ARCH="universal"
CONFIGURATION="Release"
OUTPUT_DIR="$REPO_ROOT/dist/easyapp-macos"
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
  --arch arm64|x86_64|universal   Target architecture (default: universal)
  --configuration Release|Debug   Xcode build configuration (default: Release)
  --output-dir <dir>              Output directory (default: dist/easyapp-macos)
  --skip-tests                    Skip `swift test --package-path Packages/DeskMeltKit`
  --ci-skip-video-tests           Skip VideoRoundTripTests & WindowsEncoderFixtureTests (for virtual CI Macs)
  --with-mcp                      Build and embed universal deskmelt-mcp helper (requires rustup targets)
  --sign-identity <identity>      Optional Developer ID / Apple Development signing identity
  -h, --help                      Show this help message

Requirements:
  - Full Xcode.app installed (Command Line Tools alone cannot build .app bundles)
  - xcodegen (`brew install xcodegen`)
  - macOS built-in tools: swift, plutil, ditto, hdiutil, shasum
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

case "$ARCH" in
  arm64|x86_64|universal) ;;
  *) echo "error: --arch must be arm64, x86_64, or universal (got: $ARCH)" >&2; exit 2 ;;
esac

case "$CONFIGURATION" in
  Release|Debug) ;;
  *) echo "error: --configuration must be Release or Debug (got: $CONFIGURATION)" >&2; exit 2 ;;
esac

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "error: scripts/build-easyapp-macos.sh must be run on macOS." >&2
  exit 1
fi

echo "==> [1/6] Preflight checks..."
for tool in swift plutil ditto hdiutil xcode-select; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "error: required macOS tool not found: $tool" >&2
    exit 1
  fi
done

DEVELOPER_DIR_ACTIVE="$(xcode-select -p 2>/dev/null || true)"
if [[ -z "$DEVELOPER_DIR_ACTIVE" || "$DEVELOPER_DIR_ACTIVE" == "/Library/Developer/CommandLineTools"* ]]; then
  cat >&2 <<EOF
error: Full Xcode.app is required to build macOS .app bundles, but active developer dir is:
  ${DEVELOPER_DIR_ACTIVE:-<none>}

Command Line Tools (CLT) alone cannot run xcodebuild for DeskMeltServer / DeskMeltClient.
To fix:
  1. Install Xcode from the Mac App Store (or https://developer.apple.com/xcode/).
  2. Run: sudo xcode-select -s /Applications/Xcode.app/Contents/Developer
  3. Or trigger the GitHub Actions workflow: .github/workflows/easyapp-ci-release.yml
EOF
  exit 1
fi

if ! xcodebuild -version >/dev/null 2>&1; then
  echo "error: xcodebuild failed; verify Xcode installation and license acceptance (sudo xcodebuild -license accept)." >&2
  exit 1
fi

if ! command -v xcodegen >/dev/null 2>&1; then
  echo "error: xcodegen is not installed. Install with: brew install xcodegen" >&2
  exit 1
fi

VERSION="$(sed -n 's/^ *MARKETING_VERSION: *\(.*\)$/\1/p' "$REPO_ROOT/project.yml" | head -n 1)"
if [[ -z "$VERSION" ]]; then
  echo "error: MARKETING_VERSION not found in project.yml" >&2
  exit 1
fi

echo "    Xcode: $(xcodebuild -version | tr '\n' ' ')"
echo "    Version: $VERSION | Arch: $ARCH | Configuration: $CONFIGURATION"

echo "==> [2/6] Validating localization catalogs (plutil -lint)..."
LOCALES_DIR="$REPO_ROOT/Packages/DeskMeltKit/Sources/DMLocalization/Resources"
for locale in en ja zh-Hans; do
  plutil -lint "$LOCALES_DIR/$locale.lproj/Localizable.strings"
done

if [[ "$SKIP_TESTS" -eq 0 ]]; then
  echo "==> [3/6] Running DeskMeltKit SwiftPM tests..."
  SWIFT_TEST_ARGS=(test --package-path "$REPO_ROOT/Packages/DeskMeltKit")
  if [[ "$CI_SKIP_VIDEO_TESTS" -eq 1 ]]; then
    # Hosted virtual Macs lack hardware VideoToolbox encoding/decoding support (matches automated-tests.yml).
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

DERIVED_DATA="${TMPDIR:-/tmp}/easyapp-macos-derived-data-$$"
mkdir -p "$OUTPUT_DIR" "$DERIVED_DATA"
cleanup() {
  rm -rf "$DERIVED_DATA"
}
trap cleanup EXIT

XCODE_ARCH_ARGS=()
case "$ARCH" in
  universal)
    XCODE_ARCH_ARGS=(ONLY_ACTIVE_ARCH=NO ARCHS="arm64 x86_64")
    ;;
  arm64)
    XCODE_ARCH_ARGS=(ONLY_ACTIVE_ARCH=NO ARCHS="arm64")
    ;;
  x86_64)
    XCODE_ARCH_ARGS=(ONLY_ACTIVE_ARCH=NO ARCHS="x86_64")
    ;;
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

echo "==> [5/6] Building DeskMeltServer.app and DeskMelt.app (with embedded DeskMeltProxy.app)..."
# scheme:product — DeskMeltClient builds DeskMelt.app and embeds DeskMeltProxy.app in Contents/Library/Helpers.
for pair in "DeskMeltServer:DeskMeltServer" "DeskMeltClient:DeskMelt"; do
  SCHEME="${pair%%:*}"
  PRODUCT="${pair##*:}"
  echo "    Building scheme $SCHEME -> $PRODUCT.app ($ARCH, $CONFIGURATION)..."
  xcodebuild \
    -project "$REPO_ROOT/DeskMelt.xcodeproj" \
    -scheme "$SCHEME" \
    -configuration "$CONFIGURATION" \
    -destination "generic/platform=macOS" \
    -derivedDataPath "$DERIVED_DATA" \
    "${XCODE_ARCH_ARGS[@]}" \
    "${XCODE_SIGN_ARGS[@]}" \
    build

  BUILT_APP="$DERIVED_DATA/Build/Products/$CONFIGURATION/$PRODUCT.app"
  if [[ ! -d "$BUILT_APP" ]]; then
    echo "error: expected built app not found: $BUILT_APP" >&2
    exit 1
  fi

  DEST_APP="$OUTPUT_DIR/$PRODUCT.app"
  rm -rf "$DEST_APP"
  ditto --norsrc "$BUILT_APP" "$DEST_APP"
done

if [[ ! -d "$OUTPUT_DIR/DeskMelt.app/Contents/Library/Helpers/DeskMeltProxy.app" ]]; then
  echo "warning: DeskMeltProxy.app was not found inside DeskMelt.app/Contents/Library/Helpers" >&2
fi

echo "==> [6/6] Packaging .zip and .dmg deliverables into $OUTPUT_DIR..."
for PRODUCT in DeskMeltServer DeskMelt; do
  APP_PATH="$OUTPUT_DIR/$PRODUCT.app"
  ZIP_PATH="$OUTPUT_DIR/$PRODUCT-$VERSION-macos-$ARCH.zip"
  DMG_PATH="$OUTPUT_DIR/$PRODUCT-$VERSION-macos-$ARCH.dmg"

  rm -f "$ZIP_PATH" "$DMG_PATH"
  ditto -c -k --norsrc --keepParent "$APP_PATH" "$ZIP_PATH"

  DMG_STAGE="$DERIVED_DATA/dmg-$PRODUCT"
  rm -rf "$DMG_STAGE"
  mkdir -p "$DMG_STAGE"
  ditto --norsrc "$APP_PATH" "$DMG_STAGE/$PRODUCT.app"
  ln -s /Applications "$DMG_STAGE/Applications"

  hdiutil create \
    -volname "$PRODUCT $VERSION" \
    -srcfolder "$DMG_STAGE" \
    -ov \
    -format UDZO \
    "$DMG_PATH" >/dev/null
done

(
  cd "$OUTPUT_DIR"
  shasum -a 256 -- *.zip *.dmg > SHA256SUMS.txt
)

echo "==> macOS build complete. Artifacts in $OUTPUT_DIR:"
ls -lh "$OUTPUT_DIR"/*.zip "$OUTPUT_DIR"/*.dmg "$OUTPUT_DIR/SHA256SUMS.txt"
