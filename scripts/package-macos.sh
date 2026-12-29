#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

TARGET=""
RUNTIME_SHADERS="auto"
SKIP_BUILD=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --target)
      TARGET="${2:?missing target triple}"
      shift 2
      ;;
    --runtime-shaders)
      RUNTIME_SHADERS="on"
      shift
      ;;
    --precompiled-shaders)
      RUNTIME_SHADERS="off"
      shift
      ;;
    --skip-build)
      SKIP_BUILD=1
      shift
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

VERSION="$(awk -F'"' '/^\[workspace\.package\]/{in_pkg=1;next} /^\[/{in_pkg=0} in_pkg && /^version =/{print $2; exit}' Cargo.toml)"
if [[ -z "$VERSION" ]]; then
  echo "Failed to detect version from Cargo.toml" >&2
  exit 1
fi

# Match LSMinimumSystemVersion in assets/macos/Info.plist.template so C/ObjC
# dependencies built via cc/Xcode SDK stay compatible with macOS 12+.
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-12.0}"

HOST_ARCH="$(uname -m)"
if [[ -n "$TARGET" ]]; then
  case "$TARGET" in
    aarch64-apple-darwin) ARCH_LABEL="arm64" ;;
    *)                    ARCH_LABEL="$TARGET" ;;
  esac
  BIN_PATH="$ROOT_DIR/target/$TARGET/release/gitvein"
else
  ARCH_LABEL="$HOST_ARCH"
  BIN_PATH="$ROOT_DIR/target/release/gitvein"
fi

# Auto-detect whether Apple's Metal shader compiler is usable; fall back cleanly to runtime_shaders.
USE_RUNTIME_SHADERS=0
if [[ "$RUNTIME_SHADERS" == "on" ]]; then
  USE_RUNTIME_SHADERS=1
elif [[ "$RUNTIME_SHADERS" == "auto" ]]; then
  if ! xcrun -sdk macosx metal --version >/dev/null 2>&1; then
    echo "[package-macos] Metal compiler unavailable; enabling gpui_platform/runtime_shaders"
    USE_RUNTIME_SHADERS=1
  fi
fi

if [[ "$SKIP_BUILD" -eq 0 ]]; then
  BUILD_ARGS=(build --release --locked -p gitvein-app)
  if [[ -n "$TARGET" ]]; then
    BUILD_ARGS+=(--target "$TARGET")
  fi
  if [[ "$USE_RUNTIME_SHADERS" -eq 1 ]]; then
    BUILD_ARGS+=(--features gpui_platform/runtime_shaders)
  fi
  echo "[package-macos] Running: cargo ${BUILD_ARGS[*]}"
  cargo "${BUILD_ARGS[@]}"
fi

if [[ ! -f "$BIN_PATH" ]]; then
  echo "Binary not found: $BIN_PATH" >&2
  exit 1
fi

BUNDLE_ROOT="$ROOT_DIR/target/release/bundle/$ARCH_LABEL"
APP_DIR="$BUNDLE_ROOT/GitVein.app"
DMG_STAGE="$BUNDLE_ROOT/dmg-stage"
DMG_OUT="$ROOT_DIR/target/release/GitVein-${VERSION}-macos-${ARCH_LABEL}.dmg"

rm -rf "$APP_DIR" "$DMG_STAGE" "$DMG_OUT"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$BIN_PATH" "$APP_DIR/Contents/MacOS/gitvein"
chmod +x "$APP_DIR/Contents/MacOS/gitvein"
cp "$ROOT_DIR/assets/icon/GitVein.icns" "$APP_DIR/Contents/Resources/GitVein.icns"
printf 'APPL????' > "$APP_DIR/Contents/PkgInfo"
sed "s/__VERSION__/${VERSION}/g" "$ROOT_DIR/assets/macos/Info.plist.template" > "$APP_DIR/Contents/Info.plist"

plutil -lint "$APP_DIR/Contents/Info.plist"

# Ad-hoc sign so Apple Silicon macOS accepts the Mach-O signature cleanly.
codesign --force --deep --sign - "$APP_DIR"
codesign --verify --deep --strict --verbose=2 "$APP_DIR"

mkdir -p "$DMG_STAGE"
cp -R "$APP_DIR" "$DMG_STAGE/GitVein.app"
ln -s /Applications "$DMG_STAGE/Applications"

hdiutil create \
  -volname "GitVein" \
  -srcfolder "$DMG_STAGE" \
  -ov \
  -format UDZO \
  -imagekey zlib-level=9 \
  "$DMG_OUT"

rm -rf "$DMG_STAGE"
hdiutil verify "$DMG_OUT"
echo "[package-macos] Created verified DMG: $DMG_OUT"
ls -lh "$DMG_OUT"
