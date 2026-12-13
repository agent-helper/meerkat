#!/bin/sh
# Install or update the latest stable Host from GitHub Releases.
set -eu

action=${1:-install}
if [ "$#" -gt 1 ] || { [ "$action" != install ] && [ "$action" != update ]; }; then
    echo "Usage: sh install.sh [install|update]" >&2
    exit 2
fi
case "$(uname -s)/$(uname -m)" in
    Linux/x86_64)
        target=x86_64-unknown-linux-gnu
        installed="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/meerkat-host.service"
        ;;
    Darwin/arm64)
        target=aarch64-apple-darwin
        installed="$HOME/Library/Application Support/Meerkat/host/bin/meerkat-host"
        ;;
    *) echo "Supported platforms: Linux x86_64 and macOS arm64." >&2; exit 1 ;;
esac

work=$(mktemp -d)
trap 'rm -rf -- "$work"' 0
repo=agent-helper/meerkat
fetch() {
    curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' --retry 3 "$@"
}
page=1
while true; do
    fetch --output "$work/releases.json" \
        "https://api.github.com/repos/$repo/releases?per_page=100&page=$page"
    tag=$(python3 - "$work/releases.json" "$work/sha256" "$target" <<'PY'
import json
import re
import sys

with open(sys.argv[1]) as source:
    releases = json.load(source)
for release in releases:
    tag = release["tag_name"]
    if not release["draft"] and not release["prerelease"] and re.fullmatch(r"host-v[0-9]+\.[0-9]+\.[0-9]+", tag):
        name = f"meerkat-host-{tag[6:]}-{sys.argv[3]}"
        assets = [asset for asset in release["assets"] if asset["name"] == name]
        if len(assets) != 1 or not re.fullmatch(r"sha256:[0-9a-f]{64}", assets[0].get("digest") or ""):
            sys.exit(f"Missing {sys.argv[3]} Host asset or SHA-256 digest for {tag}.")
        with open(sys.argv[2], "w") as output:
            print(assets[0]["digest"][7:], file=output)
        print(tag)
        break
else:
    print("next" if len(releases) == 100 else "end")
PY
    )
    case "$tag" in
        next) page=$((page + 1)) ;;
        end) echo "No stable Host release found in $repo." >&2; exit 1 ;;
        *) break ;;
    esac
done

version=${tag#host-v}
if [ "$action" = install ] && [ -e "$installed" ]; then
    # curl | sh already uses stdin. Read the confirmation from the terminal.
    if ( : <>/dev/tty ) 2>/dev/null; then
        printf 'Host already installed. Update to release %s? [y/N] ' "$version" >/dev/tty
        IFS= read -r answer </dev/tty || answer=
    else
        echo "Host already installed. Run in a terminal to confirm the update, or pass update explicitly." >&2
        exit 1
    fi
    case "$answer" in
        y|Y|[Yy][Ee][Ss]) action=update ;;
        *) echo "Update skipped."; exit 0 ;;
    esac
fi

asset="meerkat-host-$version-$target"
binary="$work/meerkat-host"
echo "Downloading $target Host $tag..." >&2
fetch --output "$binary" "https://github.com/$repo/releases/download/$tag/$asset"
case "$target" in
    *-darwin) actual=$(shasum -a 256 "$binary") ;;
    *) actual=$(sha256sum "$binary") ;;
esac
if [ "${actual%% *}" != "$(cat "$work/sha256")" ]; then
    echo "Host download failed SHA-256 verification." >&2
    exit 1
fi
chmod 700 "$binary"
if [ "$action" = update ]; then
    "$binary" upgrade
else
    "$binary" install-service --auto-start on
    "$binary" start
fi
