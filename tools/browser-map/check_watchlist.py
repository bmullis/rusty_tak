#!/usr/bin/env python3
"""End-to-end Playwright verification for RT-42 Tactical Watchlist & CoT Telemetry."""

from __future__ import annotations

import time
from typing import Any

from local_map import (
    HANDHELD_VIEWPORT,
    MapHarness,
    assert_markers_positioned_absolutely,
    assert_min_target_height,
    assert_no_overflow,
    parse_scenario_args,
    wait_for_markers_settled,
)


def assert_watchlist_marker_geometry(page: Any, label: str) -> float:
    """Assert tracks & TOC anchor stay geographically locked without vertical flow stacking.

    Returns the horizontal pixel distance between same-latitude BRAVO-STATIC and DELTA-RECON.
    """
    assert_markers_positioned_absolutely(page, label, min_count=6)

    # BRAVO-STATIC (35.000, -110.000) and DELTA-RECON (35.000, -109.980) share exact latitude 35.000
    # and are separated in DOM order by CHARLIE-PLAIN; their screen Y centers must match within 2px.
    bravo_box = page.locator('.track-marker[aria-label*="BRAVO-STATIC"]').bounding_box()
    delta_box = page.locator('.track-marker[aria-label*="DELTA-RECON"]').bounding_box()
    anchor_box = page.locator(".toc-anchor-marker").bounding_box()
    assert bravo_box is not None and delta_box is not None and anchor_box is not None, (
        bravo_box, delta_box, anchor_box
    )
    bravo_cx = bravo_box["x"] + bravo_box["width"] / 2.0
    bravo_cy = bravo_box["y"] + bravo_box["height"] / 2.0
    delta_cx = delta_box["x"] + delta_box["width"] / 2.0
    delta_cy = delta_box["y"] + delta_box["height"] / 2.0
    anchor_cx = anchor_box["x"] + anchor_box["width"] / 2.0
    anchor_cy = anchor_box["y"] + anchor_box["height"] / 2.0

    assert abs(bravo_cy - delta_cy) <= 2.0, (
        f"Same-latitude tracks BRAVO-STATIC ({bravo_cy:.2f}) and DELTA-RECON ({delta_cy:.2f}) "
        f"diverged vertically on {label}"
    )
    # TOC Anchor was placed on BRAVO-STATIC (35.000, -110.000); centers must coincide within 2px.
    assert abs(anchor_cx - bravo_cx) <= 2.0 and abs(anchor_cy - bravo_cy) <= 2.0, (
        f"TOC Anchor ({anchor_cx:.2f}, {anchor_cy:.2f}) drifted from BRAVO-STATIC "
        f"({bravo_cx:.2f}, {bravo_cy:.2f}) on {label}"
    )

    # Verify .marker-heading, .marker-symbol, and .marker-label stay centered on moving .track-marker
    alpha = page.locator('.track-marker[aria-label*="ALPHA-MOVING"]')
    alpha_box = alpha.bounding_box()
    heading_box = alpha.locator(".marker-heading").bounding_box()
    symbol_box = alpha.locator(".marker-symbol").bounding_box()
    label_box = alpha.locator(".marker-label").bounding_box()
    assert alpha_box and heading_box and symbol_box and label_box, (
        alpha_box, heading_box, symbol_box, label_box
    )
    a_cx = alpha_box["x"] + alpha_box["width"] / 2.0
    a_cy = alpha_box["y"] + alpha_box["height"] / 2.0
    h_cx = heading_box["x"] + heading_box["width"] / 2.0
    h_cy = heading_box["y"] + heading_box["height"] / 2.0
    s_cx = symbol_box["x"] + symbol_box["width"] / 2.0
    s_cy = symbol_box["y"] + symbol_box["height"] / 2.0
    l_cx = label_box["x"] + label_box["width"] / 2.0
    assert abs(h_cx - a_cx) <= 1.5 and abs(h_cy - a_cy) <= 1.5, (
        f".marker-heading not centered on .track-marker on {label}: heading=({h_cx},{h_cy}) marker=({a_cx},{a_cy})"
    )
    assert abs(s_cx - a_cx) <= 1.5 and abs(s_cy - a_cy) <= 1.5, (
        f".marker-symbol not centered on .track-marker on {label}: symbol=({s_cx},{s_cy}) marker=({a_cx},{a_cy})"
    )
    assert abs(l_cx - a_cx) <= 2.0 and label_box["y"] >= symbol_box["y"] + symbol_box["height"] - 1.0, (
        f".marker-label misaligned on moving .track-marker on {label}: label={label_box} symbol={symbol_box}"
    )

    # Verify .toc-anchor-svg and .toc-anchor-label stay centered on .toc-anchor-marker
    toc_svg_box = page.locator(".toc-anchor-marker .toc-anchor-svg").bounding_box()
    toc_lbl_box = page.locator(".toc-anchor-marker .toc-anchor-label").bounding_box()
    assert toc_svg_box and toc_lbl_box, (toc_svg_box, toc_lbl_box)
    ts_cx = toc_svg_box["x"] + toc_svg_box["width"] / 2.0
    ts_cy = toc_svg_box["y"] + toc_svg_box["height"] / 2.0
    tl_cx = toc_lbl_box["x"] + toc_lbl_box["width"] / 2.0
    assert abs(ts_cx - anchor_cx) <= 1.5 and abs(ts_cy - anchor_cy) <= 1.5, (
        f".toc-anchor-svg not centered on .toc-anchor-marker on {label}"
    )
    assert abs(tl_cx - anchor_cx) <= 2.0, (
        f".toc-anchor-label not horizontally centered on .toc-anchor-marker on {label}"
    )

    dx = delta_cx - bravo_cx
    assert dx > 10.0, f"Expected DELTA-RECON east of BRAVO-STATIC on {label}: dx={dx:.2f}"
    return dx


def run_watchlist_checks(harness: MapHarness, channel: str | None) -> None:
    from playwright.sync_api import expect

    # 1. Verify /map/api/tracks exposes telemetry fields and enforces channel isolation
    resp = harness.get("toc-viewer", "/map/api/tracks")
    assert resp.status == 200, resp.status
    by_uid = {t["uid"]: t for t in resp.json()["tracks"]}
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

    with harness.browser_session(channel=channel) as browser:
        page = browser.open_page("toc-viewer")
        expect(page.locator(".track-row")).to_have_count(5, timeout=6000)
        expect(page.locator(".track-marker")).to_have_count(5, timeout=6000)
        wait_for_markers_settled(page)
        assert_no_overflow(page, "desktop initial")

        # 2. Verify heading indicators on moving markers and absence on stationary/plain markers
        alpha_marker = page.locator('.track-marker[aria-label*="ALPHA-MOVING"]')
        bravo_marker = page.locator('.track-marker[aria-label*="BRAVO-STATIC"]')
        charlie_marker = page.locator('.track-marker[aria-label*="CHARLIE-PLAIN"]')
        delta_marker = page.locator('.track-marker[aria-label*="DELTA-RECON"]')

        expect(alpha_marker.locator('svg.heading-indicator-svg[data-course-deg="90"]')).to_have_count(1)
        expect(alpha_marker.locator("svg.heading-indicator-svg g")).to_have_attribute("transform", "rotate(90 22 22)")
        expect(delta_marker.locator('svg.heading-indicator-svg[data-course-deg="270"]')).to_have_count(1)
        # Speed 0.2 <= 0.25 m/s must NOT show heading arrow
        expect(bravo_marker.locator("svg.heading-indicator-svg")).to_have_count(0)
        expect(charlie_marker.locator("svg.heading-indicator-svg")).to_have_count(0)

        # Dynamic heading lifecycle: stopping ALPHA-MOVING removes heading indicator cleanly
        harness.publish_track(
            "ops-sender", "ALPHA-MOVING", uid="wl-alpha", cot_type="a-f-G-U-C-I",
            lat=35.010, lon=-110.000, speed="0.0", course="90.0", battery="15", stale_seconds=300,
        )
        expect(alpha_marker.locator("svg.heading-indicator-svg")).to_have_count(0, timeout=3000)
        # Resuming movement restores heading indicator cleanly
        harness.publish_track(
            "ops-sender", "ALPHA-MOVING", uid="wl-alpha", cot_type="a-f-G-U-C-I",
            lat=35.010, lon=-110.000, speed="12.5", course="90.0", battery="15", stale_seconds=300,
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

        # Verify zero zoom drift across tracks & TOC anchor at initial, high, and low zoom
        page.get_by_role("button", name="Fit to map items").click()
        wait_for_markers_settled(page)
        dx_initial = assert_watchlist_marker_geometry(page, "desktop Watchlist initial zoom")
        zoom_in = page.locator(".maplibregl-ctrl-zoom-in")
        zoom_out = page.locator(".maplibregl-ctrl-zoom-out")
        zoom_in.click()
        wait_for_markers_settled(page)
        dx_high = assert_watchlist_marker_geometry(page, "desktop Watchlist zoomed in")
        assert dx_high > dx_initial * 1.4, (
            f"Zoom-in did not scale horizontal track separation: initial={dx_initial:.2f} high={dx_high:.2f}"
        )
        zoom_out.click()
        wait_for_markers_settled(page)
        zoom_out.click()
        wait_for_markers_settled(page)
        dx_low = assert_watchlist_marker_geometry(page, "desktop Watchlist zoomed out")
        assert dx_low < dx_initial * 0.7, (
            f"Zoom-out did not shrink horizontal track separation: initial={dx_initial:.2f} low={dx_low:.2f}"
        )
        zoom_in.click()
        wait_for_markers_settled(page)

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
        assert_no_overflow(page, "desktop Watchlist")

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

        # Re-apply known anchor for handheld check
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
        page.set_viewport_size(HANDHELD_VIEWPORT)
        expect(watchlist_panel).to_be_visible()
        assert_no_overflow(page, "handheld Watchlist")
        assert_min_target_height(watchlist_tab, "handheld Watchlist tab")
        assert_min_target_height(anchor_card.get_by_role("button", name="Set on Map"), "handheld Set on Map")
        assert_min_target_height(alpha_item.locator(".watchlist-unpin-btn"), "handheld Watchlist Unpin")

        # Check handheld Track Inspector telemetry with 0 overflow
        alpha_item.locator(".watchlist-select-btn").click()
        expect(page.get_by_role("region", name="Selected track")).to_be_visible()
        assert_no_overflow(page, "handheld Track Inspector")
        watchlist_tab.click()

        # 9. Channel revocation immediately drops pinned DELTA-RECON from Watchlist & map
        harness.grant("toc-viewer", "recon", "none")
        expect(watchlist_panel.locator('.watchlist-item[data-watchlist-uid="wl-delta"]')).to_have_count(0, timeout=4000)
        expect(watchlist_tab.locator(".panel-count")).to_have_text("1", timeout=4000)
        expect(page.locator('.track-marker[aria-label*="DELTA-RECON"]')).to_have_count(0, timeout=4000)
        expect(watchlist_panel.locator('.watchlist-item[data-watchlist-uid="wl-alpha"]')).to_have_count(1)


def main() -> None:
    args, assets = parse_scenario_args(__doc__)
    with MapHarness.workspace(args.binary, openssl=args.openssl, assets=assets, prefix="rusty-tak-watchlist-e2e-") as harness:
        harness.setup()
        harness.create_channels("ops", "recon", "secret")
        for alias in ("toc-viewer", "ops-sender", "recon-sender", "secret-sender"):
            harness.device(alias)
        harness.grant("toc-viewer", "ops", "both")
        harness.grant("toc-viewer", "recon", "receive")
        harness.grant("ops-sender", "ops", "send")
        harness.grant("recon-sender", "recon", "send")
        harness.grant("secret-sender", "secret", "send")

        with harness.running():
            harness.publish_track(
                "ops-sender", "ALPHA-MOVING", uid="wl-alpha", cot_type="a-f-G-U-C-I",
                lat=35.010, lon=-110.000, speed="12.5", course="90.0", battery="15", stale_seconds=300,
            )
            harness.publish_track(
                "ops-sender", "BRAVO-STATIC", uid="wl-bravo", cot_type="a-f-G-U-C",
                lat=35.000, lon=-110.000, speed="0.2", course="180.0", battery="82", stale_seconds=300,
            )
            harness.publish_track(
                "ops-sender", "CHARLIE-PLAIN", uid="wl-charlie", cot_type="a-h-A-M-F-Q",
                lat=35.020, lon=-109.985, stale_seconds=300,
            )
            harness.publish_track(
                "recon-sender", "DELTA-RECON", uid="wl-delta", cot_type="a-n-S",
                lat=35.000, lon=-109.980, speed="6.0", course="270.0", battery="20", stale_seconds=300,
            )
            harness.publish_track(
                "ops-sender", "ECHO-STALE", uid="wl-echo", cot_type="a-u-G",
                lat=35.005, lon=-110.010, speed="3.0", course="45.0", battery="65", stale_seconds=2,
            )
            harness.publish_track(
                "secret-sender", "SECRET-GHOST", uid="wl-secret", cot_type="a-h-G",
                lat=35.015, lon=-109.970, speed="15.0", course="180.0", battery="5", stale_seconds=300,
            )

            # Wait for ECHO-STALE to lapse past its 2-second CoT stale window
            time.sleep(2.6)
            run_watchlist_checks(harness, args.browser_channel)
            print("RT-42 Watchlist & Telemetry E2E: heading indicators, Inspector telemetry & low-battery badge, TOC anchor controls, Watchlist range/bearing & overdue cues, channel revocation removal, and desktop+handheld responsive checks passed (0 console errors).")


if __name__ == "__main__":
    main()
