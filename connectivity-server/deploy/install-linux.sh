#!/bin/bash
set -euo pipefail
if [[ $# != 2 || ! -x $1 || ! -f $1 || $EUID != 0 ]]; then
    echo 'usage (as root): install-linux.sh /path/to/meerkat-connectivity-server https://HOST[:PORT]' >&2
    exit 2
fi
binary=$1
origin=$2
src=$(cd -- "$(dirname -- "$0")" && pwd)
prefix=/usr/local/libexec/meerkat-private-relay
dir=/etc/meerkat-private-relay
units=/etc/systemd/system
user=meerkat-relay
service=meerkat-private-relay.service
timer=meerkat-private-relay-renew.timer
files=("$service" meerkat-private-relay-renew.service "$timer")
fail() { echo "$*" >&2; exit 1; }

exec 9>/run/lock/meerkat-private-relay-install.lock
flock -x 9
identity=$prefix/.installed-by-meerkat-v1
if [[ -f $identity ]]; then
    [[ -f $dir/admin/ca.der ]] || fail "installed CA missing; restore the deployment backup"
    fingerprint=$(sha256sum "$dir/admin/ca.der")
    [[ $(cat "$identity") == "${fingerprint%% *}" ]] || fail "installed CA differs from the deployment identity"
else
    for path in "$prefix" "$dir"; do
        [[ ! -e $path && ! -L $path ]] || fail "existing deployment path: $path"
    done
    for unit in "${files[@]}"; do
        [[ ! -e $units/$unit && ! -L $units/$unit && ! -d $units/$unit.d ]] || fail "existing unit: $unit"
        state=$(systemctl show -p LoadState --value "$unit") || [[ $state == not-found ]] || fail "cannot inspect unit: $unit"
        [[ $state == not-found ]] || fail "existing unit: $unit"
    done
    if getent passwd "$user" >/dev/null || getent group "$user" >/dev/null; then
        fail "existing service account or group: $user"
    fi
fi

# Validate the origin and existing CA identity before touching a running service.
"$binary" init --origin "$origin" --dir "$dir"
if [[ ! -f $identity ]]; then
    install -d -m 0755 "$prefix"
    fingerprint=$(sha256sum "$dir/admin/ca.der")
    printf '%s\n' "${fingerprint%% *}" > "$identity"
fi
exec 8>"$dir/admin/activation.lock"
flock -x 8
if ! getent passwd "$user" >/dev/null; then
    useradd --system --user-group --no-create-home --home-dir /nonexistent --shell /sbin/nologin "$user"
fi
chown root:"$user" "$dir/server-key.pem"
chmod 0640 "$dir/server-key.pem"
install -m 0755 "$binary" "$prefix/server.new"
mv -f "$prefix/server.new" "$prefix/meerkat-connectivity-server"
install -m 0755 "$src/renew-linux.sh" "$prefix/renew-linux.sh"
for unit in "${files[@]}"; do
    install -m 0644 "$src/$unit" "$units/$unit"
done
if command -v restorecon >/dev/null; then
    restorecon -RF "$prefix" "$dir"
    for unit in "${files[@]}"; do restorecon -F "$units/$unit"; done
fi
systemctl daemon-reload
systemctl enable "$service" "$timer"
fingerprint=$(sha256sum "$dir/server-cert.pem")
systemctl restart "$service"
printf '%s\n' "${fingerprint%% *}" > "$dir/admin/activated-sha256.tmp"
mv -f "$dir/admin/activated-sha256.tmp" "$dir/admin/activated-sha256"
systemctl start "$timer"
