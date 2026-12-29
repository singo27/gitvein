#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

SKIP_BUILD=0
STAGE_ONLY=0
APPIMAGETOOL="${APPIMAGETOOL:-}"

usage() {
  cat <<'USAGE'
Usage: scripts/package-appimage.sh [OPTIONS]

Build an optional Linux AppImage bundle from GitVein's release binary.
Does not alter or replace scripts/package-linux.sh (.tar.gz / .deb).

Options:
  --skip-build             Reuse existing target/release/gitvein binary
  --stage-only             Assemble AppDir only without invoking appimagetool
  --appimagetool <path>    Path to appimagetool binary (or set APPIMAGETOOL env)
  -h, --help               Show this help message
USAGE
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-build)
      SKIP_BUILD=1
      shift
      ;;
    --stage-only)
      STAGE_ONLY=1
      shift
      ;;
    --appimagetool)
      APPIMAGETOOL="${2:?missing path for --appimagetool}"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
done

VERSION="$(awk -F'"' '/^\[workspace\.package\]/{in_pkg=1;next} /^\[/{in_pkg=0} in_pkg && /^version =/{print $2; exit}' Cargo.toml)"
if [[ -z "$VERSION" ]]; then
  echo "[package-appimage] Failed to detect version from Cargo.toml" >&2
  exit 1
fi

ARCH_UNAME="$(uname -m)"
case "$ARCH_UNAME" in
  x86_64)  ARCH_LABEL="x86_64"; APPIMAGE_ARCH="x86_64" ;;
  aarch64) ARCH_LABEL="arm64";  APPIMAGE_ARCH="aarch64" ;;
  *)       ARCH_LABEL="$ARCH_UNAME"; APPIMAGE_ARCH="$ARCH_UNAME" ;;
esac

if [[ "$SKIP_BUILD" -eq 0 ]]; then
  echo "[package-appimage] Building release binary..."
  cargo build --release --locked -p gitvein-app
fi

BIN_PATH="$ROOT_DIR/target/release/gitvein"
if [[ ! -f "$BIN_PATH" ]]; then
  echo "[package-appimage] Release binary not found: $BIN_PATH" >&2
  exit 1
fi

OUT_DIR="$ROOT_DIR/target/release"
APPDIR="$OUT_DIR/bundle/linux-appimage/GitVein.AppDir"
APPIMAGE_OUT="$OUT_DIR/GitVein-${VERSION}-linux-${ARCH_LABEL}.AppImage"

rm -rf "$APPDIR" "$APPIMAGE_OUT"
mkdir -p \
  "$APPDIR/usr/bin" \
  "$APPDIR/usr/share/applications" \
  "$APPDIR/usr/share/icons/hicolor/scalable/apps" \
  "$APPDIR/usr/share/doc/gitvein"

cp "$BIN_PATH" "$APPDIR/usr/bin/gitvein"
chmod 0755 "$APPDIR/usr/bin/gitvein"

cp "$ROOT_DIR/assets/linux/gitvein.desktop" "$APPDIR/usr/share/applications/gitvein.desktop"
cp "$ROOT_DIR/assets/linux/gitvein.desktop" "$APPDIR/gitvein.desktop"

cp "$ROOT_DIR/assets/icon/GitVein.svg" "$APPDIR/usr/share/icons/hicolor/scalable/apps/gitvein.svg"
for sz in 16 24 32 48 64 128 256 512; do
  mkdir -p "$APPDIR/usr/share/icons/hicolor/${sz}x${sz}/apps"
  cp "$ROOT_DIR/assets/icon/png/${sz}x${sz}.png" \
    "$APPDIR/usr/share/icons/hicolor/${sz}x${sz}/apps/gitvein.png"
done
cp "$ROOT_DIR/assets/icon/png/512x512.png" "$APPDIR/gitvein.png"
ln -sf gitvein.png "$APPDIR/.DirIcon"

cp "$ROOT_DIR/LICENSE" "$ROOT_DIR/NOTICE" "$ROOT_DIR/README.md" "$APPDIR/usr/share/doc/gitvein/"

cat > "$APPDIR/AppRun" <<'APPRUN'
#!/usr/bin/env bash
set -euo pipefail
HERE="$(dirname "$(readlink -f "$0")")"
export PATH="${HERE}/usr/bin:${PATH}"
export XDG_DATA_DIRS="${HERE}/usr/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec "${HERE}/usr/bin/gitvein" "$@"
APPRUN
chmod 0755 "$APPDIR/AppRun"

echo "[package-appimage] Staged AppDir at: $APPDIR"

if [[ "$STAGE_ONLY" -eq 1 ]]; then
  echo "[package-appimage] --stage-only requested; skipping appimagetool invocation."
  exit 0
fi

if [[ -z "$APPIMAGETOOL" ]]; then
  if command -v appimagetool >/dev/null 2>&1; then
    APPIMAGETOOL="$(command -v appimagetool)"
  elif command -v appimagetool-x86_64.AppImage >/dev/null 2>&1; then
    APPIMAGETOOL="$(command -v appimagetool-x86_64.AppImage)"
  fi
fi

if [[ -z "$APPIMAGETOOL" ]]; then
  echo "[package-appimage] appimagetool not found on PATH." >&2
  echo "[package-appimage] Install appimagetool (https://github.com/AppImage/appimagetool) or pass --appimagetool <path>." >&2
  echo "[package-appimage] Tip: run with --stage-only to prepare AppDir without appimagetool." >&2
  exit 1
fi

echo "[package-appimage] Packaging AppImage via $APPIMAGETOOL (ARCH=$APPIMAGE_ARCH)..."
ARCH="$APPIMAGE_ARCH" APPIMAGE_EXTRACT_AND_RUN="${APPIMAGE_EXTRACT_AND_RUN:-1}" \
  "$APPIMAGETOOL" "$APPDIR" "$APPIMAGE_OUT"

echo "[package-appimage] Created AppImage: $APPIMAGE_OUT"
ls -lh "$APPIMAGE_OUT"
