#!/usr/bin/env python3
"""End-to-end Playwright verification for RT-43 (Channel-Scoped Geofencing & Alert Rules Engine)."""

from __future__ import annotations

import json
import re

from local_map import (
    DESKTOP_VIEWPORT,
    HANDHELD_VIEWPORT,
    MapHarness,
    assert_markers_positioned_absolutely,
    assert_min_target_height,
    assert_no_overflow,
    parse_scenario_args,
)


def run_unconfigured_pass(harness: MapHarness, channel: str | None) -> None:
    from playwright.sync_api import expect

    with harness.browser_session(channel=channel) as browser:
        page = browser.open_page("ops-op")
        expect(page.locator(".link-status.live")).to_be_visible(timeout=6000)

        page.get_by_role("button", name=re.compile(r"^Geofences")).click()
        panel = page.get_by_role("region", name="Geofences")
        expect(panel).to_be_visible()
        expect(panel.locator(".geofence-unconfigured")).to_contain_text("Geofences not configured")
        expect(page.locator(".geofence-breach-banner")).to_have_count(0)
        assert_no_overflow(page, "desktop unconfigured Geofences")

        page.set_viewport_size(HANDHELD_VIEWPORT)
        assert_no_overflow(page, "handheld unconfigured Geofences")


def run_configured_pass(harness: MapHarness, channel: str | None) -> None:
    from playwright.sync_api import expect

    # Seed one friendly anchor track near the exercise area so the map frames around (35.02, -109.98)
    harness.publish_track(
        "ops-sender", "OPS-BASE", uid="ANCHOR-1", cot_type="a-f-G-U-C", lat=35.02, lon=-109.98, stale_seconds=300
    )

    # Ignore expected 503 console log from our simulated store-outage route check
    with harness.browser_session(channel=channel, ignore_console_errors=("status of 503",)) as browser:
        page = browser.open_page("ops-op", tag="ops")
        secret_page = browser.open_page("secret-viewer", tag="secret")
        expect(page.locator(".link-status.live")).to_be_visible(timeout=6000)
        expect(secret_page.locator(".link-status.live")).to_be_visible(timeout=6000)

        # Open Geofences tab on ops-op and interactively create a rule on the map
        page.get_by_role("button", name=re.compile(r"^Geofences")).click()
        geo_panel = page.get_by_role("region", name="Geofences")
        expect(geo_panel).to_be_visible()

        new_btn = geo_panel.get_by_role("button", name="New Rule", exact=True)
        assert_min_target_height(new_btn, "desktop New Rule button")
        expect(new_btn).to_have_css("border-radius", "0px")
        new_btn.click()

        form = geo_panel.get_by_role("form", name="New geofence rule")
        expect(form).to_be_visible()
        expect(page.locator(".map-instruction")).to_contain_text("Click or tap the map to place geofence polygon vertices")

        form.get_by_label("Geofence name").fill("UI Draft Zone")
        form.get_by_label("Geofence channel").select_option("ops")
        form.get_by_label("Trigger mode").select_option("both")
        form.get_by_label("Affiliation filter").select_option("hostile")
        form.get_by_label("Broadcast TAK CoT alert").check()

        # Place 4 vertices interactively on the map canvas
        map_box = page.locator("#map").bounding_box()
        assert map_box is not None
        cx = map_box["x"] + map_box["width"] * 0.5
        cy = map_box["y"] + map_box["height"] * 0.5
        for dx, dy in ((-80, -60), (80, -60), (80, 60), (-80, 60)):
            page.mouse.click(cx + dx, cy + dy)

        expect(form).to_contain_text("4 of 64 vertices")
        save_btn = form.get_by_role("button", name="Save Rule", exact=True)
        assert_min_target_height(save_btn, "desktop Save Rule button")
        save_btn.click()

        expect(geo_panel.locator(".geofence-rule-card").filter(has_text="UI Draft Zone")).to_be_visible(timeout=5000)
        expect(page.locator("#map")).to_have_attribute("data-geofences-count", "1", timeout=5000)
        expect(page.locator(".geofence-label").filter(has_text="UI Draft Zone")).to_be_visible(timeout=5000)
        assert_markers_positioned_absolutely(page, "desktop Geofences with label", min_count=2)

        # Toggle Disable -> Enable, then test inline-confirmed Delete on UI Draft Zone
        draft_card = geo_panel.locator(".geofence-rule-card").filter(has_text="UI Draft Zone")
        disable_btn = draft_card.get_by_role("button", name="Disable UI Draft Zone")
        assert_min_target_height(disable_btn, "desktop Disable rule button")
        disable_btn.click()
        expect(draft_card).to_contain_text("Disabled", timeout=5000)
        draft_card.get_by_role("button", name="Enable UI Draft Zone").click()
        expect(draft_card).to_contain_text("Enabled", timeout=5000)

        delete_btn = draft_card.get_by_role("button", name="Delete UI Draft Zone")
        assert_min_target_height(delete_btn, "desktop Delete rule button")
        delete_btn.click()
        expect(draft_card).to_contain_text('Delete geofence "UI Draft Zone"?')
        draft_card.get_by_role("button", name="Confirm delete UI Draft Zone").click()
        expect(geo_panel.locator(".geofence-rule-card").filter(has_text="UI Draft Zone")).to_have_count(0, timeout=5000)

        # Create a deterministic coordinate geofence around (35.02, -109.98) so we can trigger a live breach
        created = harness.post("ops-op", "/map/api/geofences", {
            "name": "North Perimeter",
            "channel": "ops",
            "triggerMode": "enter",
            "affiliation": "hostile",
            "broadcastCot": True,
            "vertices": [
                [35.00, -110.00],
                [35.00, -109.96],
                [35.04, -109.96],
                [35.04, -110.00],
            ],
        })
        assert created.status == 201, (created.status, created.body)
        expect(geo_panel.locator(".geofence-rule-card").filter(has_text="North Perimeter")).to_be_visible(timeout=5000)

        # Trigger a live hostile breach inside North Perimeter
        harness.publish_track(
            "ops-sender", "BANDIT-ALPHA", uid="BREACH-H1", cot_type="a-h-G-U-C", lat=35.02, lon=-109.98, stale_seconds=300
        )

        # Accessible live breach banner appears sub-second over SSE!
        banner = page.locator(".geofence-breach-banner")
        expect(banner).to_be_visible(timeout=4000)
        expect(banner).to_have_attribute("role", "alert")
        expect(banner).to_have_attribute("aria-live", "assertive")
        expect(banner).to_have_css("border-radius", "0px")
        expect(banner).to_contain_text("North Perimeter")
        expect(banner).to_contain_text("ENTER")
        expect(banner).to_contain_text("BANDIT-ALPHA")

        geo_rail_btn = page.locator('.workspace-panels button[data-panel="geofences"]')
        expect(geo_rail_btn.locator(".panel-count.is-alert")).to_have_text("1", timeout=4000)

        # Secret viewer MUST NOT see ops rule or ops breach
        secret_page.get_by_role("button", name=re.compile(r"^Geofences")).click()
        expect(secret_page.locator('.workspace-panels button[data-panel="geofences"] .panel-count')).to_have_count(0)
        expect(secret_page.locator(".geofence-breach-banner")).to_have_count(0)
        expect(secret_page.get_by_role("region", name="Geofences")).to_contain_text("No geofence rules on authorized channels")
        expect(secret_page.get_by_role("region", name="Geofences")).to_contain_text("No geofence breaches recorded")

        # Verify Breach History shows the breach on ops-op
        history_card = geo_panel.locator(".geofence-breach-card").filter(has_text="BANDIT-ALPHA")
        expect(history_card).to_be_visible(timeout=4000)
        assert_no_overflow(page, "desktop configured Geofences with active breach")

        # Handheld viewport check (390x844) while banner + Geofences tab are visible
        page.set_viewport_size(HANDHELD_VIEWPORT)
        expect(banner).to_be_visible()
        ack_btn = banner.get_by_role("button", name="Acknowledge North Perimeter breach")
        assert_min_target_height(ack_btn, "handheld Acknowledge button")
        assert_no_overflow(page, "handheld configured Geofences with active breach")

        # Acknowledge breach -> banner clears, history marks Acknowledged, alert pill clears
        ack_btn.click()
        expect(banner).to_have_count(0, timeout=4000)
        expect(geo_rail_btn.locator(".panel-count.is-alert")).to_have_count(0, timeout=4000)
        expect(geo_rail_btn.locator(".panel-count")).to_have_text("1", timeout=4000)
        expect(history_card).to_contain_text("Acknowledged", timeout=4000)
        expect(page.locator(".toast")).to_contain_text("Acknowledged North Perimeter breach", timeout=4000)

        # Fail-closed UI regression: trigger a second unacknowledged breach, then simulate HTTP 503
        page.set_viewport_size(DESKTOP_VIEWPORT)
        harness.publish_track(
            "ops-sender", "BANDIT-BRAVO", uid="BREACH-H2", cot_type="a-h-G-U-C", lat=35.025, lon=-109.975, stale_seconds=300
        )
        expect(banner).to_be_visible(timeout=4000)
        expect(banner).to_contain_text("BANDIT-BRAVO")
        expect(page.locator("#map")).to_have_attribute("data-geofences-count", "1")
        expect(page.locator(".geofence-label")).to_have_count(1)

        page.route(
            "**/map/api/geofences*",
            lambda route: route.fulfill(
                status=503,
                headers={"Content-Type": "application/json", "Cache-Control": "no-store"},
                body=json.dumps({"error": "Geofence store is temporarily unavailable."}),
            ),
        )
        page.get_by_role("button", name=re.compile(r"^Tracks")).click()
        page.get_by_role("button", name=re.compile(r"^Geofences")).click()

        expect(geo_panel.locator(".action-error")).to_contain_text(
            "Geofence store is temporarily unavailable.", timeout=4000
        )
        expect(banner).to_have_count(0, timeout=4000)
        expect(geo_panel.locator(".geofence-rule-card")).to_have_count(0, timeout=4000)
        expect(page.locator("#map")).to_have_attribute("data-geofences-count", "0", timeout=4000)
        expect(page.locator(".geofence-label")).to_have_count(0, timeout=4000)

        # Unroute 503 and verify Geofences cleanly recover
        page.unroute("**/map/api/geofences*")
        page.get_by_role("button", name=re.compile(r"^Tracks")).click()
        page.get_by_role("button", name=re.compile(r"^Geofences")).click()
        expect(geo_panel.locator(".geofence-rule-card")).to_have_count(1, timeout=4000)
        expect(geo_panel.locator(".action-error")).to_have_count(0, timeout=4000)
        expect(banner).to_be_visible(timeout=4000)
        expect(page.locator("#map")).to_have_attribute("data-geofences-count", "1", timeout=4000)

        # Return to desktop & verify Admin Health shows Geofences store configured
        page.get_by_role("button", name="Admin", exact=True).click()
        nav = page.get_by_role("navigation", name="Admin sections")
        nav.get_by_role("button", name="Health", exact=True).click()
        stores_card = page.get_by_role("region", name="Stores and retention health")
        expect(stores_card.locator('[data-store-key="geofences"]')).to_contain_text("Configured", timeout=5000)
        expect(stores_card.locator('[data-store-key="geofences"]')).to_contain_text("1 rules · 2 breaches", timeout=5000)
        assert_no_overflow(page, "desktop Admin Health with geofences")


def main() -> None:
    args, assets = parse_scenario_args(__doc__)

    # Pass 1: Unconfigured fallback
    with MapHarness.workspace(args.binary, openssl=args.openssl, assets=assets, prefix="rusty-tak-geo-unconf-") as harness:
        harness.setup()
        harness.create_channels("ops")
        harness.device("ops-op")
        harness.grant("ops-op", "ops", "both")
        with harness.running():
            run_unconfigured_pass(harness, args.browser_channel)

    # Pass 2: Full configured geofencing E2E
    with MapHarness.workspace(args.binary, openssl=args.openssl, assets=assets, prefix="rusty-tak-geo-conf-") as harness:
        harness.setup()
        harness.create_channels("ops", "secret")
        harness.device("ops-op", admin=True)
        harness.device("ops-sender")
        harness.device("secret-viewer")
        harness.grant("ops-op", "ops", "both")
        harness.grant("ops-sender", "ops", "send")
        harness.grant("secret-viewer", "secret", "receive")

        with harness.running(geofences="geofences.sqlite", metrics_port=0):
            run_configured_pass(harness, args.browser_channel)

    print("RT-43 Channel-Scoped Geofencing & Alert Rules Playwright checks passed (desktop 1280x800 & handheld 390x844).")


if __name__ == "__main__":
    main()
