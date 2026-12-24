#!/usr/bin/env bash
# Build unified 10RemoteHub-1.0.0-macos-{arm64|x64}-Setup.pkg
# Usage: build_setup_pkg.sh [OUT_DIR] [arm64|x64]
# Strictly fails fast if any mandatory component is missing (zero silent skips!).
# Bundles in a single password prompt (zero paid Apple Team ID required):
#   1. /Applications/10RemoteHub.app (Tauri v2 app + bundled 10remotehub-cli + LGPL notices)
#   2. /Library/Audio/Plug-Ins/HAL/RemoteHubAudio.driver (proven CoreAudio virtual mic)
#   3. /Library/PrivilegedHelperTools/10RemoteHub/ (remotehub-mac-helper + Capture.c device-capture + libusb)
#      + /Library/LaunchDaemons/org.remotehub.mac-helper.plist (USB 0416:0602 full keys & remote mic)

set -euo pipefail
export COPYFILE_DISABLE=1

PKG_VERSION="1.1.5"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
V1_DIR="$(cd "${SCRIPT_DIR}/../../../.." && pwd)"
REPO_ROOT="$(cd "${V1_DIR}/.." && pwd)"
OUT_DIR="${1:-${V1_DIR}/dist-pkg}"
TARGET_ARCH="${2:-arm64}"

# Auto-detect signing identities:
#   1. Prefer an installed Apple "Developer ID Application: ..." certificate (with Hardened Runtime
#      + secure timestamp, required for Apple Notarization) unless PREFER_SELF_SIGNED=1.
#   2. Fall back to the local self-signed "10RemoteHub" certificate (preserves macOS TCC grants).
#   3. Fall back cleanly to ad-hoc "-" on CI machines without any local certificate.
if [[ -z "${CODESIGN_IDENTITY:-}" ]]; then
  if [[ "${PREFER_SELF_SIGNED:-0}" != "1" ]]; then
    DEV_APP_ID="$(security find-identity -v -p codesigning 2>/dev/null | awk -F'"' '/"Developer ID Application:/{print $2; exit}' || true)"
  else
    DEV_APP_ID=""
  fi
  if [[ -n "${DEV_APP_ID}" ]]; then
    CODESIGN_IDENTITY="${DEV_APP_ID}"
    echo "Using Apple Developer ID Application identity: ${CODESIGN_IDENTITY}"
  else
    DETECTED_ID="$(security find-identity -v -p codesigning 2>/dev/null | awk -F'"' '/"10RemoteHub"/{print $2; exit}' || true)"
    if [[ -n "${DETECTED_ID}" ]]; then
      CODESIGN_IDENTITY="${DETECTED_ID}"
      echo "Using local codesign identity: ${CODESIGN_IDENTITY}"
    else
      CODESIGN_IDENTITY="-"
      echo "No local signing certificate found; falling back to ad-hoc signing (-)"
    fi
  fi
fi

# Note: "Developer ID Installer:" does NOT appear under `-p codesigning`; query the general list.
if [[ -z "${PKG_SIGN_IDENTITY:-}" && "${PREFER_SELF_SIGNED:-0}" != "1" ]]; then
  PKG_SIGN_IDENTITY="$(security find-identity -v 2>/dev/null | awk -F'"' '/"Developer ID Installer:/{print $2; exit}' || true)"
fi

IS_DEVELOPER_ID=0
if [[ "${CODESIGN_IDENTITY}" == "Developer ID Application:"* ]]; then
  IS_DEVELOPER_ID=1
elif [[ -n "${CODESIGN_IDENTITY}" && "${CODESIGN_IDENTITY}" != "-" ]]; then
  RESOLVED_APP_ID="$(security find-identity -v -p codesigning 2>/dev/null | grep -F "${CODESIGN_IDENTITY}" | awk -F'"' '/"Developer ID Application:/{print $2; exit}' || true)"
  if [[ -n "${RESOLVED_APP_ID}" ]]; then
    IS_DEVELOPER_ID=1
  fi
fi

PKG_IS_DEVELOPER_ID=0
if [[ "${PKG_SIGN_IDENTITY:-}" == "Developer ID Installer:"* ]]; then
  PKG_IS_DEVELOPER_ID=1
elif [[ -n "${PKG_SIGN_IDENTITY:-}" ]]; then
  RESOLVED_PKG_ID="$(security find-identity -v 2>/dev/null | grep -F "${PKG_SIGN_IDENTITY}" | awk -F'"' '/"Developer ID Installer:/{print $2; exit}' || true)"
  if [[ -n "${RESOLVED_PKG_ID}" ]]; then
    PKG_IS_DEVELOPER_ID=1
  fi
fi

if [[ -n "${NOTARY_PROFILE:-}" ]]; then
  if [[ "${IS_DEVELOPER_ID}" -ne 1 ]]; then
    echo "ERROR: NOTARY_PROFILE is set but CODESIGN_IDENTITY ('${CODESIGN_IDENTITY}') is not a valid 'Developer ID Application' certificate" >&2
    exit 1
  fi
  if [[ "${PKG_IS_DEVELOPER_ID}" -ne 1 ]]; then
    echo "ERROR: NOTARY_PROFILE is set but PKG_SIGN_IDENTITY ('${PKG_SIGN_IDENTITY:-}') is not a valid 'Developer ID Installer' certificate" >&2
    exit 1
  fi
fi
ENTITLEMENTS_PLIST="${SCRIPT_DIR}/entitlements.plist"

sign_binary() {
  local target="$1"
  shift
  if [[ "${IS_DEVELOPER_ID}" -eq 1 ]]; then
    codesign --force --options runtime --timestamp --sign "${CODESIGN_IDENTITY}" "$@" "${target}"
  else
    codesign --force --sign "${CODESIGN_IDENTITY:--}" "$@" "${target}"
  fi
}

case "${TARGET_ARCH}" in
  arm64|aarch64)
    PKG_ARCH="arm64"
    CLANG_ARCH="arm64"
    RUST_TARGET="aarch64-apple-darwin"
    ;;
  x64|x86_64)
    PKG_ARCH="x64"
    CLANG_ARCH="x86_64"
    RUST_TARGET="x86_64-apple-darwin"
    ;;
  *)
    echo "ERROR: Unsupported macOS target arch '${TARGET_ARCH}' (use arm64 or x64)" >&2
    exit 1
    ;;
esac

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "${WORK_DIR}"' EXIT

TAURI_TARGET_DIR="${CARGO_TARGET_DIR:-${V1_DIR}/apps/desktop/src-tauri/target}"
WORKSPACE_TARGET_DIR="${CARGO_TARGET_DIR:-${V1_DIR}/target}"
APP_BUNDLE="${TAURI_TARGET_DIR}/${RUST_TARGET}/release/bundle/macos/10RemoteHub.app"
HELPER_BIN="${WORKSPACE_TARGET_DIR}/${RUST_TARGET}/release/remotehub-mac-helper"
CLI_BIN="${WORKSPACE_TARGET_DIR}/${RUST_TARGET}/release/10remotehub-cli"

AUDIO_SRC="${REPO_ROOT}/desktop/native/macos-audio/RemoteHubAudio.c"
LOOPBACK_SRC="${REPO_ROOT}/desktop/native/loopback.c"
AUDIO_PLIST="${REPO_ROOT}/desktop/native/macos-audio/Info.plist"
AUDIO_LICENSE="${REPO_ROOT}/desktop/native/macos-audio/LICENSE.txt"
CAPTURE_SRC="${V1_DIR}/crates/hal-macos/native/Capture.c"
# Prefer the copy built by build_libusb.sh (deployment target macOS 12.0, one per CPU);
# Homebrew's targets the build machine's macOS and would not load on older systems.
BUILT_LIBUSB="$(ls -d "${REPO_ROOT}"/artifacts/libusb-*-macos12/"${PKG_ARCH}" 2>/dev/null | sort -V | tail -1 || true)"
if [[ -z "${LIBUSB_PREFIX:-}" && -n "${BUILT_LIBUSB}" ]]; then
  LIBUSB_PREFIX="${BUILT_LIBUSB}"
fi
if [[ -z "${LIBUSB_PREFIX:-}" ]]; then
  if [[ "${PKG_ARCH}" == "x64" ]]; then
    LIBUSB_PREFIX="/usr/local/opt/libusb"
  else
    LIBUSB_PREFIX="$(brew --prefix libusb 2>/dev/null || echo "/opt/homebrew/opt/libusb")"
  fi
fi
LIBUSB_DYLIB="${LIBUSB_PREFIX}/lib/libusb-1.0.0.dylib"

# Fail fast if any mandatory component is missing or wrong CPU architecture
for req in "${APP_BUNDLE}" "${HELPER_BIN}" "${CLI_BIN}" "${AUDIO_SRC}" "${LOOPBACK_SRC}" "${AUDIO_PLIST}" "${CAPTURE_SRC}" "${LIBUSB_DYLIB}"; do
  if [[ ! -e "${req}" ]]; then
    echo "ERROR: Required packaging artifact missing: ${req}" >&2
    exit 1
  fi
done
for bin in "${APP_BUNDLE}/Contents/MacOS/10RemoteHub" "${HELPER_BIN}" "${CLI_BIN}" "${LIBUSB_DYLIB}"; do
  if ! lipo -archs "${bin}" | grep -qw "${CLANG_ARCH}"; then
    echo "ERROR: Binary ${bin} does not contain ${CLANG_ARCH} slice (found: $(lipo -archs "${bin}"))" >&2
    exit 1
  fi
done
BUNDLE_VER="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "${APP_BUNDLE}/Contents/Info.plist" 2>/dev/null || true)"
if [[ "${BUNDLE_VER}" != "${PKG_VERSION}" ]]; then
  echo "ERROR: App bundle version mismatch: Info.plist has '${BUNDLE_VER}', expected '${PKG_VERSION}'" >&2
  exit 1
fi

mkdir -p \
  "${OUT_DIR}" \
  "${WORK_DIR}/root/Applications" \
  "${WORK_DIR}/root/Library/Audio/Plug-Ins/HAL" \
  "${WORK_DIR}/root/Library/PrivilegedHelperTools/10RemoteHub" \
  "${WORK_DIR}/root/Library/LaunchDaemons" \
  "${WORK_DIR}/scripts"

# 1. Stage main app + embedded CLI & helper binaries
cp -R "${APP_BUNDLE}" "${WORK_DIR}/root/Applications/10RemoteHub.app"
MACOS_BIN_DIR="${WORK_DIR}/root/Applications/10RemoteHub.app/Contents/MacOS"
cp "${HELPER_BIN}" "${MACOS_BIN_DIR}/"
cp "${CLI_BIN}" "${MACOS_BIN_DIR}/"
# Sign nested executables first, then seal the outer bundle with stable identifier `org.remotehub.desktop`
# so macOS TCC binds Accessibility & Input Monitoring grants to the certificate + bundle ID.
sign_binary "${MACOS_BIN_DIR}/remotehub-mac-helper"
sign_binary "${MACOS_BIN_DIR}/10remotehub-cli"
if [[ "${IS_DEVELOPER_ID}" -eq 1 && -f "${ENTITLEMENTS_PLIST}" ]]; then
  sign_binary "${WORK_DIR}/root/Applications/10RemoteHub.app" --identifier "org.remotehub.desktop" --entitlements "${ENTITLEMENTS_PLIST}"
else
  sign_binary "${WORK_DIR}/root/Applications/10RemoteHub.app" --identifier "org.remotehub.desktop"
fi
codesign --verify --deep --strict "${WORK_DIR}/root/Applications/10RemoteHub.app"

# 2. Build proven CoreAudio AudioServerPlugIn virtual mic from RemoteHubAudio.c + loopback.c
DRIVER_BUNDLE="${WORK_DIR}/root/Library/Audio/Plug-Ins/HAL/RemoteHubAudio.driver"
mkdir -p "${DRIVER_BUNDLE}/Contents/MacOS" "${DRIVER_BUNDLE}/Contents/Resources" "${WORK_DIR}/inc"
cat > "${WORK_DIR}/inc/branding.h" <<'HDR'
#define RH_MIC_NAME "10RemoteHub Microphone"
#define RH_FEED_NAME "10RemoteHub Audio Feed"
#define RH_PRODUCT_NAME "10RemoteHub"
#define RH_AUDIO_NAME "10RemoteHub Audio"
HDR
cp "${AUDIO_PLIST}" "${DRIVER_BUNDLE}/Contents/Info.plist"
[[ -f "${AUDIO_LICENSE}" ]] && cp "${AUDIO_LICENSE}" "${DRIVER_BUNDLE}/Contents/Resources/LICENSE.txt"
clang -std=c11 -O2 -fblocks -bundle \
  -fmacro-prefix-map="${REPO_ROOT}=/src" \
  -arch "${CLANG_ARCH}" -mmacosx-version-min=12.0 \
  -I"${WORK_DIR}/inc" \
  -framework CoreAudio -framework CoreFoundation \
  -o "${DRIVER_BUNDLE}/Contents/MacOS/RemoteHubAudio" \
  "${AUDIO_SRC}" "${LOOPBACK_SRC}"
sign_binary "${DRIVER_BUNDLE}"

# 3. Build & bundle privileged macOS USB 0416:0602 collector (remotehub-mac-helper + Capture.c + libusb)
HELPER_DIR="${WORK_DIR}/root/Library/PrivilegedHelperTools/10RemoteHub"
cp "${HELPER_BIN}" "${HELPER_DIR}/remotehub-mac-helper"
cp "${LIBUSB_DYLIB}" "${HELPER_DIR}/libusb-1.0.dylib"
chmod 0755 "${HELPER_DIR}/libusb-1.0.dylib"
install_name_tool -id "@loader_path/libusb-1.0.dylib" "${HELPER_DIR}/libusb-1.0.dylib"
[[ -f "${LIBUSB_PREFIX}/COPYING" ]] && cp "${LIBUSB_PREFIX}/COPYING" "${HELPER_DIR}/libusb-COPYING"

clang -std=c11 -O2 -arch "${CLANG_ARCH}" -mmacosx-version-min=12.0 \
  -fmacro-prefix-map="${REPO_ROOT}=/src" \
  -I"${LIBUSB_PREFIX}/include/libusb-1.0" \
  "${CAPTURE_SRC}" \
  "${HELPER_DIR}/libusb-1.0.dylib" \
  -o "${HELPER_DIR}/device-capture"
install_name_tool -change "${LIBUSB_DYLIB}" "@loader_path/libusb-1.0.dylib" "${HELPER_DIR}/device-capture" 2>/dev/null || true
chmod 0755 "${HELPER_DIR}/remotehub-mac-helper" "${HELPER_DIR}/device-capture"
sign_binary "${HELPER_DIR}/libusb-1.0.dylib"
sign_binary "${HELPER_DIR}/device-capture"
sign_binary "${HELPER_DIR}/remotehub-mac-helper"

cat > "${WORK_DIR}/root/Library/LaunchDaemons/org.remotehub.mac-helper.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>org.remotehub.mac-helper</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Library/PrivilegedHelperTools/10RemoteHub/remotehub-mac-helper</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>ProcessType</key>
  <string>Interactive</string>
</dict>
</plist>
PLIST
chmod 0644 "${WORK_DIR}/root/Library/LaunchDaemons/org.remotehub.mac-helper.plist"

# 4. Preinstall gracefully stops any running 10RemoteHub app (so upgrading never leaves a stale
# resident process or detaches USB mid-flight) and unloads obsolete LaunchDaemons cleanly.
cat > "${WORK_DIR}/scripts/preinstall" <<'EOF'
#!/bin/sh
set -e
pkill -TERM -x "10RemoteHub" >/dev/null 2>&1 || true
i=0
while pgrep -x "10RemoteHub" >/dev/null 2>&1 && [ "$i" -lt 20 ]; do
  sleep 0.1
  i=$((i + 1))
done
for plist in /Library/LaunchDaemons/org.remotehub.device-helper.plist /Library/LaunchDaemons/org.remotehub.mac-helper.plist; do
  if [ -f "$plist" ]; then
    launchctl bootout system "$plist" >/dev/null 2>&1 || true
    rm -f "$plist"
  fi
done
rm -f /var/run/org.remotehub.mac-helper.sock
# Fingerprint the installed virtual-mic driver so postinstall restarts coreaudiod only when it
# actually changed. Restarting coreaudiod drops every app's microphone, and apps such as input
# methods keep a stale device list until they restart. The code signature is stripped before
# hashing: it carries the signing time, so an unchanged driver differed on every build.
DRIVER="/Library/Audio/Plug-Ins/HAL/RemoteHubAudio.driver"
driver_fingerprint() {
  [ -d "$1" ] || { echo absent; return; }
  t="$(mktemp)" || { echo unknown; return; }
  cp "$1/Contents/MacOS/RemoteHubAudio" "$t" 2>/dev/null && codesign --remove-signature "$t" 2>/dev/null
  { shasum -a 256 < "$t"; shasum -a 256 < "$1/Contents/Info.plist"; } 2>/dev/null
  rm -f "$t"
}
STATE_DIR="/var/db/10RemoteHub"
install -d -m 0700 -o root -g wheel "$STATE_DIR"
rm -f "$STATE_DIR/audio-before"
(umask 077 && { driver_fingerprint "$DRIVER" > "$STATE_DIR/audio-before" 2>/dev/null || echo unknown > "$STATE_DIR/audio-before"; })
exit 0
EOF
chmod +x "${WORK_DIR}/scripts/preinstall"

# 5. Postinstall enforces strict root ownership, boots mac-helper LaunchDaemon, and reloads coreaudiod
cat > "${WORK_DIR}/scripts/postinstall" <<'EOF'
#!/bin/sh
set -e
chown -R root:wheel "/Library/PrivilegedHelperTools/10RemoteHub"
chmod 0755 "/Library/PrivilegedHelperTools/10RemoteHub"
chmod 0755 "/Library/PrivilegedHelperTools/10RemoteHub/remotehub-mac-helper" "/Library/PrivilegedHelperTools/10RemoteHub/device-capture" "/Library/PrivilegedHelperTools/10RemoteHub/libusb-1.0.dylib"
chown root:wheel "/Library/LaunchDaemons/org.remotehub.mac-helper.plist"
chmod 0644 "/Library/LaunchDaemons/org.remotehub.mac-helper.plist"
launchctl bootout system "/Library/LaunchDaemons/org.remotehub.mac-helper.plist" >/dev/null 2>&1 || true
if ! launchctl bootstrap system "/Library/LaunchDaemons/org.remotehub.mac-helper.plist"; then
  echo "10RemoteHub postinstall: launchctl bootstrap failed for org.remotehub.mac-helper" >&2
  exit 1
fi
if ! launchctl print system/org.remotehub.mac-helper >/dev/null 2>&1; then
  echo "10RemoteHub postinstall: org.remotehub.mac-helper did not register with launchd" >&2
  exit 1
fi
if [ ! -x "/Library/PrivilegedHelperTools/10RemoteHub/remotehub-mac-helper" ]; then
  echo "10RemoteHub postinstall: missing executable remotehub-mac-helper" >&2
  exit 1
fi
DRIVER="/Library/Audio/Plug-Ins/HAL/RemoteHubAudio.driver"
# Same fingerprint as preinstall (signature stripped; see there).
driver_fingerprint() {
  [ -d "$1" ] || { echo absent; return; }
  t="$(mktemp)" || { echo unknown; return; }
  cp "$1/Contents/MacOS/RemoteHubAudio" "$t" 2>/dev/null && codesign --remove-signature "$t" 2>/dev/null
  { shasum -a 256 < "$t"; shasum -a 256 < "$1/Contents/Info.plist"; } 2>/dev/null
  rm -f "$t"
}
STATE_DIR="/var/db/10RemoteHub"
AFTER="$(driver_fingerprint "$DRIVER" 2>/dev/null || echo unknown)"
BEFORE="$(cat "$STATE_DIR/audio-before" 2>/dev/null || echo unknown)"
rm -f "$STATE_DIR/audio-before" /private/tmp/.remotehub-audio-before
rmdir "$STATE_DIR" 2>/dev/null || true
# Issue #33: also reload coreaudiod when RemoteHubAudio.driver is unchanged on disk yet
# "10RemoteHub Microphone" failed to register in CoreAudio (e.g. macOS 15 cold-boot AMFI race).
MIC_REGISTERED=0
if system_profiler SPAudioDataType 2>/dev/null | grep -Fq "10RemoteHub Microphone"; then
  MIC_REGISTERED=1
fi
if [ "$AFTER" != "$BEFORE" ] || [ "$MIC_REGISTERED" -eq 0 ]; then
  killall coreaudiod >/dev/null 2>&1 || true
fi
exit 0
EOF
chmod +x "${WORK_DIR}/scripts/postinstall"

find "${WORK_DIR}/root" -name '._*' -delete
xattr -cr "${WORK_DIR}/root" 2>/dev/null || true
export COPYFILE_DISABLE=1

# Audit P2-2: mark bundled components non-relocatable so macOS Installer always updates
# /Applications/10RemoteHub.app and never silently installs into a stale Downloads/build copy.
COMPONENT_PLIST="${WORK_DIR}/components.plist"
pkgbuild --analyze --root "${WORK_DIR}/root" "${COMPONENT_PLIST}" >/dev/null
python3 - "${COMPONENT_PLIST}" <<'PY'
import plistlib, sys
p = sys.argv[1]
with open(p, "rb") as f:
    items = plistlib.load(f)
for item in items:
    if isinstance(item, dict):
        item["BundleIsRelocatable"] = False
with open(p, "wb") as f:
    plistlib.dump(items, f)
PY

PKG_OUT="${OUT_DIR}/10RemoteHub-${PKG_VERSION}-macos-${PKG_ARCH}-Setup.pkg"
PKGBUILD_ARGS=(
  --root "${WORK_DIR}/root"
  --component-plist "${COMPONENT_PLIST}"
  --scripts "${WORK_DIR}/scripts"
  --identifier "org.remotehub.desktop.setup"
  --version "${PKG_VERSION}"
  --install-location "/"
)
if [[ -n "${PKG_SIGN_IDENTITY:-}" ]]; then
  echo "Signing installer package with: ${PKG_SIGN_IDENTITY}"
  PKGBUILD_ARGS+=(--sign "${PKG_SIGN_IDENTITY}" --timestamp)
fi
pkgbuild "${PKGBUILD_ARGS[@]}" "${PKG_OUT}"

# Optional Apple Notarization + Stapling (set NOTARY_PROFILE=<keychain-profile> once Apple Developer ID is active).
if [[ -n "${NOTARY_PROFILE:-}" ]]; then
  APP_SIG_INFO="$(codesign -dvv "${WORK_DIR}/root/Applications/10RemoteHub.app" 2>&1 || true)"
  if ! grep -Fq "Authority=Developer ID Application:" <<<"${APP_SIG_INFO}" \
    || ! grep -Eq "flags=.*runtime" <<<"${APP_SIG_INFO}" \
    || ! grep -Fq "Timestamp=" <<<"${APP_SIG_INFO}"; then
    echo "ERROR: Signed app failed Developer ID + Hardened Runtime + Timestamp preflight before notarization:" >&2
    echo "${APP_SIG_INFO}" >&2
    exit 1
  fi
  echo "Submitting ${PKG_OUT} to Apple Notary Service (profile: ${NOTARY_PROFILE})..."
  xcrun notarytool submit "${PKG_OUT}" --keychain-profile "${NOTARY_PROFILE}" --wait
  xcrun stapler staple "${PKG_OUT}"
  xcrun stapler validate "${PKG_OUT}"
  spctl -a -vv -t install "${PKG_OUT}"
fi

echo "Built unified installer: ${PKG_OUT}"
