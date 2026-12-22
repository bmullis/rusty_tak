#!/usr/bin/env python3
"""Exercise the compiled map and CoT listeners with disposable TLS identities."""

from __future__ import annotations

import json
from pathlib import Path
import re
import struct
import time
from typing import Any, Sequence
import zlib

from local_map import (
    HANDHELD_VIEWPORT,
    MapHarness,
    assert_no_overflow,
    parse_scenario_args,
)


def _make_pixel_png() -> bytes:
    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", 1, 1, 8, 2, 0, 0, 0)
    idat = zlib.compress(b"\x00\x18\x1e\x26", level=6)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", idat) + chunk(b"IEND", b"")


PIXEL_PNG = _make_pixel_png()


def setup_isolation(harness: MapHarness) -> None:
    harness.setup()
    harness.create_channels("atlas", "birch")
    for alias, channel, mode in (
        ("atlas-sender", "atlas", "send"),
        ("birch-sender", "birch", "send"),
        ("atlas-viewer", "atlas", "receive"),
        ("birch-viewer", "birch", "receive"),
        ("observer", None, None),
        ("unregistered", None, None),
    ):
        harness.device(alias, registered=alias != "unregistered")
        if channel and mode:
            harness.grant(alias, channel, mode)


def assert_get(
    harness: MapHarness,
    alias: str | None,
    path: str,
    expected: int = 200,
    headers: dict[str, str] | None = None,
) -> bytes:
    resp = harness.get(alias, path, headers=headers)
    assert resp.status == expected, (alias, path, resp.status, resp.body)
    assert resp.headers.get("cache-control") == "no-store", resp.headers
    return resp.body


def publish_fixture(
    harness: MapHarness,
    alias: str,
    label: str,
    *,
    uid: str = "shared-fixture-uid",
    stale_seconds: float = 110,
) -> None:
    longitude = -109.99 if alias.startswith("atlas") else -109.90
    harness.publish_track(
        alias,
        label,
        uid=uid,
        lat=35.0,
        lon=longitude,
        ce=0,
        le=0,
        stale_seconds=stale_seconds,
        extra_detail="<channel>atlas</channel>",
    )


def assert_tracks(
    harness: MapHarness,
    alias: str,
    labels: Sequence[str],
    *,
    lapsed: Sequence[str] = (),
) -> dict[str, Any]:
    result: dict[str, Any] = json.loads(assert_get(harness, alias, "/map/api/tracks"))
    tracks = result["tracks"]
    assert sorted(track["label"] for track in tracks) == sorted(labels), (alias, tracks)
    assert sorted(t["label"] for t in tracks if not t["current"]) == sorted(lapsed), (alias, tracks)
    return result


def check_api(harness: MapHarness) -> None:
    api = "/map/api/tracks"
    for path in ("/map/", api, "/map/api/admin/status"):
        assert_get(harness, None, path, 401, {"X-SSL-Client-Cert": harness.identities["atlas-viewer"]})
        assert_get(harness, "unregistered", path, 403)
    for non_admin in ("atlas-viewer", "birch-viewer", "observer"):
        assert_get(harness, non_admin, "/map/api/admin/status", 403)
    html = assert_get(harness, "atlas-viewer", "/map/").decode()
    for path in re.findall(r'(?:href|src)="(/map/assets/[^"]+)"', html):
        assert_get(harness, "atlas-viewer", path)
        assert_get(harness, None, path, 401)
    assert "/map/assets/" in html
    assert_tracks(harness, "observer", [])
    publish_fixture(harness, "atlas-sender", "ATLAS-ONE")
    publish_fixture(harness, "birch-sender", "BIRCH-ONE")
    atlas = assert_tracks(harness, "atlas-viewer", ["ATLAS-ONE"])
    birch = assert_tracks(harness, "birch-viewer", ["BIRCH-ONE"])
    assert atlas["isAdmin"] is False and birch["isAdmin"] is False
    assert atlas["tiles"] is None
    assert atlas["tracks"][0]["id"] != birch["tracks"][0]["id"]
    assert atlas["tracks"][0]["uid"] == birch["tracks"][0]["uid"]
    forged = assert_get(
        harness,
        "birch-viewer",
        api + "?channel=atlas",
        headers={"X-SSL-Client-Cert": harness.identities["atlas-viewer"]},
    )
    assert b"BIRCH-ONE" in forged and b"ATLAS-ONE" not in forged
    assert_tracks(harness, "atlas-sender", [])  # Sending alone does not grant view access.
    publish_fixture(harness, "birch-viewer", "RECEIVE-ONLY-SPOOF", uid="unused-uid")
    publish_fixture(harness, "atlas-sender", "STALE", uid="stale-uid", stale_seconds=-1)
    assert_tracks(harness, "birch-viewer", ["BIRCH-ONE"])
    assert_tracks(harness, "atlas-viewer", ["ATLAS-ONE"])

    # A report past its CoT stale time stays listed as a last report, under the same channel check.
    publish_fixture(harness, "atlas-sender", "ATLAS-LAPSED", uid="lapsed-uid", stale_seconds=2)
    time.sleep(2.5)
    lapsed = assert_tracks(harness, "atlas-viewer", ["ATLAS-ONE", "ATLAS-LAPSED"], lapsed=["ATLAS-LAPSED"])
    last = next(t for t in lapsed["tracks"] if t["label"] == "ATLAS-LAPSED")
    assert last["updatedAt"] < last["staleAt"] < time.time(), last
    assert_tracks(harness, "birch-viewer", ["BIRCH-ONE"])
    assert_tracks(harness, "observer", [])

    harness.grant("atlas-viewer", "atlas", "none")
    assert_tracks(harness, "atlas-viewer", [])
    assert_tracks(harness, "birch-viewer", ["BIRCH-ONE"])
    harness.grant("atlas-viewer", "atlas", "receive")
    publish_fixture(harness, "atlas-sender", "ATLAS-TWO")
    assert_tracks(harness, "atlas-viewer", ["ATLAS-TWO", "ATLAS-LAPSED"], lapsed=["ATLAS-LAPSED"])

    harness.grant("atlas-sender", "atlas", "none")
    harness.grant("atlas-sender", "birch", "send")
    assert_tracks(harness, "atlas-viewer", [])
    assert_tracks(harness, "birch-viewer", ["BIRCH-ONE"])
    publish_fixture(harness, "atlas-sender", "ATLAS-NEW-CHANNEL")
    assert_tracks(harness, "birch-viewer", ["BIRCH-ONE", "ATLAS-NEW-CHANNEL"])
    harness.disable_device("atlas-sender")
    assert_tracks(harness, "birch-viewer", ["BIRCH-ONE"])
    harness.disable_device("birch-viewer")
    assert_get(harness, "birch-viewer", api, 403)


def write_basemap(directory: Path) -> bytes:
    """A one-tile operator basemap fixture."""
    (directory / "12" / "789").mkdir(parents=True)
    (directory / "12" / "789" / "1606.png").write_bytes(PIXEL_PNG)
    (directory / "secret.png").write_bytes(b"not a tile")
    (directory / "metadata.json").write_text(json.dumps({
        "name": "Fixture area", "attribution": "Synthetic fixture", "format": "png",
        "minzoom": 10, "maxzoom": 14, "bounds": [-110.02, 34.98, -109.97, 35.02],
    }))
    return PIXEL_PNG


def check_basemap_api(harness: MapHarness, pixel: bytes) -> None:
    snapshot = assert_tracks(harness, "observer", [])
    assert snapshot["tiles"] is None
    assert snapshot["basemap"]["tiles"] == "/map/basemap/{z}/{x}/{y}.png", snapshot
    tile = "/map/basemap/12/789/1606.png"
    assert assert_get(harness, "observer", tile) == pixel
    assert_get(harness, None, tile, 401)
    assert_get(harness, "unregistered", tile, 403)
    for path in (
        "/map/basemap/12/789/1607.png",
        "/map/basemap/16/1/1.png",
        "/map/basemap/12/789/../../secret.png",
        "/map/basemap/metadata.json",
        "/map/basemap/12/789/1606.jpg",
    ):
        assert_get(harness, "observer", path, 404)


def browser_check(harness: MapHarness, channel: str | None) -> None:
    from playwright.sync_api import expect

    with harness.browser_session(
        channel=channel,
        ignore_console_errors=("status of 503", "status of 403", "ERR_FAILED"),
    ) as browser:
        atlas = browser.open_page("atlas-viewer")
        birch = browser.open_page("birch-viewer")

        for page, own, other in ((atlas, "ATLAS-ONE", "BIRCH-ONE"), (birch, "BIRCH-ONE", "ATLAS-ONE")):
            expect(page.get_by_role("button", name=f"Select {own} on map")).to_be_visible(timeout=6000)
            expect(page.get_by_role("button", name=f"Select {other} on map")).to_have_count(0)
            expect(page.locator(".track-row")).to_have_count(1)
            expect(page.get_by_role("button", name="Admin", exact=True)).to_have_count(0)
        assert_no_overflow(atlas, "desktop isolation atlas")

        atlas.get_by_role("button", name="Layers", exact=True).click()
        expect(atlas.get_by_role("region", name="Map layers")).to_contain_text("No basemap configured")
        atlas.keyboard.press("Escape")
        expect(atlas.get_by_role("region", name="Map layers")).to_have_count(0)

        harness.grant("atlas-viewer", "atlas", "none")
        expect(atlas.get_by_text("No visible tracks")).to_be_visible(timeout=5000)
        expect(atlas.get_by_role("button", name="Select ATLAS-ONE on map")).to_have_count(0)
        expect(birch.get_by_role("button", name="Select BIRCH-ONE on map")).to_be_visible()
        atlas.reload()
        expect(atlas.get_by_text("No visible tracks")).to_be_visible(timeout=5000)
        harness.grant("atlas-viewer", "atlas", "receive")
        publish_fixture(harness, "atlas-sender", "ATLAS-NEW")
        expect(atlas.get_by_role("button", name="Select ATLAS-NEW on map")).to_be_visible(timeout=5000)

        # Switch birch onto polling fallback to exercise transient & sustained /map/api/tracks resilience
        birch.route(
            "**/map/api/events",
            lambda route: route.fulfill(
                status=200,
                headers={"Content-Type": "text/event-stream", "Cache-Control": "no-store"},
                body="",
            ),
        )
        birch.reload()
        expect(birch.locator(".link-status")).to_have_text("Live · Polling", timeout=6000)
        expect(birch.get_by_role("button", name="Select BIRCH-ONE on map")).to_be_visible(timeout=6000)

        transient: list[str] = []

        def fail_once(route: Any) -> None:
            transient.append(route.request.url)
            if len(transient) == 1:
                route.fulfill(status=503, body="temporarily unavailable")
            else:
                route.abort("failed")

        birch.route("**/map/api/tracks", fail_once, times=2)
        deadline = time.monotonic() + 8
        while len(transient) < 2 and time.monotonic() < deadline:
            birch.wait_for_timeout(100)
        assert len(transient) == 2, transient
        birch.wait_for_timeout(200)
        expect(birch.locator(".link-status.live")).to_be_visible()
        expect(birch.get_by_role("button", name="Select BIRCH-ONE on map")).to_be_visible()

        birch.route("**/map/api/tracks", lambda route: route.abort("failed"))
        expect(birch.locator(".link-status")).to_have_text("Reconnecting", timeout=10000)
        expect(birch.locator(".track-marker")).to_have_count(0)
        birch.unroute("**/map/api/tracks")
        expect(birch.locator(".link-status.live")).to_be_visible(timeout=6000)
        expect(birch.get_by_role("button", name="Select BIRCH-ONE on map")).to_be_visible()

        birch.set_viewport_size(HANDHELD_VIEWPORT)
        assert_no_overflow(birch, "handheld isolation birch")

        harness.disable_device("atlas-viewer")
        expect(atlas.locator(".link-status")).to_have_text("Access denied", timeout=5000)
        expect(atlas.locator(".track-marker")).to_have_count(0)


def basemap_check(harness: MapHarness, channel: str | None) -> None:
    from playwright.sync_api import expect

    with harness.browser_session(channel=channel, ignore_console_errors=("status of 503",)) as browser:
        page = browser.open_page("birch-viewer", goto=False)
        page.route(
            "https://tiles.example.test/**",
            lambda route: route.fulfill(
                status=200,
                body=PIXEL_PNG,
                headers={"access-control-allow-origin": "*", "content-type": "image/png"},
            ),
        )
        page.route(
            "**/map/api/events",
            lambda route: route.fulfill(
                status=200,
                headers={"Content-Type": "text/event-stream", "Cache-Control": "no-store"},
                body="",
            ),
        )
        with page.expect_response(
            lambda response: response.url.startswith("https://tiles.example.test/") and response.ok
        ):
            assert page.goto(browser.url).status == 200
        expect(page.locator(".link-status.live")).to_be_visible(timeout=6000)
        assert_no_overflow(page, "desktop configured basemap")

        page.set_viewport_size({"width": 393, "height": 650})
        for selector in (".maplibregl-ctrl-zoom-in", ".maplibregl-ctrl-attrib-button"):
            control = page.locator(selector)
            expect(control).to_be_visible()
            expect(control).to_have_css("width", "44px")
            expect(control).to_have_css("height", "44px")
        page.set_viewport_size(HANDHELD_VIEWPORT)
        assert_no_overflow(page, "handheld configured basemap")

        page.get_by_role("button", name="Layers", exact=True).click()
        imagery = page.get_by_role("checkbox", name="Server imagery")
        expect(imagery).to_be_checked()
        imagery.uncheck()
        expect(imagery).not_to_be_checked()
        imagery.check()
        expect(imagery).to_be_checked()

        # A transient failed poll must not drop the configured imagery layer.
        failed: list[int] = []

        def fail_poll(route: Any) -> None:
            failed.append(1)
            route.fulfill(status=503, body="")

        page.route("**/map/api/tracks", fail_poll, times=1)
        deadline = time.monotonic() + 6
        while not failed and time.monotonic() < deadline:
            page.wait_for_timeout(100)
        assert failed
        page.wait_for_timeout(200)
        expect(page.locator(".link-status.live")).to_be_visible()
        expect(imagery).to_be_checked()


def main() -> None:
    args, assets = parse_scenario_args(__doc__, browser_flag=True)
    run_browser = bool(args.browser or args.browser_channel)
    tiles = "https://tiles.example.test/{z}/{y}/{x}.png"

    # Pass 1: HTTPS API isolation, configured basemap URL, and operator basemap tile checks
    with MapHarness.workspace(args.binary, openssl=args.openssl, assets=assets, prefix="rusty-tak-map-") as harness:
        setup_isolation(harness)
        with harness.running():
            check_api(harness)
            print("HTTPS: mTLS, directional isolation, UID reuse, revocation and reassignment passed")
        with harness.running(tiles):
            assert assert_tracks(harness, "observer", [])["tiles"] == tiles
            print("Configured basemap returned; latest positions cleared on restart")
        basemap = harness.dir / "basemap"
        pixel = write_basemap(basemap)
        with harness.running(basemap=basemap):
            check_basemap_api(harness, pixel)
            print("Operator basemap: authenticated same-origin tiles, bounded paths")

    # Pass 2: Playwright browser isolation & imagery checks when --browser or --browser-channel is enabled
    if run_browser:
        with MapHarness.workspace(args.binary, openssl=args.openssl, assets=assets, prefix="rusty-tak-map-ui-") as harness:
            setup_isolation(harness)
            with harness.running():
                publish_fixture(harness, "atlas-sender", "ATLAS-ONE")
                publish_fixture(harness, "birch-sender", "BIRCH-ONE")
                browser_check(harness, args.browser_channel)
                print("Browser: concurrent channel isolation, revocation, reload and recovery passed")
            with harness.running(tiles):
                basemap_check(harness, args.browser_channel)
                print("Browser: requested configured tiles and toggled imagery")


if __name__ == "__main__":
    main()
