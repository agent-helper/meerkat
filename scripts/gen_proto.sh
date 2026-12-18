#!/usr/bin/env bash
# Regenerates the committed protobuf code (Rust and Swift) from proto/.
# Usage: scripts/gen_proto.sh [RUST_OUT_DIR SWIFT_OUT_DIR]   (defaults: the committed locations)
# Needs: buf, cargo, and a Swift toolchain (DEVELOPER_DIR is defaulted to Xcode.app).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
RUST_OUT="${1:-$ROOT/crates/meerkat-protocol/src/gen}"
SWIFT_OUT="${2:-$ROOT/ios/MeerkatKit/Sources/MeerkatKit/Protocol/Generated}"
KIT="$ROOT/ios/MeerkatKit"
PLUGIN_DIR="$KIT/.build/protoc-gen-swift-cache"
export DEVELOPER_DIR="${DEVELOPER_DIR:-/Applications/Xcode.app/Contents/Developer}"
BUF="${BUF:-$(command -v buf || echo "$HOME/go/bin/buf")}"

# Rust (protox + prost-build, no protoc).
cargo run -q --manifest-path "$ROOT/Cargo.toml" -p meerkat-protocol-gen -- "$RUST_OUT"

# A prebuilt generator (e.g. a Docker launcher on Windows) must match the pinned version.
if [ -n "${PROTOC_GEN_SWIFT:-}" ]; then
  VERSION="$(sed -n 's/.*swift-protobuf\.git", exact: "\([^"]*\)".*/\1/p' "$KIT/Package.swift" | head -n 1)"
  if [ -z "$VERSION" ] || [ "$("$PROTOC_GEN_SWIFT" --version | tr -d '\r')" != "protoc-gen-swift $VERSION" ]; then
    echo "error: expected protoc-gen-swift $VERSION" >&2
    exit 1
  fi
  TEMPLATE="$(sed "s|local: .*|local: $PROTOC_GEN_SWIFT|" "$ROOT/proto/buf.gen.swift.yaml")"
  (cd "$ROOT/proto" && "$BUF" generate --template "$TEMPLATE" --output "$SWIFT_OUT" .)
  exit
fi

# Swift: build protoc-gen-swift from the exact swift-protobuf version pinned in MeerkatKit.
if [ -d "$ROOT/tools/apple-iroh/Artifacts/Iroh.xcframework" ]; then
  (cd "$KIT" && swift package resolve >/dev/null)
  CHECKOUT="$KIT/.build/checkouts/swift-protobuf"
else
  SWIFT_PROTOBUF_VER="$(sed -n 's/.*swift-protobuf\.git", exact: "\([^"]*\)".*/\1/p' "$KIT/Package.swift" | head -n 1)"
  if [ -z "$SWIFT_PROTOBUF_VER" ]; then
    echo "error: could not parse pinned swift-protobuf version from $KIT/Package.swift" >&2
    exit 1
  fi
  CHECKOUT="$PLUGIN_DIR/swift-protobuf"
  if [ ! -d "$CHECKOUT/.git" ] || [ "$(git -C "$CHECKOUT" describe --tags --exact-match 2>/dev/null || true)" != "$SWIFT_PROTOBUF_VER" ]; then
    rm -rf "$CHECKOUT"
    mkdir -p "$PLUGIN_DIR"
    git clone --quiet --depth 1 --branch "$SWIFT_PROTOBUF_VER" https://github.com/apple/swift-protobuf.git "$CHECKOUT"
  fi
fi
REV="$(git -C "$CHECKOUT" rev-parse HEAD)"
if [ ! -x "$PLUGIN_DIR/protoc-gen-swift" ] || [ "$(cat "$PLUGIN_DIR/revision" 2>/dev/null)" != "$REV" ]; then
  (cd "$CHECKOUT" && swift build -c release --product protoc-gen-swift --scratch-path "$PLUGIN_DIR/build" >/dev/null)
  mkdir -p "$PLUGIN_DIR"
  cp "$PLUGIN_DIR/build/release/protoc-gen-swift" "$PLUGIN_DIR/protoc-gen-swift"
  echo "$REV" >"$PLUGIN_DIR/revision"
fi

rm -rf "$SWIFT_OUT"
mkdir -p "$SWIFT_OUT"
(cd "$ROOT/proto" && "$BUF" generate --template buf.gen.swift.yaml --output "$SWIFT_OUT" .)
