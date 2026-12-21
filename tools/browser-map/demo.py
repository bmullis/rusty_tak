#!/usr/bin/env python3
"""Build and run a private, throwaway Rusty TAK browser map with moving tracks."""

import argparse
from datetime import datetime, timedelta, timezone
from hmac import compare_digest
import json
from http.client import HTTPSConnection, HTTPException
from http.cookies import CookieError, SimpleCookie
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from math import cos, sin, tau
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Event, Thread
from xml.sax.saxutils import escape
import time

from local_map import LocalMap, stream_sse_response

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
ASSET = re.compile(r"/map/assets/[a-zA-Z0-9._-]+\.(?:css|m?js)\Z")
ADMIN_API = re.compile(r"/map/api/admin(?:/[a-zA-Z0-9._-]+)+\Z")


def build():
    for tool in ("node", "pnpm", "cargo"):
        if not shutil.which(tool):
            raise RuntimeError(f"Install {tool} before starting Rusty TAK. See tools/browser-map/README.md.")
    subprocess.run(["pnpm", "install", "--frozen-lockfile", "--ignore-scripts"], cwd=HERE, check=True, stdout=sys.stderr)
    subprocess.run(["pnpm", "build"], cwd=HERE, check=True, stdout=sys.stderr)
    subprocess.run(["cargo", "build", "--locked", "--bin", "rusty-tak"], cwd=ROOT, check=True, stdout=sys.stderr)
    result = subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"],
        cwd=ROOT, check=True, capture_output=True, text=True,
    )
    return Path(json.loads(result.stdout)["target_directory"]) / "debug" / "rusty-tak"


def openssl_command():
    for path in ("openssl", "/opt/homebrew/opt/openssl@3/bin/openssl",
                 "/usr/local/opt/openssl@3/bin/openssl"):
        if shutil.which(path):
            result = subprocess.run([path, "version"], capture_output=True, text=True, check=True)
            if result.stdout.startswith("OpenSSL "):
                return path
    raise RuntimeError("Install OpenSSL 3 or pass --openssl /path/to/openssl.")


def cot_timestamp(when):
    return when.astimezone(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")


def marker(uid, label, latitude, longitude, *, ttl):
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=ttl)
    uid = escape(uid, {'"': "&quot;"})
    label = escape(label, {'"': "&quot;"})
    now_z = cot_timestamp(now)
    stale_z = cot_timestamp(stale)
    return (
        f'<event version="2.0" uid="{uid}" type="a-f-G" '
        f'time="{now_z}" start="{now_z}" stale="{stale_z}" how="m-g">'
        f'<point lat="{latitude:.6f}" lon="{longitude:.6f}" hae="0" ce="0" le="0"/>'
        f'<detail><contact callsign="{label}"/></detail></event>'
    )


def publish(context, cot_port, events):
    # Wait for the session-local heartbeat after the events so the relay has
    # processed them before the sender closes its connection.
    heartbeat = events[0].replace('type="a-f-G"', 'type="t-x-c-t"', 1).encode()
    with socket.create_connection(("127.0.0.1", cot_port), timeout=3) as raw:
        with context.wrap_socket(raw, server_hostname="localhost") as tls:
            tls.sendall("".join(events).encode() + heartbeat)
            with tls.makefile("rb") as echo:
                if echo.read(len(heartbeat)) != heartbeat:
                    raise OSError("Rusty TAK closed before confirming the update")


def move_tracks(session, stop):
    context = session.client("sender")
    start = time.monotonic()
    while not stop.is_set():
        events = []
        for index, name in enumerate(("ALPHA", "BRAVO", "CHARLIE")):
            angle = (time.monotonic() - start) * tau / 60 + index * tau / 3
            latitude = 35.002 + sin(angle) * .005
            longitude = -109.994 + cos(angle) * .007
            events.append(marker(f"demo-{name.lower()}", f"DEMO-{name}", latitude, longitude, ttl=12))
        try:
            publish(context, session.cot_port, events)
        except OSError as error:
            print(f"Demo publisher reconnecting: {error}", file=sys.stderr)
        stop.wait(2)


def preview(session, control=None):
    token = secrets.token_urlsafe(32)
    context = session.client("viewer")

    class Handler(BaseHTTPRequestHandler):
        def handle_control(self, action):
            if control is None:
                self.send_error(404)
                return
            expected, stop = control
            key = self.headers.get("Authorization", "")
            if (self.headers.get("Host") != f"127.0.0.1:{self.server.server_port}"
                    or not key.isascii() or not compare_digest(key, f"Bearer {expected}")):
                self.send_error(403)
                return
            status = 204 if session.server.poll() is None else 503
            self.send_response(status)
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            if action == "down":
                stop.set()

        def proxy_upstream(self, method):
            host = f"127.0.0.1:{self.server.server_port}"
            if self.headers.get("Host") != host:
                self.send_error(403)
                return
            path = self.path.partition("?")[0]
            cookie_name = f"tak_demo_{self.server.server_port}"
            if method == "GET" and path.isascii() and compare_digest(path, f"/open/{token}"):
                self.send_response(303)
                self.send_header("Location", "/map/")
                self.send_header("Set-Cookie", f"{cookie_name}={token}; HttpOnly; SameSite=Lax; Path=/map/")
                self.send_header("Cache-Control", "no-store")
                self.send_header("Referrer-Policy", "no-referrer")
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
            if method == "GET":
                allowed = (
                    path in ("/map/", "/map/api/tracks", "/map/api/events", "/map/api/chat",
                             "/map/api/videos", "/map/api/emergencies")
                    or ASSET.fullmatch(path) is not None
                    or ADMIN_API.fullmatch(path) is not None
                )
            else:
                allowed = ADMIN_API.fullmatch(path) is not None or path == "/map/api/chat"
            if not allowed:
                self.send_error(404)
                return
            try:
                cookie = SimpleCookie(self.headers.get("Cookie", ""))
                key = cookie[cookie_name].value
            except (CookieError, KeyError):
                key = ""
            if not key.isascii() or not compare_digest(key, token):
                self.send_error(401, "Open the demo link printed by the launcher")
                return

            headers = {}
            payload = None
            if method != "GET":
                if self.headers.get("Origin") != f"http://{host}":
                    self.send_error(403)
                    return
                content_type = self.headers.get("Content-Type", "")
                if not content_type.split(";", 1)[0].strip().lower() == "application/json":
                    self.send_error(403)
                    return
                raw_len = self.headers.get("Content-Length", "0")
                if not raw_len.isdigit() or int(raw_len) > 64 * 1024:
                    self.send_error(400)
                    return
                payload = self.rfile.read(int(raw_len))
                headers = {
                    "Origin": f"https://localhost:{session.map_port}",
                    "Content-Type": "application/json",
                }

            is_sse = method == "GET" and path == "/map/api/events"
            connection = HTTPSConnection(
                "localhost",
                session.map_port,
                context=context,
                timeout=30 if is_sse else 4,
            )
            try:
                connection.request(method, self.path, body=payload, headers=headers)
                upstream = connection.getresponse()
                content_type = (upstream.getheader("Content-Type") or "").split(";", 1)[0].strip().lower()
                if content_type == "text/event-stream":
                    self.request.settimeout(30)
                    stream_sse_response(self, upstream)
                    return
                body = upstream.read()
            except (OSError, HTTPException):
                self.send_error(503, "Rusty TAK map listener unavailable")
                return
            finally:
                connection.close()

            self.send_response(upstream.status)
            for name in ("Content-Type", "Cache-Control", "Content-Security-Policy",
                         "Referrer-Policy", "X-Content-Type-Options"):
                value = upstream.getheader(name)
                if value:
                    self.send_header(name, value)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_POST(self):
            if self.path == "/__tak/down":
                self.handle_control("down")
            else:
                self.proxy_upstream("POST")

        def do_PUT(self):
            self.proxy_upstream("PUT")

        def do_GET(self):
            if self.path == "/__tak/status":
                self.handle_control("status")
                return
            self.proxy_upstream("GET")

        def log_message(self, *_):
            pass

        def setup(self):
            self.request.settimeout(5)
            super().setup()

    return ThreadingHTTPServer(("127.0.0.1", 0), Handler), token


USGS_TILES = ("https://basemap.nationalmap.gov/arcgis/rest/services/"
              "USGSImageryOnly/MapServer/tile/{z}/{y}/{x}")


def provision(session):
    session.setup()
    session.operator("channel", "create", "--name", "local")
    for name, mode in (("viewer", "receive"), ("sender", "send")):
        session.device(name)
        session.grant(name, "local", mode)
    session.operator("device", "set-admin", "--id", session.identities["viewer"], "--enabled", "true")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--openssl", help="Path to OpenSSL (default: discover it)")
    parser.add_argument("--imagery", action="store_true", help="Load USGS satellite tiles")
    args = parser.parse_args()
    try:
        openssl = args.openssl or openssl_command()
        binary = build()
        with TemporaryDirectory(prefix="rusty-tak-demo-") as directory:
            session = LocalMap(Path(directory), binary, openssl, HERE / "dist")
            provision(session)
            session.start(USGS_TILES if args.imagery else None)
            try:
                server, token = preview(session)
                with server:
                    stop = Event()
                    publisher = Thread(target=move_tracks, args=(session, stop))
                    publisher.start()
                    try:
                        print(f"Open http://127.0.0.1:{server.server_port}/open/{token}", flush=True)
                        print("Press Ctrl+C to stop the demo.", flush=True)
                        server.serve_forever()
                    finally:
                        stop.set()
                        publisher.join()
            finally:
                session.stop()
    except KeyboardInterrupt:
        return 0
    except (OSError, RuntimeError, subprocess.CalledProcessError) as error:
        details = getattr(error, "stderr", None)
        print(f"Demo could not start: {details.strip() if details else error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    def interrupt(*_):
        raise KeyboardInterrupt
    signal.signal(signal.SIGTERM, interrupt)
    sys.exit(main())
