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
from tempfile import TemporaryDirectory
import time

from demo import cot_timestamp
from local_map import LocalMap


class Scenario(LocalMap):
    def setup(self):
        super().setup()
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
            self.device(alias, registered=alias != "unregistered")
            if channel:
                self.grant(alias, channel, mode)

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
        now_z = cot_timestamp(now)
        stale_z = cot_timestamp(stale)
        longitude = "-109.99" if alias.startswith("atlas") else "-109.90"
        xml = (
            f'<event version="2.0" uid="{uid}" type="a-f-G" time="{now_z}" '
            f'start="{now_z}" stale="{stale_z}" how="m-g">'
            f'<point lat="35.0" lon="{longitude}" hae="0" ce="0" le="0"/>'
            f'<detail><contact callsign="{label}"/><channel>atlas</channel></detail></event>'
        )
        assert "+00:00" not in xml and now_z.endswith("Z") and stale_z.endswith("Z"), xml
        data = xml.encode()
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

    def tracks(self, alias, labels, *, lapsed=()):
        result = json.loads(self.get(alias, "/map/api/tracks"))
        tracks = result["tracks"]
        assert sorted(track["label"] for track in tracks) == sorted(labels), (alias, tracks)
        assert sorted(t["label"] for t in tracks if not t["current"]) == sorted(lapsed), (alias, tracks)
        return result

    def initial_publications(self):
        self.publish("atlas-sender", "ATLAS-ONE")
        self.publish("birch-sender", "BIRCH-ONE")

    def check_api(self):
        api = "/map/api/tracks"
        for path in ("/map/", api, "/map/api/admin/status"):
            self.get(None, path, 401, {"X-SSL-Client-Cert": self.identities["atlas-viewer"]})
            self.get("unregistered", path, 403)
        for non_admin in ("atlas-viewer", "birch-viewer", "observer"):
            self.get(non_admin, "/map/api/admin/status", 403)
        html = self.get("atlas-viewer", "/map/").decode()
        for path in re.findall(r'(?:href|src)="(/map/assets/[^"]+)"', html):
            self.get("atlas-viewer", path)
            self.get(None, path, 401)
        assert "/map/assets/" in html
        self.tracks("observer", [])
        self.initial_publications()
        atlas = self.tracks("atlas-viewer", ["ATLAS-ONE"])
        birch = self.tracks("birch-viewer", ["BIRCH-ONE"])
        assert atlas["isAdmin"] is False and birch["isAdmin"] is False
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

        # A report past its CoT stale time stays listed as a last report, under
        # the same channel check as current reports.
        self.publish("atlas-sender", "ATLAS-LAPSED", uid="lapsed-uid", stale_seconds=2)
        time.sleep(2.5)
        lapsed = self.tracks("atlas-viewer", ["ATLAS-ONE", "ATLAS-LAPSED"], lapsed=["ATLAS-LAPSED"])
        last = next(t for t in lapsed["tracks"] if t["label"] == "ATLAS-LAPSED")
        assert last["updatedAt"] < last["staleAt"] < time.time(), last
        self.tracks("birch-viewer", ["BIRCH-ONE"])
        self.tracks("observer", [])

        self.grant("atlas-viewer", "atlas", "none")
        self.tracks("atlas-viewer", [])
        self.tracks("birch-viewer", ["BIRCH-ONE"])
        self.grant("atlas-viewer", "atlas", "receive")
        self.publish("atlas-sender", "ATLAS-TWO")
        self.tracks("atlas-viewer", ["ATLAS-TWO", "ATLAS-LAPSED"], lapsed=["ATLAS-LAPSED"])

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


def write_basemap(directory):
    """A one-tile operator basemap fixture."""
    pixel = b64decode(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/"
        "ScLbtAAAAABJRU5ErkJggg=="
    )
    (directory / "12" / "789").mkdir(parents=True)
    (directory / "12" / "789" / "1606.png").write_bytes(pixel)
    (directory / "secret.png").write_bytes(b"not a tile")
    (directory / "metadata.json").write_text(json.dumps({
        "name": "Fixture area", "attribution": "Synthetic fixture", "format": "png",
        "minzoom": 10, "maxzoom": 14, "bounds": [-110.02, 34.98, -109.97, 35.02],
    }))
    return pixel


def check_basemap_api(scenario, pixel):
    snapshot = scenario.tracks("observer", [])
    assert snapshot["tiles"] is None
    assert snapshot["basemap"]["tiles"] == "/map/basemap/{z}/{x}/{y}.png", snapshot
    tile = "/map/basemap/12/789/1606.png"
    assert scenario.get("observer", tile) == pixel
    scenario.get(None, tile, 401)
    scenario.get("unregistered", tile, 403)
    for path in ("/map/basemap/12/789/1607.png", "/map/basemap/16/1/1.png",
                 "/map/basemap/12/789/../../secret.png", "/map/basemap/metadata.json",
                 "/map/basemap/12/789/1606.jpg"):
        scenario.get("observer", path, 404)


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
            expect(page.get_by_role("button", name="Admin", exact=True)).to_have_count(0)
        atlas.get_by_role("button", name="Layers", exact=True).click()
        expect(atlas.get_by_role("region", name="Map layers")).to_contain_text("No basemap configured")
        atlas.keyboard.press("Escape")
        expect(atlas.get_by_role("region", name="Map layers")).to_have_count(0)
        scenario.grant("atlas-viewer", "atlas", "none")
        expect(atlas.get_by_text("No visible tracks")).to_be_visible()
        expect(atlas.get_by_role("button", name="Select ATLAS-ONE on map")).to_have_count(0)
        expect(birch.get_by_role("button", name="Select BIRCH-ONE on map")).to_be_visible()
        atlas.reload()
        expect(atlas.get_by_text("No visible tracks")).to_be_visible()
        scenario.grant("atlas-viewer", "atlas", "receive")
        scenario.publish("atlas-sender", "ATLAS-NEW")
        expect(atlas.get_by_role("button", name="Select ATLAS-NEW on map")).to_be_visible()

        # Brief transient poll failures keep the live map populated; sustained
        # failures switch to Reconnecting and clear live items until recovery.
        transient = []

        def fail_once(route):
            transient.append(route.request.url)
            if len(transient) == 1:
                route.fulfill(status=503, body="temporarily unavailable")
            else:
                route.abort("failed")

        birch.route("**/map/api/tracks", fail_once, times=2)
        deadline = time.monotonic() + 5
        while len(transient) < 2 and time.monotonic() < deadline:
            birch.wait_for_timeout(100)
        assert len(transient) == 2, transient
        birch.wait_for_timeout(200)
        expect(birch.locator(".link-status")).to_have_text("Connected")
        expect(birch.get_by_role("button", name="Select BIRCH-ONE on map")).to_be_visible()

        birch.route("**/map/api/tracks", lambda route: route.abort("failed"))
        expect(birch.locator(".link-status")).to_have_text("Reconnecting", timeout=6000)
        expect(birch.locator(".track-marker")).to_have_count(0)
        birch.unroute("**/map/api/tracks")
        expect(birch.locator(".link-status")).to_have_text("Connected", timeout=6000)
        expect(birch.get_by_role("button", name="Select BIRCH-ONE on map")).to_be_visible()

        scenario.operator("device", "disable", "--id", scenario.identities["atlas-viewer"])
        expect(atlas.locator(".link-status")).to_have_text("Access denied")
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
        page.set_viewport_size({"width": 393, "height": 650})
        for selector in (".maplibregl-ctrl-zoom-in", ".maplibregl-ctrl-attrib-button"):
            control = page.locator(selector)
            expect(control).to_be_visible()
            expect(control).to_have_css("width", "44px")
            expect(control).to_have_css("height", "44px")
        page.get_by_role("button", name="Layers", exact=True).click()
        imagery = page.get_by_role("checkbox", name="Server imagery")
        expect(imagery).to_be_checked()
        imagery.uncheck()
        expect(imagery).not_to_be_checked()
        imagery.check()
        expect(imagery).to_be_checked()
        # A transient failed poll must not drop the configured imagery layer.
        failed = []
        page.route("**/map/api/tracks", lambda route: (failed.append(1), route.fulfill(status=503, body="")), times=1)
        deadline = time.monotonic() + 4
        while not failed and time.monotonic() < deadline:
            page.wait_for_timeout(100)
        assert failed
        page.wait_for_timeout(200)
        expect(page.locator(".link-status")).to_have_text("Connected")
        expect(imagery).to_be_checked()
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
        scenario.start()
        try:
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
        scenario.start(tiles)
        try:
            assert scenario.tracks("observer", [])["tiles"] == tiles
            print("Configured basemap returned; latest positions cleared on restart")
            if args.browser_channel:
                basemap_check(scenario, args.browser_channel)
                print("Browser: requested configured tiles and toggled imagery")
        finally:
            scenario.stop()
        basemap = directory / "basemap"
        pixel = write_basemap(basemap)
        scenario.start(basemap=basemap)
        try:
            check_basemap_api(scenario, pixel)
            print("Operator basemap: authenticated same-origin tiles, bounded paths")
        finally:
            scenario.stop()


if __name__ == "__main__":
    main()
