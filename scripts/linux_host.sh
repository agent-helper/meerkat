#!/bin/bash
# Runs the Host's Linux checks on a Linux machine over SSH, on this checkout as it is now:
# tracked and untracked files with uncommitted edits, without ignored files and ios/.
# The remote keeps its own target/ to reuse cached build artifacts.
# See host/README.md (Linux 实机检查).
set -euo pipefail

host=${MEERKAT_LINUX_HOST:-}
dir=${MEERKAT_LINUX_DIR:-}
jobs=${MEERKAT_LINUX_JOBS:-2}
root=$(git -C "$(dirname "$0")/.." rev-parse --show-toplevel)
packages="-p meerkat-host -p meerkat-host-cli -p meerkat-service-manager -p meerkat-client -p meerkat-protocol -p meerkat-presentation"

usage() {
	cat <<EOF
usage: scripts/linux_host.sh <command> [args]

  sync           mirror this checkout to the configured Linux directory (keeps the remote target/)
  test [args]    sync, then the Host tests of the Linux CI (args go after cargo's)
  check          sync, then test, test-support and clippy as .github/workflows/host-linux.yml
  smoke          sync, then check the real systemd user-service lifecycle
  cargo <args>   sync, then cargo <args> in the remote checkout

required: MEERKAT_LINUX_HOST (ssh destination), MEERKAT_LINUX_DIR
(new dedicated directory name under the remote home). Optional: MEERKAT_LINUX_JOBS (cargo -j, default 2).
EOF
}

remote_command() {
    python3 - "$root/scripts/linux_host_workspace.py" "$dir" "$@" <<'PYTHON'
import pathlib, shlex, sys
print(shlex.join(["python3", "-c", pathlib.Path(sys.argv[1]).read_text(), *sys.argv[2:]]))
PYTHON
}

sync() (
    : "${host:?set MEERKAT_LINUX_HOST}" "${dir:?set MEERKAT_LINUX_DIR}"
    if [[ $host == -* || ! $dir =~ ^[a-zA-Z0-9][a-zA-Z0-9._-]*$ || ! $jobs =~ ^[1-9][0-9]*$ ]]; then
        echo 'invalid SSH destination, workspace name or job count' >&2
        return 2
    fi
	cd "$root"
	local list
	list=$(mktemp)
	trap 'rm -f "$list"' EXIT
	git ls-files -co --exclude-standard -z -- . ':!ios' ':!target' ':!.meerkat-linux-validation' |
		while IFS= read -r -d '' file; do
			if [ -e "$file" ]; then printf '%s\0' "$file"; fi
		done >"$list"
	local state=clean
	if ! git diff --quiet HEAD -- . ':!ios' ||
		[ -n "$(git ls-files -o --exclude-standard -- . ':!ios')" ]; then
		state="with uncommitted changes"
	fi
	echo "sync $(git rev-parse --short HEAD) ($state) -> $host:~/$dir"
	local flags=(--null -T "$list" -czf -)
	if [ "$(uname)" = Darwin ]; then flags=(--no-xattrs --no-mac-metadata "${flags[@]}"); fi
	COPYFILE_DISABLE=1 tar "${flags[@]}" |
		ssh -o BatchMode=yes "$host" "$(remote_command sync)"
)

# Runs a shell command in the remote checkout with the rustup toolchain; a terminal here
# gets one there too, so colors work and Ctrl-C stops the remote cargo.
remote() {
	local tty=-T
	if [ -t 0 ] && [ -t 1 ]; then tty=-t; fi
	ssh -o BatchMode=yes -o ServerAliveInterval=30 "$tty" "$host" \
		"$(remote_command run ". ~/.cargo/env && export CARGO_PROFILE_DEV_DEBUG=line-tables-only CARGO_INCREMENTAL=0 CARGO_TARGET_DIR=target && $1")"
}

quoted() {
	local out="" arg
	for arg in "$@"; do out+=" $(printf '%q' "$arg")"; done
	printf '%s' "$out"
}

command=${1:-}
if [ $# -gt 0 ]; then shift; fi
case "$command" in
sync)
	sync
	;;
test)
	sync
	remote "cargo test -j$jobs --locked --no-fail-fast $packages --features meerkat-protocol/ipc$(quoted "$@")"
	;;
check)
	sync
	remote "set -e
		cargo test -j$jobs --locked --no-fail-fast $packages --features meerkat-protocol/ipc
		cargo test -j$jobs --locked --no-fail-fast -p meerkat-host --features test-support
		cargo clippy -j$jobs --locked $packages --features meerkat-protocol/ipc --all-targets -- -D warnings
		cargo clippy -j$jobs --locked -p meerkat-host --features test-support --all-targets -- -D warnings"
	;;
smoke)
	sync
	remote "cargo test -j$jobs --locked -p meerkat-host-cli --test systemd -- --ignored --nocapture"
	;;
cargo)
	if [ $# -eq 0 ]; then
		usage >&2
		exit 2
	fi
	sync
	remote "cargo$(quoted "$@")"
	;;
-h | --help | help)
	usage
	;;
*)
	usage >&2
	exit 2
	;;
esac
