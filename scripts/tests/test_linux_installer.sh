#!/usr/bin/env bash
# Exercise the release script without installing a service or accessing the network.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
fixture=$(mktemp -d)
trap 'rm -rf -- "$fixture"' EXIT
cd "$fixture"
mkdir bin tmp
export HOME="$fixture/home"
case "${1:-Linux}" in
    Linux) export kernel=Linux machine=x86_64 target=x86_64-unknown-linux-gnu
           marker="$fixture/config/systemd/user/meerkat-host.service" ;;
    Darwin) export kernel=Darwin machine=arm64 target=aarch64-apple-darwin
            marker="$HOME/Library/Application Support/Meerkat/host/bin/meerkat-host" ;;
    *) exit 2 ;;
esac
export XDG_CONFIG_HOME="$fixture/config"
export PATH="$fixture/bin:$PATH" TMPDIR="$fixture/tmp"
export payload="$fixture/payload" calls="$fixture/calls"

cat >bin/uname <<'SH'
#!/usr/bin/env bash
case "$1" in -s) echo "$kernel" ;; -m) echo "$machine" ;; esac
SH
cat >bin/curl <<'SH'
#!/usr/bin/env bash
set -eu
while [[ $1 != --output ]]; do shift; done
case "$3" in
    'https://api.github.com/repos/agent-helper/meerkat/releases?per_page=100&page=1')
        cp page1.json "$2"; exit ;;
    'https://api.github.com/repos/agent-helper/meerkat/releases?per_page=100&page=2')
        cp page2.json "$2"; exit ;;
esac
[[ $3 == https://github.com/agent-helper/meerkat/releases/download/host-v1.2.3/meerkat-host-1.2.3-$target ]]
cp "$payload" "$2"
SH
cat >payload <<'SH'
#!/usr/bin/env bash
echo "$*" >> "$calls"
[[ $1 != "${fail_command:-}" ]]
SH
chmod +x bin/*
# Exercise the documented entry point with a desktop-only page, then mixed Host releases.
python3 - <<'PYTHON'
import os
import hashlib
import json
from pathlib import Path

def release(tag, draft=False, prerelease=False):
    assets = [{
        "name": "meerkat-host-1.2.3-" + os.environ["target"],
        "digest": "sha256:" + hashlib.sha256(Path("payload").read_bytes()).hexdigest(),
    }] if tag == "host-v1.2.3" else []
    return {"tag_name": tag, "draft": draft, "prerelease": prerelease, "assets": assets}

Path("page1.json").write_text(json.dumps([release("desktop-v1.2.0")] * 100))
Path("page2.json").write_text(json.dumps([
    release("host-v1.3.0", draft=True), release("host-v1.3.0-rc.1", prerelease=True),
    release("host-v1.2.3"), release("host-v1.2.2"),
]))
PYTHON
cat "$root/host/install.sh" | sh
diff -u <(printf 'install-service --auto-start on\nstart\n') "$calls"
: > "$calls"
cat "$root/host/install.sh" | sh -s -- update
diff -u <(echo upgrade) "$calls"
: > "$calls"
if fail_command=install-service sh "$root/host/install.sh"; then exit 1; fi
diff -u <(echo 'install-service --auto-start on') "$calls"
if fail_command=upgrade sh "$root/host/install.sh" update; then exit 1; fi
: > "$calls"
mkdir -p "$(dirname "$marker")"
touch "$marker"
# The shell reads the script from a pipe while confirmation comes from its controlling tty.
python3 - "$root/host/install.sh" <<'PYTHON'
import os
import pty
import select
import errno
import sys
from pathlib import Path

for answer, expected in [(b"\n", ""), (b"n\n", ""), (b"y\n", "upgrade\n")]:
    pid, tty = pty.fork()
    if pid == 0:
        os.execl("/bin/sh", "sh", "-c", 'stty sane && cat "$1" | sh', "test", sys.argv[1])
    output = b""
    try:
        while b"[y/N]" not in output:
            assert select.select([tty], [], [], 10)[0], output
            chunk = os.read(tty, 1024)
            assert chunk, output
            output += chunk
        os.write(tty, answer)
        while True:
            assert select.select([tty], [], [], 10)[0], output
            try:
                chunk = os.read(tty, 1024)
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
                break
            if not chunk:
                break
            output += chunk
        assert os.waitpid(pid, 0)[1] == 0, output
    finally:
        os.close(tty)
    assert Path("calls").read_text() == expected
    Path("calls").write_text("")
PYTHON
rm "$marker"
echo '# changed after release' >> payload
if sh "$root/host/install.sh" 2> error; then exit 1; fi
grep -q "SHA-256 verification" error
echo '[]' > page1.json
if sh "$root/host/install.sh" 2> error; then exit 1; fi
grep -q 'No stable Host release' error
[[ ! -s $calls && -z $(ls -A tmp) ]]
