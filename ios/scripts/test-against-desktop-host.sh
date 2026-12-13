#!/bin/bash
# Isolated production peer MOBILE service interop. The Swift tests own private
# temporary Host/config/invitation files and never use installed app credentials.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
if [[ $# -gt 0 ]]; then
    echo 'Usage: ios/scripts/test-against-desktop-host.sh' >&2
    echo 'Runs isolated peer MOBILE interop tests without arguments.' >&2
    exit 2
fi
cd "$root"
export CARGO_TARGET_DIR="$root/target"
export CARGO_PROFILE_DEV_DEBUG=0
export CARGO_INCREMENTAL=0
cargo build --offline --locked -p meerkat-host --example peer-mobile-harness --features test-support
export MEERKAT_PEER_MOBILE_HARNESS="$root/target/debug/examples/peer-mobile-harness"
exec swift test --package-path "$root/ios/MeerkatKit" --skip-update --filter PeerMobileInteropTests
