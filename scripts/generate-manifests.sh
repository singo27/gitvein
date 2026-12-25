#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"

VERSION=""
TAG=""
REPO="${GITHUB_REPOSITORY:-singo27/gitvein}"
CHECKSUMS_FILE=""
OUT_DIR=""

usage() {
  cat <<'USAGE'
Usage: scripts/generate-manifests.sh [OPTIONS]

Generate Homebrew Cask (gitvein.rb), Scoop (gitvein.json), and AUR (PKGBUILD)
manifests from release artifact SHA-256 checksums.

Options:
  --checksums <path>   Path to SHA256SUMS.txt (default: release-artifacts/SHA256SUMS.txt)
  --out-dir <dir>      Directory to write generated manifests (default: dirname of --checksums)
  --version <semver>   Release version without leading 'v' (default: read from Cargo.toml)
  --tag <git-tag>      Git release tag for download URLs (default: v<version>)
  --repo <owner/name>  GitHub repository slug (default: $GITHUB_REPOSITORY or singo27/gitvein)
  -h, --help           Show this help message
USAGE
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --checksums)
      CHECKSUMS_FILE="${2:?missing path for --checksums}"
      shift 2
      ;;
    --out-dir)
      OUT_DIR="${2:?missing directory for --out-dir}"
      shift 2
      ;;
    --version)
      VERSION="${2-}"
      shift 2
      ;;
    --tag)
      TAG="${2-}"
      shift 2
      ;;
    --repo)
      REPO="${2:?missing repo slug for --repo}"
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

if [[ -z "$CHECKSUMS_FILE" ]]; then
  CHECKSUMS_FILE="$ROOT_DIR/release-artifacts/SHA256SUMS.txt"
fi

if [[ ! -f "$CHECKSUMS_FILE" ]]; then
  echo "[generate-manifests] Checksums file not found: $CHECKSUMS_FILE" >&2
  exit 1
fi

if [[ -z "$OUT_DIR" ]]; then
  OUT_DIR="$(cd "$(dirname "$CHECKSUMS_FILE")" && pwd)"
fi
mkdir -p "$OUT_DIR"

if [[ -z "$VERSION" ]]; then
  VERSION="$(awk -F'"' '/^\[workspace\.package\]/{in_pkg=1;next} /^\[/{in_pkg=0} in_pkg && /^version =/{print $2; exit}' "$ROOT_DIR/Cargo.toml")"
fi
VERSION="${VERSION#v}"
if [[ -z "$VERSION" ]]; then
  echo "[generate-manifests] Failed to detect version from Cargo.toml or --version" >&2
  exit 1
fi

if [[ -z "$TAG" ]]; then
  TAG="v${VERSION}"
fi

lookup_sha256() {
  local target_file="$1"
  local sha
  sha="$(awk -v target="$target_file" '
    NF >= 2 {
      file = $2
      sub(/^\*/, "", file)
      sub(/^.*\//, "", file)
      if (file == target) {
        print tolower($1)
        exit
      }
    }
  ' "$CHECKSUMS_FILE")"

  if [[ ! "$sha" =~ ^[0-9a-f]{64}$ ]]; then
    echo "[generate-manifests] Missing or invalid SHA-256 for artifact: $target_file (in $CHECKSUMS_FILE)" >&2
    return 1
  fi
  printf '%s' "$sha"
}

MACOS_ARM64_FILE="GitVein-${VERSION}-macos-arm64.dmg"
MACOS_X86_64_FILE="GitVein-${VERSION}-macos-x86_64.dmg"
WINDOWS_X86_64_FILE="GitVein-${VERSION}-windows-x86_64.zip"
LINUX_X86_64_FILE="GitVein-${VERSION}-linux-x86_64.tar.gz"

SHA_MACOS_ARM64="$(lookup_sha256 "$MACOS_ARM64_FILE")"
SHA_MACOS_X86_64="$(lookup_sha256 "$MACOS_X86_64_FILE")"
SHA_WINDOWS_X86_64="$(lookup_sha256 "$WINDOWS_X86_64_FILE")"
SHA_LINUX_X86_64="$(lookup_sha256 "$LINUX_X86_64_FILE")"

CASK_TAG="$TAG"
PKGBUILD_TAG="$TAG"
if [[ "$TAG" == "v${VERSION}" ]]; then
  CASK_TAG='v#{version}'
  PKGBUILD_TAG='v${pkgver}'
fi

# 1. Homebrew Cask (macOS arm64 + x86_64 DMG)
cat > "$OUT_DIR/gitvein.rb" <<EOF
cask "gitvein" do
  arch arm: "arm64", intel: "x86_64"

  version "${VERSION}"
  sha256 arm:   "${SHA_MACOS_ARM64}",
         intel: "${SHA_MACOS_X86_64}"

  url "https://github.com/${REPO}/releases/download/${CASK_TAG}/GitVein-#{version}-macos-#{arch}.dmg"
  name "GitVein"
  desc "Fast, lightweight, read-only Git graph viewer and multi-workspace workbench"
  homepage "https://github.com/${REPO}"

  livecheck do
    url :url
    strategy :github_latest
  end

  app "GitVein.app"
  binary "#{appdir}/GitVein.app/Contents/MacOS/gitvein"

  zap trash: [
    "~/.config/gitvein",
    "~/.local/state/gitvein",
    "~/Library/Application Support/gitvein",
    "~/Library/Caches/dev.gitvein.app",
    "~/Library/Preferences/dev.gitvein.app.plist",
  ]

  caveats <<~EOS
    GitVein macOS builds are currently ad-hoc signed without Apple notarization.
    If macOS Gatekeeper blocks the first launch, run:
      xattr -cr "#{appdir}/GitVein.app"
    or right-click GitVein.app in /Applications and choose Open.
  EOS
end
EOF

# 2. Scoop Manifest (Windows x86_64 portable ZIP)
cat > "$OUT_DIR/gitvein.json" <<EOF
{
  "version": "${VERSION}",
  "description": "Fast, lightweight, read-only Git graph viewer and multi-workspace workbench",
  "homepage": "https://github.com/${REPO}",
  "license": "Apache-2.0 OR MIT",
  "architecture": {
    "64bit": {
      "url": "https://github.com/${REPO}/releases/download/${TAG}/${WINDOWS_X86_64_FILE}",
      "hash": "${SHA_WINDOWS_X86_64}"
    }
  },
  "bin": "gitvein.exe",
  "shortcuts": [
    [
      "gitvein.exe",
      "GitVein"
    ]
  ],
  "checkver": {
    "github": "https://github.com/${REPO}"
  },
  "autoupdate": {
    "architecture": {
      "64bit": {
        "url": "https://github.com/${REPO}/releases/download/v\$version/GitVein-\$version-windows-x86_64.zip"
      }
    },
    "hash": {
      "url": "https://github.com/${REPO}/releases/download/v\$version/SHA256SUMS.txt"
    }
  }
}
EOF

# 3. Arch Linux AUR PKGBUILD (gitvein-bin)
cat > "$OUT_DIR/PKGBUILD" <<EOF
# Maintainer: GitVein Contributors <singo27@126.com>
pkgname=gitvein-bin
pkgver=${VERSION}
pkgrel=1
pkgdesc="Fast, lightweight, read-only Git graph viewer and multi-workspace workbench"
arch=('x86_64')
url="https://github.com/${REPO}"
license=('Apache-2.0 OR MIT')
depends=('fontconfig' 'vulkan-icd-loader' 'libxkbcommon' 'libxkbcommon-x11' 'libxcb')
optdepends=('wayland: Wayland display server support')
provides=('gitvein')
conflicts=('gitvein' 'gitvein-git')
source_x86_64=("\${url}/releases/download/${PKGBUILD_TAG}/GitVein-\${pkgver}-linux-x86_64.tar.gz")
sha256sums_x86_64=('${SHA_LINUX_X86_64}')

package() {
  local src_dir="\${srcdir}/gitvein-\${pkgver}-linux-x86_64"

  install -Dm755 "\${src_dir}/gitvein" "\${pkgdir}/usr/bin/gitvein"
  install -Dm644 "\${src_dir}/gitvein.desktop" "\${pkgdir}/usr/share/applications/gitvein.desktop"
  install -Dm644 "\${src_dir}/gitvein.svg" "\${pkgdir}/usr/share/icons/hicolor/scalable/apps/gitvein.svg"
  install -Dm644 "\${src_dir}/gitvein.png" "\${pkgdir}/usr/share/icons/hicolor/512x512/apps/gitvein.png"
  install -Dm644 "\${src_dir}/LICENSE" "\${pkgdir}/usr/share/licenses/\${pkgname}/LICENSE"
  install -Dm644 "\${src_dir}/NOTICE" "\${pkgdir}/usr/share/licenses/\${pkgname}/NOTICE"
  install -Dm644 "\${src_dir}/README.md" "\${pkgdir}/usr/share/doc/\${pkgname}/README.md"
}
EOF

echo "[generate-manifests] Generated manifests for GitVein ${VERSION} (${TAG}, ${REPO}) in ${OUT_DIR}:"
ls -lh "$OUT_DIR/gitvein.rb" "$OUT_DIR/gitvein.json" "$OUT_DIR/PKGBUILD"
