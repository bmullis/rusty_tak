#!/usr/bin/env python3
"""End-to-end Playwright Chrome verification for RT-42 Tactical Watchlist & CoT Telemetry."""

import argparse
from datetime import datetime, timedelta, timezone
from http.client import HTTPSConnection
import json
import os
from pathlib import Path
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
    speed=None,
    course=None,
    battery=None,
    stale_seconds=300,
):
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=stale_seconds)
    now_z = cot_timestamp(now)
    stale_z = cot_timestamp(stale)
    detail_parts = [f'<contact callsign="{label}"/>']
    if speed is not None or course is not None:
        attrs = []
        if speed is not None:
            attrs.append(f'speed="{speed}"')
        if course is not None:
            attrs.append(f'course="{course}"')
        detail_parts.append(f'<track {" ".join(attrs)}/>')
    if battery is not None:
        detail_parts.append(f'<status battery="{battery}"/>')
    detail_xml = "".join(detail_parts)
    xml = (
        f'<event version="2.0" uid="{uid}" type="{cot_type}" time="{now_z}" '
        f'start="{now_z}" stale="{stale_z}" how="m-g">'
        f'<point lat="{lat}" lon="{lon}" hae="0" ce="10" le="10"/>'
        f'<detail>{detail_xml}</detail></event>'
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


def map_get(scenario, alias, path):
    conn = HTTPSConnection("localhost", scenario.map_port, context=scenario.client(alias), timeout=5)
    try:
        conn.request("GET", path, headers={"Host": f"localhost:{scenario.map_port}"})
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


def run_watchlist_checks(scenario, channel):
    from playwright.sync_api import expect, sync_playwright

    os.environ["NODE_EXTRA_CA_CERTS"] = str(scenario.dir / "ca.pem")
    origin = f"https://localhost:{scenario.map_port}"
    url = origin + "/map/"

    # 1. Verify /map/api/tracks exposes telemetry fields and enforces channel isolation
    status, raw = map_get(scenario, "toc-viewer", "/map/api/tracks")
    assert status == 200, status
    snapshot = json.loads(raw)
    by_uid = {t["uid"]: t for t in snapshot["tracks"]}
    assert "wl-secret" not in by_uid
    assert by_uid["wl-alpha"]["speedMps"] == 12.5
    assert by_uid["wl-alpha"]["courseDeg"] == 90.0
    assert by_uid["wl-alpha"]["batteryPct"] == 15
    assert by_uid["wl-bravo"]["speedMps"] == 0.2
    assert by_uid["wl-bravo"]["courseDeg"] == 180.0
    assert by_uid["wl-bravo"]["batteryPct"] == 82
    assert "speedMps" not in by_uid["wl-charlie"]
    assert "courseDeg" not in by_uid["wl-charlie"]
    assert "batteryPct" not in by_uid["wl-charlie"]
    assert by_uid["wl-delta"]["batteryPct"] == 20
    assert by_uid["wl-echo"]["current"] is False

    console_errors = []
    page_errors = []

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel=channel)
        ctx = browser.new_context(
            viewport={"width": 1280, "height": 800},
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
        check_no_overflow(page, "desktop initial")

        # 2. Verify heading indicators on moving markers and absence on stationary/plain markers
        alpha_marker = page.locator('.track-marker[aria-label*="ALPHA-MOVING"]')
        bravo_marker = page.locator('.track-marker[aria-label*="BRAVO-STATIC"]')
        charlie_marker = page.locator('.track-marker[aria-label*="CHARLIE-PLAIN"]')
        delta_marker = page.locator('.track-marker[aria-label*="DELTA-RECON"]')

        expect(alpha_marker.locator('svg.heading-indicator-svg[data-course-deg="90"]')).to_have_count(1)
        expect(alpha_marker.locator('svg.heading-indicator-svg g')).to_have_attribute("transform", "rotate(90 22 22)")
        expect(delta_marker.locator('svg.heading-indicator-svg[data-course-deg="270"]')).to_have_count(1)
        # Speed 0.2 <= 0.25 m/s must NOT show heading arrow
        expect(bravo_marker.locator("svg.heading-indicator-svg")).to_have_count(0)
        expect(charlie_marker.locator("svg.heading-indicator-svg")).to_have_count(0)

        # Dynamic heading lifecycle: stopping ALPHA-MOVING removes heading indicator cleanly
        publish_track(
            scenario, "ops-sender", "ALPHA-MOVING",
            uid="wl-alpha", cot_type="a-f-G-U-C-I", lat=35.010, lon=-110.000,
            speed="0.0", course="90.0", battery="15",
        )
        expect(alpha_marker.locator("svg.heading-indicator-svg")).to_have_count(0, timeout=3000)
        # Resuming movement restores heading indicator cleanly
        publish_track(
            scenario, "ops-sender", "ALPHA-MOVING",
            uid="wl-alpha", cot_type="a-f-G-U-C-I", lat=35.010, lon=-110.000,
            speed="12.5", course="90.0", battery="15",
        )
        expect(alpha_marker.locator('svg.heading-indicator-svg[data-course-deg="90"]')).to_have_count(1, timeout=3000)

        # 3. Track Inspector telemetry, low-battery warning badge, absent field omission & 44px actions
        page.locator(".track-row", has_text="ALPHA-MOVING").click()
        inspector = page.get_by_role("region", name="Selected track")
        expect(inspector).to_be_visible()
        expect(inspector.locator('[data-telemetry="speed"]')).to_contain_text("12.5 m/s · 45.0 km/h")
        expect(inspector.locator('[data-telemetry="course"]')).to_contain_text("090° (1600 mils)")
        expect(inspector.locator('[data-telemetry="battery"]')).to_contain_text("15%")
        low_badge = inspector.locator('[data-telemetry="battery"] .telemetry-badge.low-battery')
        expect(low_badge).to_have_text("LOW")
        expect(low_badge).to_have_css("border-radius", "0px")

        pin_btn = inspector.get_by_role("button", name="Pin to Watchlist")
        anchor_btn = inspector.get_by_role("button", name="Set as TOC Anchor")
        assert_min_target_height(pin_btn, "desktop inspector Pin to Watchlist")
        assert_min_target_height(anchor_btn, "desktop inspector Set as TOC Anchor")
        pin_btn.click()
        expect(inspector.get_by_role("button", name="Unpin")).to_be_visible()

        # Track without telemetry omits Speed, Course, Battery rows cleanly
        page.locator(".track-row", has_text="CHARLIE-PLAIN").click()
        expect(inspector.locator('[data-telemetry="speed"]')).to_have_count(0)
        expect(inspector.locator('[data-telemetry="course"]')).to_have_count(0)
        expect(inspector.locator('[data-telemetry="battery"]')).to_have_count(0)

        # Pin DELTA-RECON (low battery 20%, recon channel) and ECHO-STALE (overdue)
        page.locator(".track-row", has_text="DELTA-RECON").click()
        expect(inspector.locator('[data-telemetry="battery"] .telemetry-badge.low-battery')).to_be_visible()
        inspector.get_by_role("button", name="Pin to Watchlist").click()

        page.locator(".track-row", has_text="ECHO-STALE").click()
        inspector.get_by_role("button", name="Pin to Watchlist").click()

        # Set TOC Anchor from BRAVO-STATIC (35.000, -110.000) via Inspector shortcut
        page.locator(".track-row", has_text="BRAVO-STATIC").click()
        expect(inspector.locator('[data-telemetry="battery"]')).to_contain_text("82%")
        expect(inspector.locator('[data-telemetry="battery"] .telemetry-badge.low-battery')).to_have_count(0)
        inspector.get_by_role("button", name="Set as TOC Anchor").click()
        expect(page.locator('#map[data-toc-anchor="true"]')).to_have_count(1)
        expect(page.locator(".toc-anchor-marker")).to_have_count(1)

        # 4. Open Watchlist tab and verify range/bearing, low-battery, overdue cues, and square corners
        watchlist_tab = page.locator(".workspace-panels button", has_text="Watchlist")
        assert_min_target_height(watchlist_tab, "desktop Watchlist tab")
        watchlist_tab.click()
        watchlist_panel = page.get_by_role("region", name="TOC Watchlist")
        expect(watchlist_panel).to_be_visible()
        expect(watchlist_tab.locator(".panel-count")).to_have_text("3")

        anchor_card = watchlist_panel.get_by_role("region", name="TOC Anchor point")
        expect(anchor_card).to_be_visible()
        expect(anchor_card).to_contain_text("BRAVO-STATIC")
        expect(anchor_card).to_have_css("border-radius", "0px")

        alpha_item = watchlist_panel.locator('.watchlist-item[data-watchlist-uid="wl-alpha"]')
        expect(alpha_item).to_be_visible()
        expect(alpha_item).to_have_css("border-radius", "0px")
        expect(alpha_item.locator('svg.cot-symbol-svg[data-renderer="mil-std-icons"]')).to_have_count(1)
        expect(alpha_item).to_contain_text("ALPHA-MOVING")
        expect(alpha_item).to_contain_text("ops")
        expect(alpha_item.locator('[data-watchlist-metric="range-bearing"]')).to_contain_text("1.11 km")
        expect(alpha_item.locator('[data-watchlist-metric="range-bearing"]')).to_contain_text("000° (0000 mils)")
        expect(alpha_item.locator('[data-watchlist-metric="movement"]')).to_contain_text("12.5 m/s · 45.0 km/h")
        expect(alpha_item.locator(".telemetry-badge.low-battery")).to_contain_text("LOW BAT 15%")
        assert_min_target_height(alpha_item.locator(".watchlist-unpin-btn"), "desktop Watchlist Unpin")

        delta_item = watchlist_panel.locator('.watchlist-item[data-watchlist-uid="wl-delta"]')
        expect(delta_item).to_be_visible()
        expect(delta_item).to_contain_text("recon")
        expect(delta_item.locator('[data-watchlist-metric="range-bearing"]')).to_contain_text("090° (1600 mils)")
        expect(delta_item.locator(".telemetry-badge.low-battery")).to_contain_text("LOW BAT 20%")

        echo_item = watchlist_panel.locator('.watchlist-item[data-watchlist-uid="wl-echo"]')
        expect(echo_item).to_be_visible()
        expect(echo_item).to_have_attribute("data-stale", "true")
        expect(echo_item.locator(".telemetry-badge.overdue")).to_contain_text("OVERDUE")
        check_no_overflow(page, "desktop Watchlist")

        # 5. TOC Anchor controls: invalid validation, Lat/Lon input, Set on Map (mutually exclusive + Esc), Clear
        coord_input = anchor_card.get_by_label("TOC Anchor coordinates")
        set_btn = anchor_card.get_by_role("button", name="Set", exact=True)
        coord_input.fill("95.0, 200.0")
        set_btn.click()
        expect(anchor_card.locator(".toc-anchor-error")).to_be_visible()

        coord_input.fill("35.005, -110.000")
        set_btn.click()
        expect(anchor_card.locator(".toc-anchor-error")).to_have_count(0)
        expect(alpha_item.locator('[data-watchlist-metric="range-bearing"]')).to_contain_text("556 m")

        # Set on Map click mode + mutual exclusivity with Ruler + Esc exit
        set_on_map_btn = anchor_card.get_by_role("button", name="Set on Map")
        assert_min_target_height(set_on_map_btn, "desktop Set on Map")
        set_on_map_btn.click()
        expect(page.locator(".map-tools.placing")).to_have_count(1)
        expect(page.locator(".map-instruction")).to_contain_text("place the TOC Anchor")

        # Activating Ruler exits TOC Anchor map placement mode
        page.get_by_role("button", name="Ruler", exact=True).click()
        expect(page.get_by_role("region", name="Distance and bearing ruler")).to_be_visible()
        expect(anchor_card.get_by_role("button", name="Set on Map")).to_have_attribute("aria-pressed", "false")
        page.keyboard.press("Escape")
        expect(page.get_by_role("region", name="Distance and bearing ruler")).to_have_count(0)

        # Set on Map again -> Esc exits cleanly
        set_on_map_btn.click()
        expect(page.locator(".map-tools.placing")).to_have_count(1)
        page.keyboard.press("Escape")
        expect(page.locator(".map-tools.placing")).to_have_count(0)

        # Set on Map -> click map canvas places TOC Anchor
        set_on_map_btn.click()
        map_box = page.locator("#map").bounding_box()
        assert map_box
        page.mouse.click(map_box["x"] + map_box["width"] * 0.52, map_box["y"] + map_box["height"] * 0.48)
        expect(page.locator(".map-tools.placing")).to_have_count(0)
        expect(page.locator(".toc-anchor-marker")).to_have_count(1)

        # Clear Anchor removes marker and range/bearing readouts
        anchor_card.get_by_role("button", name="Clear Anchor").click()
        expect(page.locator(".toc-anchor-marker")).to_have_count(0)
        expect(page.locator('#map[data-toc-anchor="true"]')).to_have_count(0)
        expect(alpha_item).to_contain_text("Set TOC Anchor for range & bearing")

        # Re-apply known anchor via MGRS string ("12S WD 91234 73500") or decimal for handheld check
        coord_input.fill("35.000, -110.000")
        set_btn.click()
        expect(alpha_item.locator('[data-watchlist-metric="range-bearing"]')).to_contain_text("1.11 km")

        # 6. Click-to-select/pan from Watchlist opens Track Inspector
        alpha_item.locator(".watchlist-select-btn").click()
        expect(page.get_by_role("region", name="Selected track")).to_contain_text("ALPHA-MOVING")
        watchlist_tab.click()

        # 7. Unpin button removes ECHO-STALE cleanly
        echo_item.locator(".watchlist-unpin-btn").click()
        expect(watchlist_panel.locator('.watchlist-item[data-watchlist-uid="wl-echo"]')).to_have_count(0)
        expect(watchlist_tab.locator(".panel-count")).to_have_text("2")

        # 8. Handheld viewport (390x844): targets >= 44px, 0 horizontal overflow
        page.set_viewport_size({"width": 390, "height": 844})
        expect(watchlist_panel).to_be_visible()
        check_no_overflow(page, "handheld Watchlist")
        assert_min_target_height(watchlist_tab, "handheld Watchlist tab")
        assert_min_target_height(anchor_card.get_by_role("button", name="Set on Map"), "handheld Set on Map")
        assert_min_target_height(alpha_item.locator(".watchlist-unpin-btn"), "handheld Watchlist Unpin")

        # Check handheld Track Inspector telemetry with 0 overflow
        alpha_item.locator(".watchlist-select-btn").click()
        expect(page.get_by_role("region", name="Selected track")).to_be_visible()
        check_no_overflow(page, "handheld Track Inspector")
        watchlist_tab.click()

        # 9. Channel revocation immediately drops pinned DELTA-RECON from Watchlist & map
        scenario.grant("toc-viewer", "recon", "none")
        expect(watchlist_panel.locator('.watchlist-item[data-watchlist-uid="wl-delta"]')).to_have_count(0, timeout=4000)
        expect(watchlist_tab.locator(".panel-count")).to_have_text("1", timeout=4000)
        expect(page.locator('.track-marker[aria-label*="DELTA-RECON"]')).to_have_count(0, timeout=4000)
        expect(watchlist_panel.locator('.watchlist-item[data-watchlist-uid="wl-alpha"]')).to_have_count(1)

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

    with TemporaryDirectory(prefix="rusty-tak-watchlist-e2e-") as path:
        scenario = LocalMap(Path(path), args.binary, args.openssl, assets)
        scenario.setup()
        for ch in ("ops", "recon", "secret"):
            scenario.operator("channel", "create", "--name", ch)
        for alias in ("toc-viewer", "ops-sender", "recon-sender", "secret-sender"):
            scenario.device(alias)
        scenario.grant("toc-viewer", "ops", "both")
        scenario.grant("toc-viewer", "recon", "receive")
        scenario.grant("ops-sender", "ops", "send")
        scenario.grant("recon-sender", "recon", "send")
        scenario.grant("secret-sender", "secret", "send")

        scenario.start()
        try:
            publish_track(
                scenario, "ops-sender", "ALPHA-MOVING",
                uid="wl-alpha", cot_type="a-f-G-U-C-I", lat=35.010, lon=-110.000,
                speed="12.5", course="90.0", battery="15",
            )
            publish_track(
                scenario, "ops-sender", "BRAVO-STATIC",
                uid="wl-bravo", cot_type="a-f-G-U-C", lat=35.000, lon=-110.000,
                speed="0.2", course="180.0", battery="82",
            )
            publish_track(
                scenario, "ops-sender", "CHARLIE-PLAIN",
                uid="wl-charlie", cot_type="a-h-A-M-F-Q", lat=35.020, lon=-109.985,
            )
            publish_track(
                scenario, "recon-sender", "DELTA-RECON",
                uid="wl-delta", cot_type="a-n-S", lat=35.000, lon=-109.980,
                speed="6.0", course="270.0", battery="20",
            )
            publish_track(
                scenario, "ops-sender", "ECHO-STALE",
                uid="wl-echo", cot_type="a-u-G", lat=35.005, lon=-110.010,
                speed="3.0", course="45.0", battery="65", stale_seconds=2,
            )
            publish_track(
                scenario, "secret-sender", "SECRET-GHOST",
                uid="wl-secret", cot_type="a-h-G", lat=35.015, lon=-109.970,
                speed="15.0", course="180.0", battery="5",
            )

            # Wait for ECHO-STALE to lapse past its 2-second CoT stale window
            time.sleep(2.6)
            run_watchlist_checks(scenario, args.browser_channel)
            print("RT-42 Watchlist & Telemetry E2E: heading indicators, Inspector telemetry & low-battery badge, TOC anchor controls, Watchlist range/bearing & overdue cues, channel revocation removal, and desktop+handheld responsive checks passed (0 console errors).")
        finally:
            scenario.stop()


if __name__ == "__main__":
    main()
