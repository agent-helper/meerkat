#!/usr/bin/env bash
# Build the independent Host executable with the host profile. The desktop packaging
# hook calls this too; --out emits versioned assets for the standalone Host release.
set -euo pipefail

out=""
case "$#" in
    0) ;;
    2) if [[ "$1" == --out ]]; then out=$2; else echo "usage: $0 [--out <dir>]" >&2; exit 2; fi ;;
    *) echo "usage: $0 [--out <dir>]" >&2; exit 2 ;;
esac
if [[ -n "$out" ]]; then
    mkdir -p "$out"
    out=$(cd "$out" && pwd)
fi
cd "$(dirname "$0")/.."

case "$(uname -s)" in
    MINGW* | MSYS* | CYGWIN*) windows=1 ;;
    *) windows=0 ;;
esac
# Windows runners have `python`, not always `python3`.
python=$(command -v python3 || command -v python)

# Give both executables one source/toolchain identity. A caller may supply a release
# build ID; the installer rejects different bytes under an already installed version.
if [[ -z "${MEERKAT_HOST_BUILD_ID:-}" ]]; then
    MEERKAT_HOST_BUILD_ID=$("$python" - <<'PY'
import hashlib
import os
from pathlib import Path
import subprocess

h = hashlib.sha256(subprocess.check_output(['rustc', '-vV']))
for key, value in sorted(os.environ.items()):
    if key in {'RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'RUSTC', 'RUSTC_WRAPPER'} or key.startswith(('CARGO_PROFILE_', 'CARGO_TARGET_', 'CARGO_BUILD_')):
        h.update(key.encode() + b'=' + value.encode() + b'\0')
files = subprocess.check_output(['git', 'ls-files', '-z', '--cached', '--others',
                                 '--exclude-standard', '--', 'Cargo.toml', 'Cargo.lock',
                                 '.cargo', 'host', 'crates', 'desktop', 'scripts/build_host_service.sh'])
for name in sorted(set(files.split(b'\0')) - {b''}):
    path = Path(name.decode())
    h.update(name + b'\0')
    h.update(path.read_bytes() if path.is_file() else b'<deleted>')
print(h.hexdigest()[:24])
PY
)
fi
if [[ ! "$MEERKAT_HOST_BUILD_ID" =~ ^[a-zA-Z0-9_-]{1,40}$ ]]; then
    echo 'MEERKAT_HOST_BUILD_ID must be 1..40 ASCII letters, digits, underscores or hyphens' >&2
    exit 2
fi
export MEERKAT_HOST_BUILD_ID
if [[ "$windows" == 1 ]]; then
    # The desktop installer ships both binaries. No ad-hoc signature on Windows.
    cargo build -p meerkat-host-cli --bin meerkat-host --bin meerkat-hook --profile host --locked
else
    cargo build -p meerkat-host-cli --bin meerkat-host --profile host --locked
fi
if [[ "$(uname -s)" == Darwin ]]; then
    # Use the same final ad-hoc signature as cargo-packager. Re-signing this artifact
    # in the bundle is byte-stable, so CLI and desktop install exactly the same file.
    codesign --force -s - --options runtime --timestamp "${CARGO_TARGET_DIR:-target}/host/meerkat-host"
fi
if [[ -n "$out" ]]; then
    version=$("$python" - <<'PY'
import re
m = re.search(r'^version\s*=\s*"([^"]+)"', open('host/Cargo.toml').read(), re.M)
print(m.group(1))
PY
)
    target=$(rustc -vV | sed -n 's/^host: //p' | tr -d '\r')
    if [[ -z "$version" || -z "$target" ]]; then
        echo 'cannot determine the Host version or target' >&2
        exit 1
    fi
    built="${CARGO_TARGET_DIR:-target}/host"
    if [[ "$windows" == 1 ]]; then
        cp "$built/meerkat-host.exe" "$out/meerkat-host-$version-$target.exe"
        cp "$built/meerkat-hook.exe" "$out/meerkat-hook-$version-$target.exe"
    else
        cp "$built/meerkat-host" "$out/meerkat-host-$version-$target"
    fi
    exit 0
fi
