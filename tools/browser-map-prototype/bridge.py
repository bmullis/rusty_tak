#!/usr/bin/env python3
"""Loopback-only browser preview for the three synthetic sandbox CoT tracks."""

import argparse
from datetime import datetime
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import mimetypes
from pathlib import Path
import socket
import ssl
from threading import Event, Lock, Thread
import time
from urllib.parse import urlsplit
from xml.etree import ElementTree as XML

DIST = Path(__file__).resolve().parent / "dist"
TRACKS = {f"rusty-tak-sandbox-{name.lower()}": f"SANDBOX-{name}"
          for name in ("ALPHA", "BRAVO", "CHARLIE")}
MAX_FRAME = 1024 * 1024


def timestamp(text):
    value = datetime.fromisoformat(text)
    if value.utcoffset() is None:
        raise ValueError("CoT time requires an offset")
    return value.timestamp()


def track_from_event(event):
    uid = event.get("uid")
    if uid not in TRACKS or not event.get("type", "").startswith("a-"):
        return None
    point = event.find("point")
    if point is None:
        return None
    try:
        latitude = float(point.get("lat", ""))
        longitude = float(point.get("lon", ""))
        updated_at, expires_at = (timestamp(event.get(key, "")) for key in ("time", "stale"))
    except (ValueError, OverflowError):
        return None
    if not (-90 <= latitude <= 90 and -180 <= longitude <= 180 and updated_at < expires_at):
        return None
    return dict(uid=uid, label=TRACKS[uid], latitude=latitude, longitude=longitude,
                updatedAt=updated_at, expiresAt=expires_at)


class Feed:
    def __init__(self, credentials):
        self.context = ssl.create_default_context(cafile=credentials / "ca.pem")
        self.context.load_cert_chain(credentials / "viewer.pem", credentials / "viewer.key")
        self.lock = Lock()
        self.tracks = {}
        self.connected = False
        self.stop = Event()

    def snapshot(self):
        with self.lock:
            now = time.time()
            return dict(connected=self.connected, tracks=sorted(
                (track for track in self.tracks.values() if track["expiresAt"] > now),
                key=lambda track: track["uid"]))

    def receive(self):
        while not self.stop.is_set():
            try:
                with socket.create_connection(("127.0.0.1", 29789), timeout=4) as raw:
                    with self.context.wrap_socket(raw, server_hostname="localhost") as stream:
                        with self.lock:
                            self.connected = True
                        self.read_events(stream)
            except (OSError, XML.ParseError, ValueError):
                pass
            finally:
                with self.lock:
                    self.connected = False
                    self.tracks.clear()
            self.stop.wait(1)

    def read_events(self, stream):
        stream.settimeout(10)
        parser = XML.XMLPullParser(events=("start", "end"))
        parser.feed(b"<stream>")
        _, root = next(parser.read_events())
        pending = 0
        while not self.stop.is_set():
            data = stream.recv(8192)
            if not data:
                return
            pending += len(data)
            if pending > MAX_FRAME:
                raise ValueError("CoT frame exceeded the preview limit")
            if b"<!" in data:
                raise ValueError("unsupported CoT markup")
            parser.feed(data)
            for action, element in parser.read_events():
                if action != "end" or element.tag != "event":
                    continue
                track = track_from_event(element)
                root.remove(element)
                pending = 0
                if track:
                    with self.lock:
                        previous = self.tracks.get(track["uid"])
                        if previous is None or track["updatedAt"] > previous["updatedAt"]:
                            self.tracks[track["uid"]] = track


def serve(feed, port):
    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            if self.headers.get("Host") not in (f"127.0.0.1:{port}", f"localhost:{port}"):
                self.send_error(403)
                return
            path = urlsplit(self.path).path
            if path == "/api/tracks":
                body, mime = json.dumps(feed.snapshot()).encode(), "application/json"
            else:
                if path == "/":
                    file = DIST / "index.html"
                elif path.startswith("/assets/"):
                    file = (DIST / path.lstrip("/")).resolve()
                else:
                    self.send_error(404)
                    return
                if not file.is_relative_to(DIST) or not file.is_file():
                    self.send_error(404)
                    return
                body, mime = file.read_bytes(), mimetypes.guess_type(file)[0] or "application/octet-stream"
            self.send_response(200)
            self.send_header("Content-Type", mime)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.send_header("X-Content-Type-Options", "nosniff")
            self.send_header("Referrer-Policy", "no-referrer")
            self.send_header("Content-Security-Policy", "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: https://basemap.nationalmap.gov; connect-src 'self' https://basemap.nationalmap.gov; worker-src blob:; frame-ancestors 'none'; base-uri 'none'")
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_):
            pass

    with ThreadingHTTPServer(("127.0.0.1", port), Handler) as server:
        Thread(target=feed.receive, daemon=True).start()
        print(f"http://127.0.0.1:{port}/", flush=True)
        try:
            server.serve_forever()
        finally:
            feed.stop.set()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--credentials", required=True, type=Path)
    parser.add_argument("--port", default=29445, type=int)
    args = parser.parse_args()
    if not (DIST / "index.html").is_file():
        parser.error("build the preview first with pnpm build")
    serve(Feed(args.credentials), args.port)
