#!/usr/bin/env bash
# Build gctrl.app from the GPUI crate: universal2 app binary and kernel,
# signed (Developer ID when GCTRL_SIGN_IDENTITY is set, else ad hoc),
# notarized when the App Store Connect key is set, then a DMG and the
# update-feed zip. Rules: vault/specs/implementation/apps/desktop-gpui.md
# § Packaging.
#
# Usage: scripts/bundle.sh [--skip-kernel] [--arch native|universal]
#                          [--stage all|build|package]
#
# Stages:
#   build    compile the app and kernel, assemble dist/gctrl.app, sign ad hoc
#   package  sign an existing dist/gctrl.app with GCTRL_SIGN_IDENTITY,
#            notarize, then write the DMG, the feed zip and latest.json
#   all      build, then package (default)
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
STAGE="all"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-kernel) BUILD_KERNEL=0 ;;
    --arch) ARCH="$2"; shift ;;
    --stage) STAGE="$2"; shift ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done

case "${STAGE}" in
  all | build | package) ;;
  *) echo "--stage must be all, build or package" >&2; exit 2 ;;
esac

command -v lipo >/dev/null || { echo "lipo not found: macOS host required" >&2; exit 1; }

# The bundle identifier comes from build.appId in ../package.json and never
# changes, so an upgrade keeps the Login Item, URL handler and privacy grants.
BUNDLE_ID="$(node -p "require('${HERE}/../package.json').build.appId")"
VERSION="$(grep -m1 '^version' "${HERE}/Cargo.toml" | cut -d'"' -f2)"

fuse() { # out, then one binary per triple
  local out="$1"; shift
  if [[ $# -eq 1 ]]; then cp "$1" "${out}"; else lipo -create -output "${out}" "$@"; fi
}

sign() { # identity: "-" for ad hoc
  local identity="$1"
  local cmd=(codesign --force --options runtime --sign "${identity}")
  if [[ "${identity}" != "-" ]]; then cmd+=(--timestamp); fi
  # The kernel is signed on its own before the bundle that seals it.
  if [[ -f "${APP}/Contents/Resources/kernel/gctrl-kernel" ]]; then
    "${cmd[@]}" --entitlements "${HERE}/entitlements.plist" \
      --identifier "${BUNDLE_ID}.kernel" "${APP}/Contents/Resources/kernel/gctrl-kernel"
  fi
  "${cmd[@]}" --entitlements "${HERE}/entitlements.plist" "${APP}"
  codesign --verify --deep --strict "${APP}"
  echo "[bundle] signed (${identity})"
}

build() {
  local triples app_bins kernel ktarget kbins t
  case "${ARCH}" in
    universal) triples=(aarch64-apple-darwin x86_64-apple-darwin) ;;
    native) triples=("$(rustc -vV | sed -n 's/^host: //p')") ;;
    *) echo "--arch must be native or universal" >&2; exit 2 ;;
  esac

  echo "[bundle] app ${VERSION} (${ARCH})"
  app_bins=()
  for t in "${triples[@]}"; do
    (cd "${HERE}" && cargo build --release --target "${t}")
    app_bins+=("${TARGET}/${t}/release/gctrl")
  done

  kernel="${GCTRL_KERNEL_BIN:-}"
  if [[ -z "${kernel}" && "${BUILD_KERNEL}" == 1 ]]; then
    ktarget="${CARGO_TARGET_DIR:-${REPO}/target}-kernel"
    kbins=()
    for t in "${triples[@]}"; do
      (cd "${REPO}" && CARGO_TARGET_DIR="${ktarget}" cargo build --release -p gctrl-cli --bin gctrld --target "${t}")
      kbins+=("${ktarget}/${t}/release/gctrld")
    done
    kernel="${DIST}/gctrl-kernel"
    mkdir -p "${DIST}"
    fuse "${kernel}" "${kbins[@]}"
  fi

  rm -rf "${APP}"
  mkdir -p "${APP}/Contents/MacOS" "${APP}/Contents/Resources/kernel"
  fuse "${APP}/Contents/MacOS/gctrl" "${app_bins[@]}"
  sed -e "s/@BUNDLE_ID@/${BUNDLE_ID}/" -e "s/@VERSION@/${VERSION}/g" \
    "${HERE}/Info.plist" > "${APP}/Contents/Info.plist"
  cp "${HERE}/../build/icon.icns" "${APP}/Contents/Resources/gctrl.icns"
  if [[ -n "${kernel}" ]]; then
    cp "${kernel}" "${APP}/Contents/Resources/kernel/gctrl-kernel"
    chmod 755 "${APP}/Contents/Resources/kernel/gctrl-kernel"
  fi
  sign -
}

package() {
  local identity plist zip feed_zip sha dmg
  [[ -d "${APP}" ]] || { echo "${APP} not found: run --stage build first" >&2; exit 1; }
  # The bundle identifier and version come from this checkout, not from the
  # bundle, so a bundle built elsewhere cannot rename the feed artifacts.
  plist="${APP}/Contents/Info.plist"
  if [[ "$(plutil -extract CFBundleIdentifier raw "${plist}")" != "${BUNDLE_ID}" \
    || "$(plutil -extract CFBundleShortVersionString raw "${plist}")" != "${VERSION}" ]]; then
    echo "${APP} does not match ${BUNDLE_ID} ${VERSION}" >&2
    exit 1
  fi

  identity="${GCTRL_SIGN_IDENTITY:--}"
  # The build stage already signed the bundle ad hoc.
  if [[ "${identity}" != "-" ]]; then sign "${identity}"; fi

  if [[ -n "${APPLE_API_KEY:-}" && -n "${APPLE_API_KEY_ID:-}" && -n "${APPLE_API_ISSUER:-}" && "${identity}" != "-" ]]; then
    zip="${DIST}/notarize.zip"
    ditto -c -k --keepParent "${APP}" "${zip}"
    xcrun notarytool submit "${zip}" --key "${APPLE_API_KEY}" --key-id "${APPLE_API_KEY_ID}" \
      --issuer "${APPLE_API_ISSUER}" --wait
    xcrun stapler staple "${APP}"
    rm -f "${zip}"
    echo "[bundle] notarized"
  else
    echo "[bundle] notarization skipped: no Developer ID identity or App Store Connect key"
  fi

  # Update feed artifacts: the zip, its SHA-256, and latest.json.
  feed_zip="${DIST}/gctrl-${VERSION}-mac.zip"
  rm -f "${feed_zip}"
  ditto -c -k --keepParent "${APP}" "${feed_zip}"
  sha="$(shasum -a 256 "${feed_zip}" | cut -d' ' -f1)"
  cat > "${DIST}/latest.json" <<JSON
{ "version": "${VERSION}", "url": "https://updates.gctrl.dev/mac/gctrl-${VERSION}-mac.zip", "sha256": "${sha}" }
JSON

  dmg="${DIST}/gctrl-${VERSION}.dmg"
  rm -f "${dmg}"
  hdiutil create -quiet -volname gctrl -srcfolder "${APP}" -ov -format UDZO "${dmg}"
  echo "[bundle] ${APP}"
  echo "[bundle] ${dmg}"
}

if [[ "${STAGE}" != "package" ]]; then build; fi
if [[ "${STAGE}" != "build" ]]; then package; fi
