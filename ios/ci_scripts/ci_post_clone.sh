#!/usr/bin/env bash
# Xcode Cloud post-clone hook (runs before SwiftPM package resolution).
# 1. Fetches and verifies prebuilt tools/apple-iroh/Artifacts from GitHub Releases
#    (keyed by sha256(versions.json)[:12]), falling back to a local Rust build only
#    when no matching prebuilt archive exists and fallback is enabled.
# 2. Generates ios/Config/Local.xcconfig from Xcode Cloud environment variables
#    (build number, optional team/bundle overrides, optional cloud/WeChat settings).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="${CI_PRIMARY_REPOSITORY_PATH:-$(cd "$SCRIPT_DIR/../.." && pwd)}"
APPLE_IROH_DIR="$REPO_ROOT/tools/apple-iroh"
CI_ARTIFACT_PY="$APPLE_IROH_DIR/ci_artifact.py"
WORK_TMP="${TMPDIR:-/tmp}/meerkat-xcode-cloud"
mkdir -p "$WORK_TMP"

log() {
  echo "[ci_post_clone] $*"
}

escape_xcconfig_url() {
  # In .xcconfig files, `//` begins a comment and truncates URLs unless escaped.
  printf '%s' "$1" | sed 's|//|/$(MEERKAT_XCCONFIG_SLASH)/|g'
}

sha256_file() {
  shasum -a 256 "$1" | awk '{print $1}'
}

download_github_release_asset() {
  local repo="$1"
  local tag="$2"
  local asset_name="$3"
  local dest="$4"

  if [ -n "${MEERKAT_GITHUB_TOKEN:-}" ]; then
    local api_url="https://api.github.com/repos/${repo}/releases/tags/${tag}"
    local asset_url
    asset_url="$(
      curl --fail --silent --show-error --location \
        -H "Authorization: Bearer ${MEERKAT_GITHUB_TOKEN}" \
        -H "Accept: application/vnd.github+json" \
        "$api_url" \
      | python3 -c '
import json, sys
target = sys.argv[1]
release = json.load(sys.stdin)
for asset in release.get("assets", []):
    if asset.get("name") == target:
        print(asset["url"])
        sys.exit(0)
sys.exit(1)
' "$asset_name"
    )" || return 1

    curl --fail --silent --show-error --location \
      -H "Authorization: Bearer ${MEERKAT_GITHUB_TOKEN}" \
      -H "Accept: application/octet-stream" \
      "$asset_url" -o "$dest"
  else
    local url="https://github.com/${repo}/releases/download/${tag}/${asset_name}"
    curl --fail --silent --show-error --location "$url" -o "$dest"
  fi
}

fetch_prebuilt_apple_iroh() {
  local hash="$1"
  local asset="apple-iroh-${hash}.tar.gz"
  local archive="$WORK_TMP/${asset}"
  local sha_file="$WORK_TMP/${asset}.sha256"
  local expected_sha="${MEERKAT_APPLE_IROH_ARTIFACT_SHA256:-}"

  if [ -n "${MEERKAT_APPLE_IROH_ARTIFACT_URL:-}" ]; then
    log "Downloading prebuilt Apple Iroh SDK from MEERKAT_APPLE_IROH_ARTIFACT_URL..."
    curl --fail --silent --show-error --location "$MEERKAT_APPLE_IROH_ARTIFACT_URL" -o "$archive"
  else
    local repo="${MEERKAT_GITHUB_REPO:-agent-helper/meerkat}"
    local tag="${MEERKAT_APPLE_IROH_RELEASE_TAG:-apple-iroh-artifacts}"
    log "Fetching prebuilt Apple Iroh SDK (${asset}) from ${repo}@${tag}..."
    if ! download_github_release_asset "$repo" "$tag" "$asset" "$archive"; then
      return 1
    fi
    if [ -z "$expected_sha" ] && download_github_release_asset "$repo" "$tag" "${asset}.sha256" "$sha_file"; then
      expected_sha="$(awk '{print $1}' "$sha_file")"
    fi
  fi

  local unpack_args=(--archive "$archive")
  if [ -n "$expected_sha" ]; then
    unpack_args+=(--sha256 "$expected_sha")
  fi
  python3 "$CI_ARTIFACT_PY" unpack "${unpack_args[@]}"
}

build_apple_iroh_from_source() {
  log "Falling back to building Apple Iroh SDK from source (this takes ~10-20 minutes)..."
  local rust_toolchain="${RUSTUP_TOOLCHAIN:-1.100.0}"

  local py_bin="python3"
  if ! "$py_bin" -c 'import sys; sys.exit(0 if sys.version_info >= (3, 12) else 1)'; then
    log "Installing python@3.12 via Homebrew..."
    export HOMEBREW_NO_AUTO_UPDATE=1
    brew install python@3.12
    py_bin="$(brew --prefix python@3.12)/bin/python3.12"
  fi

  if ! command -v rustup >/dev/null 2>&1; then
    log "Installing rustup..."
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
      | sh -s -- -y --profile minimal --default-toolchain "$rust_toolchain"
  fi
  export PATH="$HOME/.cargo/bin:$PATH"
  rustup toolchain install "$rust_toolchain" --profile minimal --target aarch64-apple-ios
  rustup default "$rust_toolchain"

  (cd "$REPO_ROOT" && "$py_bin" tools/apple-iroh/build.py --bootstrap)
}

prepare_apple_iroh() {
  if [ -d "$APPLE_IROH_DIR/Artifacts" ] && python3 "$CI_ARTIFACT_PY" verify >/dev/null 2>&1; then
    log "Existing tools/apple-iroh/Artifacts matches versions.json; reusing."
    return 0
  fi

  local hash
  hash="$(python3 "$CI_ARTIFACT_PY" hash)"
  if fetch_prebuilt_apple_iroh "$hash"; then
    log "Prebuilt Apple Iroh SDK (${hash}) is ready."
    return 0
  fi

  if [ "${MEERKAT_APPLE_IROH_ALLOW_SOURCE_BUILD:-1}" = "0" ]; then
    echo "error: prebuilt apple-iroh-${hash}.tar.gz not found and MEERKAT_APPLE_IROH_ALLOW_SOURCE_BUILD=0." >&2
    echo "Run the 'Apple Iroh SDK Artifacts' GitHub Actions workflow first." >&2
    exit 1
  fi

  build_apple_iroh_from_source
}

prepare_wechat_sdk() {
  if [ "${MEERKAT_WECHAT_ENABLED:-NO}" != "YES" ]; then
    return 0
  fi
  if [ -n "${MEERKAT_WECHAT_SDK_DIR:-}" ]; then
    return 0
  fi
  if [ -z "${MEERKAT_WECHAT_SDK_URL:-}" ]; then
    echo "error: MEERKAT_WECHAT_ENABLED=YES requires MEERKAT_WECHAT_SDK_DIR or MEERKAT_WECHAT_SDK_URL." >&2
    exit 1
  fi

  local sdk_root="$WORK_TMP/wechat-sdk"
  local archive="$WORK_TMP/wechat-sdk-archive"
  rm -rf "$sdk_root"
  mkdir -p "$sdk_root"

  log "Downloading WeChat OpenSDK from MEERKAT_WECHAT_SDK_URL..."
  curl --fail --silent --show-error --location "$MEERKAT_WECHAT_SDK_URL" -o "$archive"

  if [ -n "${MEERKAT_WECHAT_SDK_SHA256:-}" ]; then
    local actual_sha
    actual_sha="$(sha256_file "$archive")"
    if [ "$(printf '%s' "$actual_sha" | tr '[:upper:]' '[:lower:]')" != "$(printf '%s' "$MEERKAT_WECHAT_SDK_SHA256" | tr '[:upper:]' '[:lower:]')" ]; then
      echo "error: WeChat OpenSDK sha256 mismatch (got $actual_sha)." >&2
      exit 1
    fi
  fi

  if file "$archive" | grep -qi zip; then
    unzip -q "$archive" -d "$sdk_root"
  else
    tar -xf "$archive" -C "$sdk_root"
  fi

  local lib_path
  lib_path="$(find "$sdk_root" -name 'libWechatOpenSDK.a' -type f | head -n 1)"
  if [ -z "$lib_path" ]; then
    echo "error: libWechatOpenSDK.a not found inside extracted WeChat OpenSDK archive." >&2
    exit 1
  fi
  MEERKAT_WECHAT_SDK_DIR="$(dirname "$lib_path")"
  export MEERKAT_WECHAT_SDK_DIR
  log "WeChat OpenSDK prepared at $MEERKAT_WECHAT_SDK_DIR"
}

write_local_xcconfig() {
  local xcconfig="$REPO_ROOT/ios/Config/Local.xcconfig"
  local tmp_file="$WORK_TMP/Local.xcconfig"
  {
    echo "// Generated by ios/ci_scripts/ci_post_clone.sh for Xcode Cloud."
    echo "MEERKAT_XCCONFIG_SLASH = /"

    local team="${MEERKAT_DEVELOPMENT_TEAM:-${DEVELOPMENT_TEAM:-}}"
    if [ -n "$team" ]; then
      echo "DEVELOPMENT_TEAM = ${team}"
    fi

    if [ -n "${MEERKAT_BUNDLE_ID:-}" ]; then
      echo "PRODUCT_BUNDLE_IDENTIFIER = ${MEERKAT_BUNDLE_ID}"
    fi

    if [ -n "${CI_BUILD_NUMBER:-}" ]; then
      echo "CURRENT_PROJECT_VERSION = ${CI_BUILD_NUMBER}"
    fi

    if [ -n "${MEERKAT_ACCOUNT_ORIGIN:-}" ]; then
      echo "MEERKAT_ACCOUNT_ORIGIN = $(escape_xcconfig_url "$MEERKAT_ACCOUNT_ORIGIN")"
    fi

    if [ -n "${MEERKAT_APPLE_SIGN_IN_ENABLED:-}" ]; then
      echo "MEERKAT_APPLE_SIGN_IN_ENABLED = ${MEERKAT_APPLE_SIGN_IN_ENABLED}"
    fi

    if [ -n "${MEERKAT_WECHAT_ENABLED:-}" ]; then
      echo "MEERKAT_WECHAT_ENABLED = ${MEERKAT_WECHAT_ENABLED}"
    fi

    if [ -n "${MEERKAT_WECHAT_APP_ID:-}" ]; then
      echo "MEERKAT_WECHAT_APP_ID = ${MEERKAT_WECHAT_APP_ID}"
    fi

    if [ -n "${MEERKAT_WECHAT_UNIVERSAL_LINK:-}" ]; then
      echo "MEERKAT_WECHAT_UNIVERSAL_LINK = $(escape_xcconfig_url "$MEERKAT_WECHAT_UNIVERSAL_LINK")"
    fi

    if [ -n "${MEERKAT_WECHAT_ASSOCIATED_DOMAIN:-}" ]; then
      echo "MEERKAT_WECHAT_ASSOCIATED_DOMAIN = ${MEERKAT_WECHAT_ASSOCIATED_DOMAIN}"
    fi

    if [ -n "${MEERKAT_WECHAT_SDK_DIR:-}" ]; then
      echo "MEERKAT_WECHAT_SDK_DIR = ${MEERKAT_WECHAT_SDK_DIR}"
    fi
  } > "$tmp_file"

  mv "$tmp_file" "$xcconfig"
  log "Wrote ios/Config/Local.xcconfig (build=${CI_BUILD_NUMBER:-unset}, cloud=$( [ -n "${MEERKAT_ACCOUNT_ORIGIN:-}" ] && echo enabled || echo disabled ), wechat=${MEERKAT_WECHAT_ENABLED:-NO}, apple_sign_in=${MEERKAT_APPLE_SIGN_IN_ENABLED:-NO})."
}

prepare_apple_iroh
prepare_wechat_sdk
write_local_xcconfig
log "ci_post_clone finished."
