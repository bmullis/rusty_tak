#!/usr/bin/env node
/**
 * Open an authenticated Chrome preview with synthetic shares and dark USGS topo.
 */
import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import fs from "node:fs"
import fsp from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { fileURLToPath } from "node:url"
import { parseArgs } from "node:util"
import {
  SharedObjectCreated,
  readSharedObjectFixtures,
  type ShareObjectRequest
} from "../browser-map/ui_contracts.ts"
import {
  DEFAULT_ASSETS,
  MAP_ROUTES,
  MapHarness,
  PANEL_LABELS,
  REPO_ROOT,
  TOOLS_TS_DIR,
  buildMarkerXml,
  buildRustyTak,
  expectLiveStatus,
  opensslCommand
} from "./lib/map_harness.ts"

const FIXTURES_PATH = path.join(REPO_ROOT, "docs", "evidence", "browser-map-sharing", "fixtures.json")

const REFERENCE_TRACKS = [
  ["atlas-west", "ATLAS NW", 35.007, -110.010],
  ["atlas-east", "ATLAS SE", 34.992, -109.990]
] as const

async function darkBasemap(): Promise<string> {
  const cacheBase = process.env.XDG_CACHE_HOME || path.join(os.homedir(), ".cache")
  const cacheRoot = path.join(cacheBase, "rusty-tak")
  const basemap = path.join(cacheRoot, "atlas-dark-topo-v1")
  const metadata = path.join(basemap, "metadata.json")
  if (fs.existsSync(metadata)) {
    return basemap
  }

  await fsp.mkdir(cacheRoot, { recursive: true })
  process.stdout.write(
    "Preparing dark USGS topo for the exercise area. This is a one-time download.\n"
  )
  const staging = await fsp.mkdtemp(path.join(cacheRoot, "basemap-"))
  try {
    const prepared = path.join(staging, "tiles")
    execFileSync(
      process.execPath,
      [
        path.join(TOOLS_TS_DIR, "prepare_basemap.ts"),
        "--bounds=-110.025,34.975,-109.965,35.028",
        "--min-zoom",
        "11",
        "--max-zoom",
        "15",
        "--name",
        "USGS Topographic · Low light",
        "--dark",
        "--out",
        prepared
      ],
      { stdio: "inherit" }
    )
    try {
      await fsp.rename(prepared, basemap)
    } catch (err) {
      if (!fs.existsSync(metadata)) throw err
    }
  } finally {
    await fsp.rm(staging, { recursive: true, force: true })
  }
  return basemap
}

function provisionPreview(harness: MapHarness): void {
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
}

function usage(): string {
  return [
    "Usage: node tools/ts/preview_map.ts [--check] [--browser-channel CHANNEL] [--openssl PATH]",
    "",
    "Open an authenticated Chrome preview with synthetic shares and dark USGS topo.",
    "",
    "Options:",
    "  --check                    Verify startup headlessly and exit",
    "  --browser-channel CHANNEL  Playwright browser channel (default: chrome when interactive, bundled Chromium in --check unless specified)",
    "  --openssl PATH             Path to OpenSSL 3 (default: auto-discover)",
    "  -h, --help                 Show this help message"
  ].join("\n")
}

export async function main(argv: readonly string[] = process.argv.slice(2)): Promise<number> {
  const parsed = parseArgs({
    args: [...argv],
    allowPositionals: false,
    options: {
      check: { type: "boolean", default: false },
      "browser-channel": { type: "string" },
      openssl: { type: "string" },
      help: { type: "boolean", short: "h", default: false }
    }
  })

  if (parsed.values.help) {
    process.stdout.write(`${usage()}\n`)
    return 0
  }

  const headless = Boolean(parsed.values.check)
  const channel = parsed.values["browser-channel"] ?? (headless ? undefined : "chrome")
  const basemap = await darkBasemap()
  const binary = buildRustyTak()
  const openssl = opensslCommand(parsed.values.openssl)

  await using harness = await MapHarness.workspace(binary, {
    openssl,
    assets: DEFAULT_ASSETS,
    prefix: "rustytak-dark-preview-"
  })
  provisionPreview(harness)
  await using _running = await harness.running({
    basemap,
    points: "points.sqlite"
  })

  const fixtures = readSharedObjectFixtures(JSON.parse(fs.readFileSync(FIXTURES_PATH, "utf8")))
  const expiresAt = Math.floor(Date.now() / 1000) + 3600
  for (const fixture of fixtures) {
    const payload: ShareObjectRequest = {
      kind: fixture.kind,
      name: fixture.name,
      vertices: fixture.vertices,
      channel: "ops",
      expiresAt
    }
    await harness.postJson("coordinator", MAP_ROUTES.objects, payload, SharedObjectCreated, {
      expectedStatus: 201
    })
  }

  const tracksXml = REFERENCE_TRACKS.map(([uid, callsign, lat, lon]) =>
    buildMarkerXml({
      uid,
      callsign,
      lat,
      lon,
      hae: 0,
      ce: 0,
      le: 0,
      staleSeconds: 3600
    })
  ).join("")
  await harness.publishCot("other_sender", tracksXml, { pingUid: "preview-tracks-ping" })

  await using session = await harness.browserSession({
    ...(channel !== undefined ? { channel } : {}),
    headless,
    args: ["--window-size=1280,860"]
  })

  const page = await session.openPage("coordinator", {
    viewport: headless ? { width: 1280, height: 860 } : null,
    goto: false
  })

  const tileLoaded = page.waitForResponse(
    (response) => response.url().includes(MAP_ROUTES.basemap) && response.ok(),
    { timeout: 15_000 }
  )
  try {
    const navResponse = await page.goto(`${harness.mapOrigin}${MAP_ROUTES.root}`)
    assert.ok(
      navResponse !== null && navResponse.status() === 200,
      `GET ${MAP_ROUTES.root} failed: ${navResponse ? navResponse.status() : "null"}`
    )
    await tileLoaded
  } catch (err) {
    void tileLoaded.catch(() => {})
    throw err
  }
  const statusText = await expectLiveStatus(page)

  await page.getByRole("button", { name: PANEL_LABELS.objects }).click()
  const rows = page.locator(".object-row")
  await rows.nth(fixtures.length - 1).waitFor({ state: "visible", timeout: 10_000 })
  assert.equal(await rows.count(), fixtures.length)

  if (headless) {
    process.stdout.write(
      `Verified dark map preview: basemap tile loaded, status="${statusText}", ${fixtures.length} shared objects.\n`
    )
    return 0
  }

  await page.bringToFront()
  process.stdout.write(
    "Dark map opened in Chrome. Close the preview window or press Ctrl+C to stop it.\n"
  )

  const controller = new AbortController()
  const onSignal = () => controller.abort()
  process.once("SIGINT", onSignal)
  process.once("SIGTERM", onSignal)

  try {
    while (!controller.signal.aborted && session.browser.isConnected() && !page.isClosed()) {
      await page.waitForTimeout(1000).catch(() => {})
    }
  } finally {
    process.removeListener("SIGINT", onSignal)
    process.removeListener("SIGTERM", onSignal)
  }
  return 0
}

const isEntrypoint =
  process.argv[1] !== undefined && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)

if (isEntrypoint) {
  main()
    .then((code) => {
      process.exitCode = code
    })
    .catch((err: unknown) => {
      process.stderr.write(`${err instanceof Error ? err.message : String(err)}\n`)
      process.exitCode = 1
    })
}
