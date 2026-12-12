#!/usr/bin/env python3
"""Open an authenticated Chrome preview with synthetic shares and dark USGS topo."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

from demo import build, marker, openssl_command
from shared_objects import FIXTURES, HERE, OBJECTS, REFERENCE_TRACKS, Scenario, object_request, send_cot


def dark_basemap():
    cache_root = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache") / "rusty-tak"
    basemap = cache_root / "atlas-dark-topo-v1"
    metadata = basemap / "metadata.json"
    if metadata.is_file():
        return basemap

    cache_root.mkdir(parents=True, exist_ok=True)
    print("Preparing dark USGS topo for the exercise area. This is a one-time download.", flush=True)
    with TemporaryDirectory(prefix="basemap-", dir=cache_root) as staging:
        prepared = Path(staging) / "tiles"
        subprocess.run([
            sys.executable, str(HERE / "prepare_basemap.py"),
            "--bounds=-110.025,34.975,-109.965,35.028",
            "--min-zoom", "11", "--max-zoom", "15",
            "--name", "USGS Topographic · Low light", "--dark", "--out", str(prepared),
        ], check=True)
        try:
            prepared.rename(basemap)
        except OSError:
            if not metadata.is_file():
                raise
    return basemap


def open_map(scenario, *, headless=False):
    from playwright.sync_api import Error, expect, sync_playwright

    os.environ["NODE_EXTRA_CA_CERTS"] = str(scenario.dir / "ca.pem")
    origin = f"https://localhost:{scenario.map_port}"
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(
            channel="chrome", headless=headless, args=["--window-size=1280,860"],
        )
        context = browser.new_context(no_viewport=True, client_certificates=[{
            "origin": origin,
            "certPath": str(scenario.dir / "coordinator.pem"),
            "keyPath": str(scenario.dir / "coordinator.key"),
        }])
        page = context.new_page()
        with page.expect_response(lambda response: "/map/basemap/" in response.url and response.ok):
            page.goto(origin + "/map/")
            expect(page.locator(".link-status")).to_have_text("Connected")
            page.get_by_role("button", name="Shared objects").click()
            expect(page.locator(".object-row")).to_have_count(3)
        if headless:
            return
        page.bring_to_front()
        print("Dark map opened in Chrome. Close the preview window or press Ctrl+C to stop it.", flush=True)
        try:
            while browser.is_connected() and not page.is_closed():
                page.wait_for_timeout(1000)
        except Error:
            if browser.is_connected() and not page.is_closed():
                raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="Verify startup headlessly and exit")
    args = parser.parse_args()
    try:
        basemap = dark_basemap()
        binary = build()
        with TemporaryDirectory(prefix="rustytak-dark-preview-") as directory:
            scenario = Scenario(Path(directory), binary, openssl_command(), HERE / "dist", log=print)
            scenario.provision()
            scenario.start(basemap=basemap, points="points.sqlite")
            try:
                for fixture in json.loads(FIXTURES.read_text()):
                    status, reply = scenario.request("coordinator", "POST", OBJECTS, object_request(fixture))
                    if status != 201:
                        raise RuntimeError(f"Could not share {fixture['name']} ({status}): {reply}")
                send_cot(scenario, "other_sender", [
                    marker(uid, name, lat, lon, ttl=3600).encode()
                    for uid, name, lat, lon in REFERENCE_TRACKS
                ])
                open_map(scenario, headless=args.check)
            finally:
                scenario.stop()
    except KeyboardInterrupt:
        return 0
    return 0


if __name__ == "__main__":
    sys.exit(main())
