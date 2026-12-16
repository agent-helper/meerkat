#!/usr/bin/env bash
# Xcode Cloud pre-xcodebuild hook.
# Runs MeerkatKit macOS unit tests once per workflow run because MeerkatIroh ships
# macOS arm64 + iOS device arm64 slices (no iOS Simulator slice).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="${CI_PRIMARY_REPOSITORY_PATH:-$(cd "$SCRIPT_DIR/../.." && pwd)}"
SENTINEL="${TMPDIR:-/tmp}/meerkat-xcode-cloud/kit-tests-passed"

echo "[ci_pre_xcodebuild] workflow=${CI_WORKFLOW:-local} action=${CI_XCODEBUILD_ACTION:-unknown} build=${CI_BUILD_NUMBER:-unset}"
xcodebuild -version

if [ "${MEERKAT_RUN_KIT_TESTS:-1}" != "1" ]; then
  echo "[ci_pre_xcodebuild] Skipping MeerkatKit tests (MEERKAT_RUN_KIT_TESTS=${MEERKAT_RUN_KIT_TESTS})."
  exit 0
fi

if [ -f "$SENTINEL" ]; then
  echo "[ci_pre_xcodebuild] MeerkatKit tests already passed in this workflow run; skipping duplicate run."
  exit 0
fi

echo "[ci_pre_xcodebuild] Running MeerkatKit unit tests on macOS..."
swift test --package-path "$REPO_ROOT/ios/MeerkatKit"

mkdir -p "$(dirname "$SENTINEL")"
touch "$SENTINEL"
echo "[ci_pre_xcodebuild] MeerkatKit unit tests passed."
