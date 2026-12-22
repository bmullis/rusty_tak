#!/usr/bin/env python3
"""End-to-end Playwright verification for RT-41 real-time SSE push, polling fallback, and Prometheus metrics."""

from __future__ import annotations

from http.client import HTTPConnection
import time

from local_map import (
    HANDHELD_VIEWPORT,
    MapHarness,
    assert_no_overflow,
    parse_scenario_args,
)


def scrape_metrics(port: int) -> tuple[int, dict[str, str], str]:
    conn = HTTPConnection("127.0.0.1", port, timeout=5)
    try:
        conn.request("GET", "/metrics")
        resp = conn.getresponse()
        body = resp.read().decode("utf-8")
        headers = {k.lower(): v for k, v in resp.getheaders()}
        return resp.status, headers, body
    finally:
        conn.close()


def parse_metric(body: str, prefix: str) -> int | None:
    for line in body.splitlines():
        if line.startswith(prefix + " "):
            return int(line.split()[-1])
    return None


def run_checks(harness: MapHarness, channel: str | None) -> None:
    from playwright.sync_api import expect

    # Ignore expected 403 console log from the revoked dual-viewer fallback check
    with harness.browser_session(channel=channel, ignore_console_errors=("status of 403",)) as browser:
        # --- Pass 1: Live SSE Push, Channel Isolation, Playback Preservation & Revocation ---
        ops_page = browser.open_page("ops-viewer", goto=False)
        dual_page = browser.open_page("dual-viewer", goto=False)

        tracks_polls_while_sse: list[str] = []
        ops_page.on(
            "request",
            lambda req: tracks_polls_while_sse.append(req.url) if req.url.endswith("/map/api/tracks") else None,
        )

        assert ops_page.goto(browser.url).status == 200
        assert dual_page.goto(browser.url).status == 200

        ops_status = ops_page.locator(".link-status")
        dual_status = dual_page.locator(".link-status")
        expect(ops_status).to_have_text("Live · SSE", timeout=6000)
        expect(dual_status).to_have_text("Live · SSE", timeout=6000)
        expect(ops_status).to_have_css("border-radius", "0px")
        assert_no_overflow(ops_page, "desktop SSE live")

        # Verify loopback Prometheus metrics reflect both active SSE clients
        m_status, m_headers, m_body = scrape_metrics(harness.metrics_port)
        assert m_status == 200, m_status
        assert m_headers.get("content-type") == "text/plain; version=0.0.4; charset=utf-8", m_headers
        assert m_headers.get("cache-control") == "no-store", m_headers
        assert parse_metric(m_body, "rusty_tak_ready") == 1, m_body
        assert parse_metric(m_body, "rusty_tak_sse_clients_active") == 2, m_body

        # Publish tracks on ops and secret; verify sub-second SSE push + strict channel isolation
        tracks_polls_while_sse.clear()
        harness.publish_track("ops-sender", "OPS-SSE-1", uid="SSE-OPS-1", cot_type="a-f-G-U-C", lat=35.01, lon=-109.98, stale_seconds=300)
        harness.publish_track("secret-sender", "SEC-SSE-1", uid="SSE-SEC-1", cot_type="a-h-G", lat=35.02, lon=-109.95, stale_seconds=300)

        expect(ops_page.get_by_role("button", name="Select OPS-SSE-1 on map")).to_be_visible(timeout=2000)
        expect(ops_page.get_by_role("button", name="Select SEC-SSE-1 on map")).to_have_count(0)
        expect(dual_page.get_by_role("button", name="Select OPS-SSE-1 on map")).to_be_visible(timeout=2000)
        expect(dual_page.get_by_role("button", name="Select SEC-SSE-1 on map")).to_be_visible(timeout=2000)
        assert not tracks_polls_while_sse, f"Unexpected /map/api/tracks polling while SSE is active: {tracks_polls_while_sse}"

        # Push active emergency activation and cancellation over SSE
        harness.publish_emergency("ops-sender", "SSE-EM-1", callsign="OPS-SSE-1", stale_seconds=300, cancel=False)
        expect(ops_page.locator(".emergency-banner")).to_be_visible(timeout=2000)
        expect(ops_page.locator(".emergency-banner")).to_contain_text("911 Alert")
        harness.publish_emergency("ops-sender", "SSE-EM-1", callsign="OPS-SSE-1", stale_seconds=300, cancel=True)
        expect(ops_page.locator(".emergency-banner")).to_have_count(0, timeout=2000)

        # Push shared point over SSE
        pt_resp = harness.post("ops-viewer", "/map/api/points", {
            "name": "SSE-LZ-ALPHA",
            "channel": "ops",
            "latitude": 35.015,
            "longitude": -109.975,
            "color": -65536,
            "expiresAt": int(time.time()) + 3600,
        })
        assert pt_resp.status == 201, pt_resp.status
        ops_page.get_by_role("button", name="Shared points").click()
        expect(ops_page.get_by_role("button", name="Shared point SSE-LZ-ALPHA on ops")).to_be_visible(timeout=2000)
        expect(ops_page.locator(".point-row").filter(has_text="SSE-LZ-ALPHA")).to_be_visible(timeout=2000)

        # Push channel GeoChat over SSE
        chat_resp = harness.post("ops-viewer", "/map/api/chat", {
            "channel": "ops",
            "callsign": "TOC-SSE",
            "message": "SSE live push check",
        })
        assert chat_resp.status == 201, chat_resp.status
        ops_page.get_by_role("button", name="Chat").click()
        expect(ops_page.get_by_text("SSE live push check")).to_be_visible(timeout=2000)

        # Return to Tracks tab and test AAR Playback protection against live SSE updates
        ops_page.get_by_role("button", name="Tracks").click()
        with ops_page.expect_response(
            lambda resp: "/map/api/history" in resp.url and resp.status == 200,
            timeout=5000,
        ):
            ops_page.get_by_role("button", name="Playback", exact=True).click()
        expect(ops_page.get_by_role("region", name="AAR timeline playback")).to_be_visible(timeout=4000)
        expect(ops_page.locator(".playback-meta")).not_to_contain_text("Loading history", timeout=4000)
        expect(ops_page.get_by_role("button", name="Return to Live")).to_be_visible()

        harness.publish_track("ops-sender", "OPS-DURING-PB", uid="SSE-OPS-2", cot_type="a-f-G-U-C", lat=35.018, lon=-109.972, stale_seconds=300)
        ops_page.wait_for_timeout(400)
        expect(ops_page.get_by_role("region", name="AAR timeline playback")).to_be_visible()
        expect(ops_page.get_by_role("button", name="Select OPS-DURING-PB on map")).to_have_count(0)

        ops_page.get_by_role("button", name="Return to Live").click()
        expect(ops_page.get_by_role("region", name="AAR timeline playback")).to_have_count(0)
        expect(ops_page.get_by_role("button", name="Select OPS-DURING-PB on map")).to_be_visible(timeout=2000)

        # Handheld viewport check (390x844) in Live · SSE mode
        ops_page.set_viewport_size(HANDHELD_VIEWPORT)
        expect(ops_status).to_have_text("Live · SSE")
        assert_no_overflow(ops_page, "handheld SSE live")

        # Channel shrinkage immediately removes revoked channel items on dual_page
        harness.grant("dual-viewer", "secret", "none")
        expect(dual_page.get_by_role("button", name="Select SEC-SSE-1 on map")).to_have_count(0, timeout=3000)
        expect(dual_page.get_by_role("button", name="Select OPS-SSE-1 on map")).to_be_visible()

        # Immediate revocation closes dual_page SSE stream; fallback detects 403 -> Access denied
        harness.disable_device("dual-viewer")
        expect(dual_status).to_have_text("Access denied", timeout=4000)
        expect(dual_page.locator(".track-marker")).to_have_count(0)

        browser.close_page(ops_page)
        browser.close_page(dual_page)

        # --- Pass 2: Graceful Polling Fallback & Automatic SSE Recovery ---
        fb_page = browser.open_page("ops-viewer", goto=False, tag="ops-fallback")

        sse_attempts: list[int] = []

        def close_sse(route: object) -> None:
            sse_attempts.append(1)
            getattr(route, "fulfill")(
                status=200,
                headers={"Content-Type": "text/event-stream", "Cache-Control": "no-store"},
                body="",
            )

        fb_page.route("**/map/api/events", close_sse)
        assert fb_page.goto(browser.url).status == 200
        fb_status = fb_page.locator(".link-status")
        expect(fb_status).to_have_text("Live · Polling", timeout=6000)
        expect(fb_status).to_have_css("border-radius", "0px")
        assert_no_overflow(fb_page, "desktop polling fallback")

        # Verify status remains stably "Live · Polling" across background SSE retry attempts (no flicker)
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

        harness.publish_track("ops-sender", "OPS-VIA-POLL", uid="SSE-POLL-1", cot_type="a-f-G-U-C", lat=35.025, lon=-109.968, stale_seconds=300)
        expect(fb_page.get_by_role("button", name="Select OPS-VIA-POLL on map")).to_be_visible(timeout=4000)

        fb_page.set_viewport_size(HANDHELD_VIEWPORT)
        expect(fb_status).to_have_text("Live · Polling")
        assert_no_overflow(fb_page, "handheld polling fallback")

        # Restore SSE route and verify bounded exponential backoff upgrades back to Live · SSE
        fb_page.unroute("**/map/api/events")
        expect(fb_status).to_have_text("Live · SSE", timeout=12000)
        harness.publish_track("ops-sender", "OPS-RECOVERED", uid="SSE-RECOVER-1", cot_type="a-f-G-U-C", lat=35.028, lon=-109.965, stale_seconds=300)
        expect(fb_page.get_by_role("button", name="Select OPS-RECOVERED on map")).to_be_visible(timeout=2000)


def main() -> None:
    args, assets = parse_scenario_args(__doc__)
    with MapHarness.workspace(args.binary, openssl=args.openssl, assets=assets, prefix="rusty-tak-sse-") as harness:
        harness.setup()
        harness.create_channels("ops", "secret")
        for alias in ("ops-sender", "secret-sender", "ops-viewer", "dual-viewer"):
            harness.device(alias)
        harness.grant("ops-sender", "ops", "send")
        harness.grant("secret-sender", "secret", "send")
        harness.grant("ops-viewer", "ops", "both")
        harness.grant("dual-viewer", "ops", "receive")
        harness.grant("dual-viewer", "secret", "receive")

        with harness.running(
            points="points.sqlite",
            emergencies="emergencies.sqlite",
            history="history.sqlite",
            metrics_port=0,
        ):
            run_checks(harness, args.browser_channel)

    print("RT-41 real-time SSE push, polling fallback, and Prometheus metrics Playwright checks passed (desktop 1280x800 & handheld 390x844).")


if __name__ == "__main__":
    main()
