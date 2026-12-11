#!/usr/bin/env python3
"""Exercise the compiled map and CoT listeners with disposable TLS identities."""

import argparse
from base64 import b64decode
from datetime import datetime, timedelta, timezone
from http.client import HTTPSConnection
import json
import os
from pathlib import Path
import re
import socket
import ssl
import subprocess
from tempfile import TemporaryDirectory


class Scenario:
    def __init__(self, directory, binary, openssl, assets):
        self.dir = directory
        self.binary = binary
        self.openssl = openssl
        self.assets = assets
        self.identities = {}

    def command(self, program, *args):
        return subprocess.run(
            [program, *args], cwd=self.dir, check=True, text=True, capture_output=True
        ).stdout.strip()

    def operator(self, *args):
        return self.command(self.binary, args[0], args[1], "--store", "devices.sqlite", *args[2:])

    def issue(self, name, extensions):
        req = f"{name}.csr"
        self.command(self.openssl, "req", "-new", "-nodes", "-newkey", "ec",
                     "-pkeyopt", "ec_paramgen_curve:prime256v1", "-subj", f"/CN={name}",
                     "-keyout", f"{name}.key", "-out", req)
        ext = self.dir / f"{name}.ext"
        ext.write_text(extensions)
        self.command(self.openssl, "x509", "-req", "-in", req, "-CA", "ca.pem", "-CAkey",
                     "ca.key", "-CAcreateserial", "-days", "1", "-extfile", ext,
                     "-out", f"{name}.pem")

    def setup(self):
        self.command(self.openssl, "req", "-x509", "-newkey", "ec", "-pkeyopt",
                     "ec_paramgen_curve:prime256v1", "-nodes", "-days", "1", "-subj",
                     "/CN=Browser Map Test CA", "-keyout", "ca.key", "-out", "ca.pem",
                     "-addext", "basicConstraints=critical,CA:TRUE",
                     "-addext", "keyUsage=critical,keyCertSign,cRLSign")
        self.issue("server", "extendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost\n")
        self.operator("device", "init")
        for name in ("atlas", "birch"):
            self.operator("channel", "create", "--name", name)
        for alias, channel, mode in (
            ("atlas-sender", "atlas", "send"),
            ("birch-sender", "birch", "send"),
            ("atlas-viewer", "atlas", "receive"),
            ("birch-viewer", "birch", "receive"),
            ("observer", None, None),
            ("unregistered", None, None),
        ):
            self.issue(alias, "extendedKeyUsage=clientAuth\n")
            if alias != "unregistered":
                self.identities[alias] = self.operator("device", "create", "--cert", f"{alias}.pem")
            if channel:
                self.grant(alias, channel, mode)

    def grant(self, alias, channel, mode):
        self.operator("channel", "set", "--name", channel, "--id",
                      self.identities[alias], "--mode", mode)

    def client(self, alias):
        context = ssl.create_default_context(cafile=self.dir / "ca.pem")
        if alias:
            context.load_cert_chain(self.dir / f"{alias}.pem", self.dir / f"{alias}.key")
        return context

    def start(self, tiles=None):
        args = [
            self.binary, "--bind", "127.0.0.1:0", "--map-bind", "127.0.0.1:0",
            "--map-assets", str(self.assets), "--cert", "server.pem", "--key", "server.key",
            "--client-ca", "ca.pem", "--device-store", "devices.sqlite",
        ]
        if tiles:
            args.extend(("--map-tiles", tiles))
        stderr = (self.dir / "server.log").open("a")
        self.server = subprocess.Popen(args, cwd=self.dir, stdout=subprocess.PIPE,
                                       stderr=stderr, text=True)
        stderr.close()
        for prefix, attr in (("Listening on ", "cot_port"), ("Browser map listening on ", "map_port")):
            line = self.server.stdout.readline().strip()
            assert line.startswith(prefix), (line, (self.dir / "server.log").read_text())
            setattr(self, attr, int(line.rsplit(":", 1)[1]))

    def stop(self):
        self.server.terminate()
        try:
            self.server.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.server.kill()
            self.server.wait(timeout=5)
        self.server.stdout.close()

    def get(self, alias, path, expected=200, headers=None):
        connection = HTTPSConnection("localhost", self.map_port, context=self.client(alias), timeout=5)
        try:
            connection.request("GET", path, headers=headers or {})
            response = connection.getresponse()
            data = response.read()
            assert response.status == expected, (alias, path, response.status, data)
            assert response.getheader("Cache-Control") == "no-store"
            return data
        finally:
            connection.close()

    def publish(self, alias, label, *, uid="shared-fixture-uid", stale_seconds=110):
        now = datetime.now(timezone.utc)
        stale = now + timedelta(seconds=stale_seconds)
        longitude = "-109.99" if alias.startswith("atlas") else "-109.90"
        data = (
            f'<event version="2.0" uid="{uid}" type="a-f-G" time="{now.isoformat()}" '
            f'start="{now.isoformat()}" stale="{stale.isoformat()}" how="m-g">'
            f'<point lat="35.0" lon="{longitude}" hae="0" ce="0" le="0"/>'
            f'<detail><contact callsign="{label}"/><channel>atlas</channel></detail></event>'
        ).encode()
        # Wait for the server's session-local heartbeat echo after the publish.
        # It establishes ordering even when the publication should be invisible.
        ping = data.replace(b'type="a-f-G"', b'type="t-x-c-t"')
        with socket.create_connection(("127.0.0.1", self.cot_port), timeout=5) as raw:
            with self.client(alias).wrap_socket(raw, server_hostname="localhost") as tls:
                tls.sendall(data + ping)
                echo = bytearray()
                while len(echo) < len(ping):
                    part = tls.recv(8192)
                    assert part, "disconnected before heartbeat echo"
                    echo.extend(part)
                assert echo == ping, echo

    def tracks(self, alias, labels):
        result = json.loads(self.get(alias, "/map/api/tracks"))
        tracks = result["tracks"]
        assert sorted(track["label"] for track in tracks) == sorted(labels), (alias, tracks)
        return result

    def initial_publications(self):
        self.publish("atlas-sender", "ATLAS-ONE")
        self.publish("birch-sender", "BIRCH-ONE")

    def check_api(self):
        api = "/map/api/tracks"
        for path in ("/map/", api):
            self.get(None, path, 401, {"X-SSL-Client-Cert": self.identities["atlas-viewer"]})
            self.get("unregistered", path, 403)
        html = self.get("atlas-viewer", "/map/").decode()
        for path in re.findall(r'(?:href|src)="(/map/assets/[^"]+)"', html):
            self.get("atlas-viewer", path)
            self.get(None, path, 401)
        assert "/map/assets/" in html
        self.tracks("observer", [])
        self.initial_publications()
        atlas = self.tracks("atlas-viewer", ["ATLAS-ONE"])
        birch = self.tracks("birch-viewer", ["BIRCH-ONE"])
        assert atlas["tiles"] is None
        assert atlas["tracks"][0]["id"] != birch["tracks"][0]["id"]
        assert atlas["tracks"][0]["uid"] == birch["tracks"][0]["uid"]
        forged = self.get("birch-viewer", api + "?channel=atlas",
                          headers={"X-SSL-Client-Cert": self.identities["atlas-viewer"]})
        assert b"BIRCH-ONE" in forged and b"ATLAS-ONE" not in forged
        self.tracks("atlas-sender", [])  # Sending alone does not grant view access.
        self.publish("birch-viewer", "RECEIVE-ONLY-SPOOF", uid="unused-uid")
        self.publish("atlas-sender", "STALE", uid="stale-uid", stale_seconds=-1)
        self.tracks("birch-viewer", ["BIRCH-ONE"])
        self.tracks("atlas-viewer", ["ATLAS-ONE"])

        self.grant("atlas-viewer", "atlas", "none")
        self.tracks("atlas-viewer", [])
        self.tracks("birch-viewer", ["BIRCH-ONE"])
        self.grant("atlas-viewer", "atlas", "receive")
        self.publish("atlas-sender", "ATLAS-TWO")
        self.tracks("atlas-viewer", ["ATLAS-TWO"])

        self.grant("atlas-sender", "atlas", "none")
        self.grant("atlas-sender", "birch", "send")
        self.tracks("atlas-viewer", [])
        self.tracks("birch-viewer", ["BIRCH-ONE"])
        self.publish("atlas-sender", "ATLAS-NEW-CHANNEL")
        self.tracks("birch-viewer", ["BIRCH-ONE", "ATLAS-NEW-CHANNEL"])
        self.operator("device", "disable", "--id", self.identities["atlas-sender"])
        self.tracks("birch-viewer", ["BIRCH-ONE"])
        self.operator("device", "disable", "--id", self.identities["birch-viewer"])
        self.get("birch-viewer", api, 403)


def browser_page(browser, scenario, name):
    origin = f"https://localhost:{scenario.map_port}"
    context = browser.new_context(client_certificates=[{
        "origin": origin,
        "certPath": str(scenario.dir / f"{name}.pem"),
        "keyPath": str(scenario.dir / f"{name}.key"),
    }])
    return context.new_page(), origin + "/map/"


def browser_check(scenario, channel):
    from playwright.sync_api import expect, sync_playwright

    os.environ["NODE_EXTRA_CA_CERTS"] = str(scenario.dir / "ca.pem")
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel=channel)
        atlas, url = browser_page(browser, scenario, "atlas-viewer")
        birch, _ = browser_page(browser, scenario, "birch-viewer")
        for page in (atlas, birch):
            result = page.goto(url)
            assert result.status == 200, result.status

        for page, own, other in ((atlas, "ATLAS-ONE", "BIRCH-ONE"), (birch, "BIRCH-ONE", "ATLAS-ONE")):
            expect(page.get_by_role("button", name=f"Select {own} on map")).to_be_visible()
            expect(page.get_by_role("button", name=f"Select {other} on map")).to_have_count(0)
            expect(page.locator(".track-row")).to_have_count(1)
        assert atlas.get_by_role("button", name="Hide imagery").count() == 0
        scenario.grant("atlas-viewer", "atlas", "none")
        expect(atlas.get_by_text("No visible tracks")).to_be_visible()
        expect(atlas.get_by_role("button", name="Select ATLAS-ONE on map")).to_have_count(0)
        expect(birch.get_by_role("button", name="Select BIRCH-ONE on map")).to_be_visible()
        atlas.reload()
        expect(atlas.get_by_text("No visible tracks")).to_be_visible()
        scenario.grant("atlas-viewer", "atlas", "receive")
        scenario.publish("atlas-sender", "ATLAS-NEW")
        expect(atlas.get_by_role("button", name="Select ATLAS-NEW on map")).to_be_visible()
        scenario.operator("device", "disable", "--id", scenario.identities["atlas-viewer"])
        expect(atlas.get_by_role("status")).to_have_text("Access denied")
        expect(atlas.locator(".track-marker")).to_have_count(0)
        browser.close()


def basemap_check(scenario, channel):
    from playwright.sync_api import expect, sync_playwright

    pixel = b64decode(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/"
        "ScLbtAAAAABJRU5ErkJggg=="
    )
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel=channel)
        page, url = browser_page(browser, scenario, "birch-viewer")
        page.route("https://tiles.example.test/**", lambda route: route.fulfill(
            status=200, body=pixel, headers={"access-control-allow-origin": "*",
                                             "content-type": "image/png"}
        ))
        with page.expect_response(lambda response: response.url.startswith(
                "https://tiles.example.test/") and response.ok):
            assert page.goto(url).status == 200
        page.get_by_role("button", name="Hide imagery").click()
        expect(page.get_by_role("button", name="Show imagery")).to_be_visible()
        browser.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=lambda path: Path(path).resolve())
    parser.add_argument("--openssl", default="openssl")
    parser.add_argument("--browser-channel", help="Also test a Playwright browser, e.g. chrome")
    args = parser.parse_args()
    assets = Path(__file__).resolve().parent / "dist"
    if not (assets / "index.html").is_file():
        parser.error("build the browser map first with pnpm build")
    if not args.binary.is_file():
        parser.error("build the server first with cargo build --locked")
    with TemporaryDirectory(prefix="rusty-tak-map-") as path:
        directory = Path(path)
        scenario = Scenario(directory, args.binary, args.openssl, assets)
        scenario.setup()
        try:
            scenario.start()
            if args.browser_channel:
                scenario.initial_publications()
                browser_check(scenario, args.browser_channel)
                print("Browser: concurrent channel isolation, revocation, reload and recovery passed")
            else:
                scenario.check_api()
                print("HTTPS: mTLS, directional isolation, UID reuse, revocation and reassignment passed")
        finally:
            scenario.stop()
        tiles = "https://tiles.example.test/{z}/{y}/{x}.png"
        try:
            scenario.start(tiles)
            assert scenario.tracks("observer", [])["tiles"] == tiles
            print("Configured basemap returned; latest positions cleared on restart")
            if args.browser_channel:
                basemap_check(scenario, args.browser_channel)
                print("Browser: requested configured tiles and toggled imagery")
        finally:
            scenario.stop()


if __name__ == "__main__":
    main()
