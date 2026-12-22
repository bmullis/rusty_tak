#!/usr/bin/env python3
"""End-to-end Playwright verification for RT-36 TOC Tactical COP essentials."""

from __future__ import annotations

import re
import time
from typing import Any

from local_map import (
    HANDHELD_VIEWPORT,
    MapHarness,
    assert_min_target_height,
    assert_no_overflow,
    parse_scenario_args,
)


def assert_icon_rail_layout(page: Any, label: str) -> None:
    """Assert nav.workspace-panels has zero horizontal overflow and >=44x44px icon buttons."""
    nav = page.locator("nav.workspace-panels")
    nav_metrics = nav.evaluate(
        "el => ({ scrollWidth: el.scrollWidth, clientWidth: el.clientWidth })"
    )
    assert nav_metrics["scrollWidth"] <= nav_metrics["clientWidth"], (
        f"Horizontal overflow in nav.workspace-panels on {label}: {nav_metrics}"
    )
    buttons = nav.locator("button")
    count = buttons.count()
    assert count >= 5, f"Expected icon-rail buttons on {label}, found {count}"
    visible_count = 0
    for idx in range(count):
        btn = buttons.nth(idx)
        if not btn.is_visible():
            continue
        visible_count += 1
        box = btn.bounding_box()
        btn_name = btn.get_attribute("aria-label") or btn.inner_text().strip()
        assert box is not None and box["width"] >= 44.0 and box["height"] >= 44.0, (
            f"{label} icon-rail button {btn_name!r} below 44x44px: {box}"
        )
    assert visible_count >= 5, f"Expected visible icon-rail buttons on {label}, found {visible_count}"


def run_cop_checks(harness: MapHarness, channel: str | None) -> None:
    from playwright.sync_api import expect

    # Verify /map/api/tracks exposes cotType and authorized channels without leaking 'secret'
    resp = harness.get("toc-viewer", "/map/api/tracks")
    assert resp.status == 200, resp.status
    snapshot = resp.json()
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

    with harness.browser_session(channel=channel) as browser:
        page = browser.open_page(
            "toc-viewer",
            permissions=["clipboard-read", "clipboard-write"],
        )
        expect(page.locator(".track-row")).to_have_count(5, timeout=6000)
        expect(page.locator(".track-marker")).to_have_count(5, timeout=6000)
        assert_no_overflow(page, "desktop initial COP")
        assert_icon_rail_layout(page, "desktop COP")
        expect(page.locator(".rail-panel-title")).to_contain_text("Tracks")
        expect(page.locator(".rail-panel-title")).to_contain_text("5")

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
            expect(page.locator(f'.track-marker[aria-label*="{label_fragment}"]')).to_have_count(1)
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
        expect(page.locator(".rail-panel-title")).to_contain_text("Shared points")
        expect(page.locator(".rail-panel-title")).to_contain_text("1")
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
        page.get_by_role("button", name="Ruler", exact=True).click()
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
        assert_no_overflow(page, "desktop Big Board")

        page.keyboard.press("Escape")
        expect(page.locator(".workspace.big-board")).to_have_count(0)
        expect(page.locator(".workspace-rail")).to_be_visible()
        expect(page.get_by_role("button", name="Share a point")).to_be_visible()

        # 8. Handheld viewport (390x844): targets >= 44px, 0 horizontal overflow across COP, Ruler, Big Board
        page.set_viewport_size(HANDHELD_VIEWPORT)
        expect(page.locator(".zulu-clock")).to_be_visible()
        expect(page.locator(".mgrs-hud-button")).to_be_visible()
        assert_no_overflow(page, "handheld COP")
        assert_icon_rail_layout(page, "handheld COP")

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
        assert_no_overflow(page, "handheld Ruler")
        page.keyboard.press("Escape")
        expect(ruler_panel).to_have_count(0)

        # Handheld Big Board check
        page.get_by_role("button", name="Big Board", exact=True).click()
        expect(page.locator(".workspace-rail")).to_have_count(0)
        expect(page.get_by_role("region", name="Big Board COP summary")).to_be_visible()
        expect(page.locator(".zulu-clock")).to_be_visible()
        expect(page.locator(".mgrs-hud-button")).to_be_visible()
        expect(page.locator(".emergency-banner")).to_be_visible()
        assert_no_overflow(page, "handheld Big Board")
        page.keyboard.press("Escape")
        expect(page.locator(".workspace-rail")).to_be_visible()


def main() -> None:
    args, assets = parse_scenario_args(__doc__)
    with MapHarness.workspace(args.binary, openssl=args.openssl, assets=assets, prefix="rusty-tak-cop-e2e-") as harness:
        harness.setup()
        harness.create_channels("ops", "recon", "secret")
        for alias in ("toc-viewer", "ops-sender", "recon-sender"):
            harness.device(alias)
        harness.grant("toc-viewer", "ops", "both")
        harness.grant("toc-viewer", "recon", "receive")
        harness.grant("ops-sender", "ops", "send")
        harness.grant("ops-sender", "secret", "send")
        harness.grant("recon-sender", "recon", "send")

        with harness.running(points="points.sqlite", emergencies="emergencies.sqlite", emergency_max_age_secs=3600):
            harness.publish_track("ops-sender", "ALPHA-INF", uid="cop-f-inf", cot_type="a-f-G-U-C-I", lat=35.003, lon=-109.992)
            harness.publish_track("ops-sender", "BANDIT-UAV", uid="cop-h-uav", cot_type="a-h-A-M-F-Q", lat=35.015, lon=-109.980)
            harness.publish_track("recon-sender", "CIV-SHIP", uid="cop-n-sea", cot_type="a-n-S", lat=34.990, lon=-110.010)
            harness.publish_track("recon-sender", "BOGEY-1", uid="cop-u-gnd", cot_type="a-u-G", lat=35.020, lon=-110.005)
            harness.publish_track("ops-sender", "STALE-UNIT", uid="cop-stale", cot_type="a-f-G", lat=35.008, lon=-109.970, stale_seconds=2)
            harness.publish_emergency("ops-sender", "cop-sos-1", callsign="SOS-ALPHA", emergency_type="911 Alert", lat=35.010, lon=-109.990)

            created = harness.post("toc-viewer", "/map/api/points", {
                "name": "RALLY-NORTH",
                "channel": "ops",
                "color": -65536,
                "latitude": 35.003,
                "longitude": -109.992,
                "expiresAt": int(time.time()) + 3600,
            })
            assert created.status == 201, (created.status, created.body)

            # Wait for STALE-UNIT to lapse past its 2-second CoT stale time
            time.sleep(2.6)
            run_cop_checks(harness, args.browser_channel)
            print("COP E2E (RT-36): affiliation symbology, channel/affiliation/freshness filters, Zulu DTG clock, MGRS HUD/copy/inspectors, distance & bearing ruler, Big Board mode, and desktop+handheld responsive checks passed (0 console errors).")


if __name__ == "__main__":
    main()
