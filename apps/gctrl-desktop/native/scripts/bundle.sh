#!/usr/bin/env bash
# Build gctrl.app from the GPUI crate: universal2 app binary and kernel,
# signed (Developer ID when GCTRL_SIGN_IDENTITY is set, else ad hoc),
# notarized when the App Store Connect key is set, then a DMG and the
# update-feed zip. Rules: vault/specs/implementation/apps/desktop-gpui.md
# § Packaging.
#
# Usage: scripts/bundle.sh [--skip-kernel] [--arch native|universal]
#
# Env:
#   CARGO_TARGET_DIR      cargo target dir (default: ./target)
#   GCTRL_KERNEL_BIN      prebuilt universal kernel; skips the kernel build
#   GCTRL_SIGN_IDENTITY   codesign identity ("Developer ID Application: …")
#   APPLE_API_KEY, APPLE_API_KEY_ID, APPLE_API_ISSUER
#                         notarytool credentials (desktop-gpui.md
#                         § Code Signing and Notarization)

set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REPO="$(cd "${HERE}/../../.." && pwd)"
TARGET="${CARGO_TARGET_DIR:-${HERE}/target}"
DIST="${HERE}/dist"
APP="${DIST}/gctrl.app"
ARCH="universal"
BUILD_KERNEL=1

while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-kernel) BUILD_KERNEL=0 ;;
    --arch) ARCH="$2"; shift ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done

command -v lipo >/dev/null || { echo "lipo not found: macOS host required" >&2; exit 1; }

# The bundle identifier comes from build.appId in ../package.json and never
# changes, so an upgrade keeps the Login Item, URL handler and privacy grants.
BUNDLE_ID="$(node -p "require('${HERE}/../package.json').build.appId")"
VERSION="$(grep -m1 '^version' "${HERE}/Cargo.toml" | cut -d'"' -f2)"

case "${ARCH}" in
  universal) TRIPLES=(aarch64-apple-darwin x86_64-apple-darwin) ;;
  native) TRIPLES=("$(rustc -vV | sed -n 's/^host: //p')") ;;
  *) echo "--arch must be native or universal" >&2; exit 2 ;;
esac

fuse() { # out, then one binary per triple
  local out="$1"; shift
  if [[ $# -eq 1 ]]; then cp "$1" "${out}"; else lipo -create -output "${out}" "$@"; fi
}

echo "[bundle] app ${VERSION} (${ARCH})"
APP_BINS=()
for t in "${TRIPLES[@]}"; do
  (cd "${HERE}" && cargo build --release --target "${t}")
  APP_BINS+=("${TARGET}/${t}/release/gctrl")
done

KERNEL="${GCTRL_KERNEL_BIN:-}"
if [[ -z "${KERNEL}" && "${BUILD_KERNEL}" == 1 ]]; then
  KTARGET="${CARGO_TARGET_DIR:-${REPO}/target}-kernel"
  KBINS=()
  for t in "${TRIPLES[@]}"; do
    (cd "${REPO}" && CARGO_TARGET_DIR="${KTARGET}" cargo build --release -p gctrl-cli --bin gctrld --target "${t}")
    KBINS+=("${KTARGET}/${t}/release/gctrld")
  done
  KERNEL="${DIST}/gctrl-kernel"
  mkdir -p "${DIST}"
  fuse "${KERNEL}" "${KBINS[@]}"
fi

rm -rf "${APP}"
mkdir -p "${APP}/Contents/MacOS" "${APP}/Contents/Resources/kernel"
fuse "${APP}/Contents/MacOS/gctrl" "${APP_BINS[@]}"
sed -e "s/@BUNDLE_ID@/${BUNDLE_ID}/" -e "s/@VERSION@/${VERSION}/g" \
  "${HERE}/Info.plist" > "${APP}/Contents/Info.plist"
cp "${HERE}/../build/icon.icns" "${APP}/Contents/Resources/gctrl.icns"
if [[ -n "${KERNEL}" ]]; then
  cp "${KERNEL}" "${APP}/Contents/Resources/kernel/gctrl-kernel"
  chmod 755 "${APP}/Contents/Resources/kernel/gctrl-kernel"
fi

IDENTITY="${GCTRL_SIGN_IDENTITY:--}"
SIGN=(codesign --force --options runtime --sign "${IDENTITY}")
[[ "${IDENTITY}" != "-" ]] && SIGN+=(--timestamp)
# The kernel is signed on its own before the bundle that seals it.
if [[ -f "${APP}/Contents/Resources/kernel/gctrl-kernel" ]]; then
  "${SIGN[@]}" --entitlements "${HERE}/entitlements.plist" \
    --identifier "${BUNDLE_ID}.kernel" "${APP}/Contents/Resources/kernel/gctrl-kernel"
fi
"${SIGN[@]}" --entitlements "${HERE}/entitlements.plist" "${APP}"
codesign --verify --deep --strict "${APP}"
echo "[bundle] signed (${IDENTITY})"

if [[ -n "${APPLE_API_KEY:-}" && -n "${APPLE_API_KEY_ID:-}" && -n "${APPLE_API_ISSUER:-}" && "${IDENTITY}" != "-" ]]; then
  ZIP="${DIST}/notarize.zip"
  ditto -c -k --keepParent "${APP}" "${ZIP}"
  xcrun notarytool submit "${ZIP}" --key "${APPLE_API_KEY}" --key-id "${APPLE_API_KEY_ID}" \
    --issuer "${APPLE_API_ISSUER}" --wait
  xcrun stapler staple "${APP}"
  rm -f "${ZIP}"
  echo "[bundle] notarized"
else
  echo "[bundle] notarization skipped: no Developer ID identity or App Store Connect key"
fi

# Update feed artifacts: the zip, its SHA-256, and latest.json.
FEED_ZIP="${DIST}/gctrl-${VERSION}-mac.zip"
rm -f "${FEED_ZIP}"
ditto -c -k --keepParent "${APP}" "${FEED_ZIP}"
SHA="$(shasum -a 256 "${FEED_ZIP}" | cut -d' ' -f1)"
cat > "${DIST}/latest.json" <<JSON
{ "version": "${VERSION}", "url": "https://updates.gctrl.dev/mac/gctrl-${VERSION}-mac.zip", "sha256": "${SHA}" }
JSON

DMG="${DIST}/gctrl-${VERSION}.dmg"
rm -f "${DMG}"
hdiutil create -quiet -volname gctrl -srcfolder "${APP}" -ov -format UDZO "${DMG}"
echo "[bundle] ${APP}"
echo "[bundle] ${DMG}"
