#!/usr/bin/env python3
"""Exercise synthetic map objects on disposable loopback HTTPS and CoT listeners."""

import argparse
from datetime import timedelta
import json
from math import log, radians, tan, pi
import os
from pathlib import Path
import socket
import sqlite3
from tempfile import TemporaryDirectory
import time
import xml.etree.ElementTree as ET

from demo import marker
from shared_points import CotStream, Scenario, epoch, free_port, now, stamp

HERE = Path(__file__).resolve().parent
FIXTURES = HERE.parents[1] / "docs/evidence/browser-map-sharing/fixtures.json"
OBJECTS = "/map/api/objects"
REFERENCE_TRACKS = [
    ("atlas-west", "ATLAS NW", 35.007, -110.010),
    ("atlas-east", "ATLAS SE", 34.992, -109.990),
]


class ObjectStream(CotStream):
    def __init__(self, scenario, alias):
        self.raw = {}
        super().__init__(scenario, alias, None)

    def record(self, frame):
        root = ET.fromstring(frame)
        with self.lock:
            self.raw[root.get("uid")] = frame
            self.events.append(root)

    def frame(self, uid):
        with self.lock:
            return next((e for e in self.events if e.get("uid") == uid), None)

    def frames(self, uid):
        with self.lock:
            return [event for event in self.events if event.get("uid") == uid]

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
    if kind != "location":
        label = "vertex" if kind == "polygon" else "waypoint"
        draft.get_by_role("button", name=f"Undo last {label}").click()
        click_vertices(page, vertices[-1:])
    else:
        click_vertices(page, [{"latitude": vertices[0]["latitude"] + 0.0004, "longitude": vertices[0]["longitude"]}])
        click_vertices(page, vertices)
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


def object_request(fixture, **changes):
    return {
        "kind": fixture["kind"], "name": fixture["name"], "vertices": fixture["vertices"],
        "expiresAt": time.time() + 3600, "channel": "ops", **changes,
    }


def verify_submission(scenario, fixtures, created, streams):
    fixture = fixtures[0]
    vertices = fixture["vertices"]
    expected = [("receive only", "viewer", object_request(fixture), {}, 403),
                ("other channel viewer", "outsider", object_request(fixture), {}, 403),
                ("unregistered", "unregistered", object_request(fixture), {}, 403),
                ("no certificate", None, object_request(fixture), {}, 401),
                ("cross origin", "coordinator", object_request(fixture), {"origin": "https://example.invalid"}, 403),
                ("no origin", "coordinator", object_request(fixture), {"origin": False}, 403),
                ("form content type", "coordinator", object_request(fixture), {"content_type": "text/plain"}, 403),
                ("multiple channels", "coordinator", object_request(fixture, channel=["ops", "logistics"]), {}, 400),
                ("origin override", "coordinator", object_request(fixture, creator="another-device"), {}, 400),
                ("unsupported type", "coordinator", object_request(fixture, kind="unknown"), {}, 400),
                ("too many vertices", "coordinator", object_request(fixture, vertices=vertices * 33), {}, 400),
                ("no vertices", "coordinator", object_request(fixture, vertices=[]), {}, 400),
                ("invalid latitude", "coordinator", object_request(fixture, vertices=[
                    {**vertices[0], "latitude": 100}, *vertices[1:],
                ]), {}, 400)]
    if polygon := next((item for item in fixtures if item["kind"] == "polygon"), None):
        a, b, c, d = polygon["vertices"]
        expected += [
            ("self intersection", "coordinator", object_request(polygon, vertices=[a, c, b, d]), {}, 400),
            ("already closed polygon", "coordinator", object_request(polygon, vertices=[a, b, c, d, a]), {}, 400),
        ]
    if route := next((item for item in fixtures if item["kind"] == "route"), None):
        a, b, c = route["vertices"]
        expected += [
            ("adjacent duplicate", "coordinator", object_request(route, vertices=[a, b, b, c]), {}, 400),
            ("date line crossing", "coordinator", object_request(route, vertices=[a, {**b, "longitude": 179}]), {}, 400),
        ]
    observed = {}
    for case, alias, body, headers, status in expected:
        actual, _ = scenario.request(alias, "POST", OBJECTS, body, **headers)
        assert actual == status, (case, actual, status)
        observed[case] = actual

    forged_uid = "atlas-no-send"
    send_cot(scenario, "viewer", [ET.tostring(reference_frame(fixture, forged_uid))])
    # Another sender has legitimate ops send access. Even that sender may
    # neither replace a browser object's event nor delete it by UID.
    target = created[fixture["kind"]]
    forged = reference_frame(fixture, target["uid"])
    forged.find("detail/contact").set("callsign", "ATLAS FORGERY")
    delete = delete_frame(target["uid"], fixture["cotType"], uid="atlas-untrusted-delete")
    child = reference_frame(fixture, target["uid"] + ".1")
    send_cot(scenario, "other_sender", [ET.tostring(node) for node in (forged, delete, child)])
    # The encoded UID check covers decoded XML attributes as well.
    encoded = ET.tostring(forged).replace(b'uid="rt-map-object-', b'uid="&#114;t-map-object-', 1)
    send_cot(scenario, "other_sender", [encoded])
    reference_uid = "atlas-managed-object-reference"
    reference = ET.fromstring(marker(reference_uid, "ATLAS REFERENCE", 35, -110, ttl=60))
    ET.SubElement(reference.find("detail"), "link", uid=target["uid"], relation="p-p",
                  type=fixture["cotType"])
    reference_bytes = ET.tostring(reference)
    send_cot(scenario, "other_sender", [reference_bytes])
    viewer = streams["viewer"]
    viewer.wait(lambda stream: stream.frame(reference_uid) is not None, what="ordinary managed-object reference")
    assert viewer.raw[reference_uid] == reference_bytes

    probe_uid = "atlas-positive-control"
    probe = reference_frame({**fixture, "name": "COT POSITIVE CONTROL"}, probe_uid)
    send_cot(scenario, "other_sender", [ET.tostring(probe)])
    viewer = streams["viewer"]
    viewer.wait(lambda stream: stream.frame(probe_uid) is not None, what="post-denial positive control")
    send_cot(scenario, "other_sender", [ET.tostring(delete_frame(
        probe_uid, fixture["cotType"], "atlas-positive-control-delete",
    ))])
    assert viewer.object_ids().count(target["uid"]) == 1
    for missing in (forged_uid, delete.get("uid"), child.get("uid")):
        assert viewer.frame(missing) is None, missing
    assert {item["uid"] for item in view(scenario, "viewer")} == {item["uid"] for item in created.values()}
    return {"httpsRefusals": observed, "cotSubmissions": {
        "receiveOnly": "no delivery", "reservedUid": "no update", "reservedChildUid": "no delivery",
        "encodedReservedUid": "no update", "forcedDeleteTarget": "no delivery",
        "ordinaryOpsFrameAfterRefusals": "delivered", "ordinaryManagedObjectReference": "preserved byte for byte",
    }}


def delete_frame(target, cot_type, uid):
    event = reference_frame({"kind": "location", "cotType": "t-x-d-d", "name": "ATLAS DELETE",
                             "vertices": [{"latitude": 0, "longitude": 0}]}, uid)
    detail = event.find("detail")
    detail.clear()
    ET.SubElement(detail, "link", uid=target, relation="none", type=cot_type)
    ET.SubElement(detail, "__forcedelete")
    return event


def lifecycle(scenario, fixtures, created, streams, pages):
    from playwright.sync_api import expect

    author, viewer, outsider = (pages[key] for key in ("coordinator", "viewer", "outsider"))
    withdrawn = dict(next(iter(created.values())))
    withdraw_path = f"{OBJECTS}/{withdrawn['uid']}/withdraw"
    name = withdrawn["name"]
    withdrawals = {}
    for alias, expected in (("other_sender", 403), ("outsider", 404)):
        status, _ = scenario.request(alias, "POST", withdraw_path, {})
        assert status == expected, (alias, status)
        withdrawals[alias] = status
    scenario.grant("coordinator", "ops", "receive")
    status, _ = scenario.request("coordinator", "POST", withdraw_path, {})
    assert status == 403
    withdrawals["creator without send"] = status
    row(author, name).click()
    expect(author.get_by_text("Send access to ops is needed to withdraw")).to_be_visible()
    scenario.grant("coordinator", "ops", "both")
    author.get_by_role("button", name=f"Withdraw {name}").click()
    author.get_by_role("button", name=f"Confirm withdrawal of {name}").click()
    expect(row(author, name)).to_have_count(0)
    expect(row(viewer, name)).to_have_count(0)
    active = {item["uid"]: item for item in created.values() if item["uid"] != withdrawn["uid"]}
    expires_at = round(time.time() + 60)
    expiring = {}
    for fixture in fixtures:
        name = "EXPIRING " + fixture["kind"].upper()
        status, reply = scenario.request("coordinator", "POST", OBJECTS, object_request(
            fixture, name=name, expiresAt=expires_at,
        ))
        assert status == 201, reply
        expiring[reply["uid"]] = name
        expect(row(viewer, name)).to_be_visible()

    # Reconnect while active, including a receiver revoked while disconnected.
    for alias in ("viewer", "revoked"):
        streams[alias].close()
    scenario.grant("revoked", "ops", "none")
    for alias in ("viewer", "revoked"):
        streams[alias] = ObjectStream(scenario, alias)
    assert view(scenario, "revoked") == []
    assert_replay(streams["viewer"], active, expiring, [withdrawn["uid"]])

    # Keep a complete private draft while offline, then reconnect as an
    # admitted viewer with no send grants. Only the selected grant may enable Share.
    author.get_by_role("button", name="Fit to map items").click()
    author.wait_for_timeout(500)
    author.get_by_role("button", name="Share an object").click()
    author.get_by_role("button", name="Polygon", exact=True).click()
    draft = author.get_by_role("region", name="Draft polygon")
    polygon = next(item for item in json.loads(FIXTURES.read_text()) if item["kind"] == "polygon")
    click_vertices(author, polygon["vertices"])
    draft.get_by_role("button", name="Rename").click()
    draft.get_by_label("Name").fill("PRIVATE DRAFT")
    draft.get_by_label("Channel").select_option("ops")
    draft.get_by_label("Expires after").select_option(label="15 minutes")
    saved_vertices = draft.locator(".geometry-coordinates li").all_text_contents()
    assert len(saved_vertices) == len(polygon["vertices"])

    def expect_draft():
        expect(draft.get_by_label("Name")).to_have_value("PRIVATE DRAFT")
        expect(draft.get_by_label("Channel")).to_have_value("ops")
        expect(draft.get_by_label("Expires after")).to_have_value("900")
        expect(draft.locator(".geometry-coordinates li")).to_have_text(saved_vertices)

    expect(draft.get_by_role("button", name="Share to ops")).to_be_enabled()
    scenario.stop()
    expect(viewer.locator(".link-status")).to_have_text("Reconnecting")
    expect(author.locator(".link-status")).to_have_text("Reconnecting")
    expect(viewer.locator(".object-row")).to_have_count(0)
    expect(viewer.locator(".point-marker[data-geometry]")).to_have_count(0)
    expect_draft()

    scenario.grant("coordinator", "ops", "receive")
    scenario.grant("coordinator", "logistics", "none")
    scenario.start(**scenario.start_options)
    expect(author.locator(".link-status")).to_have_text("Connected")
    expect(draft.get_by_label("Channel")).to_be_disabled()
    expect_draft()
    expect(draft.get_by_role("button", name="Share", exact=True)).to_be_disabled()

    scenario.grant("coordinator", "logistics", "send")
    expect(draft.get_by_label("Channel")).to_be_enabled()
    expect_draft()
    expect(draft.get_by_role("button", name="Share", exact=True)).to_be_disabled()

    scenario.grant("coordinator", "ops", "both")
    expect(draft.get_by_role("button", name="Share to ops")).to_be_enabled()
    expect_draft()
    draft.get_by_role("button", name="Discard").click()
    late = ObjectStream(scenario, "late")
    try:
        assert_replay(late, active, expiring, [withdrawn["uid"]])
        for uid, name in expiring.items():
            late.wait(lambda stream: stream.frame(f"{uid}-delete") is not None,
                      timeout=max(15, expires_at - time.time() + 10), what=f"expiry of {name}")
            expect(row(viewer, name)).to_have_count(0)
        assert {item["uid"] for item in view(scenario, "viewer")} == set(active)
    finally:
        late.close()

    assert not streams["outsider"].object_ids()
    assert not streams["revoked"].object_ids()
    assert view(scenario, "outsider") == []
    expect(outsider.locator(".object-row")).to_have_count(0)
    scenario.restart()
    ended = [withdrawn["uid"], *expiring]
    scenario.grant("revoked", "ops", "receive")
    revoked = ObjectStream(scenario, "revoked")
    joined = ObjectStream(scenario, "viewer")
    try:
        assert_replay(joined, active, [], ended)
        assert_replay(revoked, active, [], ended)
        scenario.grant("revoked", "ops", "none")
        for uid in ended:
            delete_uid = f"{uid}-delete"
            joined.wait(lambda stream: len(stream.frames(delete_uid)) == 2, what=f"delayed removal of {uid}")
            original, retry = joined.frames(delete_uid)
            assert epoch(retry.get("stale")) > epoch(original.get("stale"))
        assert all(len(revoked.frames(f"{uid}-delete")) == 1 for uid in ended)
    finally:
        joined.close()
        revoked.close()
    return {"withdrawalRefusals": withdrawals, "withdrawn": withdrawn["uid"], "expiring": expiring,
            "sharedExpiry": expires_at, "reconnectAndRestart": "original expiry and authorized active items replayed",
            "revokedReplay": [], "outage": "remote items hidden; draft contents survived zero send grants, and Share required the selected grant", "endedReplay": "forced deletes only",
            "delayedRemovals": "one fresh retry on join, suppressed after receive revocation"}


def assert_replay(stream, active, expiring, ended):
    for uid in [*active, *expiring]:
        stream.wait(lambda session: session.frame(uid) is not None, what=f"replay of {uid}")
        if uid in active:
            assert epoch(stream.frame(uid).get("stale")) == active[uid]["expiresAt"]
    for uid in ended:
        stream.wait(lambda session: session.frame(f"{uid}-delete") is not None, what=f"removal of {uid}")
        removal = stream.frame(f"{uid}-delete")
        assert removal.find("detail/link").get("uid") == uid
        assert removal.find("detail/__forcedelete") is not None
        assert stream.frame(uid) is None


def browser_run(scenario, fixtures, args, evidence):
    from playwright.sync_api import expect, sync_playwright

    map_port = scenario.map_port
    origin = f"https://localhost:{map_port}"
    os.environ["NODE_EXTRA_CA_CERTS"] = str(scenario.dir / "ca.pem")
    streams = {alias: ObjectStream(scenario, alias) for alias in ("viewer", "outsider", "revoked")}
    errors = []
    try:
        send_cot(scenario, "other_sender", [
            marker(uid, name, lat, lon, ttl=300).encode() for uid, name, lat, lon in REFERENCE_TRACKS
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
            expect(outsider.locator(".point-marker[data-geometry]")).to_have_count(0)
            browser_denial = outsider.evaluate("""async ({path, body}) => (await fetch(path, {
                method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify(body)
            })).status""", {"path": OBJECTS, "body": object_request(fixtures[0])})
            assert browser_denial == 403
            if evidence:
                viewer.get_by_role("button", name="Fit to map items").click()
                viewer.wait_for_timeout(500)
                viewer.screenshot(path=evidence / "browser-authorized.png")
                outsider.screenshot(path=evidence / "browser-outsider.png")
            assert not streams["outsider"].object_ids()
            results = {"browser": f"{args.browser_channel} {browser.version}", "objects": created, "wire": frames,
                       "outsider": {"rows": 0, "markers": 0, "cotFrames": 0, "browserCreateStatus": browser_denial}}
            if args.native_checkpoints:
                input("ATAK browser shares: inspect the three ATLAS objects and save captures, then press Enter. ")
            if not args.share_only:
                results.update(verify_submission(scenario, fixtures, created, streams))
                results["lifecycle"] = lifecycle(scenario, fixtures, created, streams, pages)
                if args.native_checkpoints:
                    input("ATAK after expiry and withdrawal: inspect the remaining objects, then press Enter. ")
            assert not errors, errors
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
            pending = b""
            while data := tls.recv(65536):
                pending += data
                if heartbeat in pending:
                    return
                pending = pending[-len(heartbeat):]
            raise AssertionError("CoT session closed before its heartbeat echo")


def raw_run(scenario, fixtures):
    viewer = ObjectStream(scenario, "viewer")
    outsider = ObjectStream(scenario, "outsider")
    try:
        frames = [ET.tostring(reference_frame(fixture), encoding="utf-8") for fixture in fixtures]
        roots = list(map(ET.fromstring, frames))
        send_cot(scenario, "other_sender", frames)
        for root, frame in zip(roots, frames):
            uid = root.get("uid")
            viewer.wait(lambda stream: stream.frame(uid) is not None, what=uid)
            assert viewer.raw[uid] == frame
            assert outsider.frame(uid) is None
        return {"referenceFramesThroughRustyTAK": [frame.decode() for frame in frames]}
    finally:
        viewer.close()
        outsider.close()


def provision_native(scenario):
    """Create test-only bundles for a fresh ATAK stream configured by the operator."""
    scenario.device("native_receiver")
    scenario.grant("native_receiver", "ops", "receive")
    scenario.device("native_outsider")
    scenario.grant("native_outsider", "logistics", "receive")
    scenario.command(scenario.openssl, "pkcs12", "-export", "-jdktrust", "anyExtendedKeyUsage",
                     "-in", "ca.pem", "-nokeys", "-name", "atlas-local-ca",
                     "-passout", "pass:atlastest", "-out", "atlas-local-ca.p12")
    for alias in ("native_receiver", "native_outsider"):
        scenario.command(scenario.openssl, "pkcs12", "-export", "-in", f"{alias}.pem",
                         "-inkey", f"{alias}.key", "-name", alias,
                         "-passout", "pass:atlastest", "-out", f"{alias}.p12")


def prepare_native_clients(scenario):
    print(f"Disposable credentials in {scenario.dir}: atlas-local-ca.p12, native_receiver.p12, native_outsider.p12")
    print("Bundle password: atlastest")
    print(f"Use 'adb -s EMULATOR reverse tcp:28089 tcp:{scenario.cot_port}' on each disposable emulator.")
    input("Connect the ATAK streams to localhost:28089:ssl with separate identities, then press Enter. ")


def install_legacy_point(scenario):
    """Seed the pre-objects version-1 point store without the new binary."""
    created = round(time.time() * 1000)
    path = scenario.dir / "points.sqlite"
    with sqlite3.connect(path) as db:
        db.executescript("""
            CREATE TABLE point_schema(version INTEGER PRIMARY KEY CHECK(version=1));
            INSERT INTO point_schema VALUES(1);
            CREATE TABLE points(uid TEXT PRIMARY KEY, name TEXT NOT NULL, latitude REAL NOT NULL,
              longitude REAL NOT NULL, channel TEXT NOT NULL, creator TEXT NOT NULL, created_ms INTEGER NOT NULL,
              expires_ms INTEGER NOT NULL, withdrawn_ms INTEGER, color INTEGER NOT NULL DEFAULT -65536,
              CHECK(expires_ms > created_ms));
            CREATE INDEX points_expiry ON points(expires_ms);
        """)
        db.execute("INSERT INTO points VALUES(?, 'INSTALLED POINT', 35.001, -110.008, 'ops', ?, ?, ?, NULL, -16776961)",
                   ("rt-point-atlas-installed", scenario.identities["coordinator"], created, created + 3600000))


def verify_legacy_point(scenario):
    sharing = scenario.view("viewer")
    point, = sharing["points"]
    assert point["name"] == "INSTALLED POINT" and point["color"] == -16776961
    assert "geometry" not in point
    assert scenario.view("outsider")["points"] == []
    viewer = ObjectStream(scenario, "viewer")
    try:
        viewer.wait(lambda stream: stream.frame(point["uid"]) is not None, what="installed point replay")
        event = viewer.frame(point["uid"])
        assert event.get("type") == "b-m-p-s-m"
        assert event.find("detail/usericon").get("iconsetpath") == "COT_MAPPING_SPOTMAP/b-m-p-s-m/-16776961"
        assert epoch(event.get("stale")) == point["expiresAt"]
    finally:
        viewer.close()
    cli = scenario.command(scenario.binary, "point", "list", "--store", "points.sqlite")
    assert len(cli.splitlines()) == 1 and cli.startswith(point["uid"])
    return {"type": event.get("type"), "name": point["name"], "color": point["color"], "expiresAt": point["expiresAt"]}


def verify_object_audit(scenario):
    records = [dict(field.split("=", 1) for field in line.split()[1:])
               for line in (scenario.dir / "server.log").read_text().splitlines()
               if line.startswith("audit_v1 ") and "event=shared_map_object " in line]
    assert any(record["outcome"] == "created" and record["actor"] == "peer"
               and record["identity"] == scenario.identities["coordinator"] for record in records)
    assert any(record["outcome"] == "expired" and record["actor"] == "server" for record in records)
    return {"creation": "authenticated peer", "expiry": "server"}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--openssl", default="openssl")
    parser.add_argument("--browser-channel", default="chrome")
    parser.add_argument("--evidence", type=Path)
    parser.add_argument("--raw-only", action="store_true")
    parser.add_argument("--share-only", action="store_true", help="Skip denial, durability and expiry checks")
    parser.add_argument("--kind", action="append", choices=["polygon", "route", "location"])
    parser.add_argument("--native-checkpoints", action="store_true",
                        help="Prepare fresh PKCS#12 bundles and pause for manual observations on disposable ATAK runtimes")
    args = parser.parse_args()
    fixtures = [f for f in json.loads(FIXTURES.read_text()) if not args.kind or f["kind"] in args.kind]
    evidence = args.evidence and args.evidence.resolve()
    if evidence:
        evidence.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix="rustytak-map-shares-") as directory:
        scenario = Scenario(Path(directory), args.binary.resolve(), args.openssl, HERE / "dist", log=print)
        scenario.provision()
        if args.native_checkpoints:
            provision_native(scenario)
        if not args.raw_only:
            install_legacy_point(scenario)
        scenario.start(points=None if args.raw_only else "points.sqlite",
                       cot_port=free_port(), map_port=free_port())
        try:
            if args.native_checkpoints:
                prepare_native_clients(scenario)
            result = raw_run(scenario, fixtures)
            if args.native_checkpoints:
                input("ATAK source CoT fixtures: inspect the map and save captures, then press Enter. ")
                send_cot(scenario, "other_sender", [
                    ET.tostring(delete_frame(f"atlas-reference-{fixture['kind']}", fixture["cotType"],
                                             uid=f"atlas-reference-delete-{fixture['kind']}"))
                    for fixture in fixtures])
            if not args.raw_only:
                result.update(browser_run(scenario, fixtures, args, evidence))
                result["installedPoint"] = verify_legacy_point(scenario)
                if not args.share_only:
                    result["audit"] = verify_object_audit(scenario)
        finally:
            scenario.stop()
    if evidence:
        (evidence / ("raw-reference.json" if args.raw_only else "walkthrough.json")).write_text(
            json.dumps(result, indent=2) + "\n")
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
