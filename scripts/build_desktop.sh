#!/usr/bin/env bash
# cargo-packager invokes this from desktop/. Both programs remain independent.
set -euo pipefail
cd "$(dirname "$0")/.."
bash scripts/build_host_service.sh
# Always rebuild normally: diagnostics builds overwrite the desktop release executable.
cargo build -p meerkat --release --locked
built="${CARGO_TARGET_DIR:-target}"
mkdir -p desktop/.host-bundle
rm -f desktop/.host-bundle/meerkat-hook.exe
case "$(uname -s)" in
    MINGW* | MSYS* | CYGWIN*)
        cp "$built/host/meerkat-host.exe" "$built/release/meerkat-host.exe"
        cp "$built/host/meerkat-hook.exe" desktop/.host-bundle/meerkat-hook.exe
        ;;
    *) cp "$built/host/meerkat-host" "$built/release/meerkat-host" ;;
esac
