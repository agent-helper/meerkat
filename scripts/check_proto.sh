#!/usr/bin/env bash
# Lints and format-checks proto/, and verifies the committed generated code matches a fresh generation.
# Exits non-zero on lint errors, unformatted proto files, or drift. Leaves no files behind.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BUF="${BUF:-$(command -v buf || echo "$HOME/go/bin/buf")}"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

"$BUF" lint "$ROOT/proto"
"$BUF" format --diff --exit-code "$ROOT/proto"

"$ROOT/scripts/gen_proto.sh" "$TMP/rust" "$TMP/swift"
diff -r "$TMP/rust" "$ROOT/crates/meerkat-protocol/src/gen"
diff -r "$TMP/swift" "$ROOT/ios/MeerkatKit/Sources/MeerkatKit/Protocol/Generated"
echo "proto: lint ok, formatted, generated code up to date"
