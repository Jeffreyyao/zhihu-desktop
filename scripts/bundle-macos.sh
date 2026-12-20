#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_NAME="Zhihu Desktop"
BIN_NAME="zhihu-desktop"
ICON_PNG="${ROOT_DIR}/assets/AppIcon.png"
ICON_ICNS="${ROOT_DIR}/assets/AppIcon.icns"
PLIST_SRC="${ROOT_DIR}/macos/Info.plist"
DIST_DIR="${ROOT_DIR}/dist"
APP_BUNDLE="${DIST_DIR}/${APP_NAME}.app"
CONTENTS_DIR="${APP_BUNDLE}/Contents"
MACOS_DIR="${CONTENTS_DIR}/MacOS"
RESOURCES_DIR="${CONTENTS_DIR}/Resources"
TMP_WORK_DIR="/tmp/zhihu-desktop-bundle-$$"
TMP_ICONSET="${TMP_WORK_DIR}/AppIcon.iconset"

trap 'rm -rf "${TMP_WORK_DIR}"' EXIT

echo "Building ${BIN_NAME} (release)..."
cargo build --release --manifest-path "${ROOT_DIR}/Cargo.toml" "$@"

echo "Packaging ${APP_BUNDLE}..."
rm -rf "${APP_BUNDLE}"
mkdir -p "${MACOS_DIR}" "${RESOURCES_DIR}"

cp "${ROOT_DIR}/target/release/${BIN_NAME}" "${MACOS_DIR}/${BIN_NAME}"
chmod +x "${MACOS_DIR}/${BIN_NAME}"
cp "${PLIST_SRC}" "${CONTENTS_DIR}/Info.plist"
printf 'APPL????' > "${CONTENTS_DIR}/PkgInfo"

if [[ -f "${ICON_PNG}" ]] && [[ ! -f "${ICON_ICNS}" || "${ICON_PNG}" -nt "${ICON_ICNS}" ]]; then
    echo "Generating AppIcon.icns from ${ICON_PNG}..."
    if command -v python3 >/dev/null 2>&1 && python3 -c "import PIL" >/dev/null 2>&1; then
        python3 - "${ICON_PNG}" "${ICON_ICNS}" <<'PY'
import sys
from PIL import Image

src, dst = sys.argv[1], sys.argv[2]
img = Image.open(src).convert("RGBA")
img.save(
    dst,
    format="ICNS",
    sizes=[(16, 16), (32, 32), (64, 64), (128, 128), (256, 256), (512, 512), (1024, 1024)],
)
PY
    else
        mkdir -p "${TMP_ICONSET}"
        sips -s format png -z 16 16     "${ICON_PNG}" --out "${TMP_ICONSET}/icon_16x16.png"      >/dev/null
        sips -s format png -z 32 32     "${ICON_PNG}" --out "${TMP_ICONSET}/icon_16x16@2x.png"   >/dev/null
        sips -s format png -z 32 32     "${ICON_PNG}" --out "${TMP_ICONSET}/icon_32x32.png"      >/dev/null
        sips -s format png -z 64 64     "${ICON_PNG}" --out "${TMP_ICONSET}/icon_32x32@2x.png"   >/dev/null
        sips -s format png -z 128 128   "${ICON_PNG}" --out "${TMP_ICONSET}/icon_128x128.png"    >/dev/null
        sips -s format png -z 256 256   "${ICON_PNG}" --out "${TMP_ICONSET}/icon_128x128@2x.png" >/dev/null
        sips -s format png -z 256 256   "${ICON_PNG}" --out "${TMP_ICONSET}/icon_256x256.png"    >/dev/null
        sips -s format png -z 512 512   "${ICON_PNG}" --out "${TMP_ICONSET}/icon_256x256@2x.png" >/dev/null
        sips -s format png -z 512 512   "${ICON_PNG}" --out "${TMP_ICONSET}/icon_512x512.png"    >/dev/null
        sips -s format png -z 1024 1024 "${ICON_PNG}" --out "${TMP_ICONSET}/icon_512x512@2x.png" >/dev/null
        iconutil -c icns "${TMP_ICONSET}" -o "${ICON_ICNS}"
    fi
fi

if [[ -f "${ICON_ICNS}" ]]; then
    cp "${ICON_ICNS}" "${RESOURCES_DIR}/AppIcon.icns"
else
    echo "Error: Neither ${ICON_ICNS} nor ${ICON_PNG} was found." >&2
    exit 1
fi

if command -v codesign >/dev/null 2>&1; then
    codesign --force --deep --sign - "${APP_BUNDLE}" >/dev/null 2>&1 || true
fi

echo "Done! Created: ${APP_BUNDLE}"
