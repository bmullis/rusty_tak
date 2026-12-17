#!/usr/bin/env python3
"""End-to-end Playwright Chrome verification for the Operator Admin Console (Stage 1)."""

import argparse
from datetime import datetime, timedelta, timezone
import os
from pathlib import Path
import re
import socket
from tempfile import TemporaryDirectory

from demo import cot_timestamp
from local_map import LocalMap


def publish(scenario, alias, label, *, uid="admin-console-track"):
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=120)
    now_z = cot_timestamp(now)
    stale_z = cot_timestamp(stale)
    xml = (
        f'<event version="2.0" uid="{uid}" type="a-f-G" time="{now_z}" '
        f'start="{now_z}" stale="{stale_z}" how="m-g">'
        f'<point lat="35.002" lon="-109.994" hae="0" ce="0" le="0"/>'
        f'<detail><contact callsign="{label}"/></detail></event>'
    ).encode()
    ping = xml.replace(b'type="a-f-G"', b'type="t-x-c-t"')
    with socket.create_connection(("127.0.0.1", scenario.cot_port), timeout=5) as raw:
        with scenario.client(alias).wrap_socket(raw, server_hostname="localhost") as tls:
            tls.sendall(xml + ping)
            echo = bytearray()
            while len(echo) < len(ping):
                part = tls.recv(8192)
                assert part, "disconnected before heartbeat echo"
                echo.extend(part)
            assert echo == ping


def check_no_overflow(page, label):
    overflow = page.evaluate("document.documentElement.scrollWidth - window.innerWidth")
    assert overflow <= 1, f"Horizontal overflow on {label}: {overflow}px"


def run_browser_checks(scenario, channel):
    from playwright.sync_api import expect, sync_playwright

    os.environ["NODE_EXTRA_CA_CERTS"] = str(scenario.dir / "ca.pem")
    origin = f"https://localhost:{scenario.map_port}"
    url = origin + "/map/"

    # Prepare a fresh client certificate PEM to register via the Admin UI
    scenario.device("dispatch-01", registered=False)
    dispatch_pem = (scenario.dir / "dispatch-01.pem").read_text()

    console_errors = []
    page_errors = []

    def attach_error_listeners(page, tag):
        page.on("console", lambda msg: console_errors.append(f"[{tag}] {msg.text}") if msg.type == "error" else None)
        page.on("pageerror", lambda err: page_errors.append(f"[{tag}] {err}"))

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel=channel)

        # 1. Non-admin browser context: NO Admin tab and 403 on /map/api/admin/status
        viewer_ctx = browser.new_context(
            viewport={"width": 1280, "height": 800},
            client_certificates=[{
                "origin": origin,
                "certPath": str(scenario.dir / "viewer.pem"),
                "keyPath": str(scenario.dir / "viewer.key"),
            }],
        )
        viewer = viewer_ctx.new_page()
        attach_error_listeners(viewer, "viewer")
        assert viewer.goto(url).status == 200
        expect(viewer.get_by_role("heading", name="Live map")).to_be_visible()
        expect(viewer.get_by_role("button", name="Admin", exact=True)).to_have_count(0)
        expect(viewer.get_by_role("button", name="Select FIELD-ONE on map")).to_be_visible()
        admin_status_resp = viewer_ctx.request.get(origin + "/map/api/admin/status")
        assert admin_status_resp.status == 403, f"expected 403 for non-admin, got {admin_status_resp.status}"
        viewer_ctx.close()

        # 2. Admin browser context at desktop viewport (1280x800)
        admin_ctx = browser.new_context(
            viewport={"width": 1280, "height": 800},
            client_certificates=[{
                "origin": origin,
                "certPath": str(scenario.dir / "admin-op.pem"),
                "keyPath": str(scenario.dir / "admin-op.key"),
            }],
        )
        page = admin_ctx.new_page()
        attach_error_listeners(page, "admin")
        assert page.goto(url).status == 200

        # Sees Map | Admin tabs and live track on Map
        map_tab = page.get_by_role("button", name="Map", exact=True)
        admin_tab = page.get_by_role("button", name="Admin", exact=True)
        expect(map_tab).to_be_visible()
        expect(admin_tab).to_be_visible()
        expect(page.get_by_role("button", name="Select FIELD-ONE on map")).to_be_visible()

        # Switch to Admin -> Overview
        admin_tab.click()
        expect(page.get_by_role("heading", name="Overview", exact=True)).to_be_visible()
        expect(page.get_by_text("Ready", exact=True)).to_be_visible()
        expect(page.get_by_text("Traffic counters")).to_be_visible()
        expect(page.get_by_text("Policy inventory")).to_be_visible()
        check_no_overflow(page, "desktop overview")

        # Verify square corners & >= 44px controls
        expect(admin_tab).to_have_css("border-radius", "0px")
        admin_box = admin_tab.bounding_box()
        assert admin_box and admin_box["height"] >= 44, admin_box

        # Switch back to Map -> map canvas/track preserved, then return to Admin
        map_tab.click()
        expect(page.get_by_role("button", name="Select FIELD-ONE on map")).to_be_visible()
        admin_tab.click()
        expect(page.get_by_role("heading", name="Overview", exact=True)).to_be_visible()

        # Channels: create a new channel "recon"
        page.get_by_role("navigation", name="Admin sections").get_by_role("button", name="Channels").click()
        expect(page.get_by_role("heading", name="Channels", exact=True)).to_be_visible()
        page.get_by_role("button", name="Create channel").click()
        page.get_by_label("Channel name").fill("recon")
        page.get_by_role("region", name="Create channel").get_by_role("button", name="Create channel").click()
        expect(page.locator(".toast")).to_contain_text("Created channel recon.")
        expect(page.get_by_role("region", name="Channel recon")).to_be_visible()

        # Devices: register local user "dispatch-01"
        page.get_by_role("navigation", name="Admin sections").get_by_role("button", name="Devices").click()
        expect(page.get_by_role("heading", name="Devices", exact=True)).to_be_visible()
        page.get_by_role("button", name="Register local user").click()
        page.get_by_label("User name").fill("dispatch-01")
        page.get_by_label("Client certificate (PEM)").fill(dispatch_pem)
        page.get_by_role("button", name="Register user").click()
        expect(page.locator(".toast")).to_contain_text("Registered local user dispatch-01.")
        expect(page.get_by_role("region", name="Device dispatch-01")).to_be_visible()

        # Edit channel grant on dispatch-01 -> set recon to both, then test remove confirmation
        recon_select = page.get_by_label("recon grant for dispatch-01")
        recon_select.select_option("both")
        expect(page.locator(".toast")).to_contain_text("Updated dispatch-01 on recon (both).")
        expect(recon_select).to_have_value("both")

        # Removing channel access requires explicit confirmation
        recon_select.select_option("none")
        expect(page.get_by_text("Remove dispatch-01 from recon?")).to_be_visible()
        page.get_by_role("region", name="Device dispatch-01").get_by_role("button", name="Cancel").click()
        expect(page.get_by_text("Remove dispatch-01 from recon?")).to_have_count(0)
        expect(recon_select).to_have_value("both")

        recon_select.select_option("none")
        page.get_by_role("button", name="Remove access").click()
        expect(page.locator(".toast")).to_contain_text("Removed dispatch-01 from recon.")
        expect(recon_select).to_have_value("none")

        # Disable & re-enable dispatch-01 with explicit confirmation
        page.get_by_role("button", name="Disable dispatch-01").click()
        expect(page.get_by_text("Disable dispatch-01?")).to_be_visible()
        page.get_by_role("button", name="Confirm disable dispatch-01").click()
        expect(page.locator(".toast")).to_contain_text("Disabled dispatch-01.")
        expect(page.get_by_role("region", name="Device dispatch-01")).to_contain_text("Disabled")

        page.get_by_role("button", name="Enable dispatch-01").click()
        expect(page.locator(".toast")).to_contain_text("Enabled dispatch-01.")
        expect(page.get_by_role("region", name="Device dispatch-01")).to_contain_text("Enabled")

        # Check self-disable protection on current admin row
        page.locator(".admin-row", has_text="You").click()
        expect(page.get_by_text("Your current admin certificate cannot be disabled from this session.")).to_be_visible()
        check_no_overflow(page, "desktop devices")

        # Add dispatch-01 to recon from Channels Inspector
        page.get_by_role("navigation", name="Admin sections").get_by_role("button", name="Channels").click()
        page.locator(".admin-row", has_text="recon").click()
        channel_inspector = page.get_by_role("region", name="Channel recon")
        dispatch_option_val = channel_inspector.locator("option", has_text="dispatch-01").get_attribute("value")
        assert dispatch_option_val
        channel_inspector.get_by_label("Device").select_option(value=dispatch_option_val)
        channel_inspector.get_by_role("button", name="Grant access").click()
        expect(page.locator(".toast")).to_contain_text("Updated dispatch-01 on recon (both).")
        expect(channel_inspector).to_contain_text("dispatch-01")
        check_no_overflow(page, "desktop channels")

        # Enrollment: create grant -> verify one-time secret reveal -> dismiss -> disable with confirmation
        page.get_by_role("navigation", name="Admin sections").get_by_role("button", name="Enrollment").click()
        expect(page.get_by_role("heading", name="Enrollment", exact=True)).to_be_visible()
        page.get_by_role("button", name="Create enrollment grant").click()
        page.get_by_label("Grant name").fill("kit-alpha")
        page.get_by_label("Client UID (optional)").fill("ATAK-KIT-ALPHA")
        page.get_by_role("button", name="Create grant").click()
        expect(page.locator(".toast")).to_contain_text("Created enrollment grant kit-alpha.")
        secret_region = page.get_by_role("region", name="One-time enrollment secret")
        expect(secret_region).to_be_visible()
        secret_text = secret_region.locator(".secret-value").inner_text().strip()
        assert re.fullmatch(r"[0-9a-f]{64}", secret_text), secret_text
        secret_region.get_by_role("button", name="Done").first.click()
        expect(page.locator(".secret-value")).to_have_count(0)

        # Select kit-alpha and disable with confirmation
        page.locator(".admin-row", has_text="kit-alpha").click()
        grant_inspector = page.get_by_role("region", name="Enrollment grant kit-alpha")
        expect(grant_inspector).to_be_visible()
        page.get_by_role("button", name="Disable enrollment grant kit-alpha").click()
        expect(page.get_by_text("Disable enrollment grant kit-alpha?")).to_be_visible()
        page.get_by_role("button", name="Confirm disable kit-alpha").click()
        expect(page.locator(".toast")).to_contain_text("Disabled enrollment grant kit-alpha.")
        expect(grant_inspector).to_contain_text("Disabled")
        check_no_overflow(page, "desktop enrollments")

        # 3. Handheld viewport (390x844): verify clean responsive stacking & 0 horizontal overflow
        page.set_viewport_size({"width": 390, "height": 844})
        for section in ("Overview", "Devices", "Channels", "Enrollment"):
            nav_btn = page.get_by_role("navigation", name="Admin sections").get_by_role("button", name=section)
            nav_btn.click()
            box = nav_btn.bounding_box()
            assert box and box["height"] >= 44, (section, box)
            check_no_overflow(page, f"handheld {section}")

        # Open a device inspector at handheld size and confirm 0 horizontal overflow
        page.get_by_role("navigation", name="Admin sections").get_by_role("button", name="Devices").click()
        page.locator(".admin-row", has_text="dispatch-01").click()
        expect(page.get_by_role("region", name="Device dispatch-01")).to_be_visible()
        check_no_overflow(page, "handheld device inspector")

        # Return to Map at handheld size
        map_tab.click()
        expect(page.get_by_role("button", name="Select FIELD-ONE on map")).to_be_visible()
        check_no_overflow(page, "handheld map")

        admin_ctx.close()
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

    with TemporaryDirectory(prefix="rusty-tak-admin-e2e-") as path:
        scenario = LocalMap(Path(path), args.binary, args.openssl, assets)
        scenario.setup()
        scenario.operator("channel", "create", "--name", "ops")
        for alias, mode in (("admin-op", "receive"), ("viewer", "receive"), ("field-unit", "send")):
            scenario.device(alias)
            scenario.grant(alias, "ops", mode)
        scenario.operator("device", "set-admin", "--id", scenario.identities["admin-op"], "--enabled", "true")
        scenario.start()
        try:
            publish(scenario, "field-unit", "FIELD-ONE")
            run_browser_checks(scenario, args.browser_channel)
            print("Admin Console E2E: non-admin isolation, Map|Admin switching, Overview, Devices, Channels, Enrollment, and desktop+handheld responsive checks passed (0 console errors).")
        finally:
            scenario.stop()


if __name__ == "__main__":
    main()
