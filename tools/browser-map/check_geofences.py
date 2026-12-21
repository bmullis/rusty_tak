#!/usr/bin/env python3
"""End-to-end Playwright Chrome verification for RT-43 (Channel-Scoped Geofencing & Alert Rules Engine)."""

import argparse
from datetime import datetime, timedelta, timezone
from http.client import HTTPSConnection
import json
import os
from pathlib import Path
import re
import socket
from tempfile import TemporaryDirectory

from demo import cot_timestamp
from local_map import LocalMap


def check_no_overflow(page, label):
    overflow = page.evaluate("document.documentElement.scrollWidth - window.innerWidth")
    assert overflow <= 1, f"Horizontal overflow on {label}: {overflow}px"


def assert_min_target_height(locator, label):
    box = locator.bounding_box()
    assert box and box["height"] >= 44, f"{label} height below 44px: {box}"


def publish_cot(scenario, alias, event_xml):
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=300)
    ping = (
        f'<event version="2.0" uid="rt43-ping" type="t-x-c-t" how="m-g" '
        f'time="{cot_timestamp(now)}" start="{cot_timestamp(now)}" stale="{cot_timestamp(stale)}">'
        f'<point lat="0" lon="0" hae="0" ce="10" le="10"/></event>'
    ).encode()
    with socket.create_connection(("127.0.0.1", scenario.cot_port), timeout=5) as raw:
        with scenario.client(alias).wrap_socket(raw, server_hostname="localhost") as tls:
            tls.sendall(event_xml.encode() + ping)
            echo = bytearray()
            while ping not in echo:
                part = tls.recv(4096)
                assert part, "disconnected before heartbeat echo"
                echo.extend(part)


def track_xml(uid, callsign, lat, lon, cot_type="a-h-G-U-C"):
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=300)
    return (
        f'<event version="2.0" uid="{uid}" type="{cot_type}" how="m-g" '
        f'time="{cot_timestamp(now)}" start="{cot_timestamp(now)}" stale="{cot_timestamp(stale)}">'
        f'<point lat="{lat:.6f}" lon="{lon:.6f}" hae="0" ce="10" le="10"/>'
        f'<detail><contact callsign="{callsign}"/></detail></event>'
    )


def map_post(scenario, alias, path, payload):
    conn = HTTPSConnection("localhost", scenario.map_port, context=scenario.client(alias), timeout=5)
    try:
        body = json.dumps(payload).encode("utf-8")
        conn.request(
            "POST",
            path,
            body=body,
            headers={
                "Origin": f"https://localhost:{scenario.map_port}",
                "Content-Type": "application/json",
            },
        )
        resp = conn.getresponse()
        return resp.status, json.loads(resp.read().decode("utf-8"))
    finally:
        conn.close()


def run_unconfigured_pass(scenario, channel):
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
                "certPath": str(scenario.dir / "ops-op.pem"),
                "keyPath": str(scenario.dir / "ops-op.key"),
            }],
        )
        page = ctx.new_page()
        page.on("console", lambda m: console_errors.append(m.text) if m.type == "error" else None)
        page.on("pageerror", lambda e: page_errors.append(str(e)))

        assert page.goto(url).status == 200
        expect(page.locator(".link-status.live")).to_be_visible(timeout=6000)

        page.get_by_role("button", name=re.compile(r"^Geofences")).click()
        panel = page.get_by_role("region", name="Geofences")
        expect(panel).to_be_visible()
        expect(panel.locator(".geofence-unconfigured")).to_contain_text("Geofences not configured")
        expect(page.locator(".geofence-breach-banner")).to_have_count(0)
        check_no_overflow(page, "desktop unconfigured Geofences")

        page.set_viewport_size({"width": 390, "height": 844})
        check_no_overflow(page, "handheld unconfigured Geofences")
        ctx.close()
        browser.close()

    assert not console_errors, f"Unconfigured console errors: {console_errors}"
    assert not page_errors, f"Unconfigured page errors: {page_errors}"


def run_configured_pass(scenario, channel):
    from playwright.sync_api import expect, sync_playwright

    os.environ["NODE_EXTRA_CA_CERTS"] = str(scenario.dir / "ca.pem")
    origin = f"https://localhost:{scenario.map_port}"
    url = origin + "/map/"
    console_errors = []
    page_errors = []

    def attach(page, tag):
        page.on("console", lambda m: console_errors.append(f"[{tag}] {m.text}") if m.type == "error" else None)
        page.on("pageerror", lambda e: page_errors.append(f"[{tag}] {e}"))

    # Seed one friendly anchor track near the exercise area so the map frames around (35.02, -109.98)
    publish_cot(scenario, "ops-sender", track_xml("ANCHOR-1", "OPS-BASE", 35.02, -109.98, "a-f-G-U-C"))

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel=channel)

        ops_ctx = browser.new_context(
            viewport={"width": 1280, "height": 800},
            client_certificates=[{
                "origin": origin,
                "certPath": str(scenario.dir / "ops-op.pem"),
                "keyPath": str(scenario.dir / "ops-op.key"),
            }],
        )
        secret_ctx = browser.new_context(
            viewport={"width": 1280, "height": 800},
            client_certificates=[{
                "origin": origin,
                "certPath": str(scenario.dir / "secret-viewer.pem"),
                "keyPath": str(scenario.dir / "secret-viewer.key"),
            }],
        )
        page = ops_ctx.new_page()
        secret_page = secret_ctx.new_page()
        attach(page, "ops")
        attach(secret_page, "secret")

        assert page.goto(url).status == 200
        assert secret_page.goto(url).status == 200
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
        status, created = map_post(scenario, "ops-op", "/map/api/geofences", {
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
        assert status == 201, (status, created)
        expect(geo_panel.locator(".geofence-rule-card").filter(has_text="North Perimeter")).to_be_visible(timeout=5000)

        # Trigger a live hostile breach inside North Perimeter
        publish_cot(scenario, "ops-sender", track_xml("BREACH-H1", "BANDIT-ALPHA", 35.02, -109.98, "a-h-G-U-C"))

        # Accessible live breach banner appears sub-second over SSE!
        banner = page.locator(".geofence-breach-banner")
        expect(banner).to_be_visible(timeout=4000)
        expect(banner).to_have_attribute("role", "alert")
        expect(banner).to_have_attribute("aria-live", "assertive")
        expect(banner).to_have_css("border-radius", "0px")
        expect(banner).to_contain_text("North Perimeter")
        expect(banner).to_contain_text("ENTER")
        expect(banner).to_contain_text("BANDIT-ALPHA")

        # Secret viewer MUST NOT see ops rule or ops breach
        secret_page.get_by_role("button", name=re.compile(r"^Geofences")).click()
        expect(secret_page.locator(".geofence-breach-banner")).to_have_count(0)
        expect(secret_page.get_by_role("region", name="Geofences")).to_contain_text("No geofence rules on authorized channels")
        expect(secret_page.get_by_role("region", name="Geofences")).to_contain_text("No geofence breaches recorded")

        # Verify Breach History shows the breach on ops-op
        history_card = geo_panel.locator(".geofence-breach-card").filter(has_text="BANDIT-ALPHA")
        expect(history_card).to_be_visible(timeout=4000)
        check_no_overflow(page, "desktop configured Geofences with active breach")

        # Handheld viewport check (390x844) while banner + Geofences tab are visible
        page.set_viewport_size({"width": 390, "height": 844})
        expect(banner).to_be_visible()
        ack_btn = banner.get_by_role("button", name="Acknowledge North Perimeter breach")
        assert_min_target_height(ack_btn, "handheld Acknowledge button")
        check_no_overflow(page, "handheld configured Geofences with active breach")

        # Acknowledge breach -> banner clears, history marks Acknowledged
        ack_btn.click()
        expect(banner).to_have_count(0, timeout=4000)
        expect(history_card).to_contain_text("Acknowledged", timeout=4000)
        expect(page.locator(".toast")).to_contain_text("Acknowledged North Perimeter breach", timeout=4000)

        # Fail-closed UI regression: trigger a second unacknowledged breach, then simulate HTTP 503
        # on /map/api/geofences* and verify stale rules, breach banner, and MapLibre overlays clear
        # immediately with an error alert (never lingering).
        page.set_viewport_size({"width": 1280, "height": 800})
        publish_cot(scenario, "ops-sender", track_xml("BREACH-H2", "BANDIT-BRAVO", 35.025, -109.975, "a-h-G-U-C"))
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
        # Switch away and back to Geofences to trigger LoadGeofences against the 503 response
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
        check_no_overflow(page, "desktop Admin Health with geofences")

        ops_ctx.close()
        secret_ctx.close()
        browser.close()

    # Ignore the expected browser console 503 log from our simulated store-outage route check
    unexpected_console = [err for err in console_errors if "status of 503" not in err]
    assert not unexpected_console, f"Configured console errors: {unexpected_console}"
    assert not page_errors, f"Configured page errors: {page_errors}"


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

    # Pass 1: Unconfigured fallback
    with TemporaryDirectory(prefix="rusty-tak-geo-unconf-") as path:
        scenario = LocalMap(Path(path), args.binary, args.openssl, assets)
        scenario.setup()
        scenario.operator("channel", "create", "--name", "ops")
        scenario.device("ops-op")
        scenario.grant("ops-op", "ops", "both")
        scenario.start()
        try:
            run_unconfigured_pass(scenario, args.browser_channel)
        finally:
            scenario.stop()

    # Pass 2: Full configured geofencing E2E
    with TemporaryDirectory(prefix="rusty-tak-geo-conf-") as path:
        scenario = LocalMap(Path(path), args.binary, args.openssl, assets)
        scenario.setup()
        for ch in ("ops", "secret"):
            scenario.operator("channel", "create", "--name", ch)
        for alias in ("ops-op", "ops-sender", "secret-viewer"):
            scenario.device(alias)
        scenario.operator("device", "set-admin", "--id", scenario.identities["ops-op"], "--enabled", "true")
        scenario.grant("ops-op", "ops", "both")
        scenario.grant("ops-sender", "ops", "send")
        scenario.grant("secret-viewer", "secret", "receive")

        scenario.start(geofences="geofences.sqlite", metrics_port=0)
        try:
            run_configured_pass(scenario, args.browser_channel)
        finally:
            scenario.stop()

    print("RT-43 Channel-Scoped Geofencing & Alert Rules Playwright Chrome checks passed (desktop 1280x800 & handheld 390x844).")


if __name__ == "__main__":
    main()
