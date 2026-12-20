#!/usr/bin/env python3
"""End-to-end Playwright Chrome verification for RT-38 Wave 3 (Trails, AAR Playback, Range Rings & Channel GeoChat)."""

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


def publish_cot(scenario, alias, xml_body, ping_uid):
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=60)
    now_z = cot_timestamp(now)
    stale_z = cot_timestamp(stale)
    ping = (
        f'<event version="2.0" uid="{ping_uid}" type="t-x-c-t" time="{now_z}" '
        f'start="{now_z}" stale="{stale_z}" how="m-g">'
        f'<point lat="0" lon="0" hae="0" ce="0" le="0"/><detail/></event>'
    ).encode()
    with socket.create_connection(("127.0.0.1", scenario.cot_port), timeout=5) as raw:
        with scenario.client(alias).wrap_socket(raw, server_hostname="localhost") as tls:
            tls.sendall(xml_body.encode() + ping)
            echo = bytearray()
            while ping not in echo:
                part = tls.recv(8192)
                assert part, "disconnected before heartbeat echo"
                echo.extend(part)


def publish_track(scenario, alias, label, *, uid, cot_type, lat, lon, stale_seconds=300):
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=stale_seconds)
    now_z = cot_timestamp(now)
    stale_z = cot_timestamp(stale)
    xml = (
        f'<event version="2.0" uid="{uid}" type="{cot_type}" time="{now_z}" '
        f'start="{now_z}" stale="{stale_z}" how="m-g">'
        f'<point lat="{lat:.6f}" lon="{lon:.6f}" hae="120" ce="10" le="10"/>'
        f'<detail><contact callsign="{label}"/></detail></event>'
    )
    publish_cot(scenario, alias, xml, f"{uid}-ping-{int(time.time() * 1000)}")


def publish_inbound_chat(scenario, alias, callsign, message, msg_id):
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
    publish_cot(scenario, alias, xml, f"chat-ping-{msg_id}")


def connect_cot_receiver(scenario, alias):
    raw = socket.create_connection(("127.0.0.1", scenario.cot_port), timeout=5)
    tls = scenario.client(alias).wrap_socket(raw, server_hostname="localhost")
    tls.settimeout(4)
    return tls


def heartbeat_drain(tls, ping_uid):
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=60)
    now_z = cot_timestamp(now)
    stale_z = cot_timestamp(stale)
    ping = (
        f'<event version="2.0" uid="{ping_uid}" type="t-x-c-t" time="{now_z}" '
        f'start="{now_z}" stale="{stale_z}" how="m-g">'
        f'<point lat="0" lon="0" hae="0" ce="0" le="0"/><detail/></event>'
    ).encode()
    tls.sendall(ping)
    buf = bytearray()
    while ping not in buf:
        part = tls.recv(8192)
        assert part, "unexpected EOF waiting for heartbeat echo"
        buf.extend(part)
    return buf.decode("utf-8", errors="replace")


def check_no_overflow(page, label):
    overflow = page.evaluate("document.documentElement.scrollWidth - window.innerWidth")
    assert overflow <= 1, f"Horizontal overflow on {label}: {overflow}px"


def assert_min_target_height(locator, label):
    box = locator.bounding_box()
    assert box and box["height"] >= 44, f"{label} height below 44px: {box}"


def run_unconfigured_check(scenario, channel):
    from playwright.sync_api import expect, sync_playwright

    os.environ["NODE_EXTRA_CA_CERTS"] = str(scenario.dir / "ca.pem")
    origin = f"https://localhost:{scenario.map_port}"
    url = origin + "/map/"
    console_errors = []
    page_errors = []

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel=channel)
        ctx = browser.new_context(
            viewport={"width": 1280, "height": 800},
            client_certificates=[{
                "origin": origin,
                "certPath": str(scenario.dir / "toc-operator.pem"),
                "keyPath": str(scenario.dir / "toc-operator.key"),
            }],
        )
        page = ctx.new_page()
        page.on("console", lambda msg: console_errors.append(msg.text) if msg.type == "error" else None)
        page.on("pageerror", lambda err: page_errors.append(str(err)))

        assert page.goto(url).status == 200
        expect(page.locator(".link-status.live")).to_be_visible(timeout=6000)

        # Playback button must be cleanly disabled without --history-store
        expect(page.get_by_role("button", name="Playback", exact=True)).to_be_disabled()

        # Layers popover must show disabled Trails buttons and unconfigured note
        page.get_by_role("button", name="Layers", exact=True).click()
        layers = page.get_by_role("region", name="Map layers")
        expect(layers).to_be_visible()
        expect(layers).to_contain_text("Track history not configured")
        expect(layers.get_by_role("button", name="1h", exact=True)).to_be_disabled()

        ctx.close()
        browser.close()

    assert not console_errors, f"Unconfigured pass console errors: {console_errors}"
    assert not page_errors, f"Unconfigured pass page errors: {page_errors}"


def run_wave3_checks(scenario, channel):
    from playwright.sync_api import expect, sync_playwright

    os.environ["NODE_EXTRA_CA_CERTS"] = str(scenario.dir / "ca.pem")
    origin = f"https://localhost:{scenario.map_port}"
    url = origin + "/map/"
    console_errors = []
    page_errors = []

    ops_cot = connect_cot_receiver(scenario, "ops-receiver")
    recon_cot = connect_cot_receiver(scenario, "recon-readonly")
    try:
        heartbeat_drain(ops_cot, "hb-ops-ready")
        heartbeat_drain(recon_cot, "hb-recon-ready")

        with sync_playwright() as playwright:
            browser = playwright.chromium.launch(channel=channel)

            # Primary TOC operator context (ops: both, recon: receive)
            ctx = browser.new_context(
                viewport={"width": 1280, "height": 800},
                client_certificates=[{
                    "origin": origin,
                    "certPath": str(scenario.dir / "toc-operator.pem"),
                    "keyPath": str(scenario.dir / "toc-operator.key"),
                }],
            )
            page = ctx.new_page()
            page.on("console", lambda msg: console_errors.append(msg.text) if msg.type == "error" else None)
            page.on("pageerror", lambda err: page_errors.append(str(err)))

            assert page.goto(url).status == 200
            expect(page.locator(".track-row")).to_have_count(2, timeout=6000)
            check_no_overflow(page, "desktop Wave 3 initial")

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
            check_no_overflow(page, "desktop AAR playback")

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
            publish_track(scenario, "ops-sender", "LIVE-INGEST", uid="w3-live-new", cot_type="a-f-G-U-C", lat=35.018, lon=-109.982)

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
            labels = page.locator(".range-ring-label").all_inner_texts()
            assert labels == ["500 m", "1 km", "5 km"], labels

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

            # Channel select must list only 'ops' (send grant)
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
            ops_frames = heartbeat_drain(ops_cot, "hb-ops-after-ui-chat")
            assert 'type="b-t-f"' in ops_frames and 'senderCallsign="TOC-ACTUAL"' in ops_frames, ops_frames
            assert "Hold at CP Alpha" in ops_frames, ops_frames
            recon_frames = heartbeat_drain(recon_cot, "hb-recon-after-ui-chat")
            assert "b-t-f" not in recon_frames and "Hold at CP Alpha" not in recon_frames, recon_frames

            # 5. Read-only viewer context (recon: receive only) sees read-only notice & zero ops messages
            ro_ctx = browser.new_context(
                viewport={"width": 1280, "height": 800},
                client_certificates=[{
                    "origin": origin,
                    "certPath": str(scenario.dir / "recon-readonly.pem"),
                    "keyPath": str(scenario.dir / "recon-readonly.key"),
                }],
            )
            ro_page = ro_ctx.new_page()
            ro_page.on("console", lambda msg: console_errors.append(msg.text) if msg.type == "error" else None)
            ro_page.on("pageerror", lambda err: page_errors.append(str(err)))
            assert ro_page.goto(url).status == 200
            expect(ro_page.locator(".link-status.live")).to_be_visible(timeout=6000)
            ro_page.get_by_role("button", name=re.compile(r"^Chat")).click()
            ro_chat = ro_page.get_by_role("region", name="Channel GeoChat")
            expect(ro_chat).to_contain_text("Read-only access")
            assert "Hold at CP Alpha" not in ro_chat.inner_text()
            assert "Inbound ATAK check-in" not in ro_chat.inner_text()
            ro_ctx.close()

            # 6. Handheld (390x844) responsive checks across Chat, Range Rings, and AAR Playback
            page.set_viewport_size({"width": 390, "height": 844})
            check_no_overflow(page, "handheld Chat")
            assert_min_target_height(chat_panel.get_by_role("button", name="Send", exact=True), "handheld Chat Send")
            assert_min_target_height(page.get_by_role("button", name="Rings", exact=True), "handheld Rings")
            assert_min_target_height(page.get_by_role("button", name="Playback", exact=True), "handheld Playback")

            # Handheld Range Rings
            page.get_by_role("button", name="Rings", exact=True).click()
            expect(rings_panel).to_be_visible()
            check_no_overflow(page, "handheld Range Rings")
            page.keyboard.press("Escape")

            # Handheld AAR Playback
            page.get_by_role("button", name="Playback", exact=True).click()
            expect(pb_bar).to_be_visible(timeout=5000)
            assert_min_target_height(pb_bar.get_by_role("button", name="Play", exact=True), "handheld Playback Play")
            assert_min_target_height(pb_bar.get_by_role("button", name="Return to Live", exact=True), "handheld Return to Live")
            check_no_overflow(page, "handheld AAR Playback")
            pb_bar.get_by_role("button", name="Return to Live", exact=True).click()
            expect(pb_bar).to_have_count(0)

            ctx.close()
            browser.close()
    finally:
        ops_cot.close()
        recon_cot.close()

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

    # Pass 1: Unconfigured history store
    with TemporaryDirectory(prefix="rusty-tak-wave3-unconf-") as path:
        scenario = LocalMap(Path(path), args.binary, args.openssl, assets)
        scenario.setup()
        scenario.operator("channel", "create", "--name", "ops")
        scenario.device("toc-operator")
        scenario.grant("toc-operator", "ops", "both")
        scenario.start()
        try:
            run_unconfigured_check(scenario, args.browser_channel)
        finally:
            scenario.stop()

    # Pass 2: Full Wave 3 configured pass
    with TemporaryDirectory(prefix="rusty-tak-wave3-e2e-") as path:
        scenario = LocalMap(Path(path), args.binary, args.openssl, assets)
        scenario.setup()
        for ch in ("ops", "recon", "secret"):
            scenario.operator("channel", "create", "--name", ch)
        for alias in ("toc-operator", "recon-readonly", "ops-receiver", "ops-sender", "recon-sender", "secret-sender"):
            scenario.device(alias)
        scenario.grant("toc-operator", "ops", "both")
        scenario.grant("toc-operator", "recon", "receive")
        scenario.grant("recon-readonly", "recon", "receive")
        scenario.grant("ops-receiver", "ops", "receive")
        scenario.grant("ops-sender", "ops", "send")
        scenario.grant("recon-sender", "recon", "send")
        scenario.grant("secret-sender", "secret", "send")

        scenario.command(scenario.binary, "point", "init", "--store", "points.sqlite")
        scenario.start(
            points="points.sqlite",
            history="history.sqlite",
            emergencies="emergencies.sqlite",
            emergency_max_age_secs=3600,
        )
        try:
            # Publish chronological trail points separated by ~0.5s for clear playback timeline span
            publish_track(scenario, "ops-sender", "ALPHA-1", uid="w3-alpha", cot_type="a-f-G-U-C", lat=35.001, lon=-109.995)
            publish_track(scenario, "recon-sender", "RECON-1", uid="w3-recon", cot_type="a-n-S-X", lat=34.992, lon=-110.008)
            publish_track(scenario, "secret-sender", "SECRET-1", uid="w3-secret", cot_type="a-h-A-M-F", lat=35.030, lon=-109.960)
            time.sleep(0.6)
            publish_track(scenario, "ops-sender", "ALPHA-1", uid="w3-alpha", cot_type="a-f-G-U-C", lat=35.005, lon=-109.991)
            publish_track(scenario, "recon-sender", "RECON-1", uid="w3-recon", cot_type="a-n-S-X", lat=34.996, lon=-110.004)
            publish_track(scenario, "secret-sender", "SECRET-1", uid="w3-secret", cot_type="a-h-A-M-F", lat=35.035, lon=-109.955)
            time.sleep(0.6)
            publish_track(scenario, "ops-sender", "ALPHA-1", uid="w3-alpha", cot_type="a-f-G-U-C", lat=35.009, lon=-109.987)

            # Publish inbound ATAK GeoChat on ops and on secret (secret must stay isolated)
            publish_inbound_chat(scenario, "ops-sender", "BRAVO-2", "Inbound ATAK check-in", "in-ops-1")
            publish_inbound_chat(scenario, "secret-sender", "GHOST-9", "SECRET_CHAT_DO_NOT_LEAK", "in-sec-1")

            run_wave3_checks(scenario, args.browser_channel)
            print("Wave 3 E2E (RT-38): unconfigured fallback, live breadcrumb trails + COP filter sync, AAR timeline playback + scrubber + Return to Live, geodesic range rings, channel GeoChat (XSS-safe + CoT b-t-f fan-out + read-only), and desktop+handheld responsive checks passed (0 console errors).")
        finally:
            scenario.stop()


if __name__ == "__main__":
    main()
