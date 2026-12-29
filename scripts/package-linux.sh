#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

VERSION="$(awk -F'"' '/^\[workspace\.package\]/{in_pkg=1;next} /^\[/{in_pkg=0} in_pkg && /^version =/{print $2; exit}' Cargo.toml)"
ARCH_UNAME="$(uname -m)"
case "$ARCH_UNAME" in
  x86_64)  ARCH_LABEL="x86_64"; DEB_ARCH="amd64" ;;
  aarch64) ARCH_LABEL="arm64";  DEB_ARCH="arm64" ;;
  *)       ARCH_LABEL="$ARCH_UNAME"; DEB_ARCH="$ARCH_UNAME" ;;
esac

echo "[package-linux] Building release binary..."
cargo build --release --locked -p gitvein-app

BIN_PATH="$ROOT_DIR/target/release/gitvein"
OUT_DIR="$ROOT_DIR/target/release"
STAGE_TAR="$OUT_DIR/bundle/linux-tar/gitvein-${VERSION}-linux-${ARCH_LABEL}"
TAR_OUT="$OUT_DIR/GitVein-${VERSION}-linux-${ARCH_LABEL}.tar.gz"

rm -rf "$STAGE_TAR" "$TAR_OUT"
mkdir -p "$STAGE_TAR"
cp "$BIN_PATH" "$STAGE_TAR/gitvein"
chmod +x "$STAGE_TAR/gitvein"
cp "$ROOT_DIR/assets/linux/gitvein.desktop" "$STAGE_TAR/gitvein.desktop"
cp "$ROOT_DIR/assets/icon/GitVein.svg" "$STAGE_TAR/gitvein.svg"
cp "$ROOT_DIR/assets/icon/png/512x512.png" "$STAGE_TAR/gitvein.png"
cp "$ROOT_DIR/LICENSE" "$ROOT_DIR/NOTICE" "$ROOT_DIR/README.md" "$STAGE_TAR/"

tar -C "$(dirname "$STAGE_TAR")" -czf "$TAR_OUT" "$(basename "$STAGE_TAR")"
echo "[package-linux] Created archive: $TAR_OUT"

if command -v dpkg-deb >/dev/null 2>&1; then
  DEB_ROOT="$OUT_DIR/bundle/linux-deb"
  DEB_OUT="$OUT_DIR/GitVein-${VERSION}-linux-${ARCH_LABEL}.deb"
  rm -rf "$DEB_ROOT" "$DEB_OUT"
  mkdir -p \
    "$DEB_ROOT/DEBIAN" \
    "$DEB_ROOT/usr/bin" \
    "$DEB_ROOT/usr/share/applications" \
    "$DEB_ROOT/usr/share/icons/hicolor/scalable/apps" \
    "$DEB_ROOT/usr/share/doc/gitvein"

  cp "$BIN_PATH" "$DEB_ROOT/usr/bin/gitvein"
  chmod 0755 "$DEB_ROOT/usr/bin/gitvein"
  cp "$ROOT_DIR/assets/linux/gitvein.desktop" "$DEB_ROOT/usr/share/applications/gitvein.desktop"
  cp "$ROOT_DIR/assets/icon/GitVein.svg" "$DEB_ROOT/usr/share/icons/hicolor/scalable/apps/gitvein.svg"
  for sz in 16 24 32 48 64 128 256 512; do
    mkdir -p "$DEB_ROOT/usr/share/icons/hicolor/${sz}x${sz}/apps"
    cp "$ROOT_DIR/assets/icon/png/${sz}x${sz}.png" \
      "$DEB_ROOT/usr/share/icons/hicolor/${sz}x${sz}/apps/gitvein.png"
  done
  cp "$ROOT_DIR/LICENSE" "$ROOT_DIR/NOTICE" "$DEB_ROOT/usr/share/doc/gitvein/"

  INSTALLED_KB="$(du -sk "$DEB_ROOT/usr" | awk '{print $1}')"
  cat > "$DEB_ROOT/DEBIAN/control" <<EOF
Package: gitvein
Version: ${VERSION}
Section: devel
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${INSTALLED_KB}
Maintainer: GitVein Contributors <singo27@126.com>
Depends: libc6, libfontconfig1, libvulkan1, libxkbcommon0, libxkbcommon-x11-0, libxcb1
Description: Fast, lightweight, read-only Git graph viewer and multi-workspace workbench
 Built with Rust, GPUI, and gitoxide (gix) with zero repository pollution.
EOF

  dpkg-deb --build --root-owner-group "$DEB_ROOT" "$DEB_OUT"
  echo "[package-linux] Created Debian package: $DEB_OUT"
fi
