#!/bin/sh
set -eu
dir=/etc/meerkat-private-relay
binary=/usr/local/libexec/meerkat-private-relay/meerkat-connectivity-server
unit=meerkat-private-relay.service

# Compare with the last certificate successfully activated, so a failed service
# operation will be retried even after the certificate itself has been renewed.
exec 9>"$dir/admin/activation.lock"
flock -x 9
"$binary" renew --dir "$dir"
fingerprint=$(sha256sum "$dir/server-cert.pem")
fingerprint=${fingerprint%% *}
last=$(cat "$dir/admin/activated-sha256" 2>/dev/null || true)
if [ "$last" != "$fingerprint" ] && systemctl is-active --quiet "$unit"; then
    systemctl try-restart "$unit"
    systemctl is-active --quiet "$unit"
    printf '%s\n' "$fingerprint" > "$dir/admin/activated-sha256.tmp"
    mv -f "$dir/admin/activated-sha256.tmp" "$dir/admin/activated-sha256"
fi
