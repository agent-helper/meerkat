#!/usr/bin/env bash
# Run on a disposable GitHub-hosted macOS runner, from the repository root.
set -euo pipefail
: "${RUNNER_TEMP:?}" "${MACOS_CERTIFICATE_P12_BASE64:?}" "${MACOS_CERTIFICATE_PASSWORD:?}"
: "${MEERKAT_DEVELOPER_ID:?}" "${APPLE_ID:?}" "${APPLE_TEAM_ID:?}" "${APPLE_APP_SPECIFIC_PASSWORD:?}"

host_binary=
case $# in
    0) ;; # Desktop release
    2) [[ $1 == --host && -f $2 && -x $2 ]] || { echo "Expected --host <executable>" >&2; exit 2; }
       host_binary=$2 ;;
    *) echo "Usage: $0 [--host <executable>]" >&2; exit 2 ;;
esac

umask 077
work=$(mktemp -d "$RUNNER_TEMP/meerkat-sign.XXXXXX")
keychain="$work/signing.keychain-db"
mount="$work/mounted"
cleanup() {
    if [[ -d "$mount/Meerkat.app" ]]; then hdiutil detach "$mount" -force || return 1; fi
    security delete-keychain "$keychain" 2>/dev/null || true
    rm -rf "$work"
}
trap cleanup EXIT

password=$(openssl rand -hex 32)
printf '%s' "$MACOS_CERTIFICATE_P12_BASE64" | base64 -D > "$work/signing.p12"
security create-keychain -p "$password" "$keychain"
security unlock-keychain -p "$password" "$keychain"
security import "$work/signing.p12" -k "$keychain" -P "$MACOS_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
security set-key-partition-list -S apple-tool:,apple: -s -k "$password" "$keychain" >/dev/null
security list-keychains -d user -s "$keychain"
unset MACOS_CERTIFICATE_P12_BASE64 MACOS_CERTIFICATE_PASSWORD password

if [[ -n "$host_binary" ]]; then
    identity=$MEERKAT_DEVELOPER_ID
    codesign --force --timestamp --options runtime --identifier app.meerkat.host \
        --sign "$identity" "$host_binary"
    codesign --verify --strict "$host_binary"
    submission="$work/host.zip"
    ditto -c -k --keepParent "$host_binary" "$submission"
else
    dmg=dist/Meerkat-macos-arm64.dmg
    bash scripts/sign_macos_dmg.sh dist/Meerkat.app "$dmg"
    submission=$dmg
fi

auth=(--apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" --password "$APPLE_APP_SPECIFIC_PASSWORD")
submission_status=0
xcrun notarytool submit "$submission" "${auth[@]}" --wait --output-format json > "$work/submission.json" || submission_status=$?
cat "$work/submission.json"
if [[ ! -s "$work/submission.json" ]]; then exit 1; fi
if [[ $(plutil -extract status raw "$work/submission.json") != Accepted ]]; then
    submission_id=$(plutil -extract id raw "$work/submission.json")
    xcrun notarytool log "$submission_id" "${auth[@]}"
    exit 1
fi
if (( submission_status != 0 )); then exit "$submission_status"; fi
# Standalone Mach-O tickets are available online. Publish these exact signed bytes.
if [[ -n "$host_binary" ]]; then exit 0; fi
xcrun stapler staple "$dmg"
xcrun stapler validate "$dmg"
codesign --verify --strict "$dmg"

# The DMG ticket covers its nested app. Staple that app for offline ZIP installs.
hdiutil attach "$dmg" -readonly -nobrowse -mountpoint "$mount"
ditto "$mount/Meerkat.app" "$work/Meerkat.app"
hdiutil detach "$mount"
xcrun stapler staple "$work/Meerkat.app"
xcrun stapler validate "$work/Meerkat.app"
codesign --verify --deep --strict "$work/Meerkat.app"
spctl --assess --type execute "$work/Meerkat.app"
ditto -c -k --sequesterRsrc --keepParent "$work/Meerkat.app" dist/Meerkat-macos-arm64.zip
