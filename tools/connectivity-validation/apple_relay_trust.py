#!/usr/bin/env python3
"""Run the opt-in MeerkatKit relay trust test with owned loopback fixtures."""

import base64
from contextlib import ExitStack, contextmanager
import json
import os
from pathlib import Path
import re
import socket
import ssl
import subprocess
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[2]


def openssl(work, *args):
    subprocess.run(["openssl", *args], cwd=work, check=True, capture_output=True, timeout=10)


def make_certificates(work, relay_ip="127.0.0.1"):
    for name in ("root", "other-root"):
        openssl(work, "req", "-x509", "-sha256", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-pkeyopt", "ec_param_enc:named_curve",
                "-nodes", "-keyout", f"{name}.key", "-out", f"{name}.pem", "-days", "1",
                "-subj", f"/CN=Meerkat {name}", "-addext", "basicConstraints=critical,CA:TRUE",
                "-addext", "keyUsage=critical,keyCertSign,cRLSign")
        openssl(work, "x509", "-in", f"{name}.pem", "-outform", "DER", "-out", f"{name}.der")
    for name, san in (("relay", f"IP:{relay_ip}"), ("wrong-name", "DNS:localhost")):
        openssl(work, "req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-pkeyopt", "ec_param_enc:named_curve",
                "-nodes", "-keyout", f"{name}.key", "-out", f"{name}.csr", "-subj", "/CN=Meerkat relay")
        (work / "extensions").write_text(f"basicConstraints=critical,CA:FALSE\nextendedKeyUsage=serverAuth\nsubjectAltName={san}\n")
        openssl(work, "x509", "-req", "-sha256", "-in", f"{name}.csr", "-CA", "root.pem", "-CAkey", "root.key",
                "-CAcreateserial", "-out", f"{name}.pem", "-extfile", "extensions", "-days", "1")


@contextmanager
def observe_tls(work, certificate):
    """Record alerts from the actual iroh client handshake, not a dial timeout."""
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(work / f"{certificate}.pem", work / f"{certificate}.key")
    observations = []
    with socket.create_server(("127.0.0.1", 0)) as listener:
        listener.settimeout(0.2)
        stop = threading.Event()

        def accept():
            while not stop.is_set():
                try:
                    stream, _ = listener.accept()
                except TimeoutError:
                    continue
                with stream:
                    stream.settimeout(2)
                    try:
                        with context.wrap_socket(stream, server_side=True):
                            observations.append("ACCEPTED")
                    except ssl.SSLError as error:
                        observations.append(error.reason)
                    except OSError:
                        continue

        thread = threading.Thread(target=accept)
        thread.start()
        try:
            yield f"https://127.0.0.1:{listener.getsockname()[1]}/", observations
        finally:
            stop.set()
            thread.join()


@contextmanager
def fixture_process(work, log_name, command, *, host=False):
    with (work / log_name).open("w") as log:
        process = subprocess.Popen(command, stdin=subprocess.PIPE if host else subprocess.DEVNULL,
                                   stdout=log, stderr=log, cwd=work,
                                   env=dict(os.environ, HOME=str(work), TMPDIR=str(work)))
        try:
            yield process
        finally:
            if process.poll() is None:
                if host:
                    process.stdin.close()  # EOF triggers the fixture's own graceful shutdown.
                else:
                    process.terminate()
                try:
                    process.wait(timeout=20)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
            if process.returncode:
                raise RuntimeError(f"{log_name} fixture exited {process.returncode}")


def ready(process, read):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline and process.poll() is None:
        value = read()
        if value is not None:
            return value
        time.sleep(0.05)
    raise RuntimeError("fixture readiness deadline expired")


def read_json(path):
    try:
        return json.loads(path.read_text())
    except (FileNotFoundError, json.JSONDecodeError):
        return None


def run(work):
    make_certificates(work)
    (work / "relay.toml").write_text(
        'https_bind_addr = "127.0.0.1:0"\ncertificate = "relay.pem"\n'
        'private_key = "relay.key"\nadmission_file = "admission.toml"\n'
        'max_connections = 16\nreload_interval_ms = 50\nclient_rx_bytes_per_second = 8388608\n'
    )
    admission = work / "admission.toml"
    admission.write_text("endpoint_ids = []\n")
    target = ROOT / "target/debug"
    with ExitStack() as stack:
        relay = stack.enter_context(fixture_process(work, "relay.log", [
            target / "meerkat-connectivity-server", "--config", work / "relay.toml",
        ]))
        address = ready(relay, lambda: re.search(r"private TLS relay listening on (127\.0\.0\.1:\d+)",
                                                 (work / "relay.log").read_text())).group(1)
        host_output = work / "host.json"
        host = stack.enter_context(fixture_process(work, "host.log", [
            target / "examples/peer-mobile-harness", "--private-output", host_output,
            "--relay", f"https://{address}/", "--relay-ca-der", work / "root.der",
            "--bind", "127.0.0.1:0", "--lifetime-seconds", "240",
        ], host=True))
        export = ready(host, lambda: read_json(host_output))
        host_id = base64.urlsafe_b64decode(export["pairing"]["binding"]["endpointId"] + "=").hex()
        # PeerMemoryStore uses a fixed public test identity derived from [3; 32].
        client_id = "ed4928c628d1c2c6eae90338905995612959273a5c63f93636c14614ac8737d1"
        pending = work / "admission.new"
        pending.write_text("endpoint_ids = " + json.dumps([host_id, client_id]) + "\n")
        pending.replace(admission)

        wrong_root = stack.enter_context(observe_tls(work, "relay"))
        absent_root = stack.enter_context(observe_tls(work, "relay"))
        wrong_name = stack.enter_context(observe_tls(work, "wrong-name"))
        fixture = work / "fixture.json"
        with open(fixture, "x", opener=lambda path, flags: os.open(path, flags, 0o600)) as file:
            json.dump(dict(pairingLink=export["pairingLink"],
                           root=base64.b64encode((work / "root.der").read_bytes()).decode(),
                           wrongRoot=base64.b64encode((work / "other-root.der").read_bytes()).decode(),
                           wrongRootURL=wrong_root[0], absentRootURL=absent_root[0], wrongNameURL=wrong_name[0]), file)
        subprocess.run(["swift", "test", "--package-path", ROOT / "ios/MeerkatKit", "--skip-update",
                        "--skip-build", "--filter", "PeerRelayTrustInteropTests"],
                       env=dict(os.environ, MEERKAT_APPLE_RELAY_FIXTURE=str(fixture)), check=True, timeout=90)
    for name, (_, alerts), expected in (
        ("wrong root", wrong_root, "TLSV1_ALERT_UNKNOWN_CA"),
        ("absent root", absent_root, "TLSV1_ALERT_UNKNOWN_CA"),
        ("wrong SAN", wrong_name, "SSLV3_ALERT_BAD_CERTIFICATE"),
    ):
        if expected not in alerts or "ACCEPTED" in alerts:
            raise RuntimeError(f"{name}: expected {expected}, observed {alerts}")
        print(f"{name}: {expected}")
    if host_output.exists() or Path(export["configDir"]).exists():
        raise RuntimeError("Host fixture did not remove its configuration and invitation")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="meerkat-apple-relay-") as directory:
        run(Path(directory))
