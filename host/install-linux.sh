#!/bin/sh
# Compatibility entry point for existing curl | sh commands.
set -eu
script=$(mktemp)
trap 'rm -f -- "$script"' 0
curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' --retry 3 \
    --output "$script" https://raw.githubusercontent.com/agent-helper/meerkat/main/host/install.sh
sh "$script" "$@"
