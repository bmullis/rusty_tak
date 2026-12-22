#!/usr/bin/env python3
"""End-to-end Playwright verification for RT-38 Wave 3 (Trails, AAR Playback, Range Rings & Channel GeoChat)."""

from __future__ import annotations

from datetime import datetime, timedelta, timezone
import re
import time

from local_map import (
    HANDHELD_VIEWPORT,
    MapHarness,
    assert_markers_positioned_absolutely,
    assert_min_target_height,
    assert_no_overflow,
    cot_timestamp,
    parse_scenario_args,
)


def publish_inbound_chat(harness: MapHarness, alias: str, callsign: str, message: str, msg_id: str) -> None:
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=300)
    now_z = cot_timestamp(now)
    stale_z = cot_timestamp(stale)
    xml = (
        f'<event version="2.0" uid="GeoChat.ATAK.{msg_id}" type="b-t-f" time="{now_z}" '
        f'start="{now_z}" stale="{stale_z}" how="h-g-i-g-o">'
        f'<point lat="0" lon="0" hae="9999999" ce="9999999" le="9999999"/>'
        f'<detail><__chat chatroom="All Chat Rooms" id="All Chat Rooms" messageId="{msg_id}" '
        f'senderCallsign="{callsign}"/>'
        f'<remarks to="All Chat Rooms" time="{now_z}">{message}</remarks></detail></event>'
    )
    harness.publish_cot(alias, xml, ping_uid=f"chat-ping-{msg_id}")


def run_unconfigured_check(harness: MapHarness, channel: str | None) -> None:
    from playwright.sync_api import expect

    with harness.browser_session(channel=channel) as browser:
        page = browser.open_page("toc-operator")
        expect(page.locator(".link-status.live")).to_be_visible(timeout=6000)

        # Playback button must be cleanly disabled without --history-store
        expect(page.get_by_role("button", name="Playback", exact=True)).to_be_disabled()

        # Layers popover must show disabled Trails buttons and unconfigured note
        page.get_by_role("button", name="Layers", exact=True).click()
        layers = page.get_by_role("region", name="Map layers")
        expect(layers).to_be_visible()
        expect(layers).to_contain_text("Track history not configured")
        expect(layers.get_by_role("button", name="1h", exact=True)).to_be_disabled()


def run_wave3_checks(harness: MapHarness, channel: str | None) -> None:
    from playwright.sync_api import expect

    ops_cot = harness.connect_cot("ops-receiver", timeout=4.0)
    recon_cot = harness.connect_cot("recon-readonly", timeout=4.0)
    try:
        harness.heartbeat_drain(ops_cot, ping_uid="hb-ops-ready")
        harness.heartbeat_drain(recon_cot, ping_uid="hb-recon-ready")

        with harness.browser_session(channel=channel) as browser:
            # Primary TOC operator context (ops: both, recon: receive)
            page = browser.open_page("toc-operator")
            expect(page.locator(".track-row")).to_have_count(2, timeout=6000)
            assert_no_overflow(page, "desktop Wave 3 initial")

            # 1. Live Breadcrumb Trails (Off | 15m | 1h | 4h) + COP filter sync
            page.get_by_role("button", name="Layers", exact=True).click()
            layers = page.get_by_role("region", name="Map layers")
            expect(layers).to_be_visible()
            layers.get_by_role("button", name="1h", exact=True).click()
            expect(page.locator('#map[data-trails-count="2"]')).to_have_count(1, timeout=5000)
            expect(layers).to_contain_text("2 active trails")
            page.keyboard.press("Escape")

            # Filtering by channel recon must reduce trails to 1
            page.get_by_label("Filter by channel").select_option("recon")
            expect(page.locator('#map[data-trails-count="1"]')).to_have_count(1, timeout=3000)
            page.get_by_role("button", name="Reset filters").click()
            expect(page.locator('#map[data-trails-count="2"]')).to_have_count(1, timeout=3000)

            # Turn trails back Off
            page.get_by_role("button", name="Layers", exact=True).click()
            page.get_by_role("region", name="Map layers").get_by_role("button", name="Off", exact=True).click()
            expect(page.locator('#map[data-trails-count="0"]')).to_have_count(1, timeout=3000)
            page.keyboard.press("Escape")

            # 2. Exercise / AAR Timeline Playback Mode + uninterrupted live ingestion + Return to Live
            playback_btn = page.get_by_role("button", name="Playback", exact=True)
            expect(playback_btn).to_be_enabled()
            playback_btn.click()

            pb_bar = page.get_by_role("region", name="AAR timeline playback")
            expect(pb_bar).to_be_visible(timeout=5000)
            expect(pb_bar).to_contain_text("AAR PLAYBACK")
            expect(page.locator('#map[data-trails-count="2"]')).to_have_count(1, timeout=5000)
            ts_text = pb_bar.locator(".playback-timestamp").inner_text().strip()
            assert re.fullmatch(r"\d{6}Z [A-Z]{3} \d{2} · \d{2}:\d{2}:\d{2}Z", ts_text), f"Bad playback ts: {ts_text}"
            assert_no_overflow(page, "desktop AAR playback")

            # Scrub to start of timeline (value=0): trails drop to 0
            scrubber = pb_bar.get_by_label("Playback timeline scrubber")
            scrubber.fill("0")
            scrubber.dispatch_event("input")
            expect(page.locator('#map[data-trails-count="0"]')).to_have_count(1, timeout=3000)

            # Switch speed to 10x and Play
            pb_bar.get_by_role("button", name="10x", exact=True).click()
            pb_bar.get_by_role("button", name="Play", exact=True).click()
            page.wait_for_timeout(400)

            # Publish a new live track while still in Playback mode to confirm live ingestion continues
            harness.publish_track(
                "ops-sender", "LIVE-INGEST", uid="w3-live-new", cot_type="a-f-G-U-C",
                lat=35.018, lon=-109.982, hae=120, stale_seconds=300,
            )

            # Return to Live immediately restores live tracks including LIVE-INGEST
            pb_bar.get_by_role("button", name="Return to Live", exact=True).click()
            expect(pb_bar).to_have_count(0)
            expect(page.locator(".track-row", has_text="LIVE-INGEST")).to_be_visible(timeout=5000)

            # 3. Range Rings (Inspector shortcut, presets, custom radii, Clear Rings, map click + Esc, mutual exclusivity)
            page.locator(".track-row", has_text="ALPHA-1").click()
            track_inspector = page.get_by_role("region", name="Selected track")
            expect(track_inspector).to_be_visible()
            track_inspector.get_by_role("button", name="Range Rings", exact=True).click()

            rings_panel = page.get_by_role("region", name="Range rings")
            expect(rings_panel).to_be_visible()
            expect(rings_panel).to_contain_text("ALPHA-1")
            expect(page.locator('#map[data-rings-count="3"]')).to_have_count(1)
            expect(page.locator(".range-ring-label")).to_have_count(3)
            assert page.locator(".range-ring-label").all_inner_texts() == ["500 m", "1 km", "5 km"]
            assert_markers_positioned_absolutely(page, "desktop Wave 3 with range ring labels", min_count=6)

            # Preset update
            rings_panel.get_by_role("button", name="1km / 2km / 5km", exact=True).click()
            expect(page.locator(".range-ring-label").first).to_have_text("1 km")

            # Custom radii
            rings_panel.get_by_label("Range ring radii").fill("250m, 750m")
            rings_panel.get_by_role("button", name="Apply", exact=True).click()
            expect(page.locator('#map[data-rings-count="2"]')).to_have_count(1)
            assert page.locator(".range-ring-label").all_inner_texts() == ["250 m", "750 m"]

            # Clear Rings
            rings_panel.get_by_role("button", name="Clear Rings", exact=True).click()
            expect(rings_panel).to_have_count(0)
            expect(page.locator('#map[data-rings-count="0"]')).to_have_count(1)

            # Toolbar Rings click + map click placement + Esc exit
            page.get_by_role("button", name="Rings", exact=True).click()
            expect(rings_panel).to_be_visible()
            map_box = page.locator("#map").bounding_box()
            assert map_box
            page.mouse.click(map_box["x"] + map_box["width"] * 0.58, map_box["y"] + map_box["height"] * 0.55)
            expect(page.locator('#map[data-rings-count="2"]')).to_have_count(1)
            page.keyboard.press("Escape")
            expect(rings_panel).to_have_count(0)
            expect(page.locator('#map[data-rings-count="0"]')).to_have_count(1)

            # Mutual exclusivity with Ruler
            page.get_by_role("button", name="Rings", exact=True).click()
            expect(rings_panel).to_be_visible()
            page.get_by_role("button", name="Ruler", exact=True).click()
            expect(rings_panel).to_have_count(0)
            expect(page.get_by_role("region", name="Distance and bearing ruler")).to_be_visible()
            page.keyboard.press("Escape")
            expect(page.get_by_role("region", name="Distance and bearing ruler")).to_have_count(0)

            # 4. Channel GeoChat UI (inbound ATAK message, channel isolation, XSS-safe send, CoT b-t-f delivery)
            page.get_by_role("button", name=re.compile(r"^Chat")).click()
            chat_panel = page.get_by_role("region", name="Channel GeoChat")
            expect(chat_panel).to_be_visible()
            expect(chat_panel).to_contain_text("Inbound ATAK check-in")
            assert "SECRET_CHAT_DO_NOT_LEAK" not in chat_panel.inner_text()

            ch_options = chat_panel.get_by_label("Chat channel").locator("option").all_inner_texts()
            assert ch_options == ["ops"], ch_options

            xss_msg = '<img src=x onerror="window.__xss=1"> Hold at CP Alpha'
            chat_panel.get_by_label("Chat callsign").fill("TOC-ACTUAL")
            chat_panel.get_by_label("Chat message").fill(xss_msg)
            expect(chat_panel.locator(".chat-counter")).to_contain_text(f"{len(xss_msg)} / 500")
            chat_panel.get_by_role("button", name="Send", exact=True).click()
            expect(page.locator(".toast")).to_contain_text("Sent GeoChat to ops.", timeout=5000)
            expect(chat_panel.locator(".chat-message-body").last).to_have_text(xss_msg)
            assert page.evaluate("Boolean(window.__xss)") is False, "XSS executed!"

            # Verify live mTLS CoT fan-out: ops_cot receives b-t-f, recon_cot receives nothing
            ops_frames = harness.heartbeat_drain(ops_cot, ping_uid="hb-ops-after-ui-chat")
            assert 'type="b-t-f"' in ops_frames and 'senderCallsign="TOC-ACTUAL"' in ops_frames, ops_frames
            assert "Hold at CP Alpha" in ops_frames, ops_frames
            recon_frames = harness.heartbeat_drain(recon_cot, ping_uid="hb-recon-after-ui-chat")
            assert "b-t-f" not in recon_frames and "Hold at CP Alpha" not in recon_frames, recon_frames

            # 5. Read-only viewer context (recon: receive only) sees read-only notice & zero ops messages
            ro_page = browser.open_page("recon-readonly")
            expect(ro_page.locator(".link-status.live")).to_be_visible(timeout=6000)
            ro_page.get_by_role("button", name=re.compile(r"^Chat")).click()
            ro_chat = ro_page.get_by_role("region", name="Channel GeoChat")
            expect(ro_chat).to_contain_text("Read-only access")
            assert "Hold at CP Alpha" not in ro_chat.inner_text()
            assert "Inbound ATAK check-in" not in ro_chat.inner_text()
            browser.close_page(ro_page)

            # 6. Handheld (390x844) responsive checks across Chat, Range Rings, and AAR Playback
            page.set_viewport_size(HANDHELD_VIEWPORT)
            assert_no_overflow(page, "handheld Chat")
            assert_min_target_height(chat_panel.get_by_role("button", name="Send", exact=True), "handheld Chat Send")
            assert_min_target_height(page.get_by_role("button", name="Rings", exact=True), "handheld Rings")
            assert_min_target_height(page.get_by_role("button", name="Playback", exact=True), "handheld Playback")

            # Handheld Range Rings
            page.get_by_role("button", name="Rings", exact=True).click()
            expect(rings_panel).to_be_visible()
            assert_no_overflow(page, "handheld Range Rings")
            page.keyboard.press("Escape")

            # Handheld AAR Playback
            page.get_by_role("button", name="Playback", exact=True).click()
            expect(pb_bar).to_be_visible(timeout=5000)
            assert_min_target_height(pb_bar.get_by_role("button", name="Play", exact=True), "handheld Playback Play")
            assert_min_target_height(pb_bar.get_by_role("button", name="Return to Live", exact=True), "handheld Return to Live")
            assert_no_overflow(page, "handheld AAR Playback")
            pb_bar.get_by_role("button", name="Return to Live", exact=True).click()
            expect(pb_bar).to_have_count(0)
    finally:
        ops_cot.close()
        recon_cot.close()


def main() -> None:
    args, assets = parse_scenario_args(__doc__)

    # Pass 1: Unconfigured history store
    with MapHarness.workspace(args.binary, openssl=args.openssl, assets=assets, prefix="rusty-tak-wave3-unconf-") as harness:
        harness.setup()
        harness.create_channels("ops")
        harness.device("toc-operator")
        harness.grant("toc-operator", "ops", "both")
        with harness.running():
            run_unconfigured_check(harness, args.browser_channel)

    # Pass 2: Full Wave 3 configured pass
    with MapHarness.workspace(args.binary, openssl=args.openssl, assets=assets, prefix="rusty-tak-wave3-e2e-") as harness:
        harness.setup()
        harness.create_channels("ops", "recon", "secret")
        for alias in ("toc-operator", "recon-readonly", "ops-receiver", "ops-sender", "recon-sender", "secret-sender"):
            harness.device(alias)
        harness.grant("toc-operator", "ops", "both")
        harness.grant("toc-operator", "recon", "receive")
        harness.grant("recon-readonly", "recon", "receive")
        harness.grant("ops-receiver", "ops", "receive")
        harness.grant("ops-sender", "ops", "send")
        harness.grant("recon-sender", "recon", "send")
        harness.grant("secret-sender", "secret", "send")

        with harness.running(
            points="points.sqlite",
            history="history.sqlite",
            emergencies="emergencies.sqlite",
            emergency_max_age_secs=3600,
        ):
            # Publish chronological trail points separated by ~0.6s for clear playback timeline span
            harness.publish_track("ops-sender", "ALPHA-1", uid="w3-alpha", cot_type="a-f-G-U-C", lat=35.001, lon=-109.995, hae=120, stale_seconds=300)
            harness.publish_track("recon-sender", "RECON-1", uid="w3-recon", cot_type="a-n-S-X", lat=34.992, lon=-110.008, hae=120, stale_seconds=300)
            harness.publish_track("secret-sender", "SECRET-1", uid="w3-secret", cot_type="a-h-A-M-F", lat=35.030, lon=-109.960, hae=120, stale_seconds=300)
            time.sleep(0.6)
            harness.publish_track("ops-sender", "ALPHA-1", uid="w3-alpha", cot_type="a-f-G-U-C", lat=35.005, lon=-109.991, hae=120, stale_seconds=300)
            harness.publish_track("recon-sender", "RECON-1", uid="w3-recon", cot_type="a-n-S-X", lat=34.996, lon=-110.004, hae=120, stale_seconds=300)
            harness.publish_track("secret-sender", "SECRET-1", uid="w3-secret", cot_type="a-h-A-M-F", lat=35.035, lon=-109.955, hae=120, stale_seconds=300)
            time.sleep(0.6)
            harness.publish_track("ops-sender", "ALPHA-1", uid="w3-alpha", cot_type="a-f-G-U-C", lat=35.009, lon=-109.987, hae=120, stale_seconds=300)

            # Publish inbound ATAK GeoChat on ops and on secret (secret must stay isolated)
            publish_inbound_chat(harness, "ops-sender", "BRAVO-2", "Inbound ATAK check-in", "in-ops-1")
            publish_inbound_chat(harness, "secret-sender", "GHOST-9", "SECRET_CHAT_DO_NOT_LEAK", "in-sec-1")

            run_wave3_checks(harness, args.browser_channel)
            print("Wave 3 E2E (RT-38): unconfigured fallback, live breadcrumb trails + COP filter sync, AAR timeline playback + scrubber + Return to Live, geodesic range rings, channel GeoChat (XSS-safe + CoT b-t-f fan-out + read-only), and desktop+handheld responsive checks passed (0 console errors).")


if __name__ == "__main__":
    main()
