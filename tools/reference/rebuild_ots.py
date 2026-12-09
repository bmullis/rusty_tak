#!/usr/bin/env python3
"""Rebuild the disposable RT-04 reference twice; needs Python, Docker Compose."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import secrets
import shutil
import socket
import ssl
import subprocess
import tempfile
import time

OTS = "ghcr.io/brian7704/opentakserver@sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341"
RABBIT = "rabbitmq@sha256:d74949457982b2e9d353f8c983f6b490b3b19b83c75209761c338df4c886fc52"


def wait_for(check, description):
    deadline = time.monotonic() + 180
    while time.monotonic() < deadline:
        if check():
            return
        time.sleep(2)
    raise RuntimeError(f"Timed out waiting for {description}")


def run_round(root, project, port, https_port=None, *, exercise=None, https_verify=None):
    data = root / "data"
    data.mkdir(mode=0o700)
    config = {
        "OTS_DATA_FOLDER": "/data", "OTS_CA_FOLDER": "/data/ca",
        "SQLALCHEMY_DATABASE_URI": "sqlite:////data/ots.db",
        "OTS_RABBITMQ_SERVER_ADDRESS": "rabbitmq",
        "OTS_CA_PASSWORD": secrets.token_hex(32),
        "OTS_SSL_STREAMING_PORT": port, "OTS_SSL_VERIFICATION_MODE": 2,
        "OTS_ENABLE_TCP_STREAMING_PORT": False, "OTS_MEDIAMTX_ENABLE": False,
        "OTS_ENABLE_PLUGINS": False, "OTS_LISTENER_ADDRESS": "0.0.0.0",
    }
    if https_port is not None:
        # OTS defaults generate these per process. Provisioning and web login
        # must share the password salt; session signing must survive restart.
        config.update(SECURITY_PASSWORD_SALT=secrets.token_hex(32),
                      SECRET_KEY=secrets.token_hex(32))
    (data / "config.yml").write_text(json.dumps(config))
    (root / "rabbitmq.conf").write_text(
        "deprecated_features.permit.transient_nonexcl_queues = true\n")
    common = {
        "image": OTS, "platform": "linux/amd64", "user": "0:0",
        "environment": {"OTS_DATA_FOLDER": "/data"},
        "volumes": ["./data:/data"], "healthcheck": {"disable": True},
        "depends_on": {"rabbitmq": {"condition": "service_healthy"}},
    }
    services = {
        "rabbitmq": {"image": RABBIT,
            "volumes": ["./rabbitmq.conf:/etc/rabbitmq/conf.d/20-reference.conf:ro"],
            "healthcheck": {"test": ["CMD", "rabbitmq-diagnostics", "-q", "ping"],
                            "interval": "5s", "timeout": "5s", "retries": 30}},
        "web": dict(common),
        "tls": dict(common, entrypoint=["eud_handler", "--ssl"],
                    ports=[f"127.0.0.1:{port}:{port}"]),
        "parser": dict(common, entrypoint=["cot_parser"]),
    }
    if https_port is not None:
        from https_reference import configure_https
        configure_https(root, services, https_port)
    (root / "compose.json").write_text(json.dumps({"services": services}))
    shutil.copyfile(Path(__file__).with_name("provision_ots.py"), root / "provision.py")
    command = ["docker", "compose", "-p", project, "-f", str(root / "compose.json")]

    def compose(*args, check=True):
        result = subprocess.run(command + list(args), capture_output=True, text=True,
                                timeout=240)
        # Logs may contain generated credentials. Never print them into evidence.
        with (root / "commands.log").open("a") as log:
            log.write(result.stdout + result.stderr)
        if check and result.returncode:
            raise RuntimeError(f"Compose {args[0]} failed; private log: {root}/commands.log")
        return result

    try:
        compose("up", "-d", "rabbitmq", "web")
        wait_for(lambda: compose("exec", "-T", "web", "curl", "-fsS",
                 "http://127.0.0.1:8081/api/health", check=False).returncode == 0,
                 "web health")
        version = compose("exec", "-T", "web", "python", "-c",
            "import importlib.metadata; print(importlib.metadata.version('opentakserver'))").stdout.strip()
        assert version == "1.7.0", version
        compose("cp", str(root / "provision.py"), "web:/tmp/provision.py")
        compose("exec", "-T", "web", "python", "/tmp/provision.py",
                *(["--https"] if https_port is not None else []))
        compose("up", "-d", "tls", "parser")

        def parser_ready():
            result = compose("exec", "-T", "rabbitmq", "rabbitmqctl",
                             "list_queues", "name", "consumers", check=False)
            return result.returncode == 0 and any(
                line.split() == ["cot_parser", "1"] for line in result.stdout.splitlines())

        wait_for(parser_ready, "one cot_parser consumer")
        print("PASS OTS 1.7.0; cot_parser consumers=1", flush=True)
        ca = data / "ca"

        def connect(name):
            context = ssl.create_default_context(cafile=str(ca / "ca.pem"))
            # TLS 1.2 makes certificate rejection synchronous at the handshake.
            context.maximum_version = ssl.TLSVersion.TLSv1_2
            if name:
                context.load_cert_chain(ca / f"certs/{name}/{name}.pem",
                                        ca / f"certs/{name}/{name}.nopass.key")
            with socket.create_connection(("127.0.0.1", port), timeout=5) as raw:
                with context.wrap_socket(raw, server_hostname="localhost") as tls:
                    assert tls.getpeercert()

        def tls_ready():
            try:
                connect("rustytak-sender")
                return True
            except (OSError, ssl.SSLError):
                return False

        wait_for(tls_ready, "verified mutual TLS")
        for name in ("rustytak-sender", "rustytak-recipient"):
            connect(name)
            print(f"PASS {name}: TLS 1.2 with CA and localhost verification", flush=True)
        try:
            connect(None)
        except ssl.SSLError as error:
            assert error.reason == "SSLV3_ALERT_HANDSHAKE_FAILURE", error
            print(f"PASS missing client certificate denied: {error.reason}", flush=True)
        else:
            raise AssertionError("Unauthenticated client accepted")
        wait_for(lambda: any("PEER_DID_NOT_RETURN_A_CERTIFICATE" in path.read_text()
                             for path in (data / "logs").glob("*.log")),
                 "server log confirmation of certificate denial")
        print("PASS server log: PEER_DID_NOT_RETURN_A_CERTIFICATE", flush=True)
        fingerprints = {}
        for name, path in {"ca": ca / "ca.pem", "sender": ca / "certs/rustytak-sender/rustytak-sender.pem"}.items():
            der = ssl.PEM_cert_to_DER_cert(path.read_text())
            fingerprints[name] = hashlib.sha256(der).hexdigest()
        print(json.dumps({"certificate_sha256": fingerprints}), flush=True)
        if https_port is not None:
            from https_reference import verify_https
            verify_https = https_verify or verify_https
            compose("up", "-d", "https")
            verify_https(data, https_port)
            compose("down", "--volumes", "--remove-orphans")
            compose("up", "-d")
            wait_for(parser_ready, "one cot_parser consumer after restart")
            verify_https(data, https_port)
            print("PASS HTTPS replay after clean stack/network restart", flush=True)
        if exercise is not None:
            exercise(data, port)
        return fingerprints
    finally:
        compose("down", "--volumes", "--remove-orphans")
        print("PASS stack stopped and project volumes removed", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=24089)
    args = parser.parse_args()
    if not 1024 <= args.port <= 65535 or args.port == 18089:
        parser.error("Use a nonprivileged test port other than QA port 18089")
    os.umask(0o077)
    # Fail before starting anything if the host port is already in use.
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", args.port))
    with tempfile.TemporaryDirectory(prefix="rustytak-rt04-") as directory:
        root = Path(directory)
        project = "rustytak-rt04-" + secrets.token_hex(4)
        fingerprints = []
        for number in (1, 2):
            current = root / f"round-{number}"
            current.mkdir(mode=0o700)
            print(f"Round {number}: fresh disposable data, project {project}", flush=True)
            fingerprints.append(run_round(current, project, args.port))
        assert all(fingerprints[0][key] != fingerprints[1][key] for key in ("ca", "sender"))
        print("PASS recreated stack with different CA and sender certificates", flush=True)
    print("PASS disposable credentials and logs removed", flush=True)


if __name__ == "__main__":
    main()
