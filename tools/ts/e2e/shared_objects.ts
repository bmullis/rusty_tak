#!/usr/bin/env node
/**
 * Exercise synthetic map objects on disposable loopback HTTPS and CoT listeners.
 *
 *   node tools/ts/e2e/shared_objects.ts target/debug/rusty-tak \
 *       [--share-only] [--raw-only] [--evidence OUT_DIR] [--kind polygon|route|location]
 */
import assert from "node:assert/strict"
import fs from "node:fs"
import fsp from "node:fs/promises"
import path from "node:path"
import readline from "node:readline/promises"
import { DatabaseSync } from "node:sqlite"
import { parseArgs } from "node:util"
import type { Locator, Page } from "playwright"
import {
  OBJECT_KINDS,
  SharedObjectCreated,
  Snapshot,
  readSharedObjectFixtures,
  type Location,
  type ObjectKind,
  type SharedObjectFixture,
  type SharedPoint
} from "../../browser-map/ui_contracts.ts"
import {
  DEFAULT_ASSETS,
  MAP_ROUTES,
  MapHarness,
  PANEL_LABELS,
  REPO_ROOT,
  buildMarkerXml,
  cotTimestamp,
  expectConnectionStatus,
  expectCount,
  expectDisabled,
  expectEnabled,
  expectLiveStatus,
  expectText,
  expectValue,
  expectVisible,
  freePort,
  opensslCommand,
  xmlEscape,
  type CotStream
} from "../lib/map_harness.ts"

const FIXTURES_PATH = path.join(REPO_ROOT, "docs", "evidence", "browser-map-sharing", "fixtures.json")

const REFERENCE_TRACKS = [
  ["atlas-west", "ATLAS NW", 35.007, -110.01],
  ["atlas-east", "ATLAS SE", 34.992, -109.99]
] as const

function epoch(iso: string): number {
  return Date.parse(iso) / 1000
}

function capitalize(s: string): string {
  return s.length > 0 ? `${s[0]?.toUpperCase() ?? ""}${s.slice(1)}` : s
}

function buildReferenceFrame(fixture: SharedObjectFixture, explicitUid?: string): Buffer {
  const uid = explicitUid ?? `atlas-reference-${fixture.kind}`
  const created = new Date()
  const stale = new Date(created.getTime() + 5 * 60 * 1000)
  const nowZ = cotTimestamp(created)
  const staleZ = cotTimestamp(stale)
  const vertices = fixture.vertices
  const firstVertex = vertices[0]
  assert.ok(firstVertex !== undefined)

  let anchorLat = firstVertex.latitude
  let anchorLon = firstVertex.longitude
  if (fixture.kind === "polygon") {
    anchorLat = vertices.reduce((acc, v) => acc + v.latitude, 0) / vertices.length
    anchorLon = vertices.reduce((acc, v) => acc + v.longitude, 0) / vertices.length
  }

  const detailParts: string[] = [`<contact callsign="${xmlEscape(fixture.name)}"/>`]
  const linkVertices =
    fixture.kind === "polygon" ? [...vertices, firstVertex] : [...vertices]
  for (let i = 0; i < linkVertices.length; i += 1) {
    const v = linkVertices[i]
    assert.ok(v !== undefined)
    const pt = `${v.latitude.toFixed(6)},${v.longitude.toFixed(6)}`
    if (fixture.kind === "polygon") {
      detailParts.push(`<link point="${pt}"/>`)
    } else if (fixture.kind === "route") {
      detailParts.push(
        `<link point="${pt}" type="b-m-p-w" uid="${xmlEscape(uid)}.${i + 1}" ` +
          `callsign="WP ${i + 1}" remarks="" relation="c"/>`
      )
    }
  }
  if (fixture.kind === "polygon") {
    detailParts.push(
      '<strokeColor value="-13447937"/>',
      '<fillColor value="1077079295"/>',
      '<strokeWeight value="3.0"/>'
    )
  } else if (fixture.kind === "route") {
    detailParts.push(
      '<link_attr color="-12090369" type="On Foot" method="Walking" stroke="3" prefix="WP"/>'
    )
  }

  const xml =
    `<event version="2.0" uid="${xmlEscape(uid)}" type="${xmlEscape(fixture.cotType)}" ` +
    `time="${nowZ}" start="${nowZ}" stale="${staleZ}" how="h-e">` +
    `<point lat="${anchorLat}" lon="${anchorLon}" hae="9999999.0" ce="9999999.0" le="9999999.0"/>` +
    `<detail>${detailParts.join("")}</detail></event>`
  return Buffer.from(xml, "utf8")
}

function buildDeleteFrame(targetUid: string, cotType: string, uid: string): Buffer {
  const created = new Date()
  const stale = new Date(created.getTime() + 5 * 60 * 1000)
  const nowZ = cotTimestamp(created)
  const staleZ = cotTimestamp(stale)
  const xml =
    `<event version="2.0" uid="${xmlEscape(uid)}" type="t-x-d-d" ` +
    `time="${nowZ}" start="${nowZ}" stale="${staleZ}" how="h-e">` +
    `<point lat="0" lon="0" hae="9999999.0" ce="9999999.0" le="9999999.0"/>` +
    `<detail><link uid="${xmlEscape(targetUid)}" relation="none" type="${xmlEscape(cotType)}"/>` +
    `<__forcedelete/></detail></event>`
  return Buffer.from(xml, "utf8")
}

async function trackCenter(page: Page, label: string): Promise<readonly [number, number]> {
  const box = await page.locator(`.track-marker[aria-label^="Select ${label} on map"]`).boundingBox()
  assert.ok(box !== null, `Missing track marker for ${label}`)
  return [box.x + box.width / 2, box.y + box.height / 2]
}

async function clickVertices(page: Page, vertices: readonly Location[]): Promise<void> {
  const mercator = (lat: number) => Math.log(Math.tan(Math.PI / 4 + ((lat * Math.PI) / 180) / 2))
  const west = REFERENCE_TRACKS[0]
  const east = REFERENCE_TRACKS[1]
  const [x0, y0] = await trackCenter(page, west[1])
  const [x1, y1] = await trackCenter(page, east[1])
  for (const v of vertices) {
    const x = x0 + ((x1 - x0) * (v.longitude - west[3])) / (east[3] - west[3])
    const y =
      y0 + ((y1 - y0) * (mercator(v.latitude) - mercator(west[2]))) / (mercator(east[2]) - mercator(west[2]))
    await page.mouse.click(x, y)
  }
}

function objectRow(page: Page, name: string): Locator {
  return page.locator(".object-row", { has: page.getByText(name, { exact: true }) })
}

async function fetchObjects(harness: MapHarness, alias: string): Promise<readonly SharedPoint[]> {
  const snapshot = await harness.getJson(alias, MAP_ROUTES.tracks, Snapshot)
  return snapshot.sharing?.objects ?? []
}

function objectRequest(
  fixture: SharedObjectFixture,
  changes?: Record<string, unknown>
): Record<string, unknown> {
  return {
    kind: fixture.kind,
    name: fixture.name,
    vertices: fixture.vertices,
    expiresAt: Date.now() / 1000 + 3600,
    channel: "ops",
    ...changes
  }
}

async function shareViaBrowser(
  page: Page,
  harness: MapHarness,
  fixture: SharedObjectFixture,
  evidence?: string
): Promise<string> {
  const { name, kind, vertices } = fixture
  await page.getByRole("button", { name: "Fit to map items" }).click()
  await page.waitForTimeout(500)
  await page.getByRole("button", { name: "Share an object" }).click()
  await page.getByRole("button", { name: capitalize(kind), exact: true }).click()
  const draft = page.getByRole("region", { name: `Draft ${kind}` })
  await clickVertices(page, vertices)
  if (kind !== "location") {
    const label = kind === "polygon" ? "vertex" : "waypoint"
    await draft.getByRole("button", { name: `Undo last ${label}` }).click()
    const lastVertex = vertices[vertices.length - 1]
    assert.ok(lastVertex !== undefined)
    await clickVertices(page, [lastVertex])
  } else {
    const first = vertices[0]
    assert.ok(first !== undefined)
    await clickVertices(page, [{ latitude: first.latitude + 0.0004, longitude: first.longitude }])
    await clickVertices(page, vertices)
  }
  await draft.getByRole("button", { name: "Rename" }).click()
  await draft.getByLabel("Name").fill(name)
  const channels = draft.getByLabel("Channel")
  await expectText(channels.locator("option"), ["Choose one channel", "logistics", "ops"])
  await channels.selectOption("ops")
  if (evidence) {
    await page.screenshot({ path: path.join(evidence, `draft-${kind}.png`) })
  }

  const respPromise = page.waitForResponse(
    (resp) => resp.url().endsWith(MAP_ROUTES.objects) && resp.request().method() === "POST"
  )
  const expiry = await page.evaluate(() => {
    const el = document.querySelector<HTMLTimeElement>(".share-expiry .expiry-utc")
    const btn = document.querySelector<HTMLButtonElement>(".share-submit")
    if (!el || !btn) throw new Error("Missing share expiry or submit button")
    const dt = el.dateTime
    btn.click()
    return dt
  })
  const reply = await respPromise
  if (reply.status() !== 201) {
    assert.fail(`POST ${MAP_ROUTES.objects} returned ${reply.status()}: ${await reply.text().catch(() => "")}`)
  }
  const items = await fetchObjects(harness, "coordinator")
  const item = items.find((i) => i.name === name)
  assert.ok(item !== undefined, `Missing created object ${name}`)
  assert.equal(epoch(expiry), item.expiresAt)
  await expectVisible(objectRow(page, name))
  const submitted = reply.request().postDataJSON() as {
    channel: string
    kind: string
    vertices: Location[]
  }
  assert.equal(submitted.channel, "ops")
  assert.equal(submitted.kind, kind)
  assert.equal(submitted.vertices.length, vertices.length)
  for (let i = 0; i < vertices.length; i += 1) {
    const placed = submitted.vertices[i]
    const expected = vertices[i]
    assert.ok(placed !== undefined && expected !== undefined)
    assert.ok(
      Math.abs(placed.latitude - expected.latitude) < 0.00012 &&
        Math.abs(placed.longitude - expected.longitude) < 0.00012,
      JSON.stringify({ placed, expected })
    )
  }
  return item.uid
}

async function assertReplay(
  stream: CotStream,
  active: Record<string, SharedPoint>,
  expiring: Record<string, string>,
  ended: readonly string[]
): Promise<void> {
  for (const uid of [...Object.keys(active), ...Object.keys(expiring)]) {
    await stream.wait((s) => s.frame(uid) !== undefined, 10_000, `replay of ${uid}`)
    const act = active[uid]
    if (act !== undefined) {
      const f = stream.frame(uid)
      assert.ok(f !== undefined && f.stale !== null)
      assert.equal(epoch(f.stale), act.expiresAt)
    }
  }
  for (const uid of ended) {
    await stream.wait((s) => s.frame(`${uid}-delete`) !== undefined, 10_000, `removal of ${uid}`)
    const removal = stream.frame(`${uid}-delete`)
    assert.ok(removal !== undefined)
    assert.equal(removal.removes, uid)
    assert.equal(removal.hasForceDelete, true)
    assert.equal(stream.frame(uid), undefined)
  }
}

async function verifySubmission(
  harness: MapHarness,
  fixtures: readonly SharedObjectFixture[],
  created: Record<string, SharedPoint>,
  streams: Record<string, CotStream>
): Promise<Record<string, unknown>> {
  const fixture = fixtures[0]
  assert.ok(fixture !== undefined)
  const vertices = fixture.vertices
  const v0 = vertices[0]
  assert.ok(v0 !== undefined)

  const cases: Array<
    readonly [
      string,
      string | null,
      Record<string, unknown>,
      { readonly origin?: string | false; readonly contentType?: string },
      number
    ]
  > = [
    ["receive only", "viewer", objectRequest(fixture), {}, 403],
    ["other channel viewer", "outsider", objectRequest(fixture), {}, 403],
    ["unregistered", "unregistered", objectRequest(fixture), {}, 403],
    ["no certificate", null, objectRequest(fixture), {}, 401],
    ["cross origin", "coordinator", objectRequest(fixture), { origin: "https://example.invalid" }, 403],
    ["no origin", "coordinator", objectRequest(fixture), { origin: false }, 403],
    ["form content type", "coordinator", objectRequest(fixture), { contentType: "text/plain" }, 403],
    ["multiple channels", "coordinator", objectRequest(fixture, { channel: ["ops", "logistics"] }), {}, 400],
    ["origin override", "coordinator", objectRequest(fixture, { creator: "another-device" }), {}, 400],
    ["unsupported type", "coordinator", objectRequest(fixture, { kind: "unknown" }), {}, 400],
    [
      "too many vertices",
      "coordinator",
      objectRequest(fixture, {
        vertices: Array.from({ length: 33 }, () => vertices).flat()
      }),
      {},
      400
    ],
    ["no vertices", "coordinator", objectRequest(fixture, { vertices: [] }), {}, 400],
    [
      "invalid latitude",
      "coordinator",
      objectRequest(fixture, { vertices: [{ ...v0, latitude: 100 }, ...vertices.slice(1)] }),
      {},
      400
    ]
  ]

  const polygon = fixtures.find((f) => f.kind === "polygon")
  if (polygon && polygon.vertices.length >= 4) {
    const [a, b, c, d] = polygon.vertices
    cases.push(
      ["self intersection", "coordinator", objectRequest(polygon, { vertices: [a, c, b, d] }), {}, 400],
      ["already closed polygon", "coordinator", objectRequest(polygon, { vertices: [a, b, c, d, a] }), {}, 400]
    )
  }
  const route = fixtures.find((f) => f.kind === "route")
  if (route && route.vertices.length >= 3) {
    const [a, b, c] = route.vertices
    assert.ok(b !== undefined)
    cases.push(
      ["adjacent duplicate", "coordinator", objectRequest(route, { vertices: [a, b, b, c] }), {}, 400],
      [
        "date line crossing",
        "coordinator",
        objectRequest(route, { vertices: [a, { ...b, longitude: 179 }] }),
        {},
        400
      ]
    )
  }

  const observed: Record<string, number> = {}
  for (const [label, alias, body, opts, expectedStatus] of cases) {
    const res = await harness.post(alias, MAP_ROUTES.objects, body, {
      ...(opts.origin !== undefined ? { origin: opts.origin } : {}),
      ...(opts.contentType !== undefined ? { headers: { "Content-Type": opts.contentType } } : {})
    })
    assert.equal(res.status, expectedStatus, `${label}: expected ${expectedStatus}, got ${res.status}`)
    observed[label] = res.status
  }

  const forgedUid = "atlas-no-send"
  await harness.publishCot("viewer", buildReferenceFrame(fixture, forgedUid), {
    pingUid: "atlas-no-send-ping"
  })

  const target = created[fixture.kind]
  assert.ok(target !== undefined)
  const forgedBuf = Buffer.from(
    buildReferenceFrame(fixture, target.uid)
      .toString("utf8")
      .replace(`callsign="${xmlEscape(fixture.name)}"`, 'callsign="ATLAS FORGERY"'),
    "utf8"
  )
  const deleteBuf = buildDeleteFrame(target.uid, fixture.cotType, "atlas-untrusted-delete")
  const childBuf = buildReferenceFrame(fixture, `${target.uid}.1`)
  await harness.publishCot("other_sender", Buffer.concat([forgedBuf, deleteBuf, childBuf]), {
    pingUid: "atlas-forgery-ping"
  })

  const encodedBuf = Buffer.from(
    forgedBuf.toString("utf8").replace('uid="rt-map-object-', 'uid="&#114;t-map-object-'),
    "utf8"
  )
  await harness.publishCot("other_sender", encodedBuf, { pingUid: "atlas-encoded-ping" })

  const referenceUid = "atlas-managed-object-reference"
  const referenceXml = buildMarkerXml({
    uid: referenceUid,
    callsign: "ATLAS REFERENCE",
    lat: 35,
    lon: -110,
    staleSeconds: 60,
    extraDetail: `<link uid="${xmlEscape(target.uid)}" relation="p-p" type="${xmlEscape(fixture.cotType)}"/>`
  })
  const referenceBytes = Buffer.from(referenceXml, "utf8")
  await harness.publishCot("other_sender", referenceBytes, { pingUid: "atlas-ref-ping" })
  const viewerStream = streams.viewer
  assert.ok(viewerStream !== undefined)
  await viewerStream.wait(
    (s) => s.frame(referenceUid) !== undefined,
    10_000,
    "ordinary managed-object reference"
  )
  assert.deepEqual(viewerStream.rawByUid.get(referenceUid), referenceBytes)

  const probeUid = "atlas-positive-control"
  const probeBuf = buildReferenceFrame({ ...fixture, name: "COT POSITIVE CONTROL" }, probeUid)
  await harness.publishCot("other_sender", probeBuf, { pingUid: "atlas-probe-ping" })
  await viewerStream.wait(
    (s) => s.frame(probeUid) !== undefined,
    10_000,
    "post-denial positive control"
  )
  await harness.publishCot(
    "other_sender",
    buildDeleteFrame(probeUid, fixture.cotType, "atlas-positive-control-delete"),
    { pingUid: "atlas-probe-del-ping" }
  )

  assert.equal(viewerStream.objectIds().filter((id) => id === target.uid).length, 1)
  for (const missing of [forgedUid, "atlas-untrusted-delete", `${target.uid}.1`]) {
    assert.equal(viewerStream.frame(missing), undefined, `Unexpected frame ${missing}`)
  }
  const viewerUids = (await fetchObjects(harness, "viewer")).map((i) => i.uid).sort()
  const createdUids = Object.values(created).map((i) => i.uid).sort()
  assert.deepEqual(viewerUids, createdUids)

  return {
    httpsRefusals: observed,
    cotSubmissions: {
      receiveOnly: "no delivery",
      reservedUid: "no update",
      reservedChildUid: "no delivery",
      encodedReservedUid: "no update",
      forcedDeleteTarget: "no delivery",
      ordinaryOpsFrameAfterRefusals: "delivered",
      ordinaryManagedObjectReference: "preserved byte for byte"
    }
  }
}

async function runLifecycle(
  harness: MapHarness,
  fixtures: readonly SharedObjectFixture[],
  allFixtures: readonly SharedObjectFixture[],
  created: Record<string, SharedPoint>,
  streams: Record<string, CotStream>,
  pages: Record<string, Page>
): Promise<Record<string, unknown>> {
  const author = pages.coordinator
  const viewer = pages.viewer
  const outsider = pages.outsider
  assert.ok(author && viewer && outsider)

  const withdrawn = Object.values(created)[0]
  assert.ok(withdrawn !== undefined)
  const withdrawPath = `${MAP_ROUTES.objects}/${withdrawn.uid}/withdraw`
  const withdrawnName = withdrawn.name
  const withdrawals: Record<string, number> = {}
  for (const [alias, expected] of [
    ["other_sender", 403],
    ["outsider", 404]
  ] as const) {
    const res = await harness.post(alias, withdrawPath, {})
    assert.equal(res.status, expected, `${alias}: got ${res.status}`)
    withdrawals[alias] = res.status
  }
  harness.grant("coordinator", "ops", "receive")
  const noSendRes = await harness.post("coordinator", withdrawPath, {})
  assert.equal(noSendRes.status, 403)
  withdrawals["creator without send"] = noSendRes.status
  await objectRow(author, withdrawnName).click()
  await expectVisible(author.getByText("Send access to ops is needed to withdraw"))
  harness.grant("coordinator", "ops", "both")
  await author.getByRole("button", { name: `Withdraw ${withdrawnName}` }).click()
  await author.getByRole("button", { name: `Confirm withdrawal of ${withdrawnName}` }).click()
  await expectCount(objectRow(author, withdrawnName), 0)
  await expectCount(objectRow(viewer, withdrawnName), 0)

  const active: Record<string, SharedPoint> = {}
  for (const item of Object.values(created)) {
    if (item.uid !== withdrawn.uid) active[item.uid] = item
  }

  const expiresAt = Math.round(Date.now() / 1000 + 60)
  const expiring: Record<string, string> = {}
  for (const fixture of fixtures) {
    const expName = `EXPIRING ${fixture.kind.toUpperCase()}`
    const reply = await harness.postJson(
      "coordinator",
      MAP_ROUTES.objects,
      objectRequest(fixture, { name: expName, expiresAt }),
      SharedObjectCreated,
      { expectedStatus: 201 }
    )
    expiring[reply.uid] = expName
    await expectVisible(objectRow(viewer, expName))
  }

  // Reconnect while active, including a receiver revoked while disconnected.
  for (const alias of ["viewer", "revoked"]) {
    await streams[alias]?.close()
  }
  harness.grant("revoked", "ops", "none")
  for (const alias of ["viewer", "revoked"]) {
    streams[alias] = await harness.openCotStream(alias)
  }
  assert.deepEqual(await fetchObjects(harness, "revoked"), [])
  assert.ok(streams.viewer !== undefined)
  await assertReplay(streams.viewer, active, expiring, [withdrawn.uid])

  // Keep a complete private draft while offline, then reconnect as an
  // admitted viewer with no send grants. Only the selected grant may enable Share.
  await author.getByRole("button", { name: "Fit to map items" }).click()
  await author.waitForTimeout(500)
  await author.getByRole("button", { name: "Share an object" }).click()
  await author.getByRole("button", { name: "Polygon", exact: true }).click()
  const draft = author.getByRole("region", { name: "Draft polygon" })
  const polygon = allFixtures.find((f) => f.kind === "polygon")
  assert.ok(polygon !== undefined)
  await clickVertices(author, polygon.vertices)
  await draft.getByRole("button", { name: "Rename" }).click()
  await draft.getByLabel("Name").fill("PRIVATE DRAFT")
  await draft.getByLabel("Channel").selectOption("ops")
  await draft.getByLabel("Expires after").selectOption({ label: "15 minutes" })
  const savedVertices = (await draft.locator(".geometry-coordinates li").allTextContents()).map((t) =>
    t.trim()
  )
  assert.equal(savedVertices.length, polygon.vertices.length)

  const expectDraft = async (): Promise<void> => {
    await expectValue(draft.getByLabel("Name"), "PRIVATE DRAFT")
    await expectValue(draft.getByLabel("Channel"), "ops")
    await expectValue(draft.getByLabel("Expires after"), "900")
    await expectText(draft.locator(".geometry-coordinates li"), savedVertices)
  }

  await expectEnabled(draft.getByRole("button", { name: "Share to ops" }))
  await harness.stop()
  await expectConnectionStatus(viewer, "reconnecting", { timeoutMs: 12_000 })
  await expectConnectionStatus(author, "reconnecting", { timeoutMs: 12_000 })
  await expectCount(viewer.locator(".object-row"), 0)
  await expectCount(viewer.locator(".point-marker[data-geometry]"), 0)
  await expectDraft()

  harness.grant("coordinator", "ops", "receive")
  harness.grant("coordinator", "logistics", "none")
  await harness.restart()
  await expectLiveStatus(author, { timeoutMs: 15_000 })
  await expectDisabled(draft.getByLabel("Channel"))
  await expectDraft()
  await expectDisabled(draft.getByRole("button", { name: "Share", exact: true }))

  harness.grant("coordinator", "logistics", "send")
  await expectEnabled(draft.getByLabel("Channel"))
  await expectDraft()
  await expectDisabled(draft.getByRole("button", { name: "Share", exact: true }))

  harness.grant("coordinator", "ops", "both")
  await expectEnabled(draft.getByRole("button", { name: "Share to ops" }))
  await expectDraft()
  await draft.getByRole("button", { name: "Discard" }).click()

  await using late = await harness.openCotStream("late")
  await assertReplay(late, active, expiring, [withdrawn.uid])
  for (const [uid, expName] of Object.entries(expiring)) {
    const waitMs = Math.max(15_000, (expiresAt - Date.now() / 1000 + 10) * 1000)
    await late.wait((s) => s.frame(`${uid}-delete`) !== undefined, waitMs, `expiry of ${expName}`)
    await expectCount(objectRow(viewer, expName), 0)
  }
  assert.deepEqual(
    (await fetchObjects(harness, "viewer")).map((i) => i.uid).sort(),
    Object.keys(active).sort()
  )

  assert.equal(streams.outsider?.objectIds().length, 0)
  assert.equal(streams.revoked?.objectIds().length, 0)
  assert.deepEqual(await fetchObjects(harness, "outsider"), [])
  await expectCount(outsider.locator(".object-row"), 0)

  await harness.restart()
  const ended = [withdrawn.uid, ...Object.keys(expiring)]
  harness.grant("revoked", "ops", "receive")
  await using revokedStream = await harness.openCotStream("revoked")
  await using joinedStream = await harness.openCotStream("viewer")
  await assertReplay(joinedStream, active, {}, ended)
  await assertReplay(revokedStream, active, {}, ended)
  harness.grant("revoked", "ops", "none")
  for (const uid of ended) {
    const deleteUid = `${uid}-delete`
    await joinedStream.wait(
      (s) => s.frames(deleteUid).length === 2,
      10_000,
      `delayed removal of ${uid}`
    )
    const [original, retry] = joinedStream.frames(deleteUid)
    assert.ok(original?.stale && retry?.stale)
    assert.ok(epoch(retry.stale) > epoch(original.stale))
  }
  assert.ok(ended.every((uid) => revokedStream.frames(`${uid}-delete`).length === 1))

  return {
    withdrawalRefusals: withdrawals,
    withdrawn: withdrawn.uid,
    expiring,
    sharedExpiry: expiresAt,
    reconnectAndRestart: "original expiry and authorized active items replayed",
    revokedReplay: [],
    outage: "remote items hidden; draft contents survived zero send grants, and Share required the selected grant",
    endedReplay: "forced deletes only",
    delayedRemovals: "one fresh retry on join, suppressed after receive revocation"
  }
}

async function rawRun(
  harness: MapHarness,
  fixtures: readonly SharedObjectFixture[]
): Promise<Record<string, unknown>> {
  await using viewer = await harness.openCotStream("viewer")
  await using outsider = await harness.openCotStream("outsider")
  const frames = fixtures.map((f) => buildReferenceFrame(f))
  await harness.publishCot("other_sender", Buffer.concat(frames), { pingUid: "atlas-raw-ping" })
  for (let i = 0; i < fixtures.length; i += 1) {
    const fixture = fixtures[i]
    const frame = frames[i]
    assert.ok(fixture !== undefined && frame !== undefined)
    const uid = `atlas-reference-${fixture.kind}`
    await viewer.wait((s) => s.frame(uid) !== undefined, 10_000, uid)
    assert.deepEqual(viewer.rawByUid.get(uid), frame)
    assert.equal(outsider.frame(uid), undefined)
  }
  return { referenceFramesThroughRustyTAK: frames.map((f) => f.toString("utf8")) }
}

function installLegacyPoint(harness: MapHarness): void {
  const created = Math.round(Date.now())
  const dbPath = path.join(harness.dir, "points.sqlite")
  const db = new DatabaseSync(dbPath)
  try {
    db.exec(`
      CREATE TABLE point_schema(version INTEGER PRIMARY KEY CHECK(version=1));
      INSERT INTO point_schema VALUES(1);
      CREATE TABLE points(uid TEXT PRIMARY KEY, name TEXT NOT NULL, latitude REAL NOT NULL,
        longitude REAL NOT NULL, channel TEXT NOT NULL, creator TEXT NOT NULL, created_ms INTEGER NOT NULL,
        expires_ms INTEGER NOT NULL, withdrawn_ms INTEGER, color INTEGER NOT NULL DEFAULT -65536,
        CHECK(expires_ms > created_ms));
      CREATE INDEX points_expiry ON points(expires_ms);
    `)
    const coordId = harness.identities.coordinator
    assert.ok(coordId)
    db.prepare(
      "INSERT INTO points VALUES(?, 'INSTALLED POINT', 35.001, -110.008, 'ops', ?, ?, ?, NULL, -16776961)"
    ).run("rt-point-atlas-installed", coordId, created, created + 3600000)
  } finally {
    db.close()
  }
}

async function verifyLegacyPoint(harness: MapHarness): Promise<Record<string, unknown>> {
  const snapshot = await harness.getJson("viewer", MAP_ROUTES.tracks, Snapshot)
  const points = snapshot.sharing?.points ?? []
  assert.equal(points.length, 1)
  const point = points[0]
  assert.ok(point !== undefined)
  assert.equal(point.name, "INSTALLED POINT")
  assert.equal(point.color, -16776961)
  assert.equal(point.geometry, undefined)
  const outsiderSnap = await harness.getJson("outsider", MAP_ROUTES.tracks, Snapshot)
  assert.deepEqual(outsiderSnap.sharing?.points ?? [], [])

  await using viewer = await harness.openCotStream("viewer")
  await viewer.wait((s) => s.frame(point.uid) !== undefined, 10_000, "installed point replay")
  const event = viewer.frame(point.uid)
  assert.ok(event !== undefined && event.stale !== null)
  assert.equal(event.type, "b-m-p-s-m")
  assert.equal(event.icon, "COT_MAPPING_SPOTMAP/b-m-p-s-m/-16776961")
  assert.equal(epoch(event.stale), point.expiresAt)

  const cliOut = harness.cli("point", "list", "--store", "points.sqlite")
  const cliLines = cliOut.split("\n").filter(Boolean)
  assert.equal(cliLines.length, 1)
  assert.ok(cliOut.startsWith(point.uid))
  return { type: event.type, name: point.name, color: point.color, expiresAt: point.expiresAt }
}

function verifyObjectAudit(harness: MapHarness): Record<string, string> {
  const lines = fs
    .readFileSync(path.join(harness.dir, "server.log"), "utf8")
    .split("\n")
    .filter((l) => l.startsWith("audit_v1 ") && l.includes("event=shared_map_object "))
  const records = lines.map((line) =>
    Object.fromEntries(
      line
        .split(/\s+/)
        .slice(1)
        .map((field) => {
          const idx = field.indexOf("=")
          return [field.slice(0, idx), field.slice(idx + 1)]
        })
    )
  )
  assert.ok(
    records.some(
      (r) =>
        r.outcome === "created" &&
        r.actor === "peer" &&
        r.identity === harness.identities.coordinator
    )
  )
  assert.ok(records.some((r) => r.outcome === "expired" && r.actor === "server"))
  return { creation: "authenticated peer", expiry: "server" }
}

function provisionNative(harness: MapHarness): void {
  harness.device("native_receiver")
  harness.grant("native_receiver", "ops", "receive")
  harness.device("native_outsider")
  harness.grant("native_outsider", "logistics", "receive")
  harness.command(
    harness.openssl,
    "pkcs12",
    "-export",
    "-jdktrust",
    "anyExtendedKeyUsage",
    "-in",
    "ca.pem",
    "-nokeys",
    "-name",
    "atlas-local-ca",
    "-passout",
    "pass:atlastest",
    "-out",
    "atlas-local-ca.p12"
  )
  for (const alias of ["native_receiver", "native_outsider"]) {
    harness.command(
      harness.openssl,
      "pkcs12",
      "-export",
      "-in",
      `${alias}.pem`,
      "-inkey",
      `${alias}.key`,
      "-name",
      alias,
      "-passout",
      "pass:atlastest",
      "-out",
      `${alias}.p12`
    )
  }
}

async function promptEnter(prompt: string): Promise<void> {
  const rl = readline.createInterface({ input: process.stdin, output: process.stdout })
  try {
    await rl.question(prompt)
  } finally {
    rl.close()
  }
}

async function main(): Promise<void> {
  const parsed = parseArgs({
    args: process.argv.slice(2),
    allowPositionals: true,
    options: {
      openssl: { type: "string" },
      "browser-channel": { type: "string" },
      evidence: { type: "string" },
      "raw-only": { type: "boolean", default: false },
      "share-only": { type: "boolean", default: false },
      kind: { type: "string", multiple: true },
      "native-checkpoints": { type: "boolean", default: false }
    }
  })

  const binaryArg = parsed.positionals[0]
  if (!binaryArg) throw new Error("Missing required positional argument: <binary>")

  const binary = path.resolve(binaryArg)
  const openssl = opensslCommand(parsed.values.openssl)
  const browserChannel = parsed.values["browser-channel"]
  const evidence = parsed.values.evidence ? path.resolve(parsed.values.evidence) : undefined
  const rawOnly = Boolean(parsed.values["raw-only"])
  const shareOnly = Boolean(parsed.values["share-only"])
  const nativeCheckpoints = Boolean(parsed.values["native-checkpoints"])
  const kindFilter = parsed.values.kind ?? []
  for (const k of kindFilter) {
    assert.ok((OBJECT_KINDS as readonly string[]).includes(k), `Invalid --kind: ${k}`)
  }

  const allFixtures = readSharedObjectFixtures(JSON.parse(fs.readFileSync(FIXTURES_PATH, "utf8")))
  const fixtures =
    kindFilter.length > 0
      ? allFixtures.filter((f) => kindFilter.includes(f.kind))
      : allFixtures

  if (evidence) {
    await fsp.mkdir(evidence, { recursive: true })
  }

  await using harness = await MapHarness.workspace(binary, {
    openssl,
    assets: DEFAULT_ASSETS,
    prefix: "rustytak-map-shares-"
  })

  harness.setup()
  harness.createChannels("ops", "logistics", "intel")
  for (const alias of ["coordinator", "viewer", "outsider", "other_sender", "late", "revoked"]) {
    harness.device(alias)
  }
  harness.device("unregistered", { registered: false })
  harness.grant("coordinator", "ops", "both")
  harness.grant("coordinator", "logistics", "send")
  harness.grant("coordinator", "intel", "receive")
  for (const alias of ["viewer", "late", "revoked"]) {
    harness.grant(alias, "ops", "receive")
  }
  harness.grant("outsider", "logistics", "receive")
  harness.grant("other_sender", "ops", "both")

  if (nativeCheckpoints) {
    provisionNative(harness)
  }
  if (!rawOnly) {
    installLegacyPoint(harness)
  }

  const fixedCotPort = await freePort()
  const fixedMapPort = await freePort()

  let result: Record<string, unknown> = {}
  {
    await using _running = await harness.running({
      ...(rawOnly ? {} : { points: "points.sqlite" }),
      cotPort: fixedCotPort,
      mapPort: fixedMapPort
    })

    if (nativeCheckpoints) {
      console.log(
        `Disposable credentials in ${harness.dir}: atlas-local-ca.p12, native_receiver.p12, native_outsider.p12`
      )
      console.log("Bundle password: atlastest")
      console.log(
        `Use 'adb -s EMULATOR reverse tcp:28089 tcp:${harness.cotPort}' on each disposable emulator.`
      )
      await promptEnter("Connect the ATAK streams to localhost:28089:ssl with separate identities, then press Enter. ")
    }

    result = await rawRun(harness, fixtures)

    if (nativeCheckpoints) {
      await promptEnter("ATAK source CoT fixtures: inspect the map and save captures, then press Enter. ")
      const deletes = fixtures.map((f) =>
        buildDeleteFrame(`atlas-reference-${f.kind}`, f.cotType, `atlas-reference-delete-${f.kind}`)
      )
      await harness.publishCot("other_sender", Buffer.concat(deletes), {
        pingUid: "atlas-raw-delete-ping"
      })
    }

    if (!rawOnly) {
      const streams: Record<string, CotStream> = {}
      try {
        for (const alias of ["viewer", "outsider", "revoked"]) {
          streams[alias] = await harness.openCotStream(alias)
        }
        const trackXml = REFERENCE_TRACKS.map(([uid, callsign, lat, lon]) =>
          buildMarkerXml({ uid, callsign, lat, lon, staleSeconds: 300 })
        ).join("")
        await harness.publishCot("other_sender", trackXml, { pingUid: "atlas-ref-tracks-ping" })

        await using session = await harness.browserSession({
          ...(browserChannel !== undefined ? { channel: browserChannel } : {}),
          ignoreConsoleErrors: ["status of 403", "ERR_CONNECTION_REFUSED", "ERR_FAILED", "Failed to load resource"]
        })

        const pages: Record<string, Page> = {}
        for (const alias of ["coordinator", "viewer", "outsider"] as const) {
          const page = await session.openPage(alias, {
            viewport: { width: 1200, height: 760 },
            offlineOnly: true,
            blockMode: "internetdisconnected",
            tag: alias
          })
          await expectLiveStatus(page)
          pages[alias] = page
        }
        const author = pages.coordinator
        const viewer = pages.viewer
        const outsider = pages.outsider
        assert.ok(author && viewer && outsider)

        for (const p of [viewer, outsider]) {
          await expectCount(p.getByRole("button", { name: "Share an object" }), 0)
          await p.getByRole("button", { name: PANEL_LABELS.objects }).click()
        }
        await expectCount(author.locator(".track-marker"), 2)

        const created: Partial<Record<ObjectKind, SharedPoint>> = {}
        const frames: Partial<Record<ObjectKind, string>> = {}
        for (const fixture of fixtures) {
          const uid = await shareViaBrowser(author, harness, fixture, evidence)
          const { name, kind } = fixture
          const viewerStream = streams.viewer
          assert.ok(viewerStream !== undefined)
          await viewerStream.wait((s) => s.frame(uid) !== undefined, 10_000, name)
          const event = viewerStream.frame(uid)
          assert.ok(event !== undefined && event.stale !== null)
          const item = (await fetchObjects(harness, "viewer")).find((i) => i.uid === uid)
          assert.ok(item !== undefined)
          assert.equal(event.type, fixture.cotType)
          assert.equal(event.callsign, name)
          assert.equal(epoch(event.stale), item.expiresAt)

          let wireVertices = event.links
            .map((l) => l.point)
            .filter((p): p is string => p !== undefined)
          if (kind === "polygon") {
            assert.equal(wireVertices[0], wireVertices[wireVertices.length - 1])
            wireVertices = wireVertices.slice(0, -1)
          }
          if (kind === "location") {
            assert.ok(event.lat !== null && event.lon !== null)
            wireVertices = [`${event.lat},${event.lon}`]
          }
          const actualCoords = wireVertices.map((pt) => pt.split(",").map(Number))
          const expectedCoords = (item.geometry?.vertices ?? []).map((v) => [v.latitude, v.longitude])
          assert.deepEqual(actualCoords, expectedCoords)

          await expectVisible(objectRow(viewer, name))
          await objectRow(viewer, name).click()
          const inspector = viewer.getByRole("region", { name: `Selected shared ${kind}` })
          await expectText(inspector.getByRole("heading"), name)
          await expectCount(inspector.getByRole("button", { name: `Withdraw ${name}` }), 0)
          await viewer.getByRole("button", { name: "Close" }).click()
          await viewer.getByRole("button", { name: `${capitalize(kind)} ${name} on ops` }).click()
          await expectVisible(inspector)
          await expectCount(objectRow(outsider, name), 0)
          created[kind] = item
          frames[kind] = event.rawXml
        }

        assert.deepEqual(await fetchObjects(harness, "outsider"), [])
        await expectVisible(outsider.getByText("No active shared objects"))
        await expectCount(outsider.locator(".point-marker[data-geometry]"), 0)
        const firstFixture = fixtures[0]
        assert.ok(firstFixture !== undefined)
        const browserDenial = await outsider.evaluate(
          async ({ reqPath, body }) =>
            (
              await fetch(reqPath, {
                method: "POST",
                headers: { "Content-Type": "application/json" },
                body: JSON.stringify(body)
              })
            ).status,
          { reqPath: MAP_ROUTES.objects, body: objectRequest(firstFixture) }
        )
        assert.equal(browserDenial, 403)

        if (evidence) {
          await viewer.getByRole("button", { name: "Fit to map items" }).click()
          await viewer.waitForTimeout(500)
          await viewer.screenshot({ path: path.join(evidence, "browser-authorized.png") })
          await outsider.screenshot({ path: path.join(evidence, "browser-outsider.png") })
        }
        assert.equal(streams.outsider?.objectIds().length, 0)

        const browserResult: Record<string, unknown> = {
          browser: `${browserChannel ?? "chromium"} ${session.browser.version()}`,
          objects: created,
          wire: frames,
          outsider: {
            rows: 0,
            markers: 0,
            cotFrames: 0,
            browserCreateStatus: browserDenial
          }
        }
        if (nativeCheckpoints) {
          await promptEnter("ATAK browser shares: inspect the three ATLAS objects and save captures, then press Enter. ")
        }
        if (!shareOnly) {
          const createdMap = created as Record<string, SharedPoint>
          Object.assign(browserResult, await verifySubmission(harness, fixtures, createdMap, streams))
          browserResult.lifecycle = await runLifecycle(
            harness,
            fixtures,
            allFixtures,
            createdMap,
            streams,
            pages
          )
          if (nativeCheckpoints) {
            await promptEnter(
              "ATAK after expiry and withdrawal: inspect the remaining objects, then press Enter. "
            )
          }
        }
        Object.assign(result, browserResult)
      } finally {
        for (const s of Object.values(streams)) {
          await s.close().catch(() => {})
        }
      }
      result.installedPoint = await verifyLegacyPoint(harness)
      if (!shareOnly) {
        result.audit = verifyObjectAudit(harness)
      }
    }
  }

  if (evidence) {
    fs.writeFileSync(
      path.join(evidence, rawOnly ? "raw-reference.json" : "walkthrough.json"),
      `${JSON.stringify(result, null, 2)}\n`,
      "utf8"
    )
  }
  console.log(JSON.stringify(result, null, 2))
}

main().catch((err: unknown) => {
  process.stderr.write(`${err instanceof Error ? err.stack ?? err.message : String(err)}\n`)
  process.exitCode = 1
})
