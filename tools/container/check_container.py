#!/usr/bin/env python3
"""End-to-end container smoke test for Rusty TAK's Dockerfile and runtime invariants."""

import argparse
from http.client import HTTPSConnection
import json
import os
from pathlib import Path
import shutil
import socket
import ssl
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
import uuid


def run(cmd, *, cwd=None, check=True):
    return subprocess.run(cmd, cwd=cwd, check=check, text=True, capture_output=True)


def discover_openssl():
    for path in (
        "openssl",
        "/opt/homebrew/opt/openssl@3/bin/openssl",
        "/usr/local/opt/openssl@3/bin/openssl",
    ):
        if shutil.which(path):
            result = subprocess.run([path, "version"], capture_output=True, text=True, check=False)
            if result.returncode == 0 and result.stdout.startswith("OpenSSL "):
                return path
    raise RuntimeError("Install OpenSSL 3 or pass --openssl /path/to/openssl.")


def free_loopback_port():
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def generate_fixtures(certs_dir, openssl):
    """Create disposable synthetic CA, server, client, and corrupt cert files."""
    run(
        [
            openssl,
            "req",
            "-x509",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:prime256v1",
            "-nodes",
            "-days",
            "1",
            "-subj",
            "/CN=Rusty TAK Container Smoke CA",
            "-keyout",
            "ca.key",
            "-out",
            "ca.pem",
            "-addext",
            "basicConstraints=critical,CA:TRUE",
            "-addext",
            "keyUsage=critical,keyCertSign,cRLSign",
        ],
        cwd=certs_dir,
    )

    def issue(name, extensions):
        csr = f"{name}.csr"
        ext_path = certs_dir / f"{name}.ext"
        ext_path.write_text(extensions)
        run(
            [
                openssl,
                "req",
                "-new",
                "-nodes",
                "-newkey",
                "ec",
                "-pkeyopt",
                "ec_paramgen_curve:prime256v1",
                "-subj",
                f"/CN={name}",
                "-keyout",
                f"{name}.key",
                "-out",
                csr,
            ],
            cwd=certs_dir,
        )
        run(
            [
                openssl,
                "x509",
                "-req",
                "-in",
                csr,
                "-CA",
                "ca.pem",
                "-CAkey",
                "ca.key",
                "-CAcreateserial",
                "-days",
                "1",
                "-extfile",
                str(ext_path),
                "-out",
                f"{name}.pem",
            ],
            cwd=certs_dir,
        )

    issue("server", "extendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost,IP:127.0.0.1\n")
    issue("client", "extendedKeyUsage=clientAuth\n")
    (certs_dir / "corrupt.pem").write_text("not a valid pem certificate\n")

    # Ensure container UID 10001 can read disposable fixture files on Linux & macOS.
    for path in certs_dir.iterdir():
        os.chmod(path, 0o644)


def wait_for_healthy(docker, container_name, timeout=45):
    deadline = time.monotonic() + timeout
    last_status = None
    while time.monotonic() < deadline:
        inspect = run(
            [
                docker,
                "inspect",
                "--format",
                "{{.State.Running}} {{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}",
                container_name,
            ]
        )
        parts = inspect.stdout.strip().split()
        running = parts[0] if parts else "false"
        health = parts[1] if len(parts) > 1 else "none"
        last_status = f"running={running} health={health}"
        if running != "true":
            logs = run([docker, "logs", container_name], check=False)
            raise RuntimeError(
                f"Container {container_name} exited before becoming healthy "
                f"({last_status}):\nSTDOUT:\n{logs.stdout}\nSTDERR:\n{logs.stderr}"
            )
        if health == "healthy":
            return
        time.sleep(1)
    logs = run([docker, "logs", container_name], check=False)
    raise TimeoutError(
        f"Timed out waiting for {container_name} to become healthy "
        f"(last={last_status}):\nSTDOUT:\n{logs.stdout}\nSTDERR:\n{logs.stderr}"
    )


def verify_mtls_cot_heartbeat(cot_port, certs_dir):
    ctx = ssl.create_default_context(cafile=str(certs_dir / "ca.pem"))
    ctx.load_cert_chain(str(certs_dir / "client.pem"), str(certs_dir / "client.key"))
    ping = (
        b'<event version="2.0" uid="container-smoke-ping" type="t-x-c-t" '
        b'time="2026-12-19T00:00:00Z" start="2026-12-19T00:00:00Z" '
        b'stale="2026-12-19T00:05:00Z" how="m-g">'
        b'<point lat="0" lon="0" hae="0" ce="0" le="0"/></event>'
    )
    with socket.create_connection(("127.0.0.1", cot_port), timeout=5) as raw:
        with ctx.wrap_socket(raw, server_hostname="localhost") as tls:
            tls.sendall(ping)
            echo = bytearray()
            while len(echo) < len(ping):
                chunk = tls.recv(4096)
                assert chunk, "CoT connection closed before heartbeat echo"
                echo.extend(chunk)
            assert bytes(echo) == ping, f"Unexpected heartbeat echo: {echo!r}"


def verify_browser_map_mtls(map_port, certs_dir):
    # Unauthenticated request must fail closed with 401.
    unauth_ctx = ssl.create_default_context(cafile=str(certs_dir / "ca.pem"))
    conn = HTTPSConnection("localhost", map_port, context=unauth_ctx, timeout=5)
    try:
        conn.request("GET", "/map/api/tracks")
        resp = conn.getresponse()
        resp.read()
        assert resp.status == 401, f"Expected 401 without client cert, got {resp.status}"
    finally:
        conn.close()

    # Registered mTLS client must receive 200 JSON tracks payload.
    auth_ctx = ssl.create_default_context(cafile=str(certs_dir / "ca.pem"))
    auth_ctx.load_cert_chain(str(certs_dir / "client.pem"), str(certs_dir / "client.key"))
    conn = HTTPSConnection("localhost", map_port, context=auth_ctx, timeout=5)
    try:
        conn.request("GET", "/map/api/tracks")
        resp = conn.getresponse()
        body = resp.read()
        assert resp.status == 200, f"Expected 200 with registered client cert, got {resp.status}: {body!r}"
        payload = json.loads(body.decode())
        assert "tracks" in payload, payload
    finally:
        conn.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--image",
        help="Reuse an existing container image tag instead of building Dockerfile",
    )
    parser.add_argument(
        "--keep-image",
        action="store_true",
        help="Keep the temporary built image after the smoke test finishes",
    )
    parser.add_argument("--docker", default="docker")
    parser.add_argument("--openssl", help="Path to OpenSSL 3 CLI (auto-discovered if omitted)")
    args = parser.parse_args()
    openssl = args.openssl or discover_openssl()

    repo_root = Path(__file__).resolve().parents[2]
    suffix = uuid.uuid4().hex[:10]
    built_temp_image = args.image is None
    image = args.image or f"rusty-tak-smoke:{suffix}"
    containers = []

    def track_name(label):
        name = f"rusty-tak-smoke-{label}-{suffix}"
        containers.append(name)
        return name

    try:
        if built_temp_image:
            print(f"Building container image {image} from {repo_root / 'Dockerfile'}...", flush=True)
            build = subprocess.run(
                [args.docker, "build", "-t", image, str(repo_root)],
                check=False,
            )
            if build.returncode != 0:
                raise RuntimeError(f"docker build failed with exit code {build.returncode}")

        # 1. Verify non-root user, binary version, bundled map assets, and empty certs dir.
        uid = run([args.docker, "run", "--rm", "--entrypoint", "id", image, "-u"]).stdout.strip()
        gid = run([args.docker, "run", "--rm", "--entrypoint", "id", image, "-g"]).stdout.strip()
        assert uid != "0" and gid != "0", f"Container must not run as root (uid={uid}, gid={gid})"
        assert uid == "10001" and gid == "10001", f"Expected uid/gid 10001, got {uid}:{gid}"

        version = run([args.docker, "run", "--rm", image, "--version"]).stdout.strip()
        assert version.startswith("Rusty TAK "), f"Unexpected --version output: {version!r}"

        asset_check = run(
            [
                args.docker,
                "run",
                "--rm",
                "--entrypoint",
                "sh",
                image,
                "-c",
                "test -f /usr/share/rusty-tak/map-assets/index.html && "
                "test -z \"$(ls -A /etc/rusty-tak/certs)\"",
            ]
        )
        assert asset_check.returncode == 0
        print(f"PASS: non-root ({uid}:{gid}), {version}, bundled map assets, zero embedded secrets", flush=True)

        with TemporaryDirectory(prefix="rusty-tak-container-smoke-") as tmp:
            tmp_path = Path(tmp)
            certs_dir = tmp_path / "certs"
            data_dir = tmp_path / "data"
            certs_dir.mkdir(mode=0o755)
            data_dir.mkdir(mode=0o777)
            os.chmod(tmp_path, 0o755)
            os.chmod(certs_dir, 0o755)
            os.chmod(data_dir, 0o777)

            generate_fixtures(certs_dir, openssl)

            # 2. Initialize devices.sqlite using the container's own CLI.
            def cli_run(*cli_args):
                cname = track_name(f"cli-{len(containers)}")
                res = run(
                    [
                        args.docker,
                        "run",
                        "--name",
                        cname,
                        "-v",
                        f"{certs_dir}:/etc/rusty-tak/certs:ro",
                        "-v",
                        f"{data_dir}:/var/lib/rusty-tak",
                        image,
                        *cli_args,
                    ]
                )
                return res.stdout.strip()

            cli_run("device", "init", "--store", "/var/lib/rusty-tak/devices.sqlite")
            client_id = cli_run(
                "device",
                "create",
                "--store",
                "/var/lib/rusty-tak/devices.sqlite",
                "--cert",
                "/etc/rusty-tak/certs/client.pem",
            )
            assert len(client_id) == 64, f"Unexpected device ID: {client_id!r}"
            cli_run(
                "channel",
                "create",
                "--store",
                "/var/lib/rusty-tak/devices.sqlite",
                "--name",
                "smoke",
            )
            cli_run(
                "channel",
                "set",
                "--store",
                "/var/lib/rusty-tak/devices.sqlite",
                "--name",
                "smoke",
                "--id",
                client_id,
                "--mode",
                "both",
            )
            print("PASS: initialized SQLite device store & directional channel via container CLI", flush=True)

            # 3. Start container with hardened runtime flags, verify HEALTHCHECK -> healthy,
            #    verify /readyz returns 200, and verify mTLS CoT + browser map from host.
            cot_port = free_loopback_port()
            map_port = free_loopback_port()
            live_name = track_name("live")
            run(
                [
                    args.docker,
                    "run",
                    "-d",
                    "--name",
                    live_name,
                    "--read-only",
                    "--tmpfs",
                    "/tmp:noexec,nosuid,size=16m",
                    "--security-opt",
                    "no-new-privileges:true",
                    "--cap-drop",
                    "ALL",
                    "-p",
                    f"127.0.0.1:{cot_port}:8089",
                    "-p",
                    f"127.0.0.1:{map_port}:8444",
                    "-v",
                    f"{certs_dir}:/etc/rusty-tak/certs:ro",
                    "-v",
                    f"{data_dir}:/var/lib/rusty-tak",
                    image,
                    "--bind",
                    "0.0.0.0:8089",
                    "--allow-non-loopback-bind",
                    "--cert",
                    "/etc/rusty-tak/certs/server.pem",
                    "--key",
                    "/etc/rusty-tak/certs/server.key",
                    "--client-ca",
                    "/etc/rusty-tak/certs/ca.pem",
                    "--device-store",
                    "/var/lib/rusty-tak/devices.sqlite",
                    "--health-bind",
                    "127.0.0.1:8090",
                    "--map-bind",
                    "0.0.0.0:8444",
                    "--map-assets",
                    "/usr/share/rusty-tak/map-assets",
                ]
            )

            wait_for_healthy(args.docker, live_name)
            readyz = run(
                [
                    args.docker,
                    "exec",
                    live_name,
                    "curl",
                    "--silent",
                    "--show-error",
                    "--write-out",
                    "\n%{http_code}",
                    "http://127.0.0.1:8090/readyz",
                ]
            )
            lines = readyz.stdout.strip().splitlines()
            assert lines[-1] == "200", f"Expected HTTP 200 from /readyz, got: {readyz.stdout!r}"
            assert json.loads("\n".join(lines[:-1])) == {"ready": True}, readyz.stdout

            verify_mtls_cot_heartbeat(cot_port, certs_dir)
            verify_browser_map_mtls(map_port, certs_dir)

            run([args.docker, "stop", "--time", "10", live_name])
            exit_code = run(
                [args.docker, "inspect", "--format", "{{.State.ExitCode}}", live_name]
            ).stdout.strip()
            assert exit_code == "0", f"Expected clean SIGTERM exit 0, got {exit_code}"
            print("PASS: container reached healthy, /readyz=200, host mTLS CoT & map verified, clean SIGTERM exit", flush=True)

            # 4. Fail-closed startup checks.
            fail_cases = [
                ("missing-flags", [], "--bind"),
                (
                    "default-loopback-enforced",
                    [
                        "--bind",
                        "0.0.0.0:8089",
                        "--cert",
                        "/etc/rusty-tak/certs/server.pem",
                        "--key",
                        "/etc/rusty-tak/certs/server.key",
                        "--client-ca",
                        "/etc/rusty-tak/certs/ca.pem",
                    ],
                    "loopback",
                ),
                (
                    "health-bind-loopback-only",
                    [
                        "--bind",
                        "0.0.0.0:8089",
                        "--allow-non-loopback-bind",
                        "--health-bind",
                        "0.0.0.0:8090",
                        "--cert",
                        "/etc/rusty-tak/certs/server.pem",
                        "--key",
                        "/etc/rusty-tak/certs/server.key",
                        "--client-ca",
                        "/etc/rusty-tak/certs/ca.pem",
                    ],
                    "loopback",
                ),
                (
                    "missing-cert",
                    [
                        "--bind",
                        "127.0.0.1:8089",
                        "--cert",
                        "/etc/rusty-tak/certs/does-not-exist.pem",
                        "--key",
                        "/etc/rusty-tak/certs/server.key",
                        "--client-ca",
                        "/etc/rusty-tak/certs/ca.pem",
                    ],
                    "does-not-exist.pem",
                ),
                (
                    "corrupt-cert",
                    [
                        "--bind",
                        "127.0.0.1:8089",
                        "--cert",
                        "/etc/rusty-tak/certs/corrupt.pem",
                        "--key",
                        "/etc/rusty-tak/certs/server.key",
                        "--client-ca",
                        "/etc/rusty-tak/certs/ca.pem",
                    ],
                    "no PEM certificates",
                ),
            ]
            for label, container_args, expected_err in fail_cases:
                cname = track_name(f"fail-{label}")
                res = run(
                    [
                        args.docker,
                        "run",
                        "--name",
                        cname,
                        "-v",
                        f"{certs_dir}:/etc/rusty-tak/certs:ro",
                        "-v",
                        f"{data_dir}:/var/lib/rusty-tak",
                        image,
                        *container_args,
                    ],
                    check=False,
                )
                assert res.returncode != 0, f"Case {label} unexpectedly succeeded"
                assert expected_err in res.stderr, (
                    f"Case {label} stderr missing {expected_err!r}: {res.stderr!r}"
                )
            print("PASS: all fail-closed startup cases rejected cleanly", flush=True)

        print("ALL CONTAINER SMOKE CHECKS PASSED", flush=True)
    finally:
        for cname in reversed(containers):
            run([args.docker, "rm", "-f", cname], check=False)
        if built_temp_image and not args.keep_image:
            run([args.docker, "rmi", "-f", image], check=False)


if __name__ == "__main__":
    try:
        main()
    except Exception as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        sys.exit(1)
