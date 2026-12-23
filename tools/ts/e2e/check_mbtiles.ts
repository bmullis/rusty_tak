#!/usr/bin/env node
/**
 * End-to-end Playwright verification for RT-40 built-in `.mbtiles` offline tile server.
 */
import assert from "node:assert/strict"
import path from "node:path"
import { Schema } from "effect"
import {
  HANDHELD_VIEWPORT,
  MapHarness,
  assertNoOverflow,
  expectChecked,
  expectContainsText,
  expectCount,
  expectLiveStatus,
  expectVisible,
  makeSolidPng,
  parseScenarioArgs,
  writeRasterMbtiles,
  writeVectorMbtiles
} from "../lib/map_harness.ts"

const PIXEL_PNG = makeSolidPng(256, 256, [24, 30, 38])

const TileMetadataSchema = Schema.Struct({
  name: Schema.String,
  format: Schema.String,
  attribution: Schema.String
})

async function runRasterPass(
  harness: MapHarness,
  channel: string | undefined,
  sampleTile: { readonly z: number; readonly x: number; readonly y: number }
): Promise<void> {
  const tilePath = `/map/tiles/${sampleTile.z}/${sampleTile.x}/${sampleTile.y}.png`

  // 1. Direct HTTPS verification: mTLS enforcement, headers, bounds
  assert.equal((await harness.get(null, tilePath)).status, 401)
  assert.equal((await harness.get("unregistered", tilePath)).status, 403)
  const tileResp = await harness.get("viewer", tilePath)
  assert.equal(tileResp.status, 200, `expected 200 on tile, got ${tileResp.status}`)
  assert.deepEqual(tileResp.body, PIXEL_PNG)
  assert.equal(tileResp.headers["content-type"], "image/png")
  assert.equal(tileResp.headers["cache-control"], "private, max-age=300")

  const metaResp = await harness.get("viewer", "/map/tiles/metadata.json")
  assert.equal(metaResp.status, 200)
  assert.equal(metaResp.headers["cache-control"], "no-store")
  const meta = metaResp.decode(TileMetadataSchema)
  assert.equal(meta.name, "Offline Field Topo")
  assert.equal(meta.format, "png")
  assert.equal(meta.attribution, "Synthetic Offline Topo Public Domain")

  assert.equal((await harness.get("viewer", "/map/tiles/23/0/0.png")).status, 400)

  await harness.publishTrack("sender", {
    uid: "rt40-ATLAS-MBTILES",
    callsign: "ATLAS-MBTILES",
    cotType: "a-f-G-U-C",
    lat: 35.0,
    lon: -109.995,
    staleSeconds: 300
  })

  // 2. Playwright verification (desktop 1280x800 & handheld 390x844, air-gapped)
  const tileResponses: Array<readonly [number, string | undefined, string | undefined]> = []
  await using browser = await harness.browserSession(channel !== undefined ? { channel } : undefined)
  const page = await browser.openPage("viewer", { offlineOnly: true, goto: false })
  const origin = browser.origin

  page.on("response", (resp) => {
    const urlStr = resp.url()
    if (urlStr.startsWith(`${origin}/map/tiles/`) && !urlStr.endsWith("metadata.json")) {
      const hdrs = resp.headers()
      tileResponses.push([resp.status(), hdrs["content-type"], hdrs["cache-control"]])
    }
  })

  const firstTilePromise = page.waitForResponse(
    (resp) =>
      resp.url().startsWith(`${origin}/map/tiles/`) &&
      !resp.url().endsWith("metadata.json") &&
      resp.status() === 200,
    { timeout: 10_000 }
  )
  const navResp = await page.goto(browser.url)
  assert.ok(navResp !== null && navResp.status() === 200)
  await firstTilePromise

  await expectLiveStatus(page, { timeoutMs: 6000 })
  await expectVisible(page.getByRole("button", { name: "Select ATLAS-MBTILES on map" }), 6000)
  const xssRan = await page.evaluate(
    () => Boolean((window as unknown as { __rt40_xss?: unknown }).__rt40_xss)
  )
  assert.equal(xssRan, false, "XSS executed from attribution!")
  assert.ok(tileResponses.length > 0, "expected at least one MBTiles tile response")
  for (const [statusCode, ctype, cacheCtrl] of tileResponses) {
    assert.equal(statusCode, 200, `unexpected tile status: ${JSON.stringify(tileResponses)}`)
    assert.equal(ctype, "image/png", `unexpected tile content-type: ${String(ctype)}`)
    assert.equal(cacheCtrl, "private, max-age=300", `unexpected tile cache-control: ${String(cacheCtrl)}`)
  }

  // Desktop Layers popover checks
  await page.getByRole("button", { name: "Layers", exact: true }).click()
  const layers = page.getByRole("region", { name: "Map layers" })
  await expectVisible(layers)
  const checkbox = layers.getByRole("checkbox", { name: "Offline Field Topo" })
  await expectChecked(checkbox, true)
  await expectContainsText(layers, "Offline MBTiles · PNG · z11–z13")
  await expectContainsText(layers, "Synthetic Offline Topo Public Domain")
  await checkbox.uncheck()
  await expectChecked(checkbox, false)
  await checkbox.check()
  await expectChecked(checkbox, true)
  await assertNoOverflow(page, "desktop raster MBTiles")

  // Handheld 390x844 checks
  await page.setViewportSize(HANDHELD_VIEWPORT)
  await expectVisible(layers)
  await assertNoOverflow(page, "handheld raster MBTiles")

  await page.keyboard.press("Escape")
  await expectCount(layers, 0)
}

async function runVectorPass(
  harness: MapHarness,
  channel: string | undefined,
  expectedGz: Buffer
): Promise<void> {
  const resp = await harness.get("viewer", "/map/tiles/12/789/1606.pbf")
  assert.equal(resp.status, 200)
  assert.deepEqual(resp.body, expectedGz)
  assert.equal(resp.headers["content-type"], "application/vnd.mapbox-vector-tile")
  assert.equal(resp.headers["content-encoding"], "gzip")
  assert.equal(resp.headers["cache-control"], "private, max-age=300")

  await using browser = await harness.browserSession(channel !== undefined ? { channel } : undefined)
  const page = await browser.openPage("viewer")
  await expectLiveStatus(page, { timeoutMs: 6000 })

  await page.getByRole("button", { name: "Layers", exact: true }).click()
  const layers = page.getByRole("region", { name: "Map layers" })
  await expectVisible(layers)
  await expectContainsText(layers, "Offline Vector Grid")
  await expectContainsText(layers, "Vector MBTiles (.pbf) · z10–z14")
  await expectContainsText(layers, "Synthetic Vector Attribution")
  await assertNoOverflow(page, "desktop vector MBTiles")

  await page.setViewportSize(HANDHELD_VIEWPORT)
  await assertNoOverflow(page, "handheld vector MBTiles")
}

async function main(): Promise<void> {
  const args = parseScenarioArgs()
  await using harness = await MapHarness.workspace(args.binary, {
    openssl: args.openssl,
    assets: args.assets,
    prefix: "rusty-tak-mbtiles-"
  })
  harness.setup()
  harness.createChannels("ops")
  harness.device("sender")
  harness.device("viewer")
  harness.device("unregistered", { registered: false })
  harness.grant("sender", "ops", "send")
  harness.grant("viewer", "ops", "receive")

  const rasterPath = path.join(harness.dir, "raster.mbtiles")
  const sampleTile = writeRasterMbtiles(rasterPath, PIXEL_PNG)
  {
    await using _running = await harness.running({ mbtiles: rasterPath })
    await runRasterPass(harness, args.browserChannel, sampleTile)
  }

  const vectorPath = path.join(harness.dir, "vector.mbtiles")
  const gzPayload = writeVectorMbtiles(vectorPath)
  {
    await using _running = await harness.running({ mbtiles: vectorPath })
    await runVectorPass(harness, args.browserChannel, gzPayload)
  }

  console.log(
    "RT-40 offline .mbtiles tile server Playwright checks passed (desktop 1280x800 & handheld 390x844)."
  )
}

main().catch((err: unknown) => {
  process.stderr.write(`${err instanceof Error ? err.stack ?? err.message : String(err)}\n`)
  process.exitCode = 1
})
