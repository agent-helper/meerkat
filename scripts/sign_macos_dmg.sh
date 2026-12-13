#!/usr/bin/env bash
# Package a freshly built Meerkat.app for Developer ID distribution.
set -euo pipefail

if [[ $# != 2 || ! -x "$1/Contents/MacOS/meerkat-host" || "$2" != *.dmg ]]; then
    echo "usage: $0 <Meerkat.app> <new-output.dmg>" >&2
    exit 2
fi
if [[ -e "$2" ]]; then
    echo "Output already exists: $2" >&2
    exit 1
fi
identity=${MEERKAT_DEVELOPER_ID:-}
if [[ -z "$identity" ]]; then
    echo 'Set MEERKAT_DEVELOPER_ID to your "Developer ID Application: ..." certificate name' >&2
    exit 2
fi
if [[ "$identity" != 'Developer ID Application: '* ]]; then
    echo 'Expected a Developer ID Application certificate name' >&2
    exit 2
fi
# Stage on the destination filesystem so only a fully verified image is published.
stage=$(mktemp -d "$(dirname "$2")/.meerkat-sign.XXXXXX")
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/volume"
app="$stage/volume/Meerkat.app"
ditto "$1" "$app"
codesign --force --timestamp --options runtime --sign "$identity" "$app/Contents/MacOS/meerkat-host"
codesign --force --timestamp --options runtime --sign "$identity" "$app"
codesign --verify --deep --strict "$app"
ln -s /Applications "$stage/volume/Applications"
hdiutil create -quiet -fs HFS+ -format UDZO -volname Meerkat -srcfolder "$stage/volume" "$stage/release.dmg"
codesign --timestamp --sign "$identity" "$stage/release.dmg"
codesign --verify --strict "$stage/release.dmg"
ln "$stage/release.dmg" "$2"
