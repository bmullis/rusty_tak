#!/usr/bin/env node
/**
 * Run the RT-28i offline team overview walkthrough against the compiled server.
 *
 * Three synthetic teammates (ASH, BIRCH, CEDAR) report on one channel. A coordinator
 * opens the map in a fresh browser context over a local-network address, with every
 * request outside the map origin blocked. BIRCH stops reporting while the others keep
 * moving. The coordinator identifies BIRCH from the overview, selects it once, searches
 * for CEDAR, and the run then checks that BIRCH's last report still follows channel
 * authorization.
 *
 *   node tools/ts/e2e/team_overview.ts target/debug/rusty-tak \
 *       --basemap BASEMAP_DIR --host 127.0.0.1 --evidence OUT_DIR
 */
import assert from "node:assert/strict"
import fs from "node:fs"
import fsp from "node:fs/promises"
import net from "node:net"
import path from "node:path"
import { parseArgs } from "node:util"
import { Snapshot, type Track } from "../../browser-map/ui_contracts.ts"
import {
  DEFAULT_ASSETS,
  MAP_ROUTES,
  MapHarness,
  cotTimestamp,
  expectChecked,
  expectContainsText,
  expectCount,
  expectLiveStatus,
  expectText,
  expectVisible,
  opensslCommand,
  sleep
} from "../lib/map_harness.ts"

const TEAM = ["ash", "birch", "cedar"] as const
type TeamMember = (typeof TEAM)[number]
// Birch's final report sits just south of I-40 near Coyote Rd on the USGS Topo basemap.
const BIRCH_LAST: readonly [number, number] = [34.9895, -109.985]
const TTL = 20

function buildReport(
  uid: string,
  callsign: string,
  latitude: number,
  longitude: number,
  when: Date,
  ttl: number = TTL
): string {
  const stale = new Date(when.getTime() + ttl * 1000)
  const nowZ = cotTimestamp(when)
  const staleZ = cotTimestamp(stale)
  return (
    `<event version="2.0" uid="${uid}" type="a-f-G-U-C" time="${nowZ}" ` +
    `start="${nowZ}" stale="${staleZ}" how="m-g">` +
    `<point lat="${latitude.toFixed(6)}" lon="${longitude.toFixed(6)}" hae="0" ce="10" le="10"/>` +
    `<detail><contact callsign="${callsign}" endpoint="*:-1:stcp"/>` +
    `<__group name="Cyan" role="Team Member"/>` +
    `<takv device="synthetic" platform="RT-28i fixture" os="none" version="1"/>` +
    `</detail></event>`
  )
}

function position(name: TeamMember, elapsedSec: number): readonly [number, number] {
  if (name === "birch") {
    const [lat, lon] = BIRCH_LAST
    const remaining = Math.max(0, 1 - elapsedSec / 6)
    return [lat + 0.004 * remaining, lon - 0.003 * remaining]
  }
  const angle = (elapsedSec * Math.PI * 2) / 90 + (name === "ash" ? 0 : Math.PI)
  const [cLat, cLon]: readonly [number, number] =
    name === "ash" ? [35.0035, -109.993] : [35.008, -109.97]
  return [cLat + Math.sin(angle) * 0.004, cLon + Math.cos(angle) * 0.006]
}

interface SentRecord {
  readonly time: Date
  readonly lat: number
  readonly lon: number
}

async function labelsByCallsign(
  harness: MapHarness,
  alias: string
): Promise<Record<string, Track>> {
  const snapshot = await harness.getJson(alias, MAP_ROUTES.tracks, Snapshot)
  return Object.fromEntries(snapshot.tracks.map((t) => [t.label, t]))
}

async function main(): Promise<void> {
  const parsed = parseArgs({
    args: process.argv.slice(2),
    allowPositionals: true,
    options: {
      basemap: { type: "string" },
      host: { type: "string" },
      evidence: { type: "string" },
      "browser-channel": { type: "string" },
      openssl: { type: "string" }
    }
  })

  const binaryArg = parsed.positionals[0]
  if (!binaryArg) throw new Error("Missing required positional argument: <binary>")
  if (!parsed.values.basemap) throw new Error("Missing required option: --basemap <DIR>")
  if (!parsed.values.host) throw new Error("Missing required option: --host <HOST>")
  if (!parsed.values.evidence) throw new Error("Missing required option: --evidence <DIR>")

  const binary = path.resolve(binaryArg)
  const basemap = path.resolve(parsed.values.basemap)
  const host = parsed.values.host
  const evidence = path.resolve(parsed.values.evidence)
  const browserChannel = parsed.values["browser-channel"]
  const openssl = opensslCommand(parsed.values.openssl)

  if (!fs.existsSync(path.join(DEFAULT_ASSETS, "index.html"))) {
    throw new Error("Build the browser map first with `pnpm --dir tools/browser-map build`.")
  }
  await fsp.mkdir(evidence, { recursive: true })

  const lines: string[] = []
  const log = (message: string): void => {
    const line = `${new Date().toISOString()} ${message}`
    lines.push(line)
    console.log(line)
  }

  await using harness = await MapHarness.workspace(binary, {
    openssl,
    assets: DEFAULT_ASSETS,
    prefix: "rusty-tak-rt28i-"
  })

  const san = [`${net.isIP(host) !== 0 ? "IP:" : "DNS:"}${host}`, "DNS:localhost"]
  harness.setup(san)
  harness.createChannels("team", "other")
  for (const name of TEAM) {
    harness.device(name)
    harness.grant(name, "team", "send")
  }
  harness.device("coordinator")
  harness.grant("coordinator", "team", "receive")
  harness.device("outsider")
  harness.grant("outsider", "other", "receive")
  harness.device("unregistered", { registered: false })

  await using _running = await harness.running({
    basemap,
    mapHost: host,
    mapOriginHost: host
  })

  const sent: Partial<Record<TeamMember, SentRecord>> = {}
  const stopped = new Set<TeamMember>()
  let keepRunning = true
  const startMs = Date.now()

  const publisherLoop = (async () => {
    while (keepRunning) {
      for (const name of TEAM) {
        if (stopped.has(name)) continue
        const now = new Date()
        const [lat, lon] = position(name, (Date.now() - startMs) / 1000)
        try {
          const eventXml = buildReport(`rt28i-${name}`, name.toUpperCase(), lat, lon, now)
          await harness.publishCot(name, eventXml, {
            pingUid: `rt28i-${name}-ping`,
            timeoutMs: 3000
          })
          sent[name] = {
            time: now,
            lat: Number(lat.toFixed(6)),
            lon: Number(lon.toFixed(6))
          }
        } catch (err) {
          if (keepRunning) {
            log(`${name} publish failed: ${err instanceof Error ? err.message : String(err)}`)
          }
        }
      }
      await sleep(2000)
    }
  })()

  const results: Record<string, unknown> = {
    origin_kind: "local-network address",
    map_bind: `${host}:${harness.mapPort}`
  }

  try {
    await sleep(4000)
    const requests: string[] = []
    const blocked: string[] = []
    const statuses: Record<number, string[]> = {}
    const consoleIssues: string[] = []

    await using session = await harness.browserSession({
      ...(browserChannel !== undefined ? { channel: browserChannel } : {}),
      assertOnDispose: false
    })
    results.browser = `${browserChannel ?? "chromium"} ${session.browser.version()}`
    const origin = session.origin

    const page = await session.openPage("coordinator", {
      viewport: { width: 1440, height: 900 },
      offlineOnly: true,
      blockMode: "internetdisconnected",
      onBlocked: (url) => blocked.push(url),
      goto: false
    })
    page.on("request", (req) => requests.push(req.url()))
    page.on("response", (resp) => {
      if (resp.url().includes(MAP_ROUTES.basemap)) {
        const list = statuses[resp.status()] ?? []
        list.push(resp.url().slice(origin.length))
        statuses[resp.status()] = list
      }
    })
    page.on("console", (msg) => {
      if (msg.type() === "error" || msg.type() === "warning") {
        consoleIssues.push(msg.text())
      }
    })

    // Step 1: shared basemap and a named road near BIRCH.
    const navResp = await page.goto(session.url)
    assert.ok(navResp !== null && navResp.status() === 200)
    await expectLiveStatus(page)
    for (const name of TEAM) {
      await expectVisible(
        page.getByRole("button", { name: new RegExp(`^Select ${name.toUpperCase()} on map`) })
      )
    }
    await page.getByRole("button", { name: "Layers", exact: true }).click()
    await expectChecked(page.getByRole("region", { name: "Map layers" }).getByRole("checkbox"), true)
    await page.keyboard.press("Escape")
    await expectCount(page.locator(".track-marker"), 3, 10_000)
    await page.waitForTimeout(1500)
    await page.screenshot({ path: path.join(evidence, "1-overview.png") })
    log("Overview: three teammates on the operator basemap")

    // Step 2: BIRCH stops; the other two continue.
    stopped.add("birch")
    const last = sent.birch
    assert.ok(last !== undefined, "BIRCH never published before stop")
    results.birch_last_sent = last.time.toISOString()
    results.birch_last_position = [last.lat, last.lon]
    log(`BIRCH stopped after report at ${last.time.toISOString()}`)

    const birchMarker = page.getByRole("button", {
      name: "Select BIRCH on map, no current report"
    })
    await expectVisible(birchMarker, (TTL + 10) * 1000)
    results.birch_lapsed_seen = new Date().toISOString()
    await expectText(page.locator(".lapsed-summary"), "1 without a current report")
    await expectContainsText(page.locator(".track-row").first(), "BIRCH")
    await expectContainsText(page.locator(".track-row").first(), "No current report")

    const beforeRaw = await labelsByCallsign(harness, "coordinator")
    const before = Object.fromEntries(
      Object.entries(beforeRaw).map(([k, v]) => [k, [v.latitude, v.longitude, v.current] as const])
    )
    await page.waitForTimeout(4500)
    const afterRaw = await labelsByCallsign(harness, "coordinator")
    const after = Object.fromEntries(
      Object.entries(afterRaw).map(([k, v]) => [k, [v.latitude, v.longitude, v.current] as const])
    )
    for (const name of ["ASH", "CEDAR"] as const) {
      const b = before[name]
      const a = after[name]
      assert.ok(b !== undefined && a !== undefined && b[2] && a[2], JSON.stringify({ before, after }))
      assert.ok(b[0] !== a[0] || b[1] !== a[1], `${name} did not move`)
    }
    assert.deepEqual(before.BIRCH, after.BIRCH)
    assert.equal(after.BIRCH?.[2], false)
    results.moving_while_birch_lapsed = { before, after }

    // Zoom to BIRCH's last position on the basemap, then select it once from the overview.
    assert.equal(await page.locator("input[type=search]").inputValue(), "")
    await page.locator(".track-row").first().click()
    const details = page.getByRole("region", { name: "Selected track" })
    await expectContainsText(details, "No current report")
    const reported = details.locator("time").nth(1)
    const exactTime = await reported.getAttribute("datetime")
    assert.ok(exactTime !== null)
    assert.equal(exactTime.slice(0, 19), last.time.toISOString().slice(0, 19))
    const reportedText = (await reported.innerText()).trim()
    assert.ok(reportedText.endsWith(" UTC") && !reportedText.includes(exactTime), reportedText)
    await page.waitForTimeout(1500)
    await page.screenshot({ path: path.join(evidence, "2-birch-selected.png") })
    results.birch_selected_details = await details.innerText()
    log("BIRCH selected once from the overview")

    await page.mouse.move(872, 482)
    for (let i = 0; i < 3; i += 1) {
      await page.mouse.wheel(0, -400)
      await page.waitForTimeout(400)
    }
    await page.waitForTimeout(2500)
    await page.screenshot({ path: path.join(evidence, "3-birch-basemap.png") })

    // Step 3: search a known teammate by callsign.
    await page.getByRole("searchbox", { name: "Search tracks" }).fill("cedar")
    await expectCount(page.locator(".track-row"), 1)
    await page.locator(".track-row").first().click()
    const cedar = (await labelsByCallsign(harness, "coordinator")).CEDAR
    assert.ok(cedar !== undefined)
    await expectContainsText(details, "Current")
    await expectContainsText(details, "CEDAR")
    results.cedar_selected_details = await details.innerText()
    results.cedar_api = cedar
    await page.waitForTimeout(1000)
    await page.screenshot({ path: path.join(evidence, "4-cedar-search.png") })
    await page.getByRole("searchbox", { name: "Search tracks" }).fill("")
    log("CEDAR found by search and selected")

    // Authorization still applies to BIRCH's last report.
    assert.deepEqual(await labelsByCallsign(harness, "outsider"), {})
    harness.grant("coordinator", "team", "none")
    await expectVisible(page.getByText("No visible tracks"))
    await expectCount(page.locator(".track-marker"), 0)
    harness.grant("coordinator", "team", "receive")
    await expectVisible(birchMarker)
    harness.grant("birch", "team", "none")
    await expectCount(birchMarker, 0)
    await expectCount(page.locator(".track-marker"), 2)
    assert.deepEqual(Object.keys(await labelsByCallsign(harness, "coordinator")).sort(), ["ASH", "CEDAR"])
    log("Last report hidden after viewer revocation and after publisher revocation")

    const external = requests.filter(
      (u) => !u.startsWith(`${origin}/`) && !u.startsWith("data:") && !u.startsWith("blob:")
    )
    const tiles = requests.filter((u) => u.includes(MAP_ROUTES.basemap))
    results.requests_total = requests.length
    results.basemap_tile_requests = tiles.length
    results.blocked_external_requests = blocked
    results.basemap_tile_statuses = Object.fromEntries(
      Object.entries(statuses).map(([k, v]) => [k, v.length])
    )
    results.basemap_tile_examples = Object.fromEntries(
      Object.entries(statuses).map(([k, v]) => [k, v.slice(0, 3)])
    )
    // Record both console errors and warnings in walkthrough.json for headless diagnostics
    // (SwiftShader/WebGL software rendering can emit benign warnings), while asserting zero
    // console errors and zero page errors below.
    results.console_errors = consoleIssues.slice(0, 20)
    assert.equal(external.length, 0, JSON.stringify(external))
    assert.equal(blocked.length, 0, JSON.stringify(blocked))
    assert.ok((statuses[200]?.length ?? 0) > 0, `no basemap tiles loaded: ${JSON.stringify(statuses)}`)
    assert.deepEqual(Object.keys(statuses), ["200"], JSON.stringify(statuses))
    assert.equal(session.consoleErrors.length, 0, JSON.stringify(session.consoleErrors))
    assert.equal(session.pageErrors.length, 0, JSON.stringify(session.pageErrors))

    for (const checkPath of ["/map/basemap/14/3186/6489.jpg", MAP_ROUTES.tracks]) {
      assert.equal((await harness.get(null, checkPath)).status, 401)
      assert.equal((await harness.get("unregistered", checkPath)).status, 403)
    }
    results.tile_without_certificate = 401
    results.tile_unregistered_certificate = 403
  } finally {
    keepRunning = false
    await publisherLoop
  }

  results.log = lines
  fs.writeFileSync(path.join(evidence, "walkthrough.json"), `${JSON.stringify(results, null, 2)}\n`, "utf8")
  console.log("Walkthrough passed")
}

main().catch((err: unknown) => {
  process.stderr.write(`${err instanceof Error ? err.stack ?? err.message : String(err)}\n`)
  process.exitCode = 1
})
