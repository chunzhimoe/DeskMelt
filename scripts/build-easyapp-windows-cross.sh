#!/usr/bin/env bash
# Cross-builds EasyApp / DeskMelt Windows x64 binaries (x86_64-pc-windows-gnu via MinGW-w64)
# and optional NSIS installers from Linux or macOS hosts, reusing scripts/build-paths.py
# and scripts/build-windows-installer.sh.
#
# Usage:
#   scripts/build-easyapp-windows-cross.sh [options]
#
# Options:
#   --profile release|debug    Cargo build profile (default: release)
#   --output-dir <dir>         Output directory (default: dist/easyapp-windows-cross)
#   --skip-tests               Skip host-side `cargo test --workspace --locked`
#   --skip-installer           Skip NSIS installer packaging even if makensis is installed
#   -h, --help                 Show this help message

set -euo pipefail

SCRIPT_DIR="$(cd -P "$(dirname "$0")" >/dev/null 2>&1 && pwd)"
REPO_ROOT="$(cd -P "$SCRIPT_DIR/.." >/dev/null 2>&1 && pwd)"
RUST_DIR="$REPO_ROOT/Apps/DeskMeltRust"
TARGET="x86_64-pc-windows-gnu"

PROFILE="release"
OUTPUT_DIR="$REPO_ROOT/dist/easyapp-windows-cross"
SKIP_TESTS=0
SKIP_INSTALLER=0

usage() {
  cat <<'EOF'
EasyApp / DeskMelt Windows Cross-Build Script (Linux / macOS -> Windows x64)

Usage:
  scripts/build-easyapp-windows-cross.sh [options]

Options:
  --profile release|debug    Cargo build profile (default: release)
  --output-dir <dir>         Output directory (default: dist/easyapp-windows-cross)
  --skip-tests               Skip host-side `cargo test --workspace --locked`
  --skip-installer           Skip NSIS installer generation (portable .zip archives only)
  -h, --help                 Show this help message

Prerequisites:
  macOS:
    brew install rustup mingw-w64 makensis
    rustup target add x86_64-pc-windows-gnu
  Ubuntu / Debian:
    sudo apt-get install -y gcc-mingw-w64-x86-64 binutils-mingw-w64-x86-64 nsis zip
    rustup target add x86_64-pc-windows-gnu
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --profile)
      [[ $# -ge 2 ]] || { echo "error: --profile requires a value" >&2; exit 2; }
      PROFILE="$2"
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
    --skip-installer)
      SKIP_INSTALLER=1
      shift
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

case "$PROFILE" in
  release|debug) ;;
  *) echo "error: --profile must be release or debug (got: $PROFILE)" >&2; exit 2 ;;
esac

# Prefer rustup's toolchain over Homebrew's rustc on macOS (matches scripts/build-windows.sh).
if [[ -d /opt/homebrew/opt/rustup/bin ]]; then
  export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
fi

echo "==> [1/6] Preflight checks..."
for tool in cargo rustup python3; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "error: required tool not found: $tool" >&2
    exit 1
  fi
done

if ! command -v x86_64-w64-mingw32-gcc >/dev/null 2>&1; then
  cat >&2 <<'EOF'
error: MinGW-w64 cross-compiler (x86_64-w64-mingw32-gcc) is not installed.
Install with:
  macOS:          brew install mingw-w64
  Ubuntu/Debian:  sudo apt-get install -y gcc-mingw-w64-x86-64 binutils-mingw-w64-x86-64
EOF
  exit 1
fi

if ! rustup target list --installed | grep -qx "$TARGET"; then
  echo "error: Rust target '$TARGET' is not installed. Run: rustup target add $TARGET" >&2
  exit 1
fi

HAS_MAKENSIS=0
if command -v makensis >/dev/null 2>&1; then
  HAS_MAKENSIS=1
  echo "    NSIS: $(command -v makensis)"
else
  echo "    NSIS: not found (portable .zip archives will still be created; install 'makensis'/'nsis' for .exe installers)."
fi

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$RUST_DIR/Cargo.toml" | head -n 1)"
if [[ -z "$VERSION" ]]; then
  echo "error: workspace version not found in $RUST_DIR/Cargo.toml" >&2
  exit 1
fi
echo "    Version: $VERSION | Target: $TARGET | Profile: $PROFILE"

if [[ "$SKIP_TESTS" -eq 0 ]]; then
  echo "==> [2/6] Running host-side Rust workspace tests..."
  (cd "$RUST_DIR" && cargo test --workspace --locked)
else
  echo "==> [2/6] Skipping host-side Rust tests (--skip-tests)."
fi

echo "==> [3/6] Cross-compiling Windows x64 executables ($TARGET)..."
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
EXEC_DIR="$OUTPUT_DIR/executables"
mkdir -p "$OUTPUT_DIR" "$EXEC_DIR"

CARGO_PROFILE_FLAGS=()
[[ "$PROFILE" == "release" ]] && CARGO_PROFILE_FLAGS+=(--release)

for product in \
  "deskmelt-server-win:deskmelt-server" \
  "deskmelt-client-win:deskmelt" \
  "deskmelt-input-service:deskmelt-input-service" \
  "deskmelt-mcp:deskmelt-mcp"; do
  PACKAGE="${product%%:*}"
  BINARY="${product##*:}"
  echo "    Building $PACKAGE -> $BINARY.exe..."
  (
    cd "$RUST_DIR"
    python3 "$REPO_ROOT/scripts/build-paths.py" rust -- \
      cargo build --locked "${CARGO_PROFILE_FLAGS[@]}" --target "$TARGET" -p "$PACKAGE" --bin "$BINARY"
  )
  BUILT_BIN="${CARGO_TARGET_DIR:-$RUST_DIR/target}/$TARGET/$PROFILE/$BINARY.exe"
  if [[ ! -f "$BUILT_BIN" ]]; then
    echo "error: expected binary not found: $BUILT_BIN" >&2
    exit 1
  fi
  if [[ "$PROFILE" == "release" ]]; then
    python3 "$REPO_ROOT/scripts/build-paths.py" check "$BUILT_BIN"
  fi
  cp -f "$BUILT_BIN" "$EXEC_DIR/$BINARY.exe"
done

echo "==> [4/6] Packaging portable .zip archives..."
package_zip() {
  local archive_name="$1"
  shift
  local stage
  stage="$(mktemp -d)"
  for exe in "$@"; do
    cp -f "$EXEC_DIR/$exe" "$stage/$exe"
  done
  cp -f "$REPO_ROOT/LICENSE" "$stage/LICENSE.txt"
  cp -f "$REPO_ROOT/THIRD_PARTY_NOTICES.md" "$stage/THIRD_PARTY_NOTICES.md"

  local dest_zip="$OUTPUT_DIR/$archive_name"
  rm -f "$dest_zip"
  if command -v zip >/dev/null 2>&1; then
    (cd "$stage" && zip -q -r "$dest_zip" .)
  elif command -v ditto >/dev/null 2>&1; then
    ditto -c -k --norsrc "$stage" "$dest_zip"
  else
    echo "error: neither 'zip' nor 'ditto' is available to create $dest_zip" >&2
    rm -rf "$stage"
    exit 1
  fi
  rm -rf "$stage"
  echo "    Created $dest_zip"
}

package_zip "EasyApp-DeskMelt-Server-$VERSION-windows-x64-portable.zip" \
  deskmelt-server.exe deskmelt-input-service.exe
package_zip "EasyApp-DeskMelt-Client-$VERSION-windows-x64-portable.zip" \
  deskmelt.exe deskmelt-mcp.exe
package_zip "EasyApp-DeskMelt-All-$VERSION-windows-x64-portable.zip" \
  deskmelt-server.exe deskmelt-input-service.exe deskmelt.exe deskmelt-mcp.exe

if [[ "$SKIP_INSTALLER" -eq 0 && "$HAS_MAKENSIS" -eq 1 ]]; then
  echo "==> [5/6] Building NSIS installers via scripts/build-windows-installer.sh..."
  "$REPO_ROOT/scripts/build-windows-installer.sh" server "$EXEC_DIR" \
    "$OUTPUT_DIR/DeskMelt-Server-$VERSION-windows-x64-setup.exe"
  "$REPO_ROOT/scripts/build-windows-installer.sh" client "$EXEC_DIR" \
    "$OUTPUT_DIR/DeskMelt-$VERSION-windows-x64-setup.exe"
else
  echo "==> [5/6] Skipping NSIS installers (makensis not installed or --skip-installer set)."
fi

echo "==> [6/6] Writing SHA256SUMS.txt..."
(
  cd "$OUTPUT_DIR"
  shopt -s nullglob
  checksum_targets=( *.zip *.exe )
  if [[ ${#checksum_targets[@]} -gt 0 ]]; then
    if command -v sha256sum >/dev/null 2>&1; then
      sha256sum -- "${checksum_targets[@]}" > SHA256SUMS.txt
    else
      shasum -a 256 -- "${checksum_targets[@]}" > SHA256SUMS.txt
    fi
  fi
)

echo "==> Cross-build complete. Artifacts in $OUTPUT_DIR:"
ls -lh "$OUTPUT_DIR"
