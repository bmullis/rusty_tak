#!/usr/bin/env python3
"""End-to-end Playwright Chrome verification for RT-36 TOC Tactical COP essentials."""

import argparse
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


def publish_track(
    scenario,
    alias,
    label,
    *,
    uid,
    cot_type,
    lat,
    lon,
    stale_seconds=120,
):
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=stale_seconds)
    now_z = cot_timestamp(now)
    stale_z = cot_timestamp(stale)
    xml = (
        f'<event version="2.0" uid="{uid}" type="{cot_type}" time="{now_z}" '
        f'start="{now_z}" stale="{stale_z}" how="m-g">'
        f'<point lat="{lat}" lon="{lon}" hae="0" ce="10" le="10"/>'
        f'<detail><contact callsign="{label}"/></detail></event>'
    ).encode()
    ping = (
        f'<event version="2.0" uid="{uid}-ping" type="t-x-c-t" time="{now_z}" '
        f'start="{now_z}" stale="{stale_z}" how="m-g">'
        f'<point lat="0" lon="0" hae="0" ce="0" le="0"/><detail/></event>'
    ).encode()
    with socket.create_connection(("127.0.0.1", scenario.cot_port), timeout=5) as raw:
        with scenario.client(alias).wrap_socket(raw, server_hostname="localhost") as tls:
            tls.sendall(xml + ping)
            echo = bytearray()
            while ping not in echo:
                part = tls.recv(8192)
                assert part, "disconnected before heartbeat echo"
                echo.extend(part)


def publish_emergency(scenario, alias, uid, *, callsign, emergency_type, lat, lon):
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=600)
    now_z = cot_timestamp(now)
    stale_z = cot_timestamp(stale)
    xml = (
        f'<event version="2.0" uid="{uid}" type="b-a-o-tbl" time="{now_z}" '
        f'start="{now_z}" stale="{stale_z}" how="m-g">'
        f'<point lat="{lat}" lon="{lon}" hae="0" ce="10" le="10"/>'
        f'<detail><contact callsign="{callsign}"/>'
        f'<emergency type="{emergency_type}">{callsign}</emergency></detail></event>'
    ).encode()
    ping = (
        f'<event version="2.0" uid="{uid}-ping" type="t-x-c-t" time="{now_z}" '
        f'start="{now_z}" stale="{stale_z}" how="m-g">'
        f'<point lat="0" lon="0" hae="0" ce="0" le="0"/><detail/></event>'
    ).encode()
    with socket.create_connection(("127.0.0.1", scenario.cot_port), timeout=5) as raw:
        with scenario.client(alias).wrap_socket(raw, server_hostname="localhost") as tls:
            tls.sendall(xml + ping)
            echo = bytearray()
            while ping not in echo:
                part = tls.recv(8192)
                assert part, "disconnected before heartbeat echo"
                echo.extend(part)


def map_request(scenario, alias, method, path, body=None):
    conn = HTTPSConnection("localhost", scenario.map_port, context=scenario.client(alias), timeout=5)
    headers = {"Host": f"localhost:{scenario.map_port}"}
    payload = None
    if body is not None:
        headers["Origin"] = f"https://localhost:{scenario.map_port}"
        headers["Content-Type"] = "application/json"
        payload = json.dumps(body).encode()
    try:
        conn.request(method, path, body=payload, headers=headers)
        resp = conn.getresponse()
        return resp.status, resp.read()
    finally:
        conn.close()


def check_no_overflow(page, label):
    overflow = page.evaluate("document.documentElement.scrollWidth - window.innerWidth")
    assert overflow <= 1, f"Horizontal overflow on {label}: {overflow}px"


def assert_min_target_height(locator, label):
    box = locator.bounding_box()
    assert box and box["height"] >= 44, f"{label} height below 44px: {box}"


def run_cop_checks(scenario, channel):
    from playwright.sync_api import expect, sync_playwright

    os.environ["NODE_EXTRA_CA_CERTS"] = str(scenario.dir / "ca.pem")
    origin = f"https://localhost:{scenario.map_port}"
    url = origin + "/map/"

    # Verify /map/api/tracks exposes cotType and authorized channels without leaking 'secret'
    status, raw = map_request(scenario, "toc-viewer", "GET", "/map/api/tracks")
    assert status == 200, status
    snapshot = json.loads(raw)
    assert snapshot["channels"] == ["ops", "recon"], snapshot["channels"]
    by_label = {t["label"]: t for t in snapshot["tracks"]}
    assert by_label["ALPHA-INF"]["cotType"] == "a-f-G-U-C-I", by_label["ALPHA-INF"]
    assert by_label["ALPHA-INF"]["channels"] == ["ops"], by_label["ALPHA-INF"]
    assert by_label["BANDIT-UAV"]["cotType"] == "a-h-A-M-F-Q", by_label["BANDIT-UAV"]
    assert by_label["CIV-SHIP"]["cotType"] == "a-n-S", by_label["CIV-SHIP"]
    assert by_label["CIV-SHIP"]["channels"] == ["recon"], by_label["CIV-SHIP"]
    assert by_label["BOGEY-1"]["cotType"] == "a-u-G", by_label["BOGEY-1"]
    assert by_label["STALE-UNIT"]["current"] is False, by_label["STALE-UNIT"]
    assert all("secret" not in t["channels"] for t in snapshot["tracks"])

    console_errors = []
    page_errors = []

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel=channel)
        ctx = browser.new_context(
            viewport={"width": 1280, "height": 800},
            permissions=["clipboard-read", "clipboard-write"],
            client_certificates=[{
                "origin": origin,
                "certPath": str(scenario.dir / "toc-viewer.pem"),
                "keyPath": str(scenario.dir / "toc-viewer.key"),
            }],
        )
        page = ctx.new_page()
        page.on("console", lambda msg: console_errors.append(msg.text) if msg.type == "error" else None)
        page.on("pageerror", lambda err: page_errors.append(str(err)))

        assert page.goto(url).status == 200
        expect(page.locator(".track-row")).to_have_count(5, timeout=6000)
        expect(page.locator(".track-marker")).to_have_count(5, timeout=6000)
        check_no_overflow(page, "desktop initial COP")

        # 1. Live Zulu DTG clock in header
        zulu = page.locator(".zulu-clock")
        expect(zulu).to_be_visible()
        zulu_text = zulu.inner_text().strip()
        assert re.fullmatch(r"\d{6}Z [A-Z]{3} \d{2}", zulu_text), f"Unexpected Zulu DTG: {zulu_text}"

        # 2. Pluggable @mil-std-icons/core MIL-STD-2525 SVG symbology across a-f-G-U-C-I, a-h-A-M-F-Q, a-n-S, a-u-G & stale
        for aff, domain, sidc, label_fragment in (
            ("friendly", "unit", "10031000001211000000", "Friendly Infantry Unit"),
            ("hostile", "air", "10060100001103000000", "Hostile Unmanned Aircraft"),
            ("neutral", "sea", "10043000000000000000", "Neutral Sea Surface Track"),
            ("unknown", "ground", "10011000000000000000", "Unknown Land Unit"),
        ):
            marker_svg = page.locator(
                f'.track-marker svg.cot-symbol-svg[data-renderer="mil-std-icons"]'
                f'[data-theme="low-light"][data-sidc="{sidc}"]'
                f'[data-affiliation="{aff}"][data-domain="{domain}"]'
                f'[data-cot-affiliation="{aff}"][data-cot-domain="{domain}"]'
            )
            expect(marker_svg).to_have_count(1)
            box = marker_svg.bounding_box()
            assert box and box["width"] > 0 and box["height"] > 0, f"Empty SVG box for {aff}/{domain}: {box}"
            marker_btn = page.locator(f'.track-marker[aria-label*="{label_fragment}"]')
            expect(marker_btn).to_have_count(1)
        expect(page.locator('.track-marker svg.cot-symbol-svg.is-stale[data-stale="true"][data-renderer="mil-std-icons"]')).to_have_count(1)
        expect(page.locator('.track-row svg.cot-symbol.cot-symbol-svg[data-renderer="mil-std-icons"]')).to_have_count(5)

        # 3. COP Summary counts (F 2, H 1, N 1, U 1, Stale 1)
        expect(page.locator('.workspace-rail [data-cop-count="friendly"]')).to_contain_text("F 2")
        expect(page.locator('.workspace-rail [data-cop-count="hostile"]')).to_contain_text("H 1")
        expect(page.locator('.workspace-rail [data-cop-count="neutral"]')).to_contain_text("N 1")
        expect(page.locator('.workspace-rail [data-cop-count="unknown"]')).to_contain_text("U 1")
        expect(page.locator('.workspace-rail [data-cop-count="stale"]')).to_contain_text("Stale 1")

        # 4. COP Filters update BOTH rail rows and map markers without mutating server data
        channel_select = page.get_by_label("Filter by channel")
        aff_select = page.get_by_label("Filter by affiliation")
        fresh_select = page.get_by_label("Filter by freshness")

        channel_select.select_option("recon")
        expect(page.locator(".track-row")).to_have_count(2)
        expect(page.locator(".track-marker")).to_have_count(2)
        expect(page.locator('.workspace-rail [data-cop-count="neutral"]')).to_contain_text("N 1")
        expect(page.locator('.workspace-rail [data-cop-count="unknown"]')).to_contain_text("U 1")
        expect(page.locator('.workspace-rail [data-cop-count="friendly"]')).to_contain_text("F 0")

        channel_select.select_option("")
        aff_select.select_option("hostile")
        expect(page.locator(".track-row")).to_have_count(1)
        expect(page.locator(".track-marker")).to_have_count(1)
        expect(page.locator(".track-row")).to_contain_text("BANDIT-UAV")

        aff_select.select_option("all")
        fresh_select.select_option("stale")
        expect(page.locator(".track-row")).to_have_count(1)
        expect(page.locator(".track-marker")).to_have_count(1)
        expect(page.locator(".track-row")).to_contain_text("STALE-UNIT")

        page.get_by_role("button", name="Reset filters").click()
        expect(page.locator(".track-row")).to_have_count(5)
        expect(page.locator(".track-marker")).to_have_count(5)

        # 5. Live MGRS HUD + click-to-copy + Track / Shared Point / Emergency Inspector MGRS
        hud_btn = page.locator(".mgrs-hud-button")
        expect(hud_btn).to_be_visible()
        map_box = page.locator("#map").bounding_box()
        assert map_box
        page.mouse.move(map_box["x"] + map_box["width"] * 0.55, map_box["y"] + map_box["height"] * 0.45)
        page.wait_for_timeout(120)
        hud_mgrs = hud_btn.locator(".mgrs-hud-value").inner_text().strip()
        assert re.fullmatch(r"\d{1,2}[C-HJ-NP-X] [A-HJ-NP-Z]{2} \d{5} \d{5}", hud_mgrs), f"Invalid HUD MGRS: {hud_mgrs}"
        hud_btn.click()
        expect(page.locator(".toast")).to_contain_text(f"Copied MGRS {hud_mgrs}.")

        # Track inspector MGRS (ALPHA-INF at 35.003, -109.992 -> 12S WD 91979 73839)
        page.locator(".track-row", has_text="ALPHA-INF").click()
        track_inspector = page.get_by_role("region", name="Selected track")
        expect(track_inspector).to_be_visible()
        expect(track_inspector).to_contain_text("12S WD 91979 73839")
        expect(track_inspector).to_contain_text("Friendly · Unit")
        expect(track_inspector).to_contain_text("a-f-G-U-C-I")
        assert_min_target_height(track_inspector.locator(".inspector-copy-btn"), "desktop inspector Copy MGRS button")
        expect(track_inspector.get_by_role("button", name="Measure from here")).to_be_visible()

        # Shared point inspector MGRS
        page.get_by_role("button", name="Shared points").click()
        page.locator(".point-row", has_text="RALLY-NORTH").click()
        point_inspector = page.get_by_role("region", name="Selected shared point")
        expect(point_inspector).to_be_visible()
        expect(point_inspector).to_contain_text("12S WD 91979 73839")
        expect(point_inspector.get_by_role("button", name="Measure from here")).to_be_visible()

        # Active emergency inspector MGRS
        banner = page.locator(".emergency-banner")
        expect(banner).to_be_visible()
        banner.locator(".emergency-item").first.click()
        emg_inspector = page.get_by_role("region", name="Selected emergency")
        expect(emg_inspector).to_be_visible()
        expect(emg_inspector).to_contain_text("SOS-ALPHA")
        expect(emg_inspector).to_contain_text("12S WD")
        expect(emg_inspector.get_by_role("button", name="Measure from here")).to_be_visible()

        # 6. Distance & Bearing Ruler: Measure from Inspector + multi-point click + Clear + Esc exit
        emg_inspector.get_by_role("button", name="Measure from here").click()
        ruler_panel = page.get_by_role("region", name="Distance and bearing ruler")
        expect(ruler_panel).to_be_visible()
        expect(ruler_panel).to_contain_text("1 pt")
        page.mouse.click(map_box["x"] + map_box["width"] * 0.62, map_box["y"] + map_box["height"] * 0.42)
        expect(ruler_panel).to_contain_text("2 pts")
        expect(ruler_panel).to_contain_text("km")
        expect(ruler_panel).to_contain_text("nm")
        expect(ruler_panel).to_contain_text("mils")
        page.mouse.click(map_box["x"] + map_box["width"] * 0.70, map_box["y"] + map_box["height"] * 0.52)
        expect(ruler_panel).to_contain_text("3 pts")
        expect(ruler_panel).to_contain_text("Total distance")
        expect(ruler_panel).to_contain_text("Last leg")
        ruler_panel.get_by_role("button", name="Clear").click()
        expect(ruler_panel).to_contain_text("0 pts")
        page.keyboard.press("Escape")
        expect(ruler_panel).to_have_count(0)

        # Ruler toolbar toggle + mutual exclusivity with Share a point
        ruler_btn = page.get_by_role("button", name="Ruler", exact=True)
        ruler_btn.click()
        expect(ruler_panel).to_be_visible()
        page.get_by_role("button", name="Share a point").click()
        expect(ruler_panel).to_have_count(0)
        expect(page.get_by_role("region", name="Spot Map colors")).to_be_visible()
        page.keyboard.press("Escape")
        expect(page.get_by_role("region", name="Spot Map colors")).to_have_count(0)

        # 7. TOC Big Board (Wall-Display) mode toggle + Esc exit
        page.get_by_role("button", name="Big Board", exact=True).click()
        expect(page.locator(".workspace.big-board")).to_have_count(1)
        expect(page.locator(".workspace-rail")).to_have_count(0)
        expect(page.get_by_role("button", name="Share a point")).to_have_count(0)
        expect(page.locator(".zulu-clock")).to_be_visible()
        expect(page.get_by_role("region", name="Big Board COP summary")).to_be_visible()
        expect(page.locator(".mgrs-hud-button")).to_be_visible()
        expect(page.locator(".emergency-banner")).to_be_visible()
        check_no_overflow(page, "desktop Big Board")

        page.keyboard.press("Escape")
        expect(page.locator(".workspace.big-board")).to_have_count(0)
        expect(page.locator(".workspace-rail")).to_be_visible()
        expect(page.get_by_role("button", name="Share a point")).to_be_visible()

        # 8. Handheld viewport (390x844): targets >= 44px, 0 horizontal overflow across COP, Ruler, Big Board
        page.set_viewport_size({"width": 390, "height": 844})
        expect(page.locator(".zulu-clock")).to_be_visible()
        expect(page.locator(".mgrs-hud-button")).to_be_visible()
        check_no_overflow(page, "handheld COP")

        for btn_name in ("Ruler", "Big Board", "Layers"):
            assert_min_target_height(page.get_by_role("button", name=btn_name, exact=True), f"handheld {btn_name}")
        assert_min_target_height(page.locator(".mgrs-hud-button"), "handheld MGRS HUD")
        assert_min_target_height(page.get_by_label("Filter by affiliation"), "handheld affiliation select")

        # Handheld Ruler check (click open map canvas below map-tools overlay)
        page.get_by_role("button", name="Ruler", exact=True).click()
        expect(ruler_panel).to_be_visible()
        hh_map = page.locator("#map").bounding_box()
        rp_box = ruler_panel.bounding_box()
        assert hh_map and rp_box
        open_y = max(rp_box["y"] + rp_box["height"] + 12, hh_map["y"] + hh_map["height"] * 0.72)
        assert open_y < hh_map["y"] + hh_map["height"] - 10, (hh_map, rp_box)
        page.mouse.click(hh_map["x"] + hh_map["width"] * 0.65, open_y)
        page.mouse.click(hh_map["x"] + hh_map["width"] * 0.85, open_y)
        expect(ruler_panel).to_contain_text("mils")
        check_no_overflow(page, "handheld Ruler")
        page.keyboard.press("Escape")
        expect(ruler_panel).to_have_count(0)

        # Handheld Big Board check
        page.get_by_role("button", name="Big Board", exact=True).click()
        expect(page.locator(".workspace-rail")).to_have_count(0)
        expect(page.get_by_role("region", name="Big Board COP summary")).to_be_visible()
        expect(page.locator(".zulu-clock")).to_be_visible()
        expect(page.locator(".mgrs-hud-button")).to_be_visible()
        expect(page.locator(".emergency-banner")).to_be_visible()
        check_no_overflow(page, "handheld Big Board")
        page.keyboard.press("Escape")
        expect(page.locator(".workspace-rail")).to_be_visible()

        ctx.close()
        browser.close()

    assert not console_errors, f"Browser console errors: {console_errors}"
    assert not page_errors, f"Browser page errors: {page_errors}"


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

    with TemporaryDirectory(prefix="rusty-tak-cop-e2e-") as path:
        scenario = LocalMap(Path(path), args.binary, args.openssl, assets)
        scenario.setup()
        for ch in ("ops", "recon", "secret"):
            scenario.operator("channel", "create", "--name", ch)
        for alias in ("toc-viewer", "ops-sender", "recon-sender"):
            scenario.device(alias)
        scenario.grant("toc-viewer", "ops", "both")
        scenario.grant("toc-viewer", "recon", "receive")
        scenario.grant("ops-sender", "ops", "send")
        scenario.grant("ops-sender", "secret", "send")
        scenario.grant("recon-sender", "recon", "send")

        scenario.command(scenario.binary, "point", "init", "--store", "points.sqlite")
        scenario.start(
            points="points.sqlite",
            emergencies="emergencies.sqlite",
            emergency_max_age_secs=3600,
        )
        try:
            publish_track(scenario, "ops-sender", "ALPHA-INF", uid="cop-f-inf", cot_type="a-f-G-U-C-I", lat=35.003, lon=-109.992)
            publish_track(scenario, "ops-sender", "BANDIT-UAV", uid="cop-h-uav", cot_type="a-h-A-M-F-Q", lat=35.015, lon=-109.980)
            publish_track(scenario, "recon-sender", "CIV-SHIP", uid="cop-n-sea", cot_type="a-n-S", lat=34.990, lon=-110.010)
            publish_track(scenario, "recon-sender", "BOGEY-1", uid="cop-u-gnd", cot_type="a-u-G", lat=35.020, lon=-110.005)
            publish_track(scenario, "ops-sender", "STALE-UNIT", uid="cop-stale", cot_type="a-f-G", lat=35.008, lon=-109.970, stale_seconds=2)
            publish_emergency(scenario, "ops-sender", "cop-sos-1", callsign="SOS-ALPHA", emergency_type="911 Alert", lat=35.010, lon=-109.990)

            # Create a shared point on ops so we verify Shared Point Inspector MGRS
            expires_at = int(time.time()) + 3600
            status, body = map_request(scenario, "toc-viewer", "POST", "/map/api/points", {
                "name": "RALLY-NORTH",
                "channel": "ops",
                "color": -65536,
                "latitude": 35.003,
                "longitude": -109.992,
                "expiresAt": expires_at,
            })
            assert status == 201, (status, body)

            # Wait for STALE-UNIT to lapse past its 2-second CoT stale time
            time.sleep(2.6)
            run_cop_checks(scenario, args.browser_channel)
            print("COP E2E (RT-36): affiliation symbology, channel/affiliation/freshness filters, Zulu DTG clock, MGRS HUD/copy/inspectors, distance & bearing ruler, Big Board mode, and desktop+handheld responsive checks passed (0 console errors).")
        finally:
            scenario.stop()


if __name__ == "__main__":
    main()
