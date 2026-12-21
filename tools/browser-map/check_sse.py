#!/usr/bin/env python3
"""End-to-end Playwright Chrome verification for RT-41 real-time SSE push, polling fallback, and Prometheus metrics."""

import argparse
from datetime import datetime, timedelta, timezone
from http.client import HTTPConnection, HTTPSConnection
import json
import os
from pathlib import Path
import socket
from tempfile import TemporaryDirectory
import time

from demo import cot_timestamp
from local_map import LocalMap


def check_no_overflow(page, label):
    overflow = page.evaluate("document.documentElement.scrollWidth - window.innerWidth")
    assert overflow <= 1, f"Horizontal overflow on {label}: {overflow}px"


def scrape_metrics(port):
    conn = HTTPConnection("127.0.0.1", port, timeout=5)
    try:
        conn.request("GET", "/metrics")
        resp = conn.getresponse()
        body = resp.read().decode("utf-8")
        headers = {k.lower(): v for k, v in resp.getheaders()}
        return resp.status, headers, body
    finally:
        conn.close()


def parse_metric(body, prefix):
    for line in body.splitlines():
        if line.startswith(prefix + " "):
            return int(line.split()[-1])
    return None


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
        data = resp.read()
        return resp.status, data
    finally:
        conn.close()


def publish_cot(scenario, alias, event_xml):
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=300)
    ping = (
        f'<event version="2.0" uid="rt41-ping" type="t-x-c-t" how="m-g" '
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


def track_xml(uid, callsign, lat, lon, cot_type="a-f-G-U-C"):
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=300)
    return (
        f'<event version="2.0" uid="{uid}" type="{cot_type}" how="m-g" '
        f'time="{cot_timestamp(now)}" start="{cot_timestamp(now)}" stale="{cot_timestamp(stale)}">'
        f'<point lat="{lat:.6f}" lon="{lon:.6f}" hae="0" ce="10" le="10"/>'
        f'<detail><contact callsign="{callsign}"/></detail></event>'
    )


def emergency_xml(uid, callsign, cancel=False):
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=300)
    if cancel:
        return (
            f'<event version="2.0" uid="{uid}" type="b-a-o-can" how="m-g" '
            f'time="{cot_timestamp(now)}" start="{cot_timestamp(now)}" stale="{cot_timestamp(stale)}">'
            f'<point lat="35.015" lon="-109.985" hae="0" ce="10" le="10"/>'
            f'<detail><contact callsign="{callsign}"/><emergency cancel="true"/></detail></event>'
        )
    return (
        f'<event version="2.0" uid="{uid}" type="b-a-o-tbl" how="m-g" '
        f'time="{cot_timestamp(now)}" start="{cot_timestamp(now)}" stale="{cot_timestamp(stale)}">'
        f'<point lat="35.015" lon="-109.985" hae="0" ce="10" le="10"/>'
        f'<detail><contact callsign="{callsign}"/><emergency type="911 Alert">{callsign}</emergency></detail></event>'
    )


def run_checks(scenario, channel):
    from playwright.sync_api import expect, sync_playwright

    os.environ["NODE_EXTRA_CA_CERTS"] = str(scenario.dir / "ca.pem")
    origin = f"https://localhost:{scenario.map_port}"
    url = origin + "/map/"

    console_errors = []
    page_errors = []

    def attach_error_listeners(page):
        page.on("console", lambda msg: console_errors.append(msg.text) if msg.type == "error" else None)
        page.on("pageerror", lambda err: page_errors.append(str(err)))

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel=channel)

        # --- Pass 1: Live SSE Push, Channel Isolation, Playback Preservation & Revocation ---
        ops_ctx = browser.new_context(
            viewport={"width": 1280, "height": 800},
            client_certificates=[{
                "origin": origin,
                "certPath": str(scenario.dir / "ops-viewer.pem"),
                "keyPath": str(scenario.dir / "ops-viewer.key"),
            }],
        )
        dual_ctx = browser.new_context(
            viewport={"width": 1280, "height": 800},
            client_certificates=[{
                "origin": origin,
                "certPath": str(scenario.dir / "dual-viewer.pem"),
                "keyPath": str(scenario.dir / "dual-viewer.key"),
            }],
        )
        ops_page = ops_ctx.new_page()
        dual_page = dual_ctx.new_page()
        attach_error_listeners(ops_page)
        attach_error_listeners(dual_page)

        tracks_polls_while_sse = []
        ops_page.on(
            "request",
            lambda req: tracks_polls_while_sse.append(req.url) if req.url.endswith("/map/api/tracks") else None,
        )

        assert ops_page.goto(url).status == 200
        assert dual_page.goto(url).status == 200

        ops_status = ops_page.locator(".link-status")
        dual_status = dual_page.locator(".link-status")
        expect(ops_status).to_have_text("Live · SSE", timeout=6000)
        expect(dual_status).to_have_text("Live · SSE", timeout=6000)
        expect(ops_status).to_have_css("border-radius", "0px")
        check_no_overflow(ops_page, "desktop SSE live")

        # Verify loopback Prometheus metrics reflect both active SSE clients
        m_status, m_headers, m_body = scrape_metrics(scenario.metrics_port)
        assert m_status == 200, m_status
        assert m_headers.get("content-type") == "text/plain; version=0.0.4; charset=utf-8", m_headers
        assert m_headers.get("cache-control") == "no-store", m_headers
        assert parse_metric(m_body, "rusty_tak_ready") == 1, m_body
        assert parse_metric(m_body, "rusty_tak_sse_clients_active") == 2, m_body

        # Publish tracks on ops and secret; verify sub-second SSE push + strict channel isolation
        tracks_polls_while_sse.clear()
        publish_cot(scenario, "ops-sender", track_xml("SSE-OPS-1", "OPS-SSE-1", 35.01, -109.98))
        publish_cot(scenario, "secret-sender", track_xml("SSE-SEC-1", "SEC-SSE-1", 35.02, -109.95, "a-h-G"))

        expect(ops_page.get_by_role("button", name="Select OPS-SSE-1 on map")).to_be_visible(timeout=2000)
        expect(ops_page.get_by_role("button", name="Select SEC-SSE-1 on map")).to_have_count(0)
        expect(dual_page.get_by_role("button", name="Select OPS-SSE-1 on map")).to_be_visible(timeout=2000)
        expect(dual_page.get_by_role("button", name="Select SEC-SSE-1 on map")).to_be_visible(timeout=2000)
        assert not tracks_polls_while_sse, f"Unexpected /map/api/tracks polling while SSE is active: {tracks_polls_while_sse}"

        # Push active emergency activation and cancellation over SSE
        publish_cot(scenario, "ops-sender", emergency_xml("SSE-EM-1", "OPS-SSE-1", cancel=False))
        expect(ops_page.locator(".emergency-banner")).to_be_visible(timeout=2000)
        expect(ops_page.locator(".emergency-banner")).to_contain_text("911 Alert")
        publish_cot(scenario, "ops-sender", emergency_xml("SSE-EM-1", "OPS-SSE-1", cancel=True))
        expect(ops_page.locator(".emergency-banner")).to_have_count(0, timeout=2000)

        # Push shared point over SSE
        expires_at = int(time.time()) + 3600
        status, _ = map_post(scenario, "ops-viewer", "/map/api/points", {
            "name": "SSE-LZ-ALPHA",
            "channel": "ops",
            "latitude": 35.015,
            "longitude": -109.975,
            "color": -65536,
            "expiresAt": expires_at,
        })
        assert status == 201, status
        ops_page.get_by_role("button", name="Shared points").click()
        expect(ops_page.get_by_role("button", name="Shared point SSE-LZ-ALPHA on ops")).to_be_visible(timeout=2000)
        expect(ops_page.locator(".point-row").filter(has_text="SSE-LZ-ALPHA")).to_be_visible(timeout=2000)

        # Push channel GeoChat over SSE
        status, _ = map_post(scenario, "ops-viewer", "/map/api/chat", {
            "channel": "ops",
            "callsign": "TOC-SSE",
            "message": "SSE live push check",
        })
        assert status == 201, status
        ops_page.get_by_role("button", name="Chat").click()
        expect(ops_page.get_by_text("SSE live push check")).to_be_visible(timeout=2000)

        # Return to Tracks tab and test AAR Playback protection against live SSE updates
        ops_page.get_by_role("button", name="Tracks").click()
        ops_page.get_by_role("button", name="Playback", exact=True).click()
        expect(ops_page.get_by_role("region", name="AAR timeline playback")).to_be_visible(timeout=4000)
        expect(ops_page.get_by_role("button", name="Return to Live")).to_be_visible()

        publish_cot(scenario, "ops-sender", track_xml("SSE-OPS-2", "OPS-DURING-PB", 35.018, -109.972))
        ops_page.wait_for_timeout(400)
        expect(ops_page.get_by_role("region", name="AAR timeline playback")).to_be_visible()
        expect(ops_page.get_by_role("button", name="Select OPS-DURING-PB on map")).to_have_count(0)

        ops_page.get_by_role("button", name="Return to Live").click()
        expect(ops_page.get_by_role("region", name="AAR timeline playback")).to_have_count(0)
        expect(ops_page.get_by_role("button", name="Select OPS-DURING-PB on map")).to_be_visible(timeout=2000)

        # Handheld viewport check (390x844) in Live · SSE mode
        ops_page.set_viewport_size({"width": 390, "height": 844})
        expect(ops_status).to_have_text("Live · SSE")
        check_no_overflow(ops_page, "handheld SSE live")

        # Channel shrinkage immediately removes revoked channel items on dual_page
        scenario.grant("dual-viewer", "secret", "none")
        expect(dual_page.get_by_role("button", name="Select SEC-SSE-1 on map")).to_have_count(0, timeout=3000)
        expect(dual_page.get_by_role("button", name="Select OPS-SSE-1 on map")).to_be_visible()

        # Immediate revocation closes dual_page SSE stream; fallback detects 403 -> Access denied
        scenario.operator("device", "disable", "--id", scenario.identities["dual-viewer"])
        expect(dual_status).to_have_text("Access denied", timeout=4000)
        expect(dual_page.locator(".track-marker")).to_have_count(0)

        ops_ctx.close()
        dual_ctx.close()

        # --- Pass 2: Graceful Polling Fallback & Automatic SSE Recovery ---
        fb_ctx = browser.new_context(
            viewport={"width": 1280, "height": 800},
            client_certificates=[{
                "origin": origin,
                "certPath": str(scenario.dir / "ops-viewer.pem"),
                "keyPath": str(scenario.dir / "ops-viewer.key"),
            }],
        )
        fb_page = fb_ctx.new_page()
        attach_error_listeners(fb_page)

        # Simulate SSE stream unavailable (empty 200 text/event-stream closes immediately -> triggers fallback)
        sse_attempts = []
        fb_page.route(
            "**/map/api/events",
            lambda route: (
                sse_attempts.append(1),
                route.fulfill(
                    status=200,
                    headers={"Content-Type": "text/event-stream", "Cache-Control": "no-store"},
                    body="",
                ),
            ),
        )
        assert fb_page.goto(url).status == 200
        fb_status = fb_page.locator(".link-status")
        expect(fb_status).to_have_text("Live · Polling", timeout=6000)
        expect(fb_status).to_have_css("border-radius", "0px")
        check_no_overflow(fb_page, "desktop polling fallback")

        # Verify status remains stably "Live · Polling" across background SSE retry attempts (no flicker to Reconnecting)
        fb_page.evaluate("""() => {
            window.__statusHistory = [];
            const el = document.querySelector('.link-status');
            if (el) {
                window.__statusHistory.push(el.textContent?.trim() || '');
                const obs = new MutationObserver(() => {
                    window.__statusHistory.push(el.textContent?.trim() || '');
                });
                obs.observe(el, { childList: true, characterData: true, subtree: true });
            }
        }""")
        deadline = time.monotonic() + 5.0
        while len(sse_attempts) < 2 and time.monotonic() < deadline:
            fb_page.wait_for_timeout(100)
        assert len(sse_attempts) >= 2, f"expected background SSE retry, got {len(sse_attempts)}"
        fb_page.wait_for_timeout(200)
        history = fb_page.evaluate("window.__statusHistory")
        assert all(text == "Live · Polling" for text in history), (
            f"status flickered during healthy polling SSE retry: {history}"
        )

        publish_cot(scenario, "ops-sender", track_xml("SSE-POLL-1", "OPS-VIA-POLL", 35.025, -109.968))
        expect(fb_page.get_by_role("button", name="Select OPS-VIA-POLL on map")).to_be_visible(timeout=4000)

        fb_page.set_viewport_size({"width": 390, "height": 844})
        expect(fb_status).to_have_text("Live · Polling")
        check_no_overflow(fb_page, "handheld polling fallback")

        # Restore SSE route and verify bounded exponential backoff upgrades back to Live · SSE
        fb_page.unroute("**/map/api/events")
        expect(fb_status).to_have_text("Live · SSE", timeout=12000)
        publish_cot(scenario, "ops-sender", track_xml("SSE-RECOVER-1", "OPS-RECOVERED", 35.028, -109.965))
        expect(fb_page.get_by_role("button", name="Select OPS-RECOVERED on map")).to_be_visible(timeout=2000)

        fb_ctx.close()
        browser.close()

    # Ignore expected 403 console log from the revoked dual-viewer fallback check; assert zero other errors
    unexpected_console = [
        err for err in console_errors
        if "status of 403" not in err
    ]
    assert not unexpected_console, f"Unexpected console errors: {unexpected_console}"
    assert not page_errors, f"Page errors: {page_errors}"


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

    with TemporaryDirectory(prefix="rusty-tak-sse-") as path:
        directory = Path(path)
        scenario = LocalMap(directory, args.binary, args.openssl, assets)
        scenario.setup()
        for ch in ("ops", "secret"):
            scenario.operator("channel", "create", "--name", ch)
        for alias in ("ops-sender", "secret-sender", "ops-viewer", "dual-viewer"):
            scenario.device(alias)
        scenario.grant("ops-sender", "ops", "send")
        scenario.grant("secret-sender", "secret", "send")
        scenario.grant("ops-viewer", "ops", "both")
        scenario.grant("dual-viewer", "ops", "receive")
        scenario.grant("dual-viewer", "secret", "receive")

        scenario.start(
            points="points.sqlite",
            emergencies="emergencies.sqlite",
            history="history.sqlite",
            metrics_port=0,
        )
        try:
            run_checks(scenario, args.browser_channel)
        finally:
            scenario.stop()

    print("RT-41 real-time SSE push, polling fallback, and Prometheus metrics Playwright Chrome checks passed (desktop 1280x800 & handheld 390x844).")


if __name__ == "__main__":
    main()
