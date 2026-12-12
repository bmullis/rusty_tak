#!/usr/bin/env python3
"""Run the RT-28i offline team overview walkthrough against the compiled server.

Three synthetic teammates (ASH, BIRCH, CEDAR) report on one channel. A coordinator
opens the map in a fresh Chrome context over a local-network address, with every
request outside the map origin blocked. BIRCH stops reporting while the others keep
moving. The coordinator identifies BIRCH from the overview, selects it once, searches
for CEDAR, and the run then checks that BIRCH's last report still follows channel
authorization.

    uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/team_overview.py \\
        target/debug/rusty-tak --basemap BASEMAP_DIR --host 192.168.1.10 --evidence OUT_DIR
"""

import argparse
from datetime import datetime, timedelta, timezone
from http.client import HTTPSConnection
import ipaddress
import json
import os
from pathlib import Path
import socket
from tempfile import TemporaryDirectory
from threading import Event, Lock, Thread
import time
from math import cos, sin, tau

from local_map import LocalMap

HERE = Path(__file__).resolve().parent
TEAM = ("ash", "birch", "cedar")
# Birch's final report sits just south of I-40 near Coyote Rd on the USGS Topo basemap.
BIRCH_LAST = (34.98950, -109.98500)
TTL = 20


def zulu(when):
    """ATAK 5.5.1.8 rejects CoT times with a +00:00 offset; it requires a trailing Z."""
    return when.astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.") + f"{when.microsecond // 1000:03d}Z"


def report(uid, callsign, latitude, longitude, when, ttl=TTL):
    """A team member's self-reported position, shaped like an EUD situational awareness event."""
    stale = when + timedelta(seconds=ttl)
    return (
        f'<event version="2.0" uid="{uid}" type="a-f-G-U-C" time="{zulu(when)}" '
        f'start="{zulu(when)}" stale="{zulu(stale)}" how="m-g">'
        f'<point lat="{latitude:.6f}" lon="{longitude:.6f}" hae="0" ce="10" le="10"/>'
        f'<detail><contact callsign="{callsign}" endpoint="*:-1:stcp"/>'
        f'<__group name="Cyan" role="Team Member"/>'
        f'<takv device="synthetic" platform="RT-28i fixture" os="none" version="1"/>'
        f'</detail></event>'
    )


def position(name, elapsed):
    if name == "birch":
        # Walks south to its final position, which it reaches after six seconds.
        lat, lon = BIRCH_LAST
        remaining = max(0.0, 1 - elapsed / 6)
        return lat + 0.004 * remaining, lon - 0.003 * remaining
    angle = elapsed * tau / 90 + (0 if name == "ash" else tau / 2)
    centre = (35.0035, -109.9930) if name == "ash" else (35.0080, -109.9700)
    return centre[0] + sin(angle) * 0.004, centre[1] + cos(angle) * 0.006


class Walkthrough(LocalMap):
    def __init__(self, *args, log):
        super().__init__(*args)
        self.log = log
        self.sent = {}
        self.lock = Lock()
        self.stopped = set()

    def provision(self, host):
        san = [("IP:" if is_ip(host) else "DNS:") + host, "DNS:localhost"]
        self.setup(server_names=san)
        for channel in ("team", "other"):
            self.operator("channel", "create", "--name", channel)
        for name in TEAM:
            self.device(name)
            self.grant(name, "team", "send")
        self.device("coordinator")
        self.grant("coordinator", "team", "receive")
        self.device("outsider")
        self.grant("outsider", "other", "receive")
        self.device("unregistered", registered=False)

    def publish(self, name, event):
        heartbeat = event.replace('type="a-f-G-U-C"', 'type="t-x-c-t"', 1).encode()
        with socket.create_connection(("127.0.0.1", self.cot_port), timeout=3) as raw:
            with self.client(name).wrap_socket(raw, server_hostname="localhost") as tls:
                tls.sendall(event.encode() + heartbeat)
                with tls.makefile("rb") as echo:
                    if echo.read(len(heartbeat)) != heartbeat:
                        raise OSError("server closed before confirming the report")

    def run_team(self, stop, start):
        while not stop.is_set():
            for name in TEAM:
                with self.lock:
                    if name in self.stopped:
                        continue
                now = datetime.now(timezone.utc)
                lat, lon = position(name, time.monotonic() - start)
                try:
                    self.publish(name, report(f"rt28i-{name}", name.upper(), lat, lon, now))
                except OSError as error:
                    self.log(f"{name} publish failed: {error}")
                    continue
                with self.lock:
                    self.sent[name] = {"time": now, "lat": round(lat, 6), "lon": round(lon, 6)}
            stop.wait(2)

    def stop_reporting(self, name):
        with self.lock:
            self.stopped.add(name)
            return dict(self.sent[name])

    def api(self, alias, path="/map/api/tracks", expected=200):
        connection = HTTPSConnection(self.map_host, self.map_port, context=self.client(alias), timeout=5)
        try:
            connection.request("GET", path)
            response = connection.getresponse()
            body = response.read()
            assert response.status == expected, (alias, path, response.status)
            return json.loads(body) if path.endswith("tracks") and expected == 200 else body
        finally:
            connection.close()

    def labels(self, alias):
        return {t["label"]: t for t in self.api(alias)["tracks"]}


def is_ip(host):
    try:
        ipaddress.ip_address(host)
        return True
    except ValueError:
        return False


def walkthrough(scenario, args, evidence, log):
    from playwright.sync_api import expect, sync_playwright

    origin = f"https://{args.host}:{scenario.map_port}"
    os.environ["NODE_EXTRA_CA_CERTS"] = str(scenario.dir / "ca.pem")
    requests, blocked = [], []
    results = {"origin_kind": "local-network address", "map_bind": f"{args.host}:{scenario.map_port}"}
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel=args.browser_channel)
        results["browser"] = f"{args.browser_channel} {browser.version}"
        context = browser.new_context(
            viewport={"width": 1440, "height": 900},
            client_certificates=[{
                "origin": origin,
                "certPath": str(scenario.dir / "coordinator.pem"),
                "keyPath": str(scenario.dir / "coordinator.key"),
            }],
        )

        def gate(route):
            if route.request.url.startswith(origin + "/"):
                route.continue_()
            else:
                blocked.append(route.request.url)
                route.abort("internetdisconnected")

        context.route("**/*", gate)
        page = context.new_page()
        page.on("request", lambda request: requests.append(request.url))
        statuses, console = {}, []
        page.on("response", lambda response: "/map/basemap/" in response.url and statuses.setdefault(
            response.status, []).append(response.url.removeprefix(origin)))
        page.on("console", lambda message: message.type in ("error", "warning") and console.append(message.text))

        # Step 1: shared basemap and a named road near BIRCH.
        assert page.goto(origin + "/map/").status == 200
        expect(page.locator(".link-status")).to_have_text("Connected")
        for name in TEAM:
            expect(page.get_by_role("button", name=f"Select {name.upper()} on map", exact=True)).to_be_visible()
        page.get_by_role("button", name="Layers", exact=True).click()
        expect(page.get_by_role("region", name="Map layers").get_by_role("checkbox")).to_be_checked()
        page.keyboard.press("Escape")
        page.wait_for_function("() => document.querySelectorAll('.track-marker').length === 3")
        page.wait_for_timeout(1500)
        page.screenshot(path=evidence / "1-overview.png")
        log("Overview: three teammates on the operator basemap")

        # Step 2: BIRCH stops; the other two continue.
        last = scenario.stop_reporting("birch")
        results["birch_last_sent"] = last["time"].isoformat()
        results["birch_last_position"] = [last["lat"], last["lon"]]
        log(f"BIRCH stopped after report at {last['time'].isoformat()}")
        birch_marker = page.get_by_role("button", name="Select BIRCH on map, no current report")
        expect(birch_marker).to_be_visible(timeout=(TTL + 10) * 1000)
        lapsed_at = datetime.now(timezone.utc)
        results["birch_lapsed_seen"] = lapsed_at.isoformat()
        expect(page.locator(".lapsed-summary")).to_have_text("1 without a current report")
        expect(page.locator(".track-row").first).to_contain_text("BIRCH")
        expect(page.locator(".track-row").first).to_contain_text("No current report")
        before = {k: (v["latitude"], v["longitude"], v["current"]) for k, v in scenario.labels("coordinator").items()}
        page.wait_for_timeout(4500)
        after = {k: (v["latitude"], v["longitude"], v["current"]) for k, v in scenario.labels("coordinator").items()}
        for name in ("ASH", "CEDAR"):
            assert before[name][2] and after[name][2], (before, after)
            assert before[name][:2] != after[name][:2], f"{name} did not move"
        assert before["BIRCH"] == after["BIRCH"] and not after["BIRCH"][2]
        results["moving_while_birch_lapsed"] = {"before": before, "after": after}

        # Zoom to BIRCH's last position on the basemap, then select it once from the overview.
        assert page.locator("input[type=search]").input_value() == ""
        page.locator(".track-row").first.click()
        details = page.get_by_role("region", name="Selected track")
        expect(details).to_contain_text("No current report")
        reported = details.locator("time").nth(1)
        exact_time = reported.get_attribute("datetime")
        assert exact_time[:19] == last["time"].strftime("%Y-%m-%dT%H:%M:%S")
        assert reported.inner_text().endswith(" UTC") and exact_time not in reported.inner_text()
        page.wait_for_timeout(1500)
        page.screenshot(path=evidence / "2-birch-selected.png")
        results["birch_selected_details"] = details.inner_text()
        log("BIRCH selected once from the overview")
        page.mouse.move(872, 482)  # map centre, where the selection eased BIRCH
        for _ in range(3):
            page.mouse.wheel(0, -400)
            page.wait_for_timeout(400)
        page.wait_for_timeout(2500)
        page.screenshot(path=evidence / "3-birch-basemap.png")

        # Step 3: search a known teammate by callsign.
        page.get_by_role("searchbox", name="Search tracks").fill("cedar")
        expect(page.locator(".track-row")).to_have_count(1)
        page.locator(".track-row").first.click()
        cedar = scenario.labels("coordinator")["CEDAR"]
        expect(details).to_contain_text("Current")
        expect(details).to_contain_text("CEDAR")
        results["cedar_selected_details"] = details.inner_text()
        results["cedar_api"] = cedar
        page.wait_for_timeout(1000)
        page.screenshot(path=evidence / "4-cedar-search.png")
        page.get_by_role("searchbox", name="Search tracks").fill("")
        log("CEDAR found by search and selected")

        # Authorization still applies to BIRCH's last report.
        assert scenario.labels("outsider") == {}
        scenario.grant("coordinator", "team", "none")
        expect(page.get_by_text("No visible tracks")).to_be_visible()
        expect(page.locator(".track-marker")).to_have_count(0)
        scenario.grant("coordinator", "team", "receive")
        expect(birch_marker).to_be_visible()
        scenario.grant("birch", "team", "none")
        expect(birch_marker).to_have_count(0)
        expect(page.locator(".track-marker")).to_have_count(2)
        assert set(scenario.labels("coordinator")) == {"ASH", "CEDAR"}
        log("Last report hidden after viewer revocation and after publisher revocation")

        external = [u for u in requests if not u.startswith(origin + "/")]
        tiles = [u for u in requests if "/map/basemap/" in u]
        results["requests_total"] = len(requests)
        results["basemap_tile_requests"] = len(tiles)
        results["blocked_external_requests"] = blocked
        results["basemap_tile_statuses"] = {str(k): len(v) for k, v in statuses.items()}
        results["basemap_tile_examples"] = {str(k): v[:3] for k, v in statuses.items()}
        results["console_errors"] = console[:20]
        assert not external and not blocked, external or blocked
        assert statuses.get(200), f"no basemap tiles loaded: {results['basemap_tile_examples']}"
        assert set(statuses) == {200}, results["basemap_tile_examples"]
        assert not console, console[:5]
        browser.close()

    for path in ("/map/basemap/14/3186/6489.jpg", "/map/api/tracks"):
        scenario.api(None, path, 401)
        scenario.api("unregistered", path, 403)
    results["tile_without_certificate"] = 401
    results["tile_unregistered_certificate"] = 403
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("binary", type=lambda path: Path(path).resolve())
    parser.add_argument("--basemap", required=True, type=lambda path: Path(path).resolve())
    parser.add_argument("--host", required=True, help="Local-network IP or name for the map listener")
    parser.add_argument("--evidence", required=True, type=Path, help="Directory for screenshots and results")
    parser.add_argument("--browser-channel", default="chrome")
    parser.add_argument("--openssl", default="openssl")
    args = parser.parse_args()
    if not (HERE / "dist" / "index.html").is_file():
        parser.error("build the browser map first with pnpm build")
    args.evidence.mkdir(parents=True, exist_ok=True)
    lines = []

    def log(message):
        line = f"{datetime.now(timezone.utc).isoformat(timespec='milliseconds')} {message}"
        lines.append(line)
        print(line, flush=True)

    with TemporaryDirectory(prefix="rusty-tak-rt28i-") as path:
        scenario = Walkthrough(Path(path), args.binary, args.openssl, HERE / "dist", log=log)
        scenario.provision(args.host)
        scenario.start(basemap=args.basemap, map_host=args.host)
        scenario.map_host = args.host
        stop = Event()
        team = Thread(target=scenario.run_team, args=(stop, time.monotonic()))
        team.start()
        try:
            time.sleep(4)
            results = walkthrough(scenario, args, args.evidence, log)
        finally:
            stop.set()
            team.join()
            scenario.stop()
    results["log"] = lines
    (args.evidence / "walkthrough.json").write_text(json.dumps(results, indent=2, default=str) + "\n")
    print("Walkthrough passed")


if __name__ == "__main__":
    main()
