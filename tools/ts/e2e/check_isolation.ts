#!/usr/bin/env node
/**
 * Exercise the compiled map and CoT listeners with disposable TLS identities.
 */
import assert from "node:assert/strict"
import fs from "node:fs"
import path from "node:path"
import type { Route } from "playwright"
import {
  MAP_ROUTES,
  readSnapshot,
  type Snapshot as SnapshotType
} from "../../browser-map/ui_contracts.ts"
import {
  HANDHELD_VIEWPORT,
  MapHarness,
  assertNoOverflow,
  expectChecked,
  expectConnectionStatus,
  expectContainsText,
  expectCount,
  expectCss,
  expectLiveStatus,
  expectVisible,
  makeSolidPng,
  parseScenarioArgs,
  sleep
} from "../lib/map_harness.ts"

const PIXEL_PNG = makeSolidPng(1, 1, [24, 30, 38])

function setupIsolation(harness: MapHarness): void {
  harness.setup()
  harness.createChannels("atlas", "birch")
  const roster: readonly (readonly [string, string | null, string | null])[] = [
    ["atlas-sender", "atlas", "send"],
    ["birch-sender", "birch", "send"],
    ["atlas-viewer", "atlas", "receive"],
    ["birch-viewer", "birch", "receive"],
    ["observer", null, null],
    ["unregistered", null, null]
  ]
  for (const [alias, channel, mode] of roster) {
    harness.device(alias, { registered: alias !== "unregistered" })
    if (channel && mode) {
      harness.grant(alias, channel, mode)
    }
  }
}

async function assertGet(
  harness: MapHarness,
  alias: string | null,
  reqPath: string,
  expected: number = 200,
  headers?: Readonly<Record<string, string>>
): Promise<Buffer> {
  const resp = await harness.get(alias, reqPath, headers ? { headers } : undefined)
  assert.equal(
    resp.status,
    expected,
    `GET ${reqPath} as ${String(alias)}: expected ${expected}, got ${resp.status} (${resp.text()})`
  )
  assert.equal(
    resp.headers["cache-control"],
    "no-store",
    `Expected Cache-Control: no-store on ${reqPath}, got ${JSON.stringify(resp.headers)}`
  )
  return resp.body
}

async function publishFixture(
  harness: MapHarness,
  alias: string,
  label: string,
  options?: { readonly uid?: string; readonly staleSeconds?: number }
): Promise<void> {
  const longitude = alias.startsWith("atlas") ? -109.99 : -109.9
  await harness.publishTrack(alias, {
    uid: options?.uid ?? "shared-fixture-uid",
    callsign: label,
    lat: 35.0,
    lon: longitude,
    ce: 0,
    le: 0,
    staleSeconds: options?.staleSeconds ?? 110,
    extraDetail: "<channel>atlas</channel>"
  })
}

async function assertTracks(
  harness: MapHarness,
  alias: string,
  labels: readonly string[],
  options?: { readonly lapsed?: readonly string[] }
): Promise<SnapshotType> {
  const body = await assertGet(harness, alias, MAP_ROUTES.tracks)
  const snapshot = readSnapshot(JSON.parse(body.toString("utf8")))
  const actualLabels = snapshot.tracks.map((t) => t.label).sort()
  assert.deepEqual(actualLabels, [...labels].sort(), `Track labels mismatch for ${alias}`)
  const actualLapsed = snapshot.tracks.filter((t) => !t.current).map((t) => t.label).sort()
  const expectedLapsed = [...(options?.lapsed ?? [])].sort()
  assert.deepEqual(actualLapsed, expectedLapsed, `Lapsed tracks mismatch for ${alias}`)
  return snapshot
}

async function checkApi(harness: MapHarness): Promise<void> {
  const api = MAP_ROUTES.tracks
  const atlasId = harness.identities["atlas-viewer"]
  assert.ok(atlasId, "Missing atlas-viewer identity")

  for (const reqPath of [MAP_ROUTES.root, api, "/map/api/admin/status"]) {
    await assertGet(harness, null, reqPath, 401, { "X-SSL-Client-Cert": atlasId })
    await assertGet(harness, "unregistered", reqPath, 403)
  }
  for (const nonAdmin of ["atlas-viewer", "birch-viewer", "observer"]) {
    await assertGet(harness, nonAdmin, "/map/api/admin/status", 403)
  }

  const html = (await assertGet(harness, "atlas-viewer", MAP_ROUTES.root)).toString("utf8")
  const assetMatches = [...html.matchAll(/(?:href|src)="(\/map\/assets\/[^"]+)"/g)]
  assert.ok(html.includes("/map/assets/"), "Expected /map/assets/ in /map/ HTML")
  for (const match of assetMatches) {
    const assetPath = match[1]
    assert.ok(assetPath)
    await assertGet(harness, "atlas-viewer", assetPath)
    await assertGet(harness, null, assetPath, 401)
  }

  await assertTracks(harness, "observer", [])
  await publishFixture(harness, "atlas-sender", "ATLAS-ONE")
  await publishFixture(harness, "birch-sender", "BIRCH-ONE")
  const atlas = await assertTracks(harness, "atlas-viewer", ["ATLAS-ONE"])
  const birch = await assertTracks(harness, "birch-viewer", ["BIRCH-ONE"])
  assert.equal(atlas.isAdmin, false)
  assert.equal(birch.isAdmin, false)
  assert.equal(atlas.tiles, null)
  assert.notEqual(atlas.tracks[0]?.id, birch.tracks[0]?.id)
  assert.equal(atlas.tracks[0]?.uid, birch.tracks[0]?.uid)

  const forged = (
    await assertGet(harness, "birch-viewer", `${api}?channel=atlas`, 200, {
      "X-SSL-Client-Cert": atlasId
    })
  ).toString("utf8")
  assert.ok(forged.includes("BIRCH-ONE") && !forged.includes("ATLAS-ONE"), forged)
  await assertTracks(harness, "atlas-sender", []) // Sending alone does not grant view access.
  await publishFixture(harness, "birch-viewer", "RECEIVE-ONLY-SPOOF", { uid: "unused-uid" })
  await publishFixture(harness, "atlas-sender", "STALE", { uid: "stale-uid", staleSeconds: -1 })
  await assertTracks(harness, "birch-viewer", ["BIRCH-ONE"])
  await assertTracks(harness, "atlas-viewer", ["ATLAS-ONE"])

  // A report past its CoT stale time stays listed as a last report, under the same channel check.
  await publishFixture(harness, "atlas-sender", "ATLAS-LAPSED", {
    uid: "lapsed-uid",
    staleSeconds: 2
  })
  await sleep(2500)
  const lapsed = await assertTracks(harness, "atlas-viewer", ["ATLAS-ONE", "ATLAS-LAPSED"], {
    lapsed: ["ATLAS-LAPSED"]
  })
  const last = lapsed.tracks.find((t) => t.label === "ATLAS-LAPSED")
  assert.ok(last !== undefined, "Missing ATLAS-LAPSED track")
  assert.ok(last.updatedAt < last.staleAt && last.staleAt < Date.now() / 1000, JSON.stringify(last))
  await assertTracks(harness, "birch-viewer", ["BIRCH-ONE"])
  await assertTracks(harness, "observer", [])

  harness.grant("atlas-viewer", "atlas", "none")
  await assertTracks(harness, "atlas-viewer", [])
  await assertTracks(harness, "birch-viewer", ["BIRCH-ONE"])
  harness.grant("atlas-viewer", "atlas", "receive")
  await publishFixture(harness, "atlas-sender", "ATLAS-TWO")
  await assertTracks(harness, "atlas-viewer", ["ATLAS-TWO", "ATLAS-LAPSED"], {
    lapsed: ["ATLAS-LAPSED"]
  })

  harness.grant("atlas-sender", "atlas", "none")
  harness.grant("atlas-sender", "birch", "send")
  await assertTracks(harness, "atlas-viewer", [])
  await assertTracks(harness, "birch-viewer", ["BIRCH-ONE"])
  await publishFixture(harness, "atlas-sender", "ATLAS-NEW-CHANNEL")
  await assertTracks(harness, "birch-viewer", ["BIRCH-ONE", "ATLAS-NEW-CHANNEL"])
  harness.disableDevice("atlas-sender")
  await assertTracks(harness, "birch-viewer", ["BIRCH-ONE"])
  harness.disableDevice("birch-viewer")
  await assertGet(harness, "birch-viewer", api, 403)
}

function writeBasemap(directory: string): Buffer {
  fs.mkdirSync(path.join(directory, "12", "789"), { recursive: true })
  fs.writeFileSync(path.join(directory, "12", "789", "1606.png"), PIXEL_PNG)
  fs.writeFileSync(path.join(directory, "secret.png"), Buffer.from("not a tile", "utf8"))
  fs.writeFileSync(
    path.join(directory, "metadata.json"),
    JSON.stringify({
      name: "Fixture area",
      attribution: "Synthetic fixture",
      format: "png",
      minzoom: 10,
      maxzoom: 14,
      bounds: [-110.02, 34.98, -109.97, 35.02]
    }),
    "utf8"
  )
  return PIXEL_PNG
}

async function checkBasemapApi(harness: MapHarness, pixel: Buffer): Promise<void> {
  const snapshot = await assertTracks(harness, "observer", [])
  assert.equal(snapshot.tiles, null)
  assert.equal(snapshot.basemap?.tiles, "/map/basemap/{z}/{x}/{y}.png")
  const tile = "/map/basemap/12/789/1606.png"
  assert.deepEqual(await assertGet(harness, "observer", tile), pixel)
  await assertGet(harness, null, tile, 401)
  await assertGet(harness, "unregistered", tile, 403)
  for (const badPath of [
    "/map/basemap/12/789/1607.png",
    "/map/basemap/16/1/1.png",
    "/map/basemap/12/789/../../secret.png",
    "/map/basemap/metadata.json",
    "/map/basemap/12/789/1606.jpg"
  ]) {
    await assertGet(harness, "observer", badPath, 404)
  }
}

async function browserCheck(harness: MapHarness, channel?: string): Promise<void> {
  await using browser = await harness.browserSession({
    ...(channel !== undefined ? { channel } : {}),
    ignoreConsoleErrors: ["status of 503", "status of 403", "ERR_FAILED"]
  })

  const atlas = await browser.openPage("atlas-viewer")
  const birch = await browser.openPage("birch-viewer")

  for (const [page, own, other] of [
    [atlas, "ATLAS-ONE", "BIRCH-ONE"],
    [birch, "BIRCH-ONE", "ATLAS-ONE"]
  ] as const) {
    await expectVisible(page.getByRole("button", { name: `Select ${own} on map` }), 6000)
    await expectCount(page.getByRole("button", { name: `Select ${other} on map` }), 0)
    await expectCount(page.locator(".track-row"), 1)
    await expectCount(page.getByRole("button", { name: "Admin", exact: true }), 0)
  }
  await assertNoOverflow(atlas, "desktop isolation atlas")

  await atlas.getByRole("button", { name: "Layers", exact: true }).click()
  await expectContainsText(atlas.getByRole("region", { name: "Map layers" }), "No basemap configured")
  await atlas.keyboard.press("Escape")
  await expectCount(atlas.getByRole("region", { name: "Map layers" }), 0)

  harness.grant("atlas-viewer", "atlas", "none")
  await expectVisible(atlas.getByText("No visible tracks"), 5000)
  await expectCount(atlas.getByRole("button", { name: "Select ATLAS-ONE on map" }), 0)
  await expectVisible(birch.getByRole("button", { name: "Select BIRCH-ONE on map" }))
  await atlas.reload()
  await expectVisible(atlas.getByText("No visible tracks"), 5000)
  harness.grant("atlas-viewer", "atlas", "receive")
  await publishFixture(harness, "atlas-sender", "ATLAS-NEW")
  await expectVisible(atlas.getByRole("button", { name: "Select ATLAS-NEW on map" }), 5000)

  // Switch birch onto polling fallback to exercise transient & sustained /map/api/tracks resilience
  await birch.route("**/map/api/events", (route) =>
    route.fulfill({
      status: 200,
      headers: { "Content-Type": "text/event-stream", "Cache-Control": "no-store" },
      body: ""
    })
  )
  await birch.reload()
  await expectLiveStatus(birch, { transport: "polling", timeoutMs: 6000 })
  await expectVisible(birch.getByRole("button", { name: "Select BIRCH-ONE on map" }), 6000)

  const transient: string[] = []
  await birch.route(
    "**/map/api/tracks",
    (route: Route) => {
      transient.push(route.request().url())
      if (transient.length === 1) {
        return route.fulfill({ status: 503, body: "temporarily unavailable" })
      }
      return route.abort("failed")
    },
    { times: 2 }
  )
  const deadline = Date.now() + 8000
  while (transient.length < 2 && Date.now() < deadline) {
    await birch.waitForTimeout(100)
  }
  assert.equal(transient.length, 2, JSON.stringify(transient))
  await birch.waitForTimeout(200)
  await expectLiveStatus(birch, { transport: "polling" })
  await expectVisible(birch.getByRole("button", { name: "Select BIRCH-ONE on map" }))

  await birch.route("**/map/api/tracks", (route) => route.abort("failed"))
  await expectConnectionStatus(birch, "reconnecting", { timeoutMs: 10_000 })
  await expectCount(birch.locator(".track-marker"), 0)
  await birch.unroute("**/map/api/tracks")
  await expectLiveStatus(birch, { transport: "polling", timeoutMs: 6000 })
  await expectVisible(birch.getByRole("button", { name: "Select BIRCH-ONE on map" }))

  await birch.setViewportSize(HANDHELD_VIEWPORT)
  await assertNoOverflow(birch, "handheld isolation birch")

  harness.disableDevice("atlas-viewer")
  await expectConnectionStatus(atlas, "denied", { timeoutMs: 5000 })
  await expectCount(atlas.locator(".track-marker"), 0)
}

async function basemapCheck(harness: MapHarness, channel?: string): Promise<void> {
  await using browser = await harness.browserSession({
    ...(channel !== undefined ? { channel } : {}),
    ignoreConsoleErrors: ["status of 503"]
  })

  const page = await browser.openPage("birch-viewer", { goto: false })
  await page.route("https://tiles.example.test/**", (route) =>
    route.fulfill({
      status: 200,
      body: PIXEL_PNG,
      headers: { "access-control-allow-origin": "*", "content-type": "image/png" }
    })
  )
  await page.route("**/map/api/events", (route) =>
    route.fulfill({
      status: 200,
      headers: { "Content-Type": "text/event-stream", "Cache-Control": "no-store" },
      body: ""
    })
  )
  const tileRespPromise = page.waitForResponse(
    (response) => response.url().startsWith("https://tiles.example.test/") && response.ok(),
    { timeout: 10_000 }
  )
  const navResp = await page.goto(browser.url)
  assert.ok(navResp !== null && navResp.status() === 200)
  await tileRespPromise
  await expectLiveStatus(page, { timeoutMs: 6000 })
  await assertNoOverflow(page, "desktop configured basemap")

  await page.setViewportSize({ width: 393, height: 650 })
  for (const selector of [".maplibregl-ctrl-zoom-in", ".maplibregl-ctrl-attrib-button"]) {
    const control = page.locator(selector)
    await expectVisible(control)
    await expectCss(control, "width", "44px")
    await expectCss(control, "height", "44px")
  }
  await page.setViewportSize(HANDHELD_VIEWPORT)
  await assertNoOverflow(page, "handheld configured basemap")

  await page.getByRole("button", { name: "Layers", exact: true }).click()
  const imagery = page.getByRole("checkbox", { name: "Server imagery" })
  await expectChecked(imagery, true)
  await imagery.uncheck()
  await expectChecked(imagery, false)
  await imagery.check()
  await expectChecked(imagery, true)

  // A transient failed poll must not drop the configured imagery layer.
  const failed: number[] = []
  await page.route(
    "**/map/api/tracks",
    (route) => {
      failed.push(1)
      return route.fulfill({ status: 503, body: "" })
    },
    { times: 1 }
  )
  const deadline = Date.now() + 6000
  while (failed.length === 0 && Date.now() < deadline) {
    await page.waitForTimeout(100)
  }
  assert.ok(failed.length > 0, "Expected transient 503 poll route to fire")
  await page.waitForTimeout(200)
  await expectLiveStatus(page)
  await expectChecked(imagery, true)
}

async function main(): Promise<void> {
  const args = parseScenarioArgs(process.argv.slice(2), { browserFlag: true })
  const runBrowser = Boolean(args.browser || args.browserChannel)
  const tiles = "https://tiles.example.test/{z}/{y}/{x}.png"

  // Pass 1: HTTPS API isolation, configured basemap URL, and operator basemap tile checks
  {
    await using harness = await MapHarness.workspace(args.binary, {
      openssl: args.openssl,
      assets: args.assets,
      prefix: "rusty-tak-map-"
    })
    setupIsolation(harness)
    {
      await using _running = await harness.running()
      await checkApi(harness)
      console.log("HTTPS: mTLS, directional isolation, UID reuse, revocation and reassignment passed")
    }
    {
      await using _running = await harness.running({ tiles })
      const snapshot = await assertTracks(harness, "observer", [])
      assert.equal(snapshot.tiles, tiles)
      console.log("Configured basemap returned; latest positions cleared on restart")
    }
    const basemap = path.join(harness.dir, "basemap")
    const pixel = writeBasemap(basemap)
    {
      await using _running = await harness.running({ basemap })
      await checkBasemapApi(harness, pixel)
      console.log("Operator basemap: authenticated same-origin tiles, bounded paths")
    }
  }

  // Pass 2: Playwright browser isolation & imagery checks when --browser or --browser-channel is enabled
  if (runBrowser) {
    await using harness = await MapHarness.workspace(args.binary, {
      openssl: args.openssl,
      assets: args.assets,
      prefix: "rusty-tak-map-ui-"
    })
    setupIsolation(harness)
    {
      await using _running = await harness.running()
      await publishFixture(harness, "atlas-sender", "ATLAS-ONE")
      await publishFixture(harness, "birch-sender", "BIRCH-ONE")
      await browserCheck(harness, args.browserChannel)
      console.log("Browser: concurrent channel isolation, revocation, reload and recovery passed")
    }
    {
      await using _running = await harness.running({ tiles })
      await basemapCheck(harness, args.browserChannel)
      console.log("Browser: requested configured tiles and toggled imagery")
    }
  }
}

main().catch((err: unknown) => {
  process.stderr.write(`${err instanceof Error ? err.stack ?? err.message : String(err)}\n`)
  process.exitCode = 1
})
