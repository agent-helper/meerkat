"""Give identifiers report-local labels after the runner has checked the raw evidence."""
import collections
import re

FIELDS = {
    "device": {"deviceID", "savedOwnerDeviceID"},
    "endpoint": {"endpointID", "endpoint_id", "temporaryEndpointIDs", "clientEndpointID",
                 "hostEndpointID", "preauthorizedEndpointID", "secondTabEndpointID"},
    "host": {"hostID", "hostId", "targetHostID", "siblingHostID"},
    "epoch": {"epoch", "oldEpoch", "newEpoch"},
    "connection": {"connection_id", "connectionID", "oldConnection", "newConnection",
                   "targetConnection", "siblingConnection"},
}


def public_report(report, network=None):
    labels = {}
    counts = collections.Counter()

    def collect(value, field=""):
        if isinstance(value, dict):
            for key, child in value.items():
                collect(child, key)
        elif isinstance(value, list):
            for child in value:
                collect(child, field)
        elif isinstance(value, str) and value and value not in labels:
            for kind, fields in FIELDS.items():
                if field in fields:
                    counts[kind] += 1
                    labels[value] = f"{kind}-{counts[kind]}"
                    break

    collect(report)
    for field, label in (("mac_ip", "client.test"), ("linux_ip", "host.test"),
                         ("ssh_host", "ssh.test")):
        value = getattr(network, field, None)
        if isinstance(value, str) and value:
            labels.setdefault(value, label)
            if field == "ssh_host":
                labels.setdefault(value.rsplit("@", 1)[-1], label)
    if not labels:
        return report
    # Also scrub identifiers repeated in diagnostics or embedded route strings.
    pattern = re.compile(r"(?<![A-Za-z0-9_-])(?:" +
                         "|".join(map(re.escape, sorted(labels, key=len, reverse=True))) +
                         r")(?![A-Za-z0-9_-])")

    def scrub(value):
        if isinstance(value, dict):
            return {key: scrub(child) for key, child in value.items()}
        if isinstance(value, list):
            return [scrub(child) for child in value]
        if isinstance(value, str):
            return pattern.sub(lambda match: labels[match[0]], value)
        return value

    return scrub(report)
