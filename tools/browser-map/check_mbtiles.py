#!/usr/bin/env python3
"""End-to-end Playwright Chrome verification for RT-40 built-in `.mbtiles` offline tile server."""

import argparse
from datetime import datetime, timedelta, timezone
import gzip
from http.client import HTTPSConnection
import json
import math
import os
from pathlib import Path
import socket
import sqlite3
import struct
from tempfile import TemporaryDirectory
import zlib

from demo import cot_timestamp
from local_map import LocalMap


def make_solid_png(width=256, height=256, rgb=(24, 30, 38)):
    """Build a spec-valid RGB PNG tile with stdlib zlib/struct (zero external deps)."""
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    row = b"\x00" + bytes(rgb) * width
    idat = zlib.compress(row * height, level=6)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", idat) + chunk(b"IEND", b"")


PIXEL_PNG = make_solid_png()


def check_no_overflow(page, label):
    overflow = page.evaluate("document.documentElement.scrollWidth - window.innerWidth")
    assert overflow <= 1, f"Horizontal overflow on {label}: {overflow}px"


def lon_lat_to_xyz(lon, lat, z):
    n = 1 << z
    x = int((lon + 180.0) / 360.0 * n)
    lat_rad = math.radians(lat)
    y = int((1.0 - math.asinh(math.tan(lat_rad)) / math.pi) / 2.0 * n)
    return max(0, min(n - 1, x)), max(0, min(n - 1, y))


def write_raster_mbtiles(path: Path):
    """Build a synthetic raster PNG `.mbtiles` covering all tiles inside its declared bounds."""
    west, south, east, north = -110.02, 34.98, -109.97, 35.02
    min_z, max_z = 11, 13
    conn = sqlite3.connect(path)
    try:
        conn.executescript(
            """
            CREATE TABLE metadata (name TEXT, value TEXT);
            CREATE TABLE tiles (
                zoom_level INTEGER,
                tile_column INTEGER,
                tile_row INTEGER,
                tile_data BLOB
            );
            CREATE UNIQUE INDEX tile_index ON tiles (zoom_level, tile_column, tile_row);
            """
        )
        metadata = [
            ("name", "Offline Field Topo"),
            ("format", "png"),
            ("bounds", f"{west},{south},{east},{north}"),
            ("center", "-109.995,35.0,12"),
            ("minzoom", str(min_z)),
            ("maxzoom", str(max_z)),
            (
                "attribution",
                '<a href="https://example.invalid">Synthetic Offline Topo</a> '
                '<script>window.__rt40_xss=true</script> Public Domain',
            ),
            ("description", "Synthetic RT-40 raster MBTiles fixture"),
        ]
        conn.executemany("INSERT INTO metadata (name, value) VALUES (?, ?)", metadata)

        # Populate every tile intersecting the declared bounds (plus 1-tile margin) at min_z..max_z
        # using MBTiles TMS row numbering: tms_y = (1 << z) - 1 - xyz_y.
        sample_tile = None
        for z in range(min_z, max_z + 1):
            n = 1 << z
            x_min, y_top = lon_lat_to_xyz(west, north, z)
            x_max, y_bot = lon_lat_to_xyz(east, south, z)
            for x in range(max(0, x_min - 1), min(n - 1, x_max + 1) + 1):
                for xyz_y in range(max(0, y_top - 1), min(n - 1, y_bot + 1) + 1):
                    tms_y = n - 1 - xyz_y
                    conn.execute(
                        "INSERT INTO tiles (zoom_level, tile_column, tile_row, tile_data) VALUES (?, ?, ?, ?)",
                        (z, x, tms_y, PIXEL_PNG),
                    )
                    if z == 12 and sample_tile is None:
                        sample_tile = (z, x, xyz_y)
        conn.commit()
    finally:
        conn.close()
    assert sample_tile is not None
    return sample_tile


def write_vector_mbtiles(path: Path):
    """Build a synthetic gzipped MVT `.pbf` `.mbtiles` archive."""
    conn = sqlite3.connect(path)
    try:
        conn.executescript(
            """
            CREATE TABLE metadata (name TEXT, value TEXT);
            CREATE TABLE tiles (
                zoom_level INTEGER,
                tile_column INTEGER,
                tile_row INTEGER,
                tile_data BLOB
            );
            CREATE UNIQUE INDEX tile_index ON tiles (zoom_level, tile_column, tile_row);
            """
        )
        conn.executemany(
            "INSERT INTO metadata (name, value) VALUES (?, ?)",
            [
                ("name", "Offline Vector Grid"),
                ("format", "pbf"),
                ("bounds", "-110.02,34.98,-109.97,35.02"),
                ("center", "-109.995,35.0,12"),
                ("minzoom", "10"),
                ("maxzoom", "14"),
                ("attribution", "Synthetic Vector Attribution"),
            ],
        )
        gz_payload = gzip.compress(b"\x1a\x05water")
        # z=12, x=789, xyz_y=1606 => tms_y = 4095 - 1606 = 2489
        tms_y = (1 << 12) - 1 - 1606
        conn.execute(
            "INSERT INTO tiles (zoom_level, tile_column, tile_row, tile_data) VALUES (?, ?, ?, ?)",
            (12, 789, tms_y, gz_payload),
        )
        conn.commit()
    finally:
        conn.close()
    return gz_payload


def https_get(scenario, alias, path):
    conn = HTTPSConnection("localhost", scenario.map_port, context=scenario.client(alias), timeout=5)
    try:
        conn.request("GET", path)
        resp = conn.getresponse()
        body = resp.read()
        headers = {k.lower(): v for k, v in resp.getheaders()}
        return resp.status, headers, body
    finally:
        conn.close()


def publish_track(scenario, alias, callsign):
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=300)
    now_z = cot_timestamp(now)
    stale_z = cot_timestamp(stale)
    xml = (
        f'<event version="2.0" uid="rt40-{callsign}" type="a-f-G-U-C" how="m-g" '
        f'time="{now_z}" start="{now_z}" stale="{stale_z}">'
        f'<point lat="35.000" lon="-109.995" hae="0" ce="10" le="10"/>'
        f'<detail><contact callsign="{callsign}"/></detail></event>'
    ).encode()
    ping = xml.replace(b'type="a-f-G-U-C"', b'type="t-x-c-t"')
    with socket.create_connection(("127.0.0.1", scenario.cot_port), timeout=5) as raw:
        with scenario.client(alias).wrap_socket(raw, server_hostname="localhost") as tls:
            tls.sendall(xml + ping)
            echo = bytearray()
            while len(echo) < len(ping):
                part = tls.recv(4096)
                assert part, "disconnected before heartbeat echo"
                echo.extend(part)


def run_raster_pass(scenario, channel, sample_tile):
    from playwright.sync_api import expect, sync_playwright

    z, x, xyz_y = sample_tile
    tile_path = f"/map/tiles/{z}/{x}/{xyz_y}.png"

    # 1. Direct HTTPS verification: mTLS enforcement, headers, bounds
    status, _, _ = https_get(scenario, None, tile_path)
    assert status == 401, f"expected 401 without cert, got {status}"
    status, _, _ = https_get(scenario, "unregistered", tile_path)
    assert status == 403, f"expected 403 for unregistered cert, got {status}"
    status, headers, body = https_get(scenario, "viewer", tile_path)
    assert status == 200, f"expected 200 on tile, got {status}"
    assert body == PIXEL_PNG
    assert headers.get("content-type") == "image/png", headers
    assert headers.get("cache-control") == "private, max-age=300", headers

    status, headers, meta_body = https_get(scenario, "viewer", "/map/tiles/metadata.json")
    assert status == 200
    assert headers.get("cache-control") == "no-store"
    meta = json.loads(meta_body)
    assert meta["name"] == "Offline Field Topo"
    assert meta["format"] == "png"
    assert meta["attribution"] == "Synthetic Offline Topo Public Domain", meta

    status, _, _ = https_get(scenario, "viewer", "/map/tiles/23/0/0.png")
    assert status == 400

    publish_track(scenario, "sender", "ATLAS-MBTILES")

    # 2. Playwright Chrome verification (desktop 1280x800 & handheld 390x844, air-gapped)
    os.environ["NODE_EXTRA_CA_CERTS"] = str(scenario.dir / "ca.pem")
    origin = f"https://localhost:{scenario.map_port}"
    url = origin + "/map/"
    console_errors = []
    page_errors = []
    tile_responses = []

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel=channel)
        context = browser.new_context(
            viewport={"width": 1280, "height": 800},
            client_certificates=[{
                "origin": origin,
                "certPath": str(scenario.dir / "viewer.pem"),
                "keyPath": str(scenario.dir / "viewer.key"),
            }],
        )
        # Abort any off-origin request to prove 100% offline air-gapped tile delivery
        context.route("**/*", lambda route: route.continue_()
                      if route.request.url.startswith(origin) or route.request.url.startswith("data:") or route.request.url.startswith("blob:")
                      else route.abort("blockedbyclient"))
        page = context.new_page()
        page.on("console", lambda msg: console_errors.append(msg.text) if msg.type == "error" else None)
        page.on("pageerror", lambda err: page_errors.append(str(err)))

        def on_response(resp):
            if resp.url.startswith(f"{origin}/map/tiles/") and not resp.url.endswith("metadata.json"):
                tile_responses.append((resp.status, resp.headers.get("content-type"), resp.headers.get("cache-control")))

        page.on("response", on_response)

        with page.expect_response(
            lambda resp: resp.url.startswith(f"{origin}/map/tiles/") and not resp.url.endswith("metadata.json") and resp.status == 200,
            timeout=10000,
        ):
            assert page.goto(url).status == 200

        expect(page.locator(".link-status.live")).to_be_visible(timeout=6000)
        expect(page.get_by_role("button", name="Select ATLAS-MBTILES on map")).to_be_visible(timeout=6000)
        assert page.evaluate("Boolean(window.__rt40_xss)") is False, "XSS executed from attribution!"
        assert tile_responses, "expected at least one MBTiles tile response"
        for status_code, ctype, cache_ctrl in tile_responses:
            assert status_code == 200, f"unexpected tile status: {tile_responses}"
            assert ctype == "image/png", f"unexpected tile content-type: {ctype}"
            assert cache_ctrl == "private, max-age=300", f"unexpected tile cache-control: {cache_ctrl}"

        # Desktop Layers popover checks
        page.get_by_role("button", name="Layers", exact=True).click()
        layers = page.get_by_role("region", name="Map layers")
        expect(layers).to_be_visible()
        checkbox = layers.get_by_role("checkbox", name="Offline Field Topo")
        expect(checkbox).to_be_checked()
        expect(layers).to_contain_text("Offline MBTiles · PNG · z11–z13")
        expect(layers).to_contain_text("Synthetic Offline Topo Public Domain")
        checkbox.uncheck()
        expect(checkbox).not_to_be_checked()
        checkbox.check()
        expect(checkbox).to_be_checked()
        check_no_overflow(page, "desktop raster MBTiles")

        # Handheld 390x844 checks
        page.set_viewport_size({"width": 390, "height": 844})
        expect(layers).to_be_visible()
        check_no_overflow(page, "handheld raster MBTiles")

        page.keyboard.press("Escape")
        expect(layers).to_have_count(0)
        context.close()
        browser.close()

    assert not console_errors, f"Raster MBTiles console errors: {console_errors}"
    assert not page_errors, f"Raster MBTiles page errors: {page_errors}"


def run_vector_pass(scenario, channel, expected_gz):
    from playwright.sync_api import expect, sync_playwright

    status, headers, body = https_get(scenario, "viewer", "/map/tiles/12/789/1606.pbf")
    assert status == 200
    assert body == expected_gz
    assert headers.get("content-type") == "application/vnd.mapbox-vector-tile", headers
    assert headers.get("content-encoding") == "gzip", headers
    assert headers.get("cache-control") == "private, max-age=300", headers

    os.environ["NODE_EXTRA_CA_CERTS"] = str(scenario.dir / "ca.pem")
    origin = f"https://localhost:{scenario.map_port}"
    url = origin + "/map/"
    console_errors = []
    page_errors = []

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel=channel)
        context = browser.new_context(
            viewport={"width": 1280, "height": 800},
            client_certificates=[{
                "origin": origin,
                "certPath": str(scenario.dir / "viewer.pem"),
                "keyPath": str(scenario.dir / "viewer.key"),
            }],
        )
        page = context.new_page()
        page.on("console", lambda msg: console_errors.append(msg.text) if msg.type == "error" else None)
        page.on("pageerror", lambda err: page_errors.append(str(err)))

        assert page.goto(url).status == 200
        expect(page.locator(".link-status.live")).to_be_visible(timeout=6000)

        page.get_by_role("button", name="Layers", exact=True).click()
        layers = page.get_by_role("region", name="Map layers")
        expect(layers).to_be_visible()
        expect(layers).to_contain_text("Offline Vector Grid")
        expect(layers).to_contain_text("Vector MBTiles (.pbf) · z10–z14")
        expect(layers).to_contain_text("Synthetic Vector Attribution")
        check_no_overflow(page, "desktop vector MBTiles")

        page.set_viewport_size({"width": 390, "height": 844})
        check_no_overflow(page, "handheld vector MBTiles")

        context.close()
        browser.close()

    assert not console_errors, f"Vector MBTiles console errors: {console_errors}"
    assert not page_errors, f"Vector MBTiles page errors: {page_errors}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=lambda path: Path(path).resolve())
    parser.add_argument("--openssl", default="openssl")
    parser.add_argument("--browser-channel", default="chrome")
    args = parser.parse_args()
    assets = Path(__file__).resolve().parent / "dist"
    if not (assets / "index.html").is_file():
        parser.error("build the browser map first with pnpm build")
    if not args.binary.is_file():
        parser.error("build the server first with cargo build --locked")

    with TemporaryDirectory(prefix="rusty-tak-mbtiles-") as path:
        directory = Path(path)
        scenario = LocalMap(directory, args.binary, args.openssl, assets)
        scenario.setup()
        scenario.operator("channel", "create", "--name", "ops")
        scenario.device("sender")
        scenario.device("viewer")
        scenario.device("unregistered", registered=False)
        scenario.grant("sender", "ops", "send")
        scenario.grant("viewer", "ops", "receive")

        raster_path = directory / "raster.mbtiles"
        sample_tile = write_raster_mbtiles(raster_path)
        scenario.start(mbtiles=raster_path)
        try:
            run_raster_pass(scenario, args.browser_channel, sample_tile)
        finally:
            scenario.stop()

        vector_path = directory / "vector.mbtiles"
        gz_payload = write_vector_mbtiles(vector_path)
        scenario.start(mbtiles=vector_path)
        try:
            run_vector_pass(scenario, args.browser_channel, gz_payload)
        finally:
            scenario.stop()

    print("RT-40 offline .mbtiles tile server Playwright Chrome checks passed (desktop 1280x800 & handheld 390x844).")


if __name__ == "__main__":
    main()
