#!/usr/bin/env python3
"""Replay the RT-28i team reports to a native client connected to Rusty TAK.

Uses the private QA CA that the native client already trusts (see
docs/reference-server.md). One QA sender certificate publishes ASH, BIRCH and
CEDAR with the browser walkthrough's fixture and timing; the native client's own
certificate receives the channel. BIRCH stops after --birch-seconds while the
others continue. Every send, and the browser-map API's view of the same exchange
through the native client's identity, is logged as JSON lines.

    python3 docs/evidence/rt-28i/native_replay.py target/debug/rusty-tak \\
        --ca-dir "$REF/data/ca" --client rustytak-android --cot-port 26089 \\
        --basemap BASEMAP_DIR --log OUT.jsonl
"""

import argparse
from datetime import datetime, timezone
from http.client import HTTPSConnection
import json
from pathlib import Path
import signal
import socket
import ssl
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread
import time

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools" / "browser-map"))
from team_overview import TEAM, position, report  # noqa: E402


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("binary", type=lambda p: Path(p).resolve())
    parser.add_argument("--ca-dir", required=True, type=Path)
    parser.add_argument("--client", required=True, help="Native client certificate name under certs/")
    parser.add_argument("--sender", default="rustytak-sender")
    parser.add_argument("--cot-port", type=int, default=26089)
    parser.add_argument("--basemap", type=lambda p: Path(p).resolve())
    parser.add_argument("--birch-seconds", type=float, default=120)
    parser.add_argument("--run-seconds", type=float, default=600)
    parser.add_argument("--log", required=True, type=Path)
    args = parser.parse_args()
    certs = args.ca_dir / "certs"
    log = args.log.open("a")

    def record(kind, **fields):
        fields = {"utc": datetime.now(timezone.utc).isoformat(timespec="milliseconds"), "kind": kind, **fields}
        log.write(json.dumps(fields) + "\n")
        log.flush()
        if kind != "sent":
            print(json.dumps(fields), flush=True)

    with TemporaryDirectory(prefix="rusty-tak-rt28i-native-") as tmp:
        tmp = Path(tmp)
        store = str(tmp / "devices.sqlite")

        def operator(*command):
            return subprocess.run([args.binary, *command[:2], "--store", store, *command[2:]],
                                  check=True, capture_output=True, text=True).stdout.strip()

        operator("device", "init")
        operator("channel", "create", "--name", "team")
        ids = {}
        for name, mode in ((args.sender, "send"), (args.client, "receive")):
            ids[name] = operator("device", "create", "--cert", str(certs / name / f"{name}.pem"))
            operator("channel", "set", "--name", "team", "--id", ids[name], "--mode", mode)
        command = [
            args.binary, "--bind", f"127.0.0.1:{args.cot_port}",
            "--cert", str(certs / "localhost" / "localhost.pem"),
            "--key", str(certs / "localhost" / "localhost.nopass.key"),
            "--client-ca", str(args.ca_dir / "ca.pem"), "--device-store", store,
            "--map-bind", "127.0.0.1:0", "--map-assets", str(ROOT / "tools" / "browser-map" / "dist"),
        ]
        if args.basemap:
            command += ["--map-basemap", str(args.basemap)]
        stderr = (args.log.with_suffix(".server.log")).open("a")
        server = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=stderr, text=True)
        map_port = None
        for line in server.stdout:
            if line.startswith("Browser map listening on "):
                map_port = int(line.rsplit(":", 1)[1])
                break
        accepted = []
        Thread(target=lambda: [accepted.append(l) for l in server.stdout], daemon=True).start()
        record("server", cot=f"127.0.0.1:{args.cot_port}", map_port=map_port)

        def context(name):
            ctx = ssl.create_default_context(cafile=args.ca_dir / "ca.pem")
            ctx.load_cert_chain(certs / name / f"{name}.pem", certs / name / f"{name}.nopass.key")
            return ctx

        sender, viewer = context(args.sender), context(args.client)

        def publish(event):
            heartbeat = event.replace('type="a-f-G-U-C"', 'type="t-x-c-t"', 1).encode()
            with socket.create_connection(("127.0.0.1", args.cot_port), timeout=3) as raw:
                with sender.wrap_socket(raw, server_hostname="localhost") as tls:
                    tls.sendall(event.encode() + heartbeat)
                    with tls.makefile("rb") as echo:
                        if echo.read(len(heartbeat)) != heartbeat:
                            raise OSError("no heartbeat echo")

        def browser_view():
            connection = HTTPSConnection("localhost", map_port, context=viewer, timeout=3)
            try:
                connection.request("GET", "/map/api/tracks")
                tracks = json.loads(connection.getresponse().read())["tracks"]
                return {t["label"]: t["current"] for t in tracks}
            finally:
                connection.close()

        stopping = []
        signal.signal(signal.SIGTERM, lambda *_: stopping.append(1))
        start = time.monotonic()
        birch_stopped = False
        last_view = None
        last_birch = ""
        try:
            while not stopping and time.monotonic() - start < args.run_seconds:
                elapsed = time.monotonic() - start
                if not birch_stopped and elapsed >= args.birch_seconds:
                    birch_stopped = True
                    record("birch-stopped")
                for name in TEAM:
                    if name == "birch" and birch_stopped:
                        continue
                    now = datetime.now(timezone.utc)
                    lat, lon = position(name, elapsed)
                    event = report(f"rt28i-{name}", name.upper(), lat, lon, now)
                    try:
                        publish(event)
                        record("sent", uid=f"rt28i-{name}", time=now.isoformat(), lat=round(lat, 6), lon=round(lon, 6))
                        if name == "birch":
                            last_birch = event
                    except OSError as error:
                        record("send-failed", uid=f"rt28i-{name}", error=str(error))
                view = browser_view()
                if view != last_view:
                    record("browser-api", tracks=view)
                    last_view = view
                time.sleep(2)
        finally:
            (args.log.with_suffix(".birch-last.xml")).write_text(last_birch + "\n")
            record("stopped", accepted_events=len(accepted))
            server.terminate()
            server.wait(timeout=5)


if __name__ == "__main__":
    main()
