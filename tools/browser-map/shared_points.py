#!/usr/bin/env python3
"""Run the RT-28j shared-point walkthrough against the compiled server.

A coordinator shares named points from Chrome, each to exactly one channel and
with the expiry shown before sharing. Other identities watch in Chrome and
through CoT stream sessions, which hold the same mutual-TLS connection a TAK
client does. The run covers live delivery, a viewer without receive access,
reconnect, revocation while disconnected, a late join more than five minutes
after publication, restart with the original expiry, expiry, and withdrawal by
the creator only while it keeps send access. Denied requests are exercised
through the same HTTPS API the browser uses.

    uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/shared_points.py \\
        target/debug/rusty-tak --evidence OUT_DIR [--basemap DIR]

With --native-ca-dir and --native-client, Rusty TAK presents that CA's
`localhost` server certificate on --cot-port and also admits the named native
client certificate with receive access, so a phone running ATAK through
`adb reverse` follows the same run. With --adb, the run restarts ATAK at the
reconnect checkpoints and saves screenshots to OUT_DIR/atak.
"""

import argparse
from datetime import datetime, timezone
from http.client import HTTPSConnection
import json
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
from tempfile import TemporaryDirectory
from threading import Lock, Thread
import time
import xml.etree.ElementTree as ET

from demo import marker, publish
from local_map import LocalMap

HERE = Path(__file__).resolve().parent
POINTS = {
    "EXPIRE": ("Yellow", -256, "5 minutes", 5 * 60),
    "RALLY": ("Blue", -16776961, "24 hours", 24 * 3600),
    "WITHDRAW": ("Green", -16711936, "1 hour", 3600),
}
TRACKS = [
    ("atlas-a", "ASH", 35.002, -109.999),
    ("atlas-b", "BIRCH", 34.998, -109.990),
    ("atlas-c", "CEDAR", 34.996, -109.996),
]
LATE_JOIN = 5 * 60 + 10
ATAK = "com.atakmap.app.civ"


def now():
    return datetime.now(timezone.utc)


def stamp(when=None):
    return (when or now()).isoformat(timespec="milliseconds")


def free_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def epoch(text):
    return datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp()


class CotStream:
    """One CoT stream session: connects, sends nothing, and records what arrives."""

    def __init__(self, scenario, alias, log):
        self.alias, self.log, self.events, self.lock = alias, log, [], Lock()
        raw = socket.create_connection(("127.0.0.1", scenario.cot_port), timeout=5)
        self.tls = scenario.client(alias).wrap_socket(raw, server_hostname="localhost")
        self.tls.settimeout(None)
        self.reader = Thread(target=self.read, daemon=True)
        self.reader.start()

    def read(self):
        buffer = b""
        try:
            while chunk := self.tls.recv(65536):
                buffer += chunk
                while (end := buffer.find(b"</event>")) >= 0:
                    frame, buffer = buffer[: end + 8], buffer[end + 8 :]
                    self.record(frame)
        except OSError:
            pass

    def record(self, frame):
        root = ET.fromstring(frame.strip())
        point, detail = root.find("point"), root.find("detail")
        contact = detail.find("contact") if detail is not None else None
        link = detail.find("link") if detail is not None else None
        color = detail.find("color") if detail is not None else None
        icon = detail.find("usericon") if detail is not None else None
        event = {
            "received": stamp(), "type": root.get("type"), "uid": root.get("uid"),
            "stale": root.get("stale"), "callsign": contact.get("callsign") if contact is not None else None,
            "lat": float(point.get("lat")), "lon": float(point.get("lon")),
            "removes": link.get("uid") if link is not None else None,
            "color": int(color.get("argb")) if color is not None else None,
            "icon": icon.get("iconsetpath") if icon is not None else None,
        }
        with self.lock:
            self.events.append(event)

    def points(self):
        with self.lock:
            return [e for e in self.events if e["type"] == "b-m-p-s-m"]

    def removals(self):
        with self.lock:
            return [e["removes"] for e in self.events if e["type"] == "t-x-d-d"]

    def wait(self, predicate, timeout=10, what="event"):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if predicate(self):
                return
            time.sleep(0.1)
        raise AssertionError(f"{self.alias}: timed out waiting for {what}: {self.events}")

    def close(self):
        try:
            self.tls.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        self.tls.close()
        self.reader.join(timeout=5)


class Scenario(LocalMap):
    def __init__(self, *args, log, native=None):
        super().__init__(*args)
        self.log = log
        self.native = native

    def provision(self):
        self.setup()
        if self.native:
            ca_dir, client = self.native
            (self.dir / "trust.pem").write_text((self.dir / "ca.pem").read_text() + (ca_dir / "ca.pem").read_text())
            self.identities["native"] = self.operator(
                "device", "create", "--cert", str(ca_dir / "certs" / client / f"{client}.pem"))
        for channel in ("ops", "logistics", "intel"):
            self.operator("channel", "create", "--name", channel)
        for alias in ("coordinator", "viewer", "outsider", "other_sender", "late", "revoked"):
            self.device(alias)
        self.device("unregistered", registered=False)
        self.grant("coordinator", "ops", "both")
        self.grant("coordinator", "logistics", "send")
        self.grant("coordinator", "intel", "receive")
        for alias in ("viewer", "late", "revoked"):
            self.grant(alias, "ops", "receive")
        self.grant("outsider", "logistics", "receive")
        self.grant("other_sender", "ops", "both")
        if self.native:
            self.grant("native", "ops", "receive")

    def client(self, alias):
        context = super().client(alias)
        if self.native:
            context.load_verify_locations(self.native[0] / "ca.pem")
        return context

    def request(self, alias, method, path, body=None, origin=True, content_type="application/json"):
        connection = HTTPSConnection("localhost", self.map_port, context=self.client(alias), timeout=5)
        headers = {}
        if body is not None:
            headers["Content-Type"] = content_type
        if origin:
            headers["Origin"] = f"https://localhost:{self.map_port}" if origin is True else origin
        try:
            connection.request(method, path, body=None if body is None else json.dumps(body), headers=headers)
            response = connection.getresponse()
            data = response.read()
            return response.status, (json.loads(data) if data else None)
        finally:
            connection.close()

    def view(self, alias):
        status, body = self.request(alias, "GET", "/map/api/tracks", origin=False)
        assert status == 200, (alias, status)
        return body["sharing"]

    def visible(self, alias):
        return {p["name"]: p for p in self.view(alias)["points"]}


class Native:
    """Optional ATAK on an adb-attached phone, reached through adb reverse."""

    def __init__(self, evidence, log, enabled, pause=False):
        self.dir, self.log, self.enabled, self.pause = evidence / "atak", log, enabled, pause
        if enabled:
            self.dir.mkdir(parents=True, exist_ok=True)

    def adb(self, *args, output=False):
        result = subprocess.run(["adb", *args], check=True, capture_output=True)
        return result.stdout if output else None

    def restart(self, reason):
        if not self.enabled:
            return
        self.adb("shell", "am", "force-stop", ATAK)
        time.sleep(2)
        self.adb("shell", "monkey", "-p", ATAK, "-c", "android.intent.category.LAUNCHER", "1")
        self.log(f"ATAK restarted: {reason}")

    def stop(self, reason):
        if self.enabled:
            self.adb("shell", "am", "force-stop", ATAK)
            self.log(f"ATAK stopped: {reason}")

    def checkpoint(self, name, settle=20):
        if not self.enabled:
            return
        time.sleep(settle)
        if self.pause:
            # An operator inspects ATAK, then creates the continue file.
            proceed = self.dir / f"continue-{name}"
            self.log(f"ATAK checkpoint {name}: waiting for {proceed}")
            while not proceed.exists():
                time.sleep(0.5)
        (self.dir / f"{name}.png").write_bytes(self.adb("exec-out", "screencap", "-p", output=True))
        self.log(f"ATAK screenshot {name}.png")


def row(page, name):
    """The shared-point row whose name is exactly `name`."""
    return page.locator(".point-row", has=page.locator("strong").get_by_text(name, exact=True))


# Basemap tile requests in flight, per page, so screenshots wait for the map to draw.
TILES: dict[object, set[object]] = {}


def track_tiles(page):
    pending = TILES.setdefault(page, set())
    page.on("request", lambda r: "/map/basemap/" in r.url and pending.add(r))
    page.on("requestfinished", lambda r: pending.discard(r))
    page.on("requestfailed", lambda r: pending.discard(r))


def snap(page, path):
    """Screenshot a live snapshot (not a dropped poll's empty state) once tiles settle."""
    from playwright.sync_api import expect
    status = page.locator(".link-status")
    for _ in range(5):
        expect(status).to_have_text("Connected", timeout=10000)
        quiet, deadline = 0, time.time() + 15
        while quiet < 4 and time.time() < deadline:
            page.wait_for_timeout(250)
            quiet = quiet + 1 if not TILES.get(page) else 0
        if status.text_content() == "Connected":
            break
    page.screenshot(path=path)


def arm_pin(page, color):
    from playwright.sync_api import expect

    button = page.get_by_role("button", name="Share a point")
    button.click()
    choices = page.get_by_role("region", name="Spot Map colors")
    expect(choices.get_by_role("button")).to_have_text(["Red", "Blue", "Green", "Yellow", "White"])
    for choice in choices.get_by_role("button").all():
        bounds = choice.bounding_box()
        assert bounds["width"] >= 44 and bounds["height"] >= 44, bounds
    choices.get_by_role("button", name=color).click()
    expect(choices).to_have_count(0)
    expect(page.locator(".point-marker.draft")).to_have_count(0)


def drop_pin(page, color, x, y):
    from playwright.sync_api import expect

    page.mouse.click(x, y)
    pin = page.locator(".point-marker.draft")
    expect(pin.locator(".marker-label")).to_contain_text(f"{color} point ")
    expect(pin).to_have_css("position", "absolute")
    bounds = pin.bounding_box()
    assert bounds["width"] >= 44 and bounds["height"] >= 44, bounds
    inspector = page.get_by_role("region", name="Selected map point")
    expect(inspector.locator("strong")).to_contain_text(f"{color} point ")
    return inspector


def geometry(page):
    return page.evaluate("""() => {
        const rect = (selector) => document.querySelector(selector).getBoundingClientRect()
        const canvas = document.querySelector('.maplibregl-canvas')
        const {x, y, width, height} = rect('.maplibregl-canvas')
        const pin = rect('.draft .point-pin')
        const anchor = rect('.point-marker.draft')
        return {
            canvas: {x, y, width, height},
            framebuffer: [canvas.width, canvas.height],
            pixel_ratio: devicePixelRatio,
            tip: [pin.x + pin.width / 2, pin.bottom],
            anchor: [anchor.x + anchor.width / 2, anchor.bottom],
            tracks: Object.fromEntries(Array.from(document.querySelectorAll('.track-marker'), node => {
                const box = node.getBoundingClientRect()
                return [node.getAttribute('aria-label'), [box.x + box.width / 2, box.y + box.height / 2]]
            }))
        }
    }""")


def assert_pixel(actual, expected):
    assert all(abs(a - b) <= 1 for a, b in zip(actual, expected)), (actual, expected)


def resize_map(page, width, height):
    page.set_viewport_size({"width": width, "height": height})
    page.wait_for_function("""() => {
        const map = document.querySelector('#map')
        const canvas = map.querySelector('canvas')
        return canvas.style.width === map.clientWidth + 'px' &&
               canvas.style.height === map.clientHeight + 'px' &&
               canvas.width === Math.round(map.clientWidth * devicePixelRatio) &&
               canvas.height === Math.round(map.clientHeight * devicePixelRatio)
    }""")
    controls = page.get_by_role("group", name="Map tools").bounding_box()
    assert 0 <= controls["x"] and controls["x"] + controls["width"] <= width, controls


def check_placement(page, scenario, evidence):
    from playwright.sync_api import expect

    expect(page.locator(".track-marker")).to_have_count(3)
    # Let the first camera fit finish before taking the reference click.
    page.wait_for_timeout(500)
    page.mouse.click(830, 390)
    expect(page.locator(".point-marker.draft")).to_have_count(0)
    page.get_by_role("button", name="Share a point").click()
    snap(page, evidence / "0-spot-map-choices.png")
    page.get_by_role("button", name="Share a point").click()
    arm_pin(page, "Blue")
    draft = drop_pin(page, "Blue", 830, 390)
    coords = draft.locator(".pin-coordinates")
    before = geometry(page)
    for key in ("tip", "anchor"):
        assert_pixel(before[key], (830, 390))
    original_coords = coords.text_content()
    expect(draft.get_by_role("button", name="Share", exact=True)).to_be_disabled()
    assert scenario.visible("coordinator") == {}
    snap(page, evidence / "0-desktop-draft.png")

    resize_map(page, 600, 650)
    narrow = geometry(page)
    old, new = before["canvas"], narrow["canvas"]
    dx = new["x"] - old["x"] + (new["width"] - old["width"]) / 2
    dy = new["y"] - old["y"] + (new["height"] - old["height"]) / 2
    for key in ("tip", "anchor"):
        assert_pixel(narrow[key], (830 + dx, 390 + dy))
    assert len(narrow["tracks"]) == len(before["tracks"]) == 3
    for label, (x, y) in before["tracks"].items():
        assert_pixel(narrow["tracks"][label], (x + dx, y + dy))
    expect(coords).to_have_text(original_coords)
    snap(page, evidence / "0-resized-draft.png")

    x, y = narrow["anchor"]
    page.mouse.move(x, y - 16)
    page.mouse.down()
    page.mouse.move(x - 50, y + 14, steps=8)
    page.mouse.up()
    expect(coords).not_to_have_text(original_coords)
    moved = geometry(page)
    assert_pixel(moved["tip"], (x - 50, y + 30))
    draft.get_by_role("button", name="Discard").click()
    expect(page.locator(".point-marker.draft")).to_have_count(0)

    resize_map(page, 393, 650)
    arm_pin(page, "White")
    draft = drop_pin(page, "White", 270, 225)
    handheld = geometry(page)
    assert_pixel(handheld["tip"], (270, 225))
    assert len(handheld["tracks"]) == 3
    expect(draft.get_by_label("Expiry")).to_be_in_viewport()
    expect(draft.get_by_role("button", name="Share", exact=True)).to_be_in_viewport()
    expect(draft.get_by_role("button", name="Discard")).to_be_in_viewport()
    draft.get_by_role("button", name="Discard").click()
    assert scenario.visible("coordinator") == {}

    resize_map(page, 1200, 760)
    arm_pin(page, "Red")
    draft = drop_pin(page, "Red", 830, 390)
    restored = geometry(page)
    assert_pixel(restored["tip"], (830, 390))
    for label, center in before["tracks"].items():
        assert_pixel(restored["tracks"][label], center)

    long_channel = "a" * 64
    scenario.operator("channel", "create", "--name", long_channel)
    scenario.grant("coordinator", long_channel, "send")
    channels = draft.get_by_label("Channel")
    expect(channels.locator("option", has_text=long_channel)).to_have_count(1)
    channels.select_option(long_channel)
    share = draft.get_by_role("button", name=f"Share to {long_channel}")
    for width, height in ((1200, 760), (393, 650)):
        resize_map(page, width, height)
        expect(share).to_be_enabled()
        expect(draft.get_by_role("button", name="Discard")).to_be_in_viewport(ratio=1)
        bounds = share.bounding_box()
        rail = page.locator(".workspace-rail").bounding_box()
        assert rail["x"] <= bounds["x"] and bounds["x"] + bounds["width"] <= rail["x"] + rail["width"]
        assert rail["y"] <= bounds["y"] and bounds["y"] + bounds["height"] <= rail["y"] + rail["height"]
    scenario.grant("coordinator", long_channel, "none")
    expect(channels.locator("option:disabled", has_text=f"{long_channel} · No send access")).to_have_count(1)
    expect(channels).to_have_value(long_channel)
    expect(draft.get_by_role("button", name="Share", exact=True)).to_be_disabled()
    draft.get_by_role("button", name="Discard").click()
    resize_map(page, 1200, 760)

    page.get_by_role("button", name="Share a point").press("Enter")
    page.get_by_role("region", name="Spot Map colors").get_by_role("button", name="Red").press("Enter")
    expect(page.locator(".maplibregl-canvas")).to_be_focused()
    page.keyboard.press("Enter")
    pin = page.locator(".point-marker.draft")
    expect(pin).to_be_focused()
    keyboard_placement = geometry(page)
    canvas = keyboard_placement["canvas"]
    center = (canvas["x"] + canvas["width"] / 2, canvas["y"] + canvas["height"] / 2)
    assert_pixel(keyboard_placement["tip"], center)
    coordinates = draft.locator(".pin-coordinates")
    before_nudge = coordinates.text_content()
    page.keyboard.press("ArrowRight")
    expect(coordinates).not_to_have_text(before_nudge)
    keyboard_nudge = geometry(page)
    assert_pixel(keyboard_nudge["tip"], (center[0] + 8, center[1]))
    draft.get_by_role("button", name="Discard").click()
    return {"desktop": before, "resized": narrow, "dragged": moved, "handheld": handheld, "restored": restored,
            "keyboard_placement": keyboard_placement, "keyboard_nudge": keyboard_nudge}


def share_via_ui(page, name, color, x, y, lifetime, channel="ops", screenshot=None):
    from playwright.sync_api import expect

    arm_pin(page, color)
    draft = drop_pin(page, color, x, y)
    draft.get_by_role("button", name="Rename").click()
    draft.get_by_label("Name").fill(name)
    expect(page.locator(".draft .marker-label")).to_have_text(name)
    coordinates = tuple(map(float, draft.locator(".pin-coordinates").text_content().split(", ")))
    options = draft.get_by_label("Channel").locator("option").all_inner_texts()
    draft.get_by_label("Channel").select_option(channel)
    draft.get_by_label("Expires after").select_option(label=lifetime)
    expect(draft.get_by_role("button", name=f"Share to {channel}")).to_be_enabled()
    if screenshot:
        snap(page, screenshot)
    # Read the displayed expiry's timestamp and submit in one task.
    pending = []
    page.route("**/map/api/points", lambda route: pending.append(route), times=1)
    with page.expect_request("**/map/api/points"):
        shown = page.evaluate("""() => {
            const expiry = document.querySelector('.share-expiry .expiry-utc')
            document.querySelector('.share-submit').click()
            return { label: expiry.textContent, timestamp: expiry.dateTime }
        }""")
    sharing = draft.get_by_role("button", name="Sharing…")
    expect(sharing).to_be_disabled()
    expect(sharing).to_have_attribute("aria-busy", "true")
    pending.pop().continue_()
    expect(page.locator(".workspace-toasts")).to_have_text(f"Shared {name} on {channel}.")
    return shown, options, coordinates


def walkthrough(scenario, args, evidence, log, native):
    from playwright.sync_api import expect, sync_playwright

    results = {"cases": {}}
    cases = results["cases"]
    origin = f"https://localhost:{scenario.map_port}"
    os.environ["NODE_EXTRA_CA_CERTS"] = str(scenario.trust)
    streams = {}

    def connect(alias):
        streams[alias] = CotStream(scenario, alias, log)
        return streams[alias]

    publish(scenario.client("other_sender"), scenario.cot_port, [
        marker(uid, label, lat, lon, ttl=120) for uid, label, lat, lon in TRACKS
    ])
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel=args.browser_channel)
        results["browser"] = f"{args.browser_channel} {browser.version}"
        pages, console, unavailable, polls = {}, [], [], []
        for alias in ("coordinator", "viewer", "outsider"):
            context = browser.new_context(viewport={"width": 1200, "height": 760}, client_certificates=[{
                "origin": origin, "certPath": str(scenario.dir / f"{alias}.pem"),
                "keyPath": str(scenario.dir / f"{alias}.key")}])
            # Match only external URLs in Playwright's driver so same-origin polls
            # and tiles are never paused behind Python's synchronous event loop.
            context.route(re.compile(rf"^(?!{re.escape(origin)}/)"),
                          lambda route: route.abort("internetdisconnected"))
            page = context.new_page()
            # Polls refused while the server restarts are expected. Record any 503
            # responses and failed tracks polls in walkthrough.json; every other
            # console error fails the walkthrough.
            track_tiles(page)
            page.on("requestfailed", lambda r, a=alias: r.url.endswith("/map/api/tracks")
                    and polls.append(f"{stamp()} {a}: {r.failure}"))
            page.on("response", lambda r, a=alias: r.status == 503
                    and unavailable.append(f"{stamp()} {a}: {r.url.removeprefix(origin)}"))
            page.on("console", lambda m, a=alias: m.type == "error" and "net::ERR_" not in m.text
                    and not m.location.get("url", "").endswith("/favicon.ico")
                    and "status of 503" not in m.text
                    and not ("(503)" in m.text and "/map/basemap/" in m.text)
                    and console.append(f"{a}: {m.text}"))
            assert page.goto(origin + "/map/").status == 200
            expect(page.locator(".link-status")).to_have_text("Connected")
            pages[alias] = page
        coordinator, viewer, outsider = pages["coordinator"], pages["viewer"], pages["outsider"]

        for page in (viewer, outsider):
            expect(page.get_by_role("button", name="Share a point")).to_have_count(0)

        cases["placement"] = check_placement(coordinator, scenario, evidence)
        log("Draft and three track markers followed the resized map; drag and a fresh narrow click landed on pixel")
        if args.placement_only:
            assert not console, console
            return results

        for alias in ("viewer", "outsider", "revoked", "other_sender"):
            connect(alias)
        native.restart("connect to Rusty TAK before sharing")
        native.checkpoint("0-connected", settle=15)
        time.sleep(3)

        # Share: expiry visible before sharing, exactly one channel with send access.
        created = {}
        for index, (name, (color, argb, label, lifetime)) in enumerate(POINTS.items()):
            shown, options, coordinates = share_via_ui(
                coordinator, name, color, 830 + 35 * index, 390 + 34 * index, label,
                screenshot=evidence / "1-share-draft.png" if name == "RALLY" else None,
            )
            point = scenario.visible("coordinator")[name]
            assert point["color"] == argb, point
            assert tuple(round(point[key], 6) for key in ("latitude", "longitude")) == coordinates
            assert shown["label"].endswith(" UTC") and shown["timestamp"] not in shown["label"], shown
            assert abs(point["expiresAt"] - epoch(shown["timestamp"])) < 1e-6, (shown, point)
            # The form shows (and submits) an expiry from the last 1 s poll, so the
            # stored lifetime may trail the preset by a few seconds, never exceed it.
            assert lifetime - 5 < point["expiresAt"] - point["createdAt"] <= lifetime + 1, point
            created[name] = point
            log(f"Shared {name} on ops from the browser; shown expiry {shown['label']}")
        cases["share"] = {
            "channel_choices": options,
            "points": {n: {k: p[k] for k in ("uid", "latitude", "longitude", "channel", "color", "createdAt", "expiresAt")}
                       for n, p in created.items()},
        }
        assert options == ["Choose one channel", "logistics", "ops"], options
        uids = {n: p["uid"] for n, p in created.items()}

        viewer_stream = streams["viewer"]
        viewer_stream.wait(lambda s: {p["uid"] for p in s.points()} >= set(uids.values()), what="three points")
        live = {p["callsign"]: p for p in viewer_stream.points()}
        for name, point in created.items():
            event = live[name]
            assert (event["lat"], event["lon"]) == (round(point["latitude"], 6), round(point["longitude"], 6))
            assert event["color"] == point["color"]
            assert event["icon"] == f"COT_MAPPING_SPOTMAP/b-m-p-s-m/{point['color']}"
            assert abs(epoch(event["stale"]) - point["expiresAt"]) < 1e-3, (event, point)
        for alias in ("viewer", "coordinator"):
            assert set(scenario.visible(alias)) == set(POINTS), alias
        viewer.get_by_role("button", name="Shared points", exact=True).click()
        outsider.get_by_role("button", name="Shared points", exact=True).click()
        expect(viewer.locator(".point-row")).to_have_count(3)
        for name in POINTS:
            expect(row(viewer, name)).to_contain_text("ops")
            expiry = row(viewer, name).locator("time")
            assert abs(epoch(expiry.get_attribute("datetime")) - created[name]["expiresAt"]) < 1e-6
            assert expiry.get_attribute("datetime") not in expiry.inner_text()
            expect(viewer.get_by_role("button", name=f"Shared point {name} on ops")).to_have_attribute(
                "data-spot", f"spot-{POINTS[name][0].lower()}"
            )
        viewer.get_by_role("button", name="Shared point RALLY on ops").click()
        point_details = viewer.get_by_role("region", name="Selected shared point")
        expect(point_details).to_contain_text("RALLY")
        expect(point_details).to_contain_text("UTC")
        expect(point_details.get_by_role("button", name="Withdraw RALLY")).to_have_count(0)
        point_details.get_by_role("button", name="Close").click()
        time.sleep(2)
        assert streams["outsider"].events == [], streams["outsider"].events
        assert scenario.visible("outsider") == {}
        expect(outsider.get_by_text("No active shared points")).to_be_visible()
        coordinator.wait_for_timeout(1000)
        snap(coordinator, evidence / "2-coordinator-shared.png")
        snap(viewer, evidence / "3-viewer.png")
        snap(outsider, evidence / "4-outsider.png")
        cases["share"].update({
            "viewer_stream": {n: {k: live[n][k] for k in ("uid", "lat", "lon", "color", "icon", "stale", "received")} for n in POINTS},
            "viewer_browser": sorted(scenario.visible("viewer")),
            "outsider_browser": [], "outsider_stream_events": 0,
        })
        native.checkpoint("1-shared")
        log("Viewer received all three points in the browser and stream; outsider saw none")

        # Denied requests.
        denied = {}
        base = {"name": "DENIED", "latitude": 34.99, "longitude": -109.98, "expiresAt": time.time() + 600}
        denied["receive_only_channel"] = scenario.request("coordinator", "POST", "/map/api/points", {**base, "channel": "intel"})
        denied["two_channels"] = scenario.request("coordinator", "POST", "/map/api/points", {**base, "channel": ["ops", "logistics"]})
        denied["unsupported_color"] = scenario.request(
            "coordinator", "POST", "/map/api/points", {**base, "channel": "ops", "color": 42}
        )
        denied["no_channel"] = scenario.request("coordinator", "POST", "/map/api/points", base)
        denied["viewer_without_send"] = scenario.request("viewer", "POST", "/map/api/points", {**base, "channel": "ops"})
        denied["expiry_too_short"] = scenario.request("coordinator", "POST", "/map/api/points", {**base, "channel": "ops", "expiresAt": time.time() + 10})
        denied["cross_origin"] = scenario.request("coordinator", "POST", "/map/api/points", {**base, "channel": "ops"}, origin="https://attacker.example")
        denied["form_content_type"] = scenario.request("coordinator", "POST", "/map/api/points", {**base, "channel": "ops"}, content_type="text/plain")
        denied["unregistered"] = scenario.request("unregistered", "POST", "/map/api/points", {**base, "channel": "ops"})
        withdraw = f"/map/api/points/{uids['WITHDRAW']}/withdraw"
        denied["withdraw_by_other_sender"] = scenario.request("other_sender", "POST", withdraw, {})
        denied["withdraw_by_outsider"] = scenario.request("outsider", "POST", withdraw, {})
        expected = {"receive_only_channel": 403, "two_channels": 400, "no_channel": 400, "unsupported_color": 400, "viewer_without_send": 403,
                    "expiry_too_short": 400, "cross_origin": 403, "form_content_type": 403, "unregistered": 403,
                    "withdraw_by_other_sender": 403, "withdraw_by_outsider": 404}
        assert {k: v[0] for k, v in denied.items()} == expected, denied
        assert len(scenario.view("coordinator")["points"]) == 3
        cases["denied"] = {k: {"status": v[0], "body": v[1]} for k, v in denied.items()}
        log("Denied creates and withdrawals refused; still three points")

        # Reconnect while active, and revocation while disconnected.
        streams["revoked"].close()
        scenario.grant("revoked", "ops", "none")
        connect("revoked")
        viewer_stream.close()
        viewer_stream = connect("viewer")
        viewer_stream.wait(lambda s: {p["uid"] for p in s.points()} == set(uids.values()), what="replay")
        time.sleep(2)
        assert streams["revoked"].events == [], streams["revoked"].events
        assert scenario.visible("revoked") == {}
        cases["reconnect"] = {"viewer_replayed": sorted(p["callsign"] for p in viewer_stream.points()),
                              "revoked_while_disconnected_events": 0, "revoked_browser": []}
        log("Reconnected viewer recovered all three; viewer revoked while disconnected got nothing")

        # Creator loses send access: cannot withdraw, and the browser says so.
        row(coordinator, "WITHDRAW").click()
        details = coordinator.get_by_role("region", name="Selected shared point")
        expect(details).to_contain_text("WITHDRAW")
        scenario.grant("coordinator", "ops", "receive")
        expect(details).to_contain_text("Send access to ops is needed to withdraw")
        expect(coordinator.get_by_role("button", name="Withdraw WITHDRAW")).to_have_count(0)
        lost = scenario.request("coordinator", "POST", withdraw, {})
        assert lost[0] == 403, lost
        snap(coordinator, evidence / "5-creator-without-send.png")
        scenario.grant("coordinator", "ops", "both")
        cases["withdraw_denied_creator_without_send"] = {"status": lost[0], "body": lost[1]}

        # Withdraw early, by the creator with send access.
        coordinator.get_by_role("button", name="Withdraw WITHDRAW").click()
        confirm = coordinator.get_by_role("button", name="Confirm withdrawal of WITHDRAW")
        expect(confirm).to_be_visible()
        details.get_by_role("button", name="Cancel").click()
        expect(confirm).to_have_count(0)
        assert "WITHDRAW" in scenario.visible("viewer")
        coordinator.get_by_role("button", name="Withdraw WITHDRAW").click()
        status, stale_snapshot = scenario.request("coordinator", "GET", "/map/api/tracks", origin=False)
        assert status == 200 and any(p["uid"] == uids["WITHDRAW"] for p in stale_snapshot["sharing"]["points"])
        # Hold one response at the fetch boundary so browser network timeouts do
        # not consume the stale result before the withdrawal completes.
        coordinator.evaluate("""() => {
            const fetch = window.fetch;
            window.fetch = (input, init) => {
                if (input !== "/map/api/tracks") return fetch(input, init);
                window.fetch = fetch;
                return new Promise(resolve => {
                    window.releaseMapPoll = snapshot => {
                        delete window.releaseMapPoll;
                        resolve(Response.json(snapshot));
                    };
                });
            };
        }""")
        coordinator.wait_for_function("() => typeof window.releaseMapPoll === 'function'")
        pending = []
        coordinator.route("**/map/api/points/*/withdraw", lambda route: pending.append(route), times=1)
        with coordinator.expect_request("**/map/api/points/*/withdraw"):
            confirm.click()
        withdrawing = details.get_by_role("button", name="Withdrawing WITHDRAW")
        expect(withdrawing).to_be_disabled()
        expect(withdrawing).to_have_attribute("aria-busy", "true")
        pending.pop().continue_()
        expect(coordinator.locator(".workspace-toasts")).to_have_text("Withdrew WITHDRAW.")
        withdrawn_at = now()
        assert row(coordinator, "WITHDRAW").count() == 0, "The point remained visible after withdrawal succeeded"
        assert details.count() == 0, "The withdrawn point's inspector was still open"
        coordinator.evaluate("snapshot => window.releaseMapPoll(snapshot)", stale_snapshot)
        coordinator.wait_for_timeout(200)
        assert row(coordinator, "WITHDRAW").count() == 0, "An older snapshot restored the withdrawn point"
        assert coordinator.get_by_role("button", name="Shared point WITHDRAW on ops").count() == 0
        viewer_stream.wait(lambda s: uids["WITHDRAW"] in s.removals(), what="WITHDRAW removal")
        for stream in (viewer_stream, streams["other_sender"]):
            stream.wait(lambda s: uids["WITHDRAW"] in s.removals(), what="WITHDRAW removal")
        expect(row(viewer, "WITHDRAW")).to_have_count(0)
        assert "WITHDRAW" not in scenario.visible("viewer")
        again = scenario.request("coordinator", "POST", withdraw, {})
        assert again[0] == 409, again
        snap(viewer, evidence / "6-viewer-after-withdraw.png")
        expect(coordinator.locator(".workspace-toasts")).to_have_text("", timeout=6500)
        cases["withdraw"] = {"withdrawn": stamp(withdrawn_at), "repeat_status": again[0],
                             "removal_received": [e["received"] for e in viewer_stream.events
                                                  if e["removes"] == uids["WITHDRAW"]]}
        native.checkpoint("2-withdrawn")
        log("Creator withdrew WITHDRAW; viewers received the removal")

        # Restart: active points come back with their original expiry.
        for stream in list(streams.values()):
            stream.close()
        scenario.restart()
        expect(viewer.locator(".link-status")).to_have_text("Connected", timeout=15000)
        viewer_stream = connect("viewer")
        viewer_stream.wait(lambda s: len(s.points()) == 2 and uids["WITHDRAW"] in s.removals(), what="replay after restart")
        after = {p["callsign"]: p for p in viewer_stream.points()}
        assert set(after) == {"EXPIRE", "RALLY"}, after
        for name in after:
            assert abs(epoch(after[name]["stale"]) - created[name]["expiresAt"]) < 1e-3
            assert after[name]["color"] == created[name]["color"]
            assert after[name]["icon"] == live[name]["icon"]
            visible = scenario.visible("viewer")[name]
            assert (visible["expiresAt"], visible["color"]) == (created[name]["expiresAt"], created[name]["color"])
        expect(viewer.locator(".point-row")).to_have_count(2)
        cases["restart"] = {"replayed": {n: after[n]["stale"] for n in after},
                            "removals_replayed": viewer_stream.removals(),
                            "browser": sorted(scenario.visible("viewer"))}
        native.checkpoint("3-after-restart", settle=30)
        log("After restart, EXPIRE and RALLY recovered with original expiry; WITHDRAW stayed withdrawn")

        # Expire.
        expire_at = created["EXPIRE"]["expiresAt"]
        viewer.wait_for_timeout(max(0, (expire_at - time.time() - 3)) * 1000)
        assert "EXPIRE" in scenario.visible("viewer")
        viewer_stream.wait(lambda s: uids["EXPIRE"] in s.removals(), timeout=15, what="EXPIRE removal")
        removal = next(e for e in viewer_stream.events if e["removes"] == uids["EXPIRE"])
        expect(row(viewer, "EXPIRE")).to_have_count(0, timeout=3000)
        browser_gone = time.time()
        assert "EXPIRE" not in scenario.visible("viewer")
        snap(viewer, evidence / "7-viewer-after-expiry.png")
        cases["expire"] = {"stated_expiry": datetime.fromtimestamp(expire_at, timezone.utc).isoformat(),
                           "removal_received": removal["received"],
                           "removal_delay_s": round(epoch(removal["received"]) - expire_at, 3),
                           "browser_row_gone_by_s": round(browser_gone - expire_at, 3)}
        log(f"EXPIRE removal arrived {cases['expire']['removal_delay_s']} s after its stated expiry")
        native.checkpoint("4-expired", settle=5)

        # Late join, more than five minutes after publication.
        join_at = created["RALLY"]["createdAt"] + LATE_JOIN
        time.sleep(max(0, join_at - time.time()))
        late = connect("late")
        late.wait(lambda s: len(s.points()) >= 1 and len(s.removals()) >= 2, what="late join replay")
        time.sleep(1)
        assert [p["callsign"] for p in late.points()] == ["RALLY"], late.points()
        cases["late_join"] = {"joined_after_publication_s": round(time.time() - created["RALLY"]["createdAt"], 1),
                              "points": [p["callsign"] for p in late.points()],
                              "removals": late.removals()}
        native.restart("reconnect more than five minutes after publication")
        native.checkpoint("5-late-reconnect", settle=30)
        log("Late joiner received RALLY only")

        # Restart and reconnect after expiry and withdrawal do not restore either.
        for stream in list(streams.values()):
            stream.close()
        scenario.restart()
        expect(viewer.locator(".link-status")).to_have_text("Connected", timeout=15000)
        viewer_stream = connect("viewer")
        viewer_stream.wait(lambda s: len(s.points()) >= 1 and len(s.removals()) >= 2, what="replay after second restart")
        time.sleep(1)
        assert [p["callsign"] for p in viewer_stream.points()] == ["RALLY"], viewer_stream.points()
        assert set(scenario.visible("viewer")) == {"RALLY"}
        expect(viewer.locator(".point-row")).to_have_count(1)
        snap(viewer, evidence / "8-viewer-after-second-restart.png")
        cases["restart_after_end"] = {"points": [p["callsign"] for p in viewer_stream.points()],
                                      "removals": viewer_stream.removals(),
                                      "store": scenario.command(scenario.binary, "point", "list", "--store", "points.sqlite").splitlines()}
        native.checkpoint("6-after-second-restart", settle=30)
        log("After a second restart only RALLY is active")

        # Native client whose receive access is revoked while disconnected.
        if native.enabled:
            native.stop("disconnect before revocation")
            scenario.grant("native", "ops", "none")
            native.restart("reconnect after receive revoked")
            native.checkpoint("7-native-revoked", settle=30)
            scenario.grant("native", "ops", "receive")
            native.restart("reconnect after receive restored")
            native.checkpoint("8-native-restored", settle=30)

        cases["console_errors"] = console
        cases["unavailable_responses"] = unavailable
        cases["failed_track_polls"] = polls
        assert not console, console
        for stream in list(streams.values()):
            stream.close()
        browser.close()
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("binary", type=lambda path: Path(path).resolve())
    parser.add_argument("--evidence", required=True, type=Path)
    parser.add_argument("--placement-only", action="store_true", help="Check map placement and live resize, then stop")
    parser.add_argument("--basemap", type=lambda path: Path(path).resolve())
    parser.add_argument("--browser-channel", default="chrome")
    parser.add_argument("--openssl", default=shutil.which("openssl") or "openssl")
    parser.add_argument("--native-ca-dir", type=lambda path: Path(path).resolve())
    parser.add_argument("--native-client")
    parser.add_argument("--cot-port", type=int, default=0)
    parser.add_argument("--adb", action="store_true", help="Restart ATAK and take screenshots at checkpoints")
    parser.add_argument("--pause", action="store_true",
                        help="At each ATAK checkpoint, wait for OUT_DIR/atak/continue-NAME before continuing")
    args = parser.parse_args()
    if bool(args.native_ca_dir) != bool(args.native_client) or (args.adb and not args.native_client):
        parser.error("--native-ca-dir and --native-client go together; --adb needs both")
    if not (HERE / "dist" / "index.html").is_file():
        parser.error("build the browser map first with pnpm build")
    args.evidence.mkdir(parents=True, exist_ok=True)
    lines = []

    def log(message):
        line = f"{stamp()} {message}"
        lines.append(line)
        print(line, flush=True)

    native = Native(args.evidence, log, args.adb, args.pause)
    with TemporaryDirectory(prefix="rusty-tak-rt28j-") as path:
        native_identity = (args.native_ca_dir, args.native_client) if args.native_client else None
        scenario = Scenario(Path(path), args.binary, args.openssl, HERE / "dist", log=log, native=native_identity)
        scenario.provision()
        options = dict(basemap=args.basemap, points="points.sqlite",
                       cot_port=args.cot_port or free_port(), map_port=free_port())
        if native_identity:
            certs = args.native_ca_dir / "certs" / "localhost"
            options.update(server=(certs / "localhost.pem", certs / "localhost.nopass.key"), client_ca="trust.pem")
            scenario.trust = args.native_ca_dir / "ca.pem"
        else:
            scenario.trust = scenario.dir / "ca.pem"
        scenario.start(**options)
        log(f"Rusty TAK on CoT 127.0.0.1:{scenario.cot_port}, map https://localhost:{scenario.map_port}/map/")
        try:
            results = walkthrough(scenario, args, args.evidence, log, native)
        finally:
            scenario.stop()
            (args.evidence / "server.log").write_text(
                "\n".join(line for line in (scenario.dir / "server.log").read_text().splitlines()
                          if "shared_point" in line or "point_store" in line) + "\n")
    results["log"] = lines
    (args.evidence / "walkthrough.json").write_text(json.dumps(results, indent=2, default=str) + "\n")
    print("Walkthrough passed")


if __name__ == "__main__":
    main()
