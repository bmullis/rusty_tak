#!/usr/bin/env python3
"""Exercise synthetic map objects on disposable loopback HTTPS and CoT listeners."""

import argparse
from datetime import timedelta
import json
from math import log, radians, tan, pi
import os
from pathlib import Path
import socket
from tempfile import TemporaryDirectory
import time
import xml.etree.ElementTree as ET

from demo import marker, publish
from shared_points import CotStream, Scenario, epoch, now, stamp

HERE = Path(__file__).resolve().parent
FIXTURES = HERE.parents[1] / "docs/evidence/browser-map-sharing/fixtures.json"
OBJECTS = "/map/api/objects"
REFERENCE_TRACKS = [
    ("atlas-west", "ATLAS NW", 35.007, -110.010),
    ("atlas-east", "ATLAS SE", 34.992, -109.990),
]


class ObjectStream(CotStream):
    def record(self, frame):
        root = ET.fromstring(frame)
        with self.lock:
            self.events.append(root)

    def frame(self, uid):
        with self.lock:
            return next((e for e in self.events if e.get("uid") == uid), None)

    def object_ids(self):
        with self.lock:
            return [e.get("uid") for e in self.events if e.get("uid").startswith("rt-map-object-")]


def reference_frame(fixture, uid=None):
    """Minimal synthetic CoT derived from the ATAK 5.5.1.8 importers."""
    uid = uid or f"atlas-reference-{fixture['kind']}"
    created = now()
    event = ET.Element("event", version="2.0", uid=uid, type=fixture["cotType"],
                       time=stamp(created).replace("+00:00", "Z"),
                       start=stamp(created).replace("+00:00", "Z"),
                       stale=stamp(created + timedelta(minutes=5)).replace("+00:00", "Z"), how="h-e")
    vertices = fixture["vertices"]
    anchor = vertices[0]
    if fixture["kind"] == "polygon":
        anchor = {key: sum(v[key] for v in vertices) / len(vertices) for key in ("latitude", "longitude")}
    ET.SubElement(event, "point", lat=str(anchor["latitude"]), lon=str(anchor["longitude"]),
                  hae="9999999.0", ce="9999999.0", le="9999999.0")
    detail = ET.SubElement(event, "detail")
    ET.SubElement(detail, "contact", callsign=fixture["name"])
    for i, vertex in enumerate(vertices + vertices[:1] if fixture["kind"] == "polygon" else vertices):
        point = f"{vertex['latitude']:.6f},{vertex['longitude']:.6f}"
        if fixture["kind"] == "polygon":
            ET.SubElement(detail, "link", point=point)
        elif fixture["kind"] == "route":
            ET.SubElement(detail, "link", point=point, type="b-m-p-w", uid=f"{uid}.{i + 1}",
                          callsign=f"WP {i + 1}", remarks="", relation="c")
    if fixture["kind"] == "polygon":
        ET.SubElement(detail, "strokeColor", value="-13447937")
        ET.SubElement(detail, "fillColor", value="1077079295")
        ET.SubElement(detail, "strokeWeight", value="3.0")
    elif fixture["kind"] == "route":
        ET.SubElement(detail, "link_attr", color="-12090369", type="On Foot", method="Walking",
                      stroke="3", prefix="WP")
    return event


def track_center(page, label):
    box = page.get_by_role("button", name=f"Select {label} on map", exact=True).bounding_box()
    return box["x"] + box["width"] / 2, box["y"] + box["height"] / 2


def click_vertices(page, vertices):
    """Project fixture locations from two visible references on the north-up map."""
    def mercator(latitude):
        return log(tan(pi / 4 + radians(latitude) / 2))

    west, east = REFERENCE_TRACKS
    x0, y0 = track_center(page, west[1])
    x1, y1 = track_center(page, east[1])
    for vertex in vertices:
        x = x0 + (x1 - x0) * (vertex["longitude"] - west[3]) / (east[3] - west[3])
        y = y0 + (y1 - y0) * (mercator(vertex["latitude"]) - mercator(west[2])) / (
            mercator(east[2]) - mercator(west[2]))
        page.mouse.click(x, y)


def row(page, name):
    return page.locator(".object-row", has=page.get_by_text(name, exact=True))


def share(page, scenario, fixture, evidence):
    from playwright.sync_api import expect

    name, kind, vertices = (fixture[key] for key in ("name", "kind", "vertices"))
    page.get_by_role("button", name="Fit to map items").click()
    page.wait_for_timeout(500)
    page.get_by_role("button", name="Share an object").click()
    page.get_by_role("button", name=kind.capitalize(), exact=True).click()
    draft = page.get_by_role("region", name=f"Draft {kind}")
    click_vertices(page, vertices)
    if kind == "polygon":
        draft.get_by_role("button", name="Undo last vertex").click()
        click_vertices(page, vertices[-1:])
    draft.get_by_role("button", name="Rename").click()
    draft.get_by_label("Name").fill(name)
    channels = draft.get_by_label("Channel")
    expect(channels.locator("option")).to_have_text(["Choose one channel", "logistics", "ops"])
    channels.select_option("ops")
    if evidence:
        page.screenshot(path=evidence / f"draft-{kind}.png")
    with page.expect_response(lambda response: response.url.endswith(OBJECTS) and response.request.method == "POST") as response:
        expiry = page.evaluate("""() => {
            const expiry = document.querySelector('.share-expiry .expiry-utc').dateTime
            document.querySelector('.share-submit').click()
            return expiry
        }""")
    reply = response.value
    assert reply.status == 201, reply.text()
    item = next(item for item in view(scenario, "coordinator") if item["name"] == name)
    assert epoch(expiry) == item["expiresAt"]
    expect(row(page, name)).to_be_visible()
    submitted = reply.request.post_data_json
    assert submitted["channel"] == "ops" and submitted["kind"] == kind
    assert len(submitted["vertices"]) == len(vertices)
    for placed, expected in zip(submitted["vertices"], vertices):
        assert all(abs(placed[axis] - expected[axis]) < 0.00012 for axis in expected), (placed, expected)
    return item["uid"]


def view(scenario, alias):
    return scenario.view(alias)["objects"]


def browser_run(scenario, fixtures, args, evidence):
    from playwright.sync_api import expect, sync_playwright

    map_port = scenario.map_port
    origin = f"https://localhost:{map_port}"
    os.environ["NODE_EXTRA_CA_CERTS"] = str(scenario.dir / "ca.pem")
    streams = {alias: ObjectStream(scenario, alias, None) for alias in ("viewer", "outsider", "revoked")}
    errors = []
    try:
        publish(scenario.client("other_sender"), scenario.cot_port, [
            marker(uid, name, lat, lon, ttl=300) for uid, name, lat, lon in REFERENCE_TRACKS
        ])
        with sync_playwright() as playwright:
            browser = playwright.chromium.launch(channel=args.browser_channel)
            pages = {}
            for alias in ("coordinator", "viewer", "outsider"):
                context = browser.new_context(viewport={"width": 1200, "height": 760}, client_certificates=[{
                    "origin": origin, "certPath": str(scenario.dir / f"{alias}.pem"),
                    "keyPath": str(scenario.dir / f"{alias}.key")
                }])
                context.route("**/*", lambda route: route.continue_() if route.request.url.startswith(origin + "/")
                              else route.abort("internetdisconnected"))
                page = context.new_page()
                page.on("pageerror", lambda error: errors.append(str(error)))
                assert page.goto(origin + "/map/").status == 200
                expect(page.locator(".link-status")).to_have_text("Connected")
                pages[alias] = page
            author, viewer, outsider = (pages[key] for key in ("coordinator", "viewer", "outsider"))
            for page in (viewer, outsider):
                expect(page.get_by_role("button", name="Share an object")).to_have_count(0)
                page.get_by_role("button", name="Shared objects").click()
            expect(author.locator(".track-marker")).to_have_count(2)
            created = {}
            frames = {}
            for fixture in fixtures:
                uid = share(author, scenario, fixture, evidence)
                name, kind = fixture["name"], fixture["kind"]
                streams["viewer"].wait(lambda stream: stream.frame(uid) is not None, what=name)
                event = streams["viewer"].frame(uid)
                item = next(item for item in view(scenario, "viewer") if item["uid"] == uid)
                assert event.get("type") == fixture["cotType"]
                assert event.find("detail/contact").get("callsign") == name
                assert epoch(event.get("stale")) == item["expiresAt"]
                wire_vertices = [link.get("point") for link in event.findall("detail/link")]
                if kind == "polygon":
                    assert wire_vertices[0] == wire_vertices[-1]
                    wire_vertices.pop()
                if kind == "location":
                    point = event.find("point")
                    wire_vertices = [f"{point.get('lat')},{point.get('lon')}"]
                assert [(float(v.split(",")[0]), float(v.split(",")[1])) for v in wire_vertices] == [
                    (v["latitude"], v["longitude"]) for v in item["geometry"]["vertices"]
                ]
                expect(row(viewer, name)).to_be_visible()
                row(viewer, name).click()
                inspector = viewer.get_by_role("region", name=f"Selected shared {kind}")
                expect(inspector.get_by_role("heading")).to_have_text(name)
                expect(inspector.get_by_role("button", name=f"Withdraw {name}")).to_have_count(0)
                viewer.get_by_role("button", name="Close").click()
                viewer.get_by_role("button", name=f"{kind.capitalize()} {name} on ops").click()
                expect(inspector).to_be_visible()
                expect(row(outsider, name)).to_have_count(0)
                created[kind] = item
                frames[kind] = ET.tostring(event, encoding="unicode")
            assert view(scenario, "outsider") == []
            expect(outsider.get_by_text("No active shared objects")).to_be_visible()
            if evidence:
                viewer.get_by_role("button", name="Fit to map items").click()
                viewer.wait_for_timeout(500)
                viewer.screenshot(path=evidence / "browser-authorized.png")
                outsider.screenshot(path=evidence / "browser-outsider.png")
            assert not streams["outsider"].object_ids()
            assert not errors, errors
            results = {"browser": f"{args.browser_channel} {browser.version}", "objects": created, "wire": frames}
            browser.close()
            return results
    finally:
        for stream in streams.values():
            stream.close()


def send_cot(scenario, alias, frames):
    heartbeat = marker("atlas-heartbeat", "ATLAS", 35, -110, ttl=30).replace('type="a-f-G"', 'type="t-x-c-t"').encode()
    with socket.create_connection(("127.0.0.1", scenario.cot_port), timeout=5) as raw:
        with scenario.client(alias).wrap_socket(raw, server_hostname="localhost") as tls:
            tls.sendall(b"".join(frames) + heartbeat)
            with tls.makefile("rb") as echo:
                assert echo.read(len(heartbeat)) == heartbeat


def raw_run(scenario, fixtures):
    viewer = ObjectStream(scenario, "viewer", None)
    outsider = ObjectStream(scenario, "outsider", None)
    try:
        frames = [ET.tostring(reference_frame(fixture), encoding="utf-8") for fixture in fixtures]
        roots = list(map(ET.fromstring, frames))
        send_cot(scenario, "other_sender", frames)
        for root in roots:
            uid = root.get("uid")
            viewer.wait(lambda stream: stream.frame(uid) is not None, what=uid)
            assert ET.tostring(viewer.frame(uid)) == ET.tostring(root)
            assert outsider.frame(uid) is None
        return {"referenceFramesThroughRustyTAK": [frame.decode() for frame in frames]}
    finally:
        viewer.close()
        outsider.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--openssl", default="openssl")
    parser.add_argument("--browser-channel", default="chrome")
    parser.add_argument("--evidence", type=Path)
    parser.add_argument("--raw-only", action="store_true")
    parser.add_argument("--kind", action="append", choices=["polygon", "route", "location"])
    args = parser.parse_args()
    fixtures = [f for f in json.loads(FIXTURES.read_text()) if not args.kind or f["kind"] in args.kind]
    evidence = args.evidence and args.evidence.resolve()
    if evidence:
        evidence.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix="rustytak-map-shares-") as directory:
        scenario = Scenario(Path(directory), args.binary.resolve(), args.openssl, HERE / "dist", log=print)
        scenario.provision()
        scenario.start(points=None if args.raw_only else "points.sqlite")
        try:
            result = raw_run(scenario, fixtures)
            if not args.raw_only:
                result.update(browser_run(scenario, fixtures, args, evidence))
        finally:
            scenario.stop()
    if evidence:
        (evidence / ("raw-reference.json" if args.raw_only else "walkthrough.json")).write_text(
            json.dumps(result, indent=2) + "\n")
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
