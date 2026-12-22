#!/usr/bin/env python3
"""End-to-end Playwright verification for RT-40 built-in `.mbtiles` offline tile server."""

from __future__ import annotations

import gzip
import math
from pathlib import Path
import sqlite3
import struct
import zlib

from local_map import (
    HANDHELD_VIEWPORT,
    MapHarness,
    assert_no_overflow,
    parse_scenario_args,
)


def make_solid_png(width: int = 256, height: int = 256, rgb: tuple[int, int, int] = (24, 30, 38)) -> bytes:
    """Build a spec-valid RGB PNG tile with stdlib zlib/struct (zero external deps)."""
    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    row = b"\x00" + bytes(rgb) * width
    idat = zlib.compress(row * height, level=6)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", idat) + chunk(b"IEND", b"")


PIXEL_PNG = make_solid_png()


def lon_lat_to_xyz(lon: float, lat: float, z: int) -> tuple[int, int]:
    n = 1 << z
    x = int((lon + 180.0) / 360.0 * n)
    lat_rad = math.radians(lat)
    y = int((1.0 - math.asinh(math.tan(lat_rad)) / math.pi) / 2.0 * n)
    return max(0, min(n - 1, x)), max(0, min(n - 1, y))


def write_raster_mbtiles(path: Path) -> tuple[int, int, int]:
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
        conn.executemany(
            "INSERT INTO metadata (name, value) VALUES (?, ?)",
            [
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
            ],
        )
        sample_tile: tuple[int, int, int] | None = None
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


def write_vector_mbtiles(path: Path) -> bytes:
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
        tms_y = (1 << 12) - 1 - 1606
        conn.execute(
            "INSERT INTO tiles (zoom_level, tile_column, tile_row, tile_data) VALUES (?, ?, ?, ?)",
            (12, 789, tms_y, gz_payload),
        )
        conn.commit()
    finally:
        conn.close()
    return gz_payload


def run_raster_pass(harness: MapHarness, channel: str | None, sample_tile: tuple[int, int, int]) -> None:
    from playwright.sync_api import expect

    z, x, xyz_y = sample_tile
    tile_path = f"/map/tiles/{z}/{x}/{xyz_y}.png"

    # 1. Direct HTTPS verification: mTLS enforcement, headers, bounds
    assert harness.get(None, tile_path).status == 401
    assert harness.get("unregistered", tile_path).status == 403
    tile_resp = harness.get("viewer", tile_path)
    assert tile_resp.status == 200, f"expected 200 on tile, got {tile_resp.status}"
    assert tile_resp.body == PIXEL_PNG
    assert tile_resp.headers.get("content-type") == "image/png", tile_resp.headers
    assert tile_resp.headers.get("cache-control") == "private, max-age=300", tile_resp.headers

    meta_resp = harness.get("viewer", "/map/tiles/metadata.json")
    assert meta_resp.status == 200
    assert meta_resp.headers.get("cache-control") == "no-store"
    meta = meta_resp.json()
    assert meta["name"] == "Offline Field Topo"
    assert meta["format"] == "png"
    assert meta["attribution"] == "Synthetic Offline Topo Public Domain", meta

    assert harness.get("viewer", "/map/tiles/23/0/0.png").status == 400

    harness.publish_track(
        "sender", "ATLAS-MBTILES", uid="rt40-ATLAS-MBTILES", cot_type="a-f-G-U-C", lat=35.0, lon=-109.995, stale_seconds=300
    )

    # 2. Playwright verification (desktop 1280x800 & handheld 390x844, air-gapped)
    tile_responses: list[tuple[int, str | None, str | None]] = []
    with harness.browser_session(channel=channel) as browser:
        page = browser.open_page("viewer", offline_only=True, goto=False)
        origin = browser.origin

        def on_response(resp: object) -> None:
            url_str = getattr(resp, "url")
            if url_str.startswith(f"{origin}/map/tiles/") and not url_str.endswith("metadata.json"):
                hdrs = getattr(resp, "headers")
                tile_responses.append((getattr(resp, "status"), hdrs.get("content-type"), hdrs.get("cache-control")))

        page.on("response", on_response)

        with page.expect_response(
            lambda resp: resp.url.startswith(f"{origin}/map/tiles/") and not resp.url.endswith("metadata.json") and resp.status == 200,
            timeout=10000,
        ):
            assert page.goto(browser.url).status == 200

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
        assert_no_overflow(page, "desktop raster MBTiles")

        # Handheld 390x844 checks
        page.set_viewport_size(HANDHELD_VIEWPORT)
        expect(layers).to_be_visible()
        assert_no_overflow(page, "handheld raster MBTiles")

        page.keyboard.press("Escape")
        expect(layers).to_have_count(0)


def run_vector_pass(harness: MapHarness, channel: str | None, expected_gz: bytes) -> None:
    from playwright.sync_api import expect

    resp = harness.get("viewer", "/map/tiles/12/789/1606.pbf")
    assert resp.status == 200
    assert resp.body == expected_gz
    assert resp.headers.get("content-type") == "application/vnd.mapbox-vector-tile", resp.headers
    assert resp.headers.get("content-encoding") == "gzip", resp.headers
    assert resp.headers.get("cache-control") == "private, max-age=300", resp.headers

    with harness.browser_session(channel=channel) as browser:
        page = browser.open_page("viewer")
        expect(page.locator(".link-status.live")).to_be_visible(timeout=6000)

        page.get_by_role("button", name="Layers", exact=True).click()
        layers = page.get_by_role("region", name="Map layers")
        expect(layers).to_be_visible()
        expect(layers).to_contain_text("Offline Vector Grid")
        expect(layers).to_contain_text("Vector MBTiles (.pbf) · z10–z14")
        expect(layers).to_contain_text("Synthetic Vector Attribution")
        assert_no_overflow(page, "desktop vector MBTiles")

        page.set_viewport_size(HANDHELD_VIEWPORT)
        assert_no_overflow(page, "handheld vector MBTiles")


def main() -> None:
    args, assets = parse_scenario_args(__doc__)
    with MapHarness.workspace(args.binary, openssl=args.openssl, assets=assets, prefix="rusty-tak-mbtiles-") as harness:
        harness.setup()
        harness.create_channels("ops")
        harness.device("sender")
        harness.device("viewer")
        harness.device("unregistered", registered=False)
        harness.grant("sender", "ops", "send")
        harness.grant("viewer", "ops", "receive")

        raster_path = harness.dir / "raster.mbtiles"
        sample_tile = write_raster_mbtiles(raster_path)
        with harness.running(mbtiles=raster_path):
            run_raster_pass(harness, args.browser_channel, sample_tile)

        vector_path = harness.dir / "vector.mbtiles"
        gz_payload = write_vector_mbtiles(vector_path)
        with harness.running(mbtiles=vector_path):
            run_vector_pass(harness, args.browser_channel, gz_payload)

    print("RT-40 offline .mbtiles tile server Playwright checks passed (desktop 1280x800 & handheld 390x844).")


if __name__ == "__main__":
    main()
