#!/usr/bin/env python3
"""End-to-end Playwright Chrome verification for the Operator Admin Console (Stages 1 & 2)."""

import argparse
from datetime import datetime, timedelta, timezone
import hashlib
import http.client
import io
import json
import os
from pathlib import Path
import re
import socket
from tempfile import TemporaryDirectory
import zipfile

from demo import cot_timestamp
from local_map import LocalMap


def build_zip_bytes(entries):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_STORED) as zf:
        for name, data in entries:
            zf.writestr(name, data)
    return buf.getvalue()


def https_call(scenario, alias, method, target, headers=None, body=b""):
    conn = http.client.HTTPSConnection(
        "localhost",
        scenario.https_port,
        context=scenario.client(alias),
        timeout=5,
    )
    try:
        conn.request(method, target, body=body, headers={"Host": "localhost", **(headers or {})})
        resp = conn.getresponse()
        return resp.status, resp.read()
    finally:
        conn.close()


def publish(scenario, alias, label, *, uid="admin-console-track", cot_type="a-f-G"):
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=120)
    now_z = cot_timestamp(now)
    stale_z = cot_timestamp(stale)
    xml = (
        f'<event version="2.0" uid="{uid}" type="{cot_type}" time="{now_z}" '
        f'start="{now_z}" stale="{stale_z}" how="m-g">'
        f'<point lat="35.002" lon="-109.994" hae="0" ce="0" le="0"/>'
        f'<detail><contact callsign="{label}"/></detail></event>'
    ).encode()
    ping = xml.replace(f'type="{cot_type}"'.encode(), b'type="t-x-c-t"')
    with socket.create_connection(("127.0.0.1", scenario.cot_port), timeout=5) as raw:
        with scenario.client(alias).wrap_socket(raw, server_hostname="localhost") as tls:
            tls.sendall(xml + ping)
            echo = bytearray()
            while ping not in echo:
                part = tls.recv(8192)
                assert part, "disconnected before heartbeat echo"
                echo.extend(part)


def publish_emergency(scenario, alias, uid, *, callsign="ALPHA &lt;911&gt;", emergency_type="911 Alert", cancel=False):
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=600)
    now_z = cot_timestamp(now)
    stale_z = cot_timestamp(stale)
    detail = (
        '<emergency cancel="true"/>'
        if cancel
        else f'<contact callsign="{callsign}"/><emergency type="{emergency_type}">{callsign}</emergency>'
    )
    xml = (
        f'<event version="2.0" uid="{uid}" type="b-a-o-tbl" time="{now_z}" '
        f'start="{now_z}" stale="{stale_z}" how="m-g">'
        f'<point lat="35.015" lon="-109.985" hae="0" ce="10" le="10"/>'
        f'<detail>{detail}</detail></event>'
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


def open_live_session(scenario, alias, callsign):
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=120)
    now_z = cot_timestamp(now)
    stale_z = cot_timestamp(stale)
    xml = (
        f'<event version="2.0" uid="live-sess-{callsign}" type="a-f-G" time="{now_z}" '
        f'start="{now_z}" stale="{stale_z}" how="m-g">'
        f'<point lat="35.004" lon="-109.991" hae="0" ce="0" le="0"/>'
        f'<detail><contact callsign="{callsign}"/></detail></event>'
    ).encode()
    ping = xml.replace(b'type="a-f-G"', b'type="t-x-c-t"')
    raw = socket.create_connection(("127.0.0.1", scenario.cot_port), timeout=5)
    tls = scenario.client(alias).wrap_socket(raw, server_hostname="localhost")
    tls.settimeout(3.0)
    tls.sendall(xml + ping)
    echo = bytearray()
    while ping not in echo:
        part = tls.recv(8192)
        assert part, "disconnected before heartbeat echo"
        echo.extend(part)
    return tls


def check_no_overflow(page, label):
    overflow = page.evaluate("document.documentElement.scrollWidth - window.innerWidth")
    assert overflow <= 1, f"Horizontal overflow on {label}: {overflow}px"


def run_stage1_and_unconfigured_checks(scenario, channel):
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

        # 1. Non-admin browser context: NO Admin tab and 403 on every admin route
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
        for endpoint in (
            "status", "sessions", "enrollment-templates",
            "missions", "packages", "profiles", "plugins", "videos", "history", "audit",
            "audit/export?format=jsonl",
        ):
            resp = viewer_ctx.request.get(
                origin + f"/map/api/admin/{endpoint}",
                headers={"Connection": "close"},
            )
            assert resp.status == 403, f"expected 403 for non-admin on {endpoint}, got {resp.status}"
        # When history is unconfigured, /map/api/history returns 404 with configured:false and no Export button
        expect(viewer.get_by_role("button", name="Export")).to_have_count(0)
        unconfigured_history = viewer_ctx.request.get(
            origin + "/map/api/history",
            headers={"Connection": "close"},
        )
        assert unconfigured_history.status == 404, unconfigured_history.status
        assert unconfigured_history.json()["configured"] is False
        expect(viewer.locator(".emergency-banner")).to_have_count(0)
        unconfigured_emergencies = viewer_ctx.request.get(
            origin + "/map/api/emergencies",
            headers={"Connection": "close"},
        )
        assert unconfigured_emergencies.status == 404, unconfigured_emergencies.status
        assert unconfigured_emergencies.json() == {"configured": False, "emergencies": []}
        viewer_ctx.close()

        # 2. Admin browser context at desktop viewport (1280x800)
        admin_ctx = browser.new_context(
            viewport={"width": 1280, "height": 800},
            accept_downloads=True,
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
        expect(page.get_by_role("heading", name="Expiry radar")).to_be_visible()
        expect(page.get_by_text("Device certificates")).to_be_visible()
        expect(page.get_by_text("Enrollment scopes")).to_be_visible()
        expect(page.get_by_text("Policy inventory")).to_be_visible()
        expect(page.get_by_role("heading", name="Content & audit")).to_be_visible()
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

        nav = page.get_by_role("navigation", name="Admin sections")

        # Verify clean "Not configured on this server" UI states when optional stores are omitted
        for section, expected_text in (
            ("Missions", "Missions are not configured on this server."),
            ("Packages", "Data packages are not configured on this server."),
            ("Profiles", "Device profiles are not configured on this server."),
            ("Plugins", "ATAK plugins are not configured on this server."),
            ("Video Feeds", "Video feed catalog is not configured on this server."),
            ("History", "Track history is not configured on this server."),
        ):
            nav.get_by_role("button", name=section).click()
            expect(page.locator(".admin-unconfigured")).to_contain_text(expected_text)
            check_no_overflow(page, f"desktop unconfigured {section}")

        # Audit Log works even with unconfigured optional stores and captures the viewer 403
        nav.get_by_role("button", name="Audit Log").click()
        expect(page.get_by_role("heading", name="Audit Log", exact=True)).to_be_visible()
        page.get_by_label("Filter by outcome").select_option("forbidden")
        expect(page.locator(".audit-row").first).to_be_visible()
        page.locator(".audit-row").first.click()
        expect(page.get_by_text("Sanitized audit_v1 record.")).to_be_visible()
        with page.expect_download() as dl_jsonl:
            page.get_by_role("button", name="Export JSONL").click()
        jsonl_text = Path(dl_jsonl.value.path()).read_text()
        assert jsonl_text.strip(), "expected non-empty JSONL audit export"
        for line in jsonl_text.strip().splitlines():
            rec = json.loads(line)
            assert rec["outcome"] == "forbidden", rec
        with page.expect_download() as dl_csv:
            page.get_by_role("button", name="Export CSV").click()
        csv_text = Path(dl_csv.value.path()).read_text()
        assert csv_text.startswith("seq,timestamp_ms,timestamp,event,outcome,actor,identity,session")
        assert "forbidden" in csv_text
        check_no_overflow(page, "desktop unconfigured audit")

        # Live Sessions: connect field-unit, verify listed with callsign/encoding, force-disconnect cleanly without disabling cert
        live_tls = open_live_session(scenario, "field-unit", "SESSION-LIVE-1")
        try:
            nav.get_by_role("button", name="Sessions").click()
            expect(page.get_by_role("heading", name="Sessions", exact=True)).to_be_visible()
            session_row = page.locator(".session-row", has_text="SESSION-LIVE-1")
            expect(session_row).to_be_visible(timeout=5000)
            expect(session_row).to_contain_text("XML")
            expect(session_row).to_contain_text("ops")
            session_row.click()
            session_inspector = page.get_by_role("region", name="Session SESSION-LIVE-1")
            expect(session_inspector).to_be_visible()
            session_inspector.get_by_role("button", name="Disconnect SESSION-LIVE-1").click()
            expect(page.get_by_text("Force-disconnect live session for SESSION-LIVE-1?")).to_be_visible()
            session_inspector.get_by_role("button", name="Confirm disconnect SESSION-LIVE-1").click()
            expect(page.locator(".toast")).to_contain_text("Disconnected live session for SESSION-LIVE-1.")
            expect(page.locator(".session-row", has_text="SESSION-LIVE-1")).to_have_count(0, timeout=5000)
            check_no_overflow(page, "desktop sessions")
        finally:
            try:
                live_tls.close()
            except OSError:
                pass
        # Re-publishing proves field-unit certificate was NOT disabled by force-disconnect
        publish(scenario, "field-unit", "FIELD-AFTER-KICK", uid="after-kick-track")

        # Channels: create a new channel "recon"
        nav.get_by_role("button", name="Channels").click()
        expect(page.get_by_role("heading", name="Channels", exact=True)).to_be_visible()
        page.get_by_role("button", name="Create channel").click()
        page.get_by_label("Channel name").fill("recon")
        page.get_by_role("region", name="Create channel").get_by_role("button", name="Create channel").click()
        expect(page.locator(".toast")).to_contain_text("Created channel recon.")
        expect(page.get_by_role("region", name="Channel recon")).to_be_visible()

        # Devices: register local user "dispatch-01"
        nav.get_by_role("button", name="Devices").click()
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

        # Bulk device operations: multi-select dispatch-01 + admin-op -> UI self-disable guard + API 409 rollback, then bulk grant on dispatch-01
        page.get_by_label("Select dispatch-01 for bulk action").check()
        admin_check = page.locator(".device-select-row", has_text="You").locator('input[type="checkbox"]')
        admin_check.check()
        bulk_bar = page.get_by_role("region", name="Bulk device actions")
        expect(bulk_bar).to_be_visible()
        expect(bulk_bar).to_contain_text("2 devices selected")
        expect(bulk_bar).to_contain_text("Deselect your current admin certificate to bulk disable.")
        # Also verify backend API refuses 409 on self-disable bulk-status without affecting browser console
        self_bulk_resp = admin_ctx.request.post(
            origin + "/map/api/admin/devices/bulk-status",
            headers={
                "Origin": origin,
                "Content-Type": "application/json",
                "Connection": "close",
            },
            data=json.dumps({
                "deviceIds": [scenario.identities["admin-op"]],
                "enabled": False,
            }),
        )
        assert self_bulk_resp.status == 409, self_bulk_resp.status
        admin_check.uncheck()
        bulk_bar.get_by_label("Bulk channel").select_option("recon")
        bulk_bar.get_by_label("Bulk access mode").select_option("receive")
        bulk_bar.get_by_role("button", name="Apply grant").click()
        expect(page.locator(".toast")).to_contain_text("Granted recon (receive) to 1 device.")
        check_no_overflow(page, "desktop devices")

        # Add dispatch-01 to recon from Channels Inspector (after removing bulk grant on recon first via Channels)
        nav.get_by_role("button", name="Channels").click()
        page.locator(".admin-row", has_text="recon").click()
        channel_inspector = page.get_by_role("region", name="Channel recon")
        expect(channel_inspector).to_contain_text("dispatch-01")
        channel_inspector.get_by_label("Mode for dispatch-01 on recon").select_option("both")
        expect(page.locator(".toast")).to_contain_text("Updated dispatch-01 on recon (both).")
        check_no_overflow(page, "desktop channels")

        # Enrollment: create grant -> verify one-time secret reveal -> dismiss -> disable with confirmation
        nav.get_by_role("button", name="Enrollment").click()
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

        # Channel templates + batch enrollment + one-time manifest download + ATAK onboarding ZIP
        page.get_by_role("button", name="New template").click()
        tpl_region = page.get_by_role("region", name="Create channel template")
        expect(tpl_region).to_be_visible()
        tpl_region.get_by_label("Template name").fill("platoon-e2e")
        tpl_region.get_by_label("Template access for ops").select_option("both")
        tpl_region.get_by_label("Template access for recon").select_option("receive")
        tpl_region.get_by_role("button", name="Save template").click()
        expect(page.locator(".toast")).to_contain_text("Saved channel template platoon-e2e.")
        expect(page.locator(".template-row", has_text="platoon-e2e")).to_be_visible()

        page.get_by_role("button", name="Batch enroll").click()
        batch_region = page.get_by_role("region", name="Batch enrollment")
        expect(batch_region).to_be_visible()
        batch_region.get_by_label("Grants (one per line: name or name,uid)").fill("batch-01\nbatch-02,UID-BATCH-02")
        batch_region.get_by_label("Channel template (optional)").select_option("platoon-e2e")
        batch_region.get_by_role("button", name="Create batch").click()
        expect(page.locator(".toast")).to_contain_text("Created 2 enrollment grants.")
        batch_secrets = page.get_by_role("region", name="Batch enrollment secrets")
        expect(batch_secrets).to_be_visible()
        expect(batch_secrets.locator(".secret-value")).to_have_count(2)
        with page.expect_download() as dl_manifest_json:
            batch_secrets.get_by_role("button", name="Download JSON").click()
        manifest_data = json.loads(Path(dl_manifest_json.value.path()).read_text())
        assert len(manifest_data["grants"]) == 2
        assert all(re.fullmatch(r"[0-9a-f]{64}", g["secret"]) for g in manifest_data["grants"])
        with page.expect_download() as dl_manifest_csv:
            batch_secrets.get_by_role("button", name="Download CSV").click()
        manifest_csv = Path(dl_manifest_csv.value.path()).read_text()
        assert "batch-01" in manifest_csv and "UID-BATCH-02" in manifest_csv
        batch_secrets.get_by_role("button", name="Done").first.click()
        expect(page.locator(".batch-secret-list")).to_have_count(0)

        # Onboarding ZIP download
        page.get_by_role("button", name="Onboarding ZIP").click()
        pkg_region = page.get_by_role("region", name="ATAK onboarding package")
        expect(pkg_region).to_be_visible()
        pkg_region.get_by_label("Package name").fill("exercise-e2e")
        pkg_region.get_by_label("Server host / IP").fill("tak.exercise.test")
        with page.expect_download() as dl_zip:
            pkg_region.get_by_role("button", name="Download ZIP").click()
        with zipfile.ZipFile(dl_zip.value.path(), "r") as zf:
            names = zf.namelist()
            assert names == [
                "MANIFEST/manifest.xml",
                "rusty-tak-exercise-e2e/truststore-exercise-e2e.p12",
                "rusty-tak-exercise-e2e/preference.pref",
            ], names
            pref_bytes = zf.read("rusty-tak-exercise-e2e/preference.pref")
            assert b"tak.exercise.test:8089:ssl" in pref_bytes
            assert b"8446" in pref_bytes

        # Delete template with inline confirmation
        page.get_by_role("button", name="Delete template platoon-e2e").click()
        page.get_by_role("button", name="Confirm delete template platoon-e2e").click()
        expect(page.locator(".toast")).to_contain_text("Deleted channel template platoon-e2e.")
        check_no_overflow(page, "desktop enrollments")

        # 3. Handheld viewport (390x844): verify clean responsive stacking & 0 horizontal overflow
        page.set_viewport_size({"width": 390, "height": 844})
        for section in ("Overview", "Sessions", "Devices", "Channels", "Enrollment", "Missions", "Packages", "Profiles", "Plugins", "Video Feeds", "History", "Audit Log"):
            nav_btn = nav.get_by_role("button", name=section)
            nav_btn.click()
            box = nav_btn.bounding_box()
            assert box and box["height"] >= 44, (section, box)
            check_no_overflow(page, f"handheld unconfigured {section}")

        # Open a device inspector at handheld size and confirm 0 horizontal overflow
        nav.get_by_role("button", name="Devices").click()
        page.locator(".admin-row", has_text="dispatch-01").click()
        expect(page.get_by_role("region", name="Device dispatch-01")).to_be_visible()
        check_no_overflow(page, "handheld device inspector")

        # Return to Map at handheld size
        map_tab.click()
        expect(page.get_by_role("button", name="Select FIELD-ONE on map")).to_be_visible()
        check_no_overflow(page, "handheld map")

        admin_ctx.close()
        browser.close()

    assert not console_errors, f"Browser console errors (stage 1 / unconfigured): {console_errors}"
    assert not page_errors, f"Browser page errors (stage 1 / unconfigured): {page_errors}"


def seed_stage2_stores(scenario):
    # Initialize optional stores before starting with --https-bind + all 4 stores
    scenario.operator("mission", "init")
    scenario.operator("mission", "bind", "--id", scenario.identities["field-unit"], "--uid", "UID-FIELD-01", "--username", "field-unit")
    scenario.command(scenario.binary, "package", "init", "--store", "packages.sqlite")
    scenario.command(scenario.binary, "profile", "init", "--store", "profiles.sqlite")
    scenario.command(scenario.binary, "plugin", "init", "--store", "plugins.sqlite")

    # Seed profile archive (valid ZIP with manifest + prefs)
    prof_zip = build_zip_bytes([
        ("manifest/manifest.xml", b"<MissionPackageManifest/>"),
        ("prefs/field.pref", b"<preferences/>"),
    ])
    prof_file = scenario.dir / "north-kit.zip"
    prof_file.write_bytes(prof_zip)
    scenario.command(
        scenario.binary, "profile", "assign",
        "--store", "profiles.sqlite",
        "--devices", "devices.sqlite",
        "--id", scenario.identities["field-unit"],
        "--name", "north-field-kit",
        "--file", str(prof_file),
    )

    # Seed plugin catalog entry (valid minimal APK ZIP + PNG icon)
    apk_bytes = build_zip_bytes([
        ("AndroidManifest.xml", b"manifest"),
        ("classes.dex", b"dex"),
    ])
    apk_hash = hashlib.sha256(apk_bytes).hexdigest()
    apk_file = scenario.dir / "mesh-plugin.apk"
    apk_file.write_bytes(apk_bytes)
    icon_file = scenario.dir / "mesh-icon.png"
    icon_file.write_bytes(b"\x89PNG\r\n\x1a\nfake-icon")
    meta_file = scenario.dir / "mesh-meta.json"
    meta_file.write_text(json.dumps({
        "repository": "5.5.1",
        "channel": "ops",
        "package": "com.atakmap.android.mesh.plugin",
        "filename": "mesh-plugin.apk",
        "name": "Mesh Relay Plugin",
        "version": "2.4.0",
        "revision": 24,
        "min_sdk": 26,
        "description": "Local mesh telemetry bridge",
        "tak_prerequisite": "com.atakmap.app@5.5.1.CIV",
        "sha256": apk_hash,
    }))
    scenario.command(
        scenario.binary, "plugin", "publish",
        "--store", "plugins.sqlite",
        "--metadata", str(meta_file),
        "--file", str(apk_file),
        "--icon", str(icon_file),
    )
    return {"apk_hash": apk_hash}


def seed_live_mission_and_package(scenario):
    # Upload a data package via the live HTTPS Marti sync endpoint
    pkg_zip = build_zip_bytes([("MANIFEST/manifest.xml", b"<MissionPackageManifest/>")])
    pkg_hash = hashlib.sha256(pkg_zip).hexdigest()
    boundary = "rustytake2eboundary"
    body = (
        f"--{boundary}\r\n"
        f'Content-Disposition: form-data; name="assetfile"; filename="team-overlay.zip"\r\n'
        f"Content-Type: application/zip\r\n\r\n"
    ).encode() + pkg_zip + f"\r\n--{boundary}--\r\n".encode()
    status, _ = https_call(
        scenario,
        "field-unit",
        "POST",
        "/Marti/sync/missionupload?channel=ops&creatorUid=UID-FIELD-01",
        headers={"Content-Type": f"multipart/form-data; boundary={boundary}"},
        body=body,
    )
    assert status == 200, f"package upload failed: {status}"

    # Create a mission and attach both the uploaded package and a live CoT marker
    status, _ = https_call(
        scenario,
        "field-unit",
        "PUT",
        "/Marti/api/missions/alpha-ops?creatorUid=UID-FIELD-01&group=ops&description=North+sector+sync",
    )
    assert status == 201, f"mission create failed: {status}"

    publish(scenario, "field-unit", "CHECKPOINT-1", uid="MKR-CP-1", cot_type="b-m-p-s-m")

    status, _ = https_call(
        scenario,
        "field-unit",
        "PUT",
        "/Marti/api/missions/alpha-ops/contents?creatorUid=UID-FIELD-01",
        headers={"Content-Type": "application/json"},
        body=json.dumps({"hashes": [pkg_hash], "uids": ["MKR-CP-1"]}).encode(),
    )
    assert status == 200, f"mission contents attach failed: {status}"
    return {"pkg_hash": pkg_hash}


def run_stage2_populated_checks(scenario, channel, hashes):
    from playwright.sync_api import expect, sync_playwright

    os.environ["NODE_EXTRA_CA_CERTS"] = str(scenario.dir / "ca.pem")
    origin = f"https://localhost:{scenario.map_port}"
    url = origin + "/map/"

    console_errors = []
    page_errors = []

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel=channel)
        admin_ctx = browser.new_context(
            viewport={"width": 1280, "height": 800},
            client_certificates=[{
                "origin": origin,
                "certPath": str(scenario.dir / "admin-op.pem"),
                "keyPath": str(scenario.dir / "admin-op.key"),
            }],
        )
        page = admin_ctx.new_page()
        page.on("console", lambda msg: console_errors.append(msg.text) if msg.type == "error" else None)
        page.on("pageerror", lambda err: page_errors.append(str(err)))
        assert page.goto(url).status == 200

        # Browser map renders accessible low-light emergency alert banner and dismisses on cancel
        expect(page.locator(".emergency-banner")).to_have_count(0)
        publish_emergency(scenario, "field-unit", "e2e-sos-1")
        banner = page.locator(".emergency-banner")
        expect(banner).to_be_visible(timeout=5000)
        expect(banner).to_have_attribute("role", "alert")
        expect(banner).to_have_attribute("aria-live", "assertive")
        expect(banner).to_have_css("border-radius", "0px")
        expect(banner).to_contain_text("ALPHA <911>")
        expect(banner).to_contain_text("911 Alert")
        expect(banner).to_contain_text("ops")
        expect(page.locator(".emergency-marker")).to_have_count(1)
        check_no_overflow(page, "desktop map emergency banner")
        banner.locator(".emergency-item").first.click()

        # Verify emergency banner layout at handheld size before dismissing
        page.set_viewport_size({"width": 390, "height": 844})
        expect(banner).to_be_visible()
        check_no_overflow(page, "handheld map emergency banner")
        page.set_viewport_size({"width": 1280, "height": 800})

        # Cancel emergency and confirm automatic dismissal
        publish_emergency(scenario, "field-unit", "e2e-sos-1", cancel=True)
        expect(banner).to_have_count(0, timeout=5000)
        expect(page.locator(".emergency-marker")).to_have_count(0)

        # Browser map surfaces Export popover when --history-store is configured
        export_btn = page.get_by_role("button", name="Export", exact=True)
        expect(export_btn).to_be_visible()
        export_btn.click()
        export_region = page.get_by_role("region", name="Export track history")
        expect(export_region).to_be_visible()
        expect(export_region.get_by_role("button", name="Export KML")).to_be_visible()
        expect(export_region.get_by_role("button", name="Export GeoJSON")).to_be_visible()
        page.keyboard.press("Escape")
        expect(export_region).to_have_count(0)

        page.get_by_role("button", name="Admin", exact=True).click()
        expect(page.get_by_role("heading", name="Overview", exact=True)).to_be_visible()
        expect(page.get_by_text("Configured mission store")).to_be_visible()
        check_no_overflow(page, "desktop populated overview")

        nav = page.get_by_role("navigation", name="Admin sections")

        # 1. Missions: inspect alpha-ops, verify subscriber + items, rebind channel ops -> recon
        nav.get_by_role("button", name="Missions").click()
        expect(page.get_by_role("heading", name="Missions", exact=True)).to_be_visible()
        page.locator(".admin-row", has_text="alpha-ops").click()
        mission_inspector = page.get_by_role("region", name="Mission alpha-ops")
        expect(mission_inspector).to_be_visible()
        expect(mission_inspector).to_contain_text("North sector sync")
        expect(mission_inspector).to_contain_text("CHECKPOINT-1")
        expect(mission_inspector).to_contain_text("team-overlay.zip")
        mission_inspector.get_by_label("Channel for mission alpha-ops").select_option("recon")
        mission_inspector.get_by_role("button", name="Bind channel").click()
        expect(page.locator(".toast")).to_contain_text("Bound mission alpha-ops to recon.")
        expect(mission_inspector.locator(".status-pill", has_text="recon")).to_be_visible()
        check_no_overflow(page, "desktop populated missions")

        # 2. Data Packages: inspect team-overlay.zip and verify full SHA-256 hash
        nav.get_by_role("button", name="Packages").click()
        expect(page.get_by_role("heading", name="Data Packages", exact=True)).to_be_visible()
        page.locator(".admin-row", has_text="team-overlay.zip").click()
        pkg_inspector = page.get_by_role("region", name="Data package team-overlay.zip")
        expect(pkg_inspector).to_be_visible()
        expect(pkg_inspector).to_contain_text(hashes["pkg_hash"])
        expect(pkg_inspector.get_by_role("button", name="Copy hash")).to_be_visible()
        check_no_overflow(page, "desktop populated packages")

        # 3. Device Profiles: inspect north-field-kit and verify included ZIP entries
        nav.get_by_role("button", name="Profiles").click()
        expect(page.get_by_role("heading", name="Device Profiles", exact=True)).to_be_visible()
        page.locator(".admin-row", has_text="north-field-kit").click()
        prof_inspector = page.get_by_role("region", name="Device profile north-field-kit")
        expect(prof_inspector).to_be_visible()
        expect(prof_inspector).to_contain_text("manifest/manifest.xml")
        expect(prof_inspector).to_contain_text("prefs/field.pref")
        check_no_overflow(page, "desktop populated profiles")

        # 4. Plugins: inspect Mesh Relay Plugin and verify package ID + SHA-256
        nav.get_by_role("button", name="Plugins").click()
        expect(page.get_by_role("heading", name="Plugins", exact=True)).to_be_visible()
        page.locator(".admin-row", has_text="Mesh Relay Plugin").click()
        plug_inspector = page.get_by_role("region", name="Plugin Mesh Relay Plugin")
        expect(plug_inspector).to_be_visible()
        expect(plug_inspector).to_contain_text("com.atakmap.android.mesh.plugin")
        expect(plug_inspector).to_contain_text("2.4.0")
        expect(plug_inspector).to_contain_text(hashes["apk_hash"])
        check_no_overflow(page, "desktop populated plugins")

        # 4b. Video Feeds: add a synthetic feed, verify /Marti/vcm visibility, toggle active, and delete with inline confirmation
        nav.get_by_role("button", name="Video Feeds").click()
        expect(page.get_by_role("heading", name="Video Feeds", exact=True)).to_be_visible()
        page.get_by_role("button", name="Add feed").click()
        add_video_region = page.get_by_role("region", name="Add video feed")
        expect(add_video_region).to_be_visible()
        add_video_region.get_by_label("Feed UID").fill("cam-north-e2e")
        add_video_region.get_by_label("Alias").fill("North Gate <Test>")
        add_video_region.get_by_label("Stream URL").fill("rtsp://10.10.0.50:8554/live/north")
        add_video_region.get_by_label("Channel").select_option("ops")
        add_video_region.get_by_role("button", name="Save feed").click()
        expect(page.locator(".toast")).to_contain_text("Saved video feed North Gate <Test>.")
        video_inspector = page.get_by_role("region", name="Video feed North Gate <Test>")
        expect(video_inspector).to_be_visible()
        expect(video_inspector).to_contain_text("rtsp://10.10.0.50:8554/live/north")
        # Authorized ops receiver discovers the active feed over /Marti/vcm
        vcm_status, vcm_body = https_call(scenario, "field-unit", "GET", "/Marti/vcm")
        assert vcm_status == 200 and b"cam-north-e2e" in vcm_body and b"North Gate &lt;Test&gt;" in vcm_body, (vcm_status, vcm_body)
        # Deactivate feed and verify it disappears from /Marti/vcm
        video_inspector.get_by_role("button", name="Deactivate North Gate <Test>").click()
        expect(page.locator(".toast")).to_contain_text("Deactivated North Gate <Test>.")
        vcm_status, vcm_body = https_call(scenario, "field-unit", "GET", "/Marti/vcm")
        assert vcm_status == 200 and b"cam-north-e2e" not in vcm_body, (vcm_status, vcm_body)
        # Re-activate so handheld check can inspect it, then test delete on a temporary feed
        video_inspector.get_by_role("button", name="Activate North Gate <Test>", exact=True).click()
        expect(page.locator(".toast")).to_contain_text("Activated North Gate <Test>.")
        page.get_by_role("button", name="Add feed").click()
        add_video_region.get_by_label("Feed UID").fill("cam-temp-del")
        add_video_region.get_by_label("Alias").fill("Temp Delete Cam")
        add_video_region.get_by_label("Stream URL").fill("https://media.example.test/hls/temp.m3u8")
        add_video_region.get_by_label("Channel").select_option("ops")
        add_video_region.get_by_role("button", name="Save feed").click()
        expect(page.locator(".toast")).to_contain_text("Saved video feed Temp Delete Cam.")
        del_inspector = page.get_by_role("region", name="Video feed Temp Delete Cam")
        del_inspector.get_by_role("button", name="Delete Temp Delete Cam").click()
        expect(page.get_by_text("Delete video feed Temp Delete Cam?")).to_be_visible()
        del_inspector.get_by_role("button", name="Confirm delete Temp Delete Cam").click()
        expect(page.locator(".toast")).to_contain_text("Deleted video feed Temp Delete Cam.")
        check_no_overflow(page, "desktop populated videos")

        # 5. History: inspect recorded points, retention window, export triggers, and inline-confirmed prune
        nav.get_by_role("button", name="History").click()
        expect(page.get_by_role("heading", name="History", exact=True)).to_be_visible()
        expect(page.get_by_text("Storage & retention")).to_be_visible()
        expect(page.get_by_text("24 hours")).to_be_visible()
        expect(page.get_by_role("button", name="Export KML")).to_be_visible()
        expect(page.get_by_role("button", name="Export GeoJSON")).to_be_visible()
        page.get_by_role("button", name="Prune expired").click()
        expect(page.get_by_text("Prune expired track history records older than 24 hours?")).to_be_visible()
        page.get_by_role("button", name="Confirm prune expired history").click()
        expect(page.locator(".toast")).to_contain_text("Pruned 0 expired records")
        check_no_overflow(page, "desktop populated history")

        # 6. Audit Log: filter to operator_mission_channel + inspect record
        nav.get_by_role("button", name="Audit Log").click()
        expect(page.get_by_role("heading", name="Audit Log", exact=True)).to_be_visible()
        page.get_by_label("Filter by event").select_option("operator_mission_channel")
        expect(page.locator(".audit-row", has_text="operator_mission_channel").first).to_be_visible()
        page.locator(".audit-row", has_text="operator_mission_channel").first.click()
        expect(page.get_by_text("Sanitized audit_v1 record.")).to_be_visible()
        page.get_by_role("button", name="Clear").click()
        check_no_overflow(page, "desktop populated audit")

        # 7. Handheld viewport (390x844) across all populated Content & Audit views + inspectors
        page.set_viewport_size({"width": 390, "height": 844})
        for section, row_text in (
            ("Missions", "alpha-ops"),
            ("Packages", "team-overlay.zip"),
            ("Profiles", "north-field-kit"),
            ("Plugins", "Mesh Relay Plugin"),
            ("Video Feeds", "North Gate <Test>"),
            ("History", False),
            ("Audit Log", None),
        ):
            nav_btn = nav.get_by_role("button", name=section)
            nav_btn.click()
            box = nav_btn.bounding_box()
            assert box and box["height"] >= 44, (section, box)
            check_no_overflow(page, f"handheld populated {section}")
            if row_text is False:
                continue
            row = page.locator(".admin-row", has_text=row_text).first if row_text else page.locator(".audit-row").first
            row.click()
            check_no_overflow(page, f"handheld populated {section} inspector")

        admin_ctx.close()
        browser.close()

    assert not console_errors, f"Browser console errors (stage 2 populated): {console_errors}"
    assert not page_errors, f"Browser page errors (stage 2 populated): {page_errors}"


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
        for alias, mode in (("admin-op", "receive"), ("viewer", "receive"), ("field-unit", "both")):
            scenario.device(alias)
            scenario.grant(alias, "ops", mode)
        scenario.operator("device", "set-admin", "--id", scenario.identities["admin-op"], "--enabled", "true")

        # Pass 1: Stage 1 Core Operations + Stage 2 clean unconfigured states
        scenario.start()
        try:
            publish(scenario, "field-unit", "FIELD-ONE")
            run_stage1_and_unconfigured_checks(scenario, args.browser_channel)
        finally:
            scenario.stop()

        # Pass 2: Restart with all Stage 2 optional stores + track history configured and seeded
        seeded = seed_stage2_stores(scenario)
        scenario.start(
            https_port=0,
            missions=True,
            packages="packages.sqlite",
            profiles="profiles.sqlite",
            plugins="plugins.sqlite",
            videos="videos.sqlite",
            history="history.sqlite",
            history_retention_hours=24,
            emergencies="emergencies.sqlite",
            emergency_max_age_secs=3600,
        )
        try:
            publish(scenario, "field-unit", "FIELD-HISTORY-1", uid="history-track-1")
            live = seed_live_mission_and_package(scenario)
            run_stage2_populated_checks(scenario, args.browser_channel, {**seeded, **live})
            print("Admin Console E2E (Stages 1 & 2 + Video Feeds + Track History): non-admin isolation, unconfigured states, Overview, Devices, Channels, Enrollment, Missions (channel bind), Packages, Profiles, Plugins, Video Feeds (add + toggle + /Marti/vcm + delete), History (export + prune), Audit Log, and desktop+handheld responsive checks passed (0 console errors).")
        finally:
            scenario.stop()


if __name__ == "__main__":
    main()
