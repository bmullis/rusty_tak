#!/usr/bin/env python3
"""End-to-end Playwright Chrome verification for RT-39 Wave 4 (Map Video Feeds Drawer & Admin Federation/Ingest Health)."""

import argparse
from datetime import datetime, timedelta, timezone
import os
from pathlib import Path
import re
import socket
import ssl
from tempfile import TemporaryDirectory
import time

from demo import cot_timestamp
from local_map import LocalMap


def check_no_overflow(page, label):
    overflow = page.evaluate("document.documentElement.scrollWidth - window.innerWidth")
    assert overflow <= 1, f"Horizontal overflow on {label}: {overflow}px"


def assert_min_target_height(locator, label):
    box = locator.bounding_box()
    assert box and box["height"] >= 44, f"{label} height below 44px: {box}"


def send_udp_cot(port, callsign):
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=300)
    now_z = cot_timestamp(now)
    stale_z = cot_timestamp(stale)
    xml = (
        f'<event version="2.0" uid="udp-w4-{callsign}" type="a-f-G-U-C" how="m-g" '
        f'time="{now_z}" start="{now_z}" stale="{stale_z}">'
        f'<point lat="35.012" lon="-109.988" hae="100" ce="10" le="10"/>'
        f'<detail><contact callsign="{callsign}"/></detail></event>'
    ).encode()
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.sendto(xml, ("127.0.0.1", port))
        sock.sendto(b"malformed-not-xml", ("127.0.0.1", port))


def open_federation_peer(scenario, alias):
    ctx = ssl.create_default_context(cafile=scenario.dir / "ca.pem")
    ctx.load_cert_chain(scenario.dir / f"{alias}.pem", scenario.dir / f"{alias}.key")
    raw = socket.create_connection(("127.0.0.1", scenario.federation_port), timeout=5)
    tls = ctx.wrap_socket(raw, server_hostname="localhost")
    now = datetime.now(timezone.utc)
    stale = now + timedelta(seconds=300)
    now_z = cot_timestamp(now)
    stale_z = cot_timestamp(stale)
    xml = (
        f'<event version="2.0" uid="fed-w4-1" type="a-f-G-U-C" how="m-g" '
        f'time="{now_z}" start="{now_z}" stale="{stale_z}">'
        f'<point lat="35.015" lon="-109.985" hae="100" ce="10" le="10"/>'
        f'<detail><contact callsign="FED-PEER"/></detail></event>'
    ).encode()
    tls.sendall(xml)
    return tls


def run_unconfigured_pass(scenario, channel):
    from playwright.sync_api import expect, sync_playwright

    os.environ["NODE_EXTRA_CA_CERTS"] = str(scenario.dir / "ca.pem")
    origin = f"https://localhost:{scenario.map_port}"
    url = origin + "/map/"
    console_errors = []
    page_errors = []

    def attach(page, tag):
        page.on("console", lambda msg: console_errors.append(f"[{tag}] {msg.text}") if msg.type == "error" else None)
        page.on("pageerror", lambda err: page_errors.append(f"[{tag}] {err}"))

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel=channel)

        # Non-admin viewer sees clean unconfigured Video drawer and gets 403 on /map/api/admin/health
        viewer_ctx = browser.new_context(
            viewport={"width": 1280, "height": 800},
            client_certificates=[{
                "origin": origin,
                "certPath": str(scenario.dir / "viewer.pem"),
                "keyPath": str(scenario.dir / "viewer.key"),
            }],
        )
        viewer = viewer_ctx.new_page()
        attach(viewer, "unconf-viewer")
        assert viewer.goto(url).status == 200
        expect(viewer.locator(".link-status.live")).to_be_visible(timeout=6000)

        resp = viewer_ctx.request.get(origin + "/map/api/admin/health", headers={"Connection": "close"})
        assert resp.status == 403, f"expected 403 on /map/api/admin/health for non-admin, got {resp.status}"

        viewer.get_by_role("button", name=re.compile(r"^Video")).click()
        drawer = viewer.get_by_role("region", name="Video feeds")
        expect(drawer).to_be_visible()
        expect(drawer.locator(".video-unconfigured")).to_contain_text("Video feeds not configured")
        check_no_overflow(viewer, "desktop unconfigured Video drawer")

        viewer.set_viewport_size({"width": 390, "height": 844})
        check_no_overflow(viewer, "handheld unconfigured Video drawer")
        viewer_ctx.close()

        # Admin sees clean unconfigured Health view across desktop & handheld
        admin_ctx = browser.new_context(
            viewport={"width": 1280, "height": 800},
            client_certificates=[{
                "origin": origin,
                "certPath": str(scenario.dir / "admin-op.pem"),
                "keyPath": str(scenario.dir / "admin-op.key"),
            }],
        )
        page = admin_ctx.new_page()
        attach(page, "unconf-admin")
        assert page.goto(url).status == 200
        expect(page.locator(".link-status.live")).to_be_visible(timeout=6000)

        page.get_by_role("button", name="Admin", exact=True).click()
        nav = page.get_by_role("navigation", name="Admin sections")
        nav.get_by_role("button", name="Health", exact=True).click()

        expect(page.get_by_role("heading", name="Health", exact=True)).to_be_visible()
        fed_card = page.get_by_role("region", name="Federation health")
        udp_card = page.get_by_role("region", name="Loopback UDP ingest health")
        stores_card = page.get_by_role("region", name="Stores and retention health")
        expect(fed_card).to_contain_text("Not configured")
        expect(udp_card).to_contain_text("Not configured")
        expect(stores_card).to_contain_text("1 / 9 configured")
        expect(stores_card.locator('[data-store-key="devices"]')).to_contain_text("Configured")
        expect(stores_card.locator('[data-store-key="videos"]')).to_contain_text("Not configured")
        check_no_overflow(page, "desktop unconfigured Health")

        page.set_viewport_size({"width": 390, "height": 844})
        check_no_overflow(page, "handheld unconfigured Health")
        admin_ctx.close()
        browser.close()

    assert not console_errors, f"Unconfigured pass console errors: {console_errors}"
    assert not page_errors, f"Unconfigured pass page errors: {page_errors}"


def run_configured_pass(scenario, channel):
    from playwright.sync_api import expect, sync_playwright

    os.environ["NODE_EXTRA_CA_CERTS"] = str(scenario.dir / "ca.pem")
    origin = f"https://localhost:{scenario.map_port}"
    url = origin + "/map/"

    # Register synthetic video feeds (RTSP, same-origin HTTPS, cross-origin HTTPS, inactive, and restricted channel)
    scenario.command(
        scenario.binary, "video", "add", "--store", "videos.sqlite",
        "--uid", "cam-ops-rtsp", "--alias", "North Gate <RTSP>",
        "--url", "rtsp://10.20.0.10:8554/live/north", "--channel", "ops",
    )
    scenario.command(
        scenario.binary, "video", "add", "--store", "videos.sqlite",
        "--uid", "cam-ops-local", "--alias", "Local TOC Preview",
        "--url", f"{origin}/streams/local.mp4", "--channel", "ops",
    )
    scenario.command(
        scenario.binary, "video", "add", "--store", "videos.sqlite",
        "--uid", "cam-ops-xorigin", "--alias", "Cross-Origin HLS",
        "--url", "https://media.example.invalid/live/cam.m3u8", "--channel", "ops",
    )
    scenario.command(
        scenario.binary, "video", "add", "--store", "videos.sqlite",
        "--uid", "cam-ops-off", "--alias", "Inactive Ops Cam",
        "--url", "rtsp://10.20.0.11:8554/off", "--channel", "ops", "--inactive",
    )
    scenario.command(
        scenario.binary, "video", "add", "--store", "videos.sqlite",
        "--uid", "cam-secret", "--alias", "SECRET_FEED_DO_NOT_LEAK",
        "--url", "srt://10.20.0.12:9000/secret", "--channel", "secret",
    )

    send_udp_cot(scenario.udp_port, "UDP-W4")
    fed_tls = open_federation_peer(scenario, "fed-peer")

    console_errors = []
    page_errors = []

    def attach(page, tag):
        page.on("console", lambda msg: console_errors.append(f"[{tag}] {msg.text}") if msg.type == "error" else None)
        page.on("pageerror", lambda err: page_errors.append(f"[{tag}] {err}"))

    try:
        # Give UDP ingest and federation peer a moment to record live state
        time.sleep(0.3)

        with sync_playwright() as playwright:
            browser = playwright.chromium.launch(channel=channel)

            # 1. Non-admin viewer (ops:receive only) tests Map Video Feeds drawer across desktop & handheld
            viewer_ctx = browser.new_context(
                viewport={"width": 1280, "height": 800},
                permissions=["clipboard-read", "clipboard-write"],
                client_certificates=[{
                    "origin": origin,
                    "certPath": str(scenario.dir / "viewer.pem"),
                    "keyPath": str(scenario.dir / "viewer.key"),
                }],
            )
            viewer = viewer_ctx.new_page()
            attach(viewer, "conf-viewer")
            assert viewer.goto(url).status == 200
            expect(viewer.locator(".link-status.live")).to_be_visible(timeout=6000)

            video_tab = viewer.get_by_role("button", name=re.compile(r"^Video"))
            video_tab.click()
            drawer = viewer.get_by_role("region", name="Video feeds")
            expect(drawer).to_be_visible()
            expect(drawer.locator(".video-feed-card")).to_have_count(3, timeout=6000)

            drawer_text = drawer.inner_text()
            assert "North Gate <RTSP>" in drawer_text
            assert "Local TOC Preview" in drawer_text
            assert "Cross-Origin HLS" in drawer_text
            assert "Inactive Ops Cam" not in drawer_text
            assert "SECRET_FEED_DO_NOT_LEAK" not in drawer_text

            # RTSP card: external-player cue, no Preview button, 44px Copy URL + square corners
            rtsp_card = drawer.locator('[data-video-uid="cam-ops-rtsp"]')
            expect(rtsp_card).to_contain_text("Open in ATAK / VLC — Copy URL")
            expect(rtsp_card.get_by_role("button", name=re.compile(r"Preview"))).to_have_count(0)
            copy_btn = rtsp_card.get_by_role("button", name="Copy URL for North Gate <RTSP>")
            assert_min_target_height(copy_btn, "desktop Video Copy URL")
            expect(copy_btn).to_have_css("border-radius", "0px")
            copy_btn.click()
            expect(viewer.locator(".toast")).to_contain_text("North Gate <RTSP>", timeout=5000)

            # Cross-origin HTTPS card: external-player cue and NO Preview button (CSP preserved)
            xorigin_card = drawer.locator('[data-video-uid="cam-ops-xorigin"]')
            expect(xorigin_card).to_contain_text("Open in ATAK / VLC — Copy URL")
            expect(xorigin_card.get_by_role("button", name=re.compile(r"Preview"))).to_have_count(0)

            # Same-origin HTTPS card: Preview toggle opens <video controls muted playsinline> with 0 console errors
            local_card = drawer.locator('[data-video-uid="cam-ops-local"]')
            preview_btn = local_card.get_by_role("button", name="Preview Local TOC Preview")
            assert_min_target_height(preview_btn, "desktop Video Preview toggle")
            preview_btn.click()
            video_el = local_card.locator("video.video-preview-player")
            expect(video_el).to_be_visible()
            assert video_el.get_attribute("controls") is not None
            assert video_el.get_attribute("muted") is not None
            assert video_el.get_attribute("playsinline") is not None
            assert video_el.get_attribute("src") == f"{origin}/streams/local.mp4"
            local_card.get_by_role("button", name="Hide preview Local TOC Preview").click()
            expect(local_card.locator("video")).to_have_count(0)
            check_no_overflow(viewer, "desktop configured Video drawer")

            # Handheld 390x844 Video drawer checks
            viewer.set_viewport_size({"width": 390, "height": 844})
            check_no_overflow(viewer, "handheld configured Video drawer")
            assert_min_target_height(copy_btn, "handheld Video Copy URL")
            viewer_ctx.close()

            # 2. Admin tests configured Health section across desktop & handheld
            admin_ctx = browser.new_context(
                viewport={"width": 1280, "height": 800},
                client_certificates=[{
                    "origin": origin,
                    "certPath": str(scenario.dir / "admin-op.pem"),
                    "keyPath": str(scenario.dir / "admin-op.key"),
                }],
            )
            page = admin_ctx.new_page()
            attach(page, "conf-admin")
            assert page.goto(url).status == 200
            expect(page.locator(".link-status.live")).to_be_visible(timeout=6000)

            page.get_by_role("button", name="Admin", exact=True).click()
            nav = page.get_by_role("navigation", name="Admin sections")
            nav.get_by_role("button", name="Health", exact=True).click()

            expect(page.get_by_role("heading", name="Health", exact=True)).to_be_visible()
            fed_card = page.get_by_role("region", name="Federation health")
            expect(fed_card).to_contain_text("Connected", timeout=6000)
            expect(fed_card).to_contain_text("XML (pinned mTLS)")
            expect(fed_card).to_contain_text("ops")
            expect(fed_card).to_contain_text(scenario.identities["fed-peer"])

            udp_card = page.get_by_role("region", name="Loopback UDP ingest health")
            expect(udp_card).to_contain_text("Configured")
            expect(udp_card).to_contain_text(scenario.identities["sensor"])
            expect(udp_card.locator("dd.metric-value").nth(0)).to_have_text("1")
            expect(udp_card.locator("dd.metric-value").nth(2)).to_have_text("1")

            stores_card = page.get_by_role("region", name="Stores and retention health")
            expect(stores_card).to_contain_text("8 / 9 configured")
            expect(stores_card.locator('[data-store-key="history"]')).to_contain_text("72 h (3 d)")
            expect(stores_card.locator('[data-store-key="emergencies"]')).to_contain_text("1 h (3,600 s)")
            expect(stores_card.locator('[data-store-key="videos"]')).to_contain_text("5 total · 4 active")
            expect(stores_card.locator('[data-store-key="missions"]')).to_contain_text("Shared (devices)")
            check_no_overflow(page, "desktop configured Health")

            # Handheld 390x844 Health view checks
            page.set_viewport_size({"width": 390, "height": 844})
            check_no_overflow(page, "handheld configured Health")
            admin_ctx.close()
            browser.close()
    finally:
        try:
            fed_tls.close()
        except OSError:
            pass

    assert not console_errors, f"Configured pass console errors: {console_errors}"
    assert not page_errors, f"Configured pass page errors: {page_errors}"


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

    # Pass 1: Unconfigured Video Store, UDP Ingest, Federation, and optional stores
    with TemporaryDirectory(prefix="rusty-tak-wave4-unconf-") as path:
        scenario = LocalMap(Path(path), args.binary, args.openssl, assets)
        scenario.setup()
        scenario.operator("channel", "create", "--name", "ops")
        scenario.device("admin-op")
        scenario.device("viewer")
        scenario.operator("device", "set-admin", "--id", scenario.identities["admin-op"], "--enabled", "true")
        scenario.grant("admin-op", "ops", "both")
        scenario.grant("viewer", "ops", "receive")
        scenario.start()
        try:
            run_unconfigured_pass(scenario, args.browser_channel)
        finally:
            scenario.stop()

    # Pass 2: Full Wave 4 configured pass
    with TemporaryDirectory(prefix="rusty-tak-wave4-conf-") as path:
        scenario = LocalMap(Path(path), args.binary, args.openssl, assets)
        scenario.setup()
        for ch in ("ops", "secret"):
            scenario.operator("channel", "create", "--name", ch)
        for alias in ("admin-op", "viewer", "sensor", "fed-peer"):
            scenario.device(alias)
        scenario.operator("device", "set-admin", "--id", scenario.identities["admin-op"], "--enabled", "true")
        scenario.grant("admin-op", "ops", "both")
        scenario.grant("viewer", "ops", "receive")
        scenario.grant("sensor", "ops", "send")
        scenario.grant("fed-peer", "ops", "both")

        (scenario.dir / "enroll.secret").write_text(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        )
        scenario.operator(
            "enrollment", "grant",
            "--name", "seed-kit", "--uid", "SEED-KIT", "--secret-file", "enroll.secret",
        )
        scenario.command(scenario.binary, "mission", "init", "--store", "devices.sqlite")
        scenario.command(scenario.binary, "package", "init", "--store", "packages.sqlite")
        scenario.command(scenario.binary, "profile", "init", "--store", "profiles.sqlite")
        scenario.command(scenario.binary, "plugin", "init", "--store", "plugins.sqlite")
        scenario.command(scenario.binary, "video", "init", "--store", "videos.sqlite")

        scenario.start(
            https_port=0,
            missions=True,
            packages="packages.sqlite",
            profiles="profiles.sqlite",
            plugins="plugins.sqlite",
            videos="videos.sqlite",
            history="history.sqlite",
            history_retention_hours=72,
            emergencies="emergencies.sqlite",
            emergency_max_age_secs=3600,
            udp_ingest=("127.0.0.1:0", scenario.identities["sensor"]),
            federation={
                "bind": "127.0.0.1:0",
                "cert": "server.pem",
                "key": "server.key",
                "ca": "ca.pem",
                "peer": scenario.identities["fed-peer"],
                "channel": "ops",
                "hostname": "localhost",
            },
        )
        try:
            run_configured_pass(scenario, args.browser_channel)
        finally:
            scenario.stop()

    print("Wave 4 (RT-39) Map Video Feeds Drawer & Admin Federation/Ingest Health Playwright Chrome checks passed.")


if __name__ == "__main__":
    main()
