#!/usr/bin/env bash
# 构建终端 macOS 包。每次在新 staging 目录工作，避免覆盖运行中的应用。
set -euo pipefail

PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CPU_ARCH="${1:-$(uname -m)}"
case "$CPU_ARCH" in
  arm64|aarch64) CPU_ARCH=arm64; RUST_TARGET=aarch64-apple-darwin ;;
  x86_64|amd64) CPU_ARCH=x86_64; RUST_TARGET=x86_64-apple-darwin ;;
  *) printf 'Use arm64 or x86_64.\n' >&2; exit 2 ;;
esac
WORKSPACE_VERSION="$(python3 -I -c 'import pathlib,re,sys;print(re.search(r"(?m)^version = \"([^\"]+)\"",pathlib.Path(sys.argv[1]).read_text()).group(1))' "$PROJECT_ROOT/Cargo.toml")"
if [[ "${2:-}" != --no-build ]]; then
  cargo build --manifest-path "$PROJECT_ROOT/Cargo.toml" --release -p mystocks --locked --target "$RUST_TARGET"
fi
EXECUTABLE="$PROJECT_ROOT/target/$RUST_TARGET/release/mystocks"
if [[ ! -x "$EXECUTABLE" && "$CPU_ARCH" == "$(uname -m)" && -x "$PROJECT_ROOT/target/release/mystocks" ]]; then
  EXECUTABLE="$PROJECT_ROOT/target/release/mystocks"
fi
[[ -x "$EXECUTABLE" ]] || { printf 'Missing executable: %s\n' "$EXECUTABLE" >&2; exit 1; }
PACKAGE_ROOT="$PROJECT_ROOT/target/package"
mkdir -p "$PACKAGE_ROOT"
STAGING_DIR="$(mktemp -d "$PACKAGE_ROOT/macos-$CPU_ARCH-XXXXXX")"
BUNDLE="$STAGING_DIR/MyStocks.app"
mkdir -p "$BUNDLE/Contents/MacOS" "$BUNDLE/Contents/Resources"
# current_exe() must remain a real binary inside the bundle: it is copied as
# the detached update helper. The updater restarts Contents/MacOS/MyStocks,
# so that fixed path must also open Terminal when launched without a TTY.
cp "$EXECUTABLE" "$BUNDLE/Contents/MacOS/mystocks-bin"
python3 -I - "$BUNDLE/Contents/MacOS/MyStocks" <<'PY'
import pathlib, sys
pathlib.Path(sys.argv[1]).write_text(r'''#!/bin/bash
set -euo pipefail
BINARY="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)/mystocks-bin"

# Helpers and noninteractive CLI operations must never open Terminal.
if [[ "${1:-}" == --apply-update ]]; then
  exec "$BINARY" "$@"
fi
for argument in "$@"; do
  case "$argument" in
    --help|-h|--check|--import-legacy) exec "$BINARY" "$@" ;;
  esac
done
if [[ -t 0 && -t 1 ]]; then
  exec "$BINARY" "$@"
fi

# Pass values as argv to AppleScript, never interpolate them into its source.
# Quote each shell word separately, including empty arguments and the cwd.
# Updater restarts arrive here with stdio deliberately set to /dev/null.
exec /usr/bin/osascript - "$PWD" "$BINARY" "$@" <<'APPLESCRIPT'
on run argv
    set commandText to "cd -- " & quoted form of (item 1 of argv) & " && exec"
    repeat with wordIndex from 2 to count of argv
        set commandText to commandText & " " & quoted form of (item wordIndex of argv)
    end repeat
    tell application "Terminal"
        do script ("/bin/bash -c " & quoted form of commandText)
        activate
    end tell
end run
APPLESCRIPT
''')
PY
chmod 755 "$BUNDLE/Contents/MacOS/MyStocks" "$BUNDLE/Contents/MacOS/mystocks-bin"
cp "$PROJECT_ROOT/LICENSE" "$BUNDLE/Contents/Resources/LICENSE"
cp "$PROJECT_ROOT/crates/tdx/LICENSE" "$BUNDLE/Contents/Resources/gotdx-LICENSE.txt"
cp "$PROJECT_ROOT/assets/icons/icon-runtime.png" "$BUNDLE/Contents/Resources/icon-runtime.png"
cp -R "$PROJECT_ROOT/assets/tray" "$BUNDLE/Contents/Resources/tray"
ICONSET="$STAGING_DIR/MyStocks.iconset"
mkdir -p "$ICONSET"
for ICON_SIZE in 16 32 128 256 512; do
  sips -z "$ICON_SIZE" "$ICON_SIZE" "$PROJECT_ROOT/assets/icons/icon-runtime.png" --out "$ICONSET/icon_${ICON_SIZE}x${ICON_SIZE}.png" >/dev/null
 done
iconutil -c icns "$ICONSET" -o "$BUNDLE/Contents/Resources/MyStocks.icns"
SEMANTIC_VERSION="${WORKSPACE_VERSION%%-*}"
BUILD_VERSION="${MYSTOCKS_BUILD_NUMBER:-7}"
python3 -I - "$BUNDLE/Contents/Info.plist" "$SEMANTIC_VERSION" "$BUILD_VERSION" "$WORKSPACE_VERSION" <<'PY'
import plistlib,sys
metadata = {
    'CFBundleDevelopmentRegion':'en', 'CFBundleExecutable':'MyStocks',
    'CFBundleIdentifier':'com.mystocks.app', 'CFBundleName':'MyStocks',
    'CFBundleDisplayName':'myStocks', 'CFBundlePackageType':'APPL',
    'CFBundleShortVersionString':sys.argv[2], 'CFBundleVersion':sys.argv[3],
    'MyStocksVersion':sys.argv[4], 'CFBundleIconFile':'MyStocks.icns',
    'LSMinimumSystemVersion':'12.0',
}
with open(sys.argv[1], 'wb') as stream:
    plistlib.dump(metadata,stream)
PY
plutil -lint "$BUNDLE/Contents/Info.plist"
codesign --force --sign - "$BUNDLE/Contents/MacOS/mystocks-bin"
codesign --force --sign - "$BUNDLE"
codesign --verify --deep --strict "$BUNDLE"
RELEASE_LABEL="${MYSTOCKS_TAG:-v${WORKSPACE_VERSION}}"
RELEASE_LABEL="${RELEASE_LABEL//\//-}"
ARCHIVE="$PACKAGE_ROOT/MyStocks-macos-release-$RELEASE_LABEL-$CPU_ARCH.zip"
if [[ -e "$ARCHIVE" ]]; then
  printf 'Archive exists: %s. Move it before packaging again.\n' "$ARCHIVE" >&2
  exit 1
fi
# The updater accepts only MyStocks.app/ entries; AppleDouble/__MACOSX
# resource-fork entries would make the release archive fail validation.
ditto -c -k --norsrc --noextattr --keepParent "$BUNDLE" "$ARCHIVE"
printf 'Bundle: %s\nArchive: %s\n' "$BUNDLE" "$ARCHIVE"
