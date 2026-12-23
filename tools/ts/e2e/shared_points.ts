#!/usr/bin/env node
/**
 * Run the RT-28j shared-point walkthrough against the compiled server.
 *
 * A coordinator shares named points from the browser, each to exactly one channel
 * and with the expiry shown before sharing. Other identities watch in the browser
 * and through CoT stream sessions, which hold the same mutual-TLS connection a TAK
 * client does. Covers placement/resize/drag/keyboard, live delivery, unauthorized
 * viewer, denied API writes, reconnect, revocation while disconnected, withdrawal
 * with stale-poll race protection, restart durability, expiry, and late join.
 *
 *   node tools/ts/e2e/shared_points.ts target/debug/rusty-tak \
 *       --evidence OUT_DIR [--placement-only] [--basemap DIR]
 */
import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import fs from "node:fs"
import fsp from "node:fs/promises"
import path from "node:path"
import { parseArgs } from "node:util"
import type { Locator, Page, Request, Route } from "playwright"
import {
  LIVE_STATUS_LABELS,
  Snapshot,
  type SharedPoint,
  type Sharing
} from "../../browser-map/ui_contracts.ts"
import {
  DEFAULT_ASSETS,
  LINK_STATUS_SELECTOR,
  MAP_ROUTES,
  MapHarness,
  PANEL_LABELS,
  buildMarkerXml,
  expectAttribute,
  expectContainsText,
  expectCount,
  expectCss,
  expectDisabled,
  expectEnabled,
  expectFocused,
  expectInViewport,
  expectLiveStatus,
  expectNotText,
  expectText,
  expectValue,
  expectVisible,
  freePort,
  opensslCommand,
  sleep,
  type CotStream
} from "../lib/map_harness.ts"

const POINTS = {
  EXPIRE: ["Yellow", -256, "5 minutes", 5 * 60],
  RALLY: ["Blue", -16776961, "24 hours", 24 * 3600],
  WITHDRAW: ["Green", -16711936, "1 hour", 3600]
} as const

type PointName = keyof typeof POINTS

const TRACKS = [
  ["atlas-a", "ASH", 35.002, -109.999],
  ["atlas-b", "BIRCH", 34.998, -109.99],
  ["atlas-c", "CEDAR", 34.996, -109.996]
] as const

const LATE_JOIN = 5 * 60 + 10
const ATAK_PKG = "com.atakmap.app.civ"

function stamp(when: Date = new Date()): string {
  return when.toISOString()
}

function epoch(iso: string): number {
  return Date.parse(iso) / 1000
}

class NativeAtak {
  readonly dir: string
  readonly log: (msg: string) => void
  readonly enabled: boolean
  readonly pause: boolean

  constructor(evidence: string, log: (msg: string) => void, enabled: boolean, pause: boolean) {
    this.dir = path.join(evidence, "atak")
    this.log = log
    this.enabled = enabled
    this.pause = pause
    if (enabled) {
      fs.mkdirSync(this.dir, { recursive: true })
    }
  }

  private adb(...args: string[]): Buffer {
    return execFileSync("adb", args, { stdio: ["ignore", "pipe", "pipe"] })
  }

  async restart(reason: string): Promise<void> {
    if (!this.enabled) return
    this.adb("shell", "am", "force-stop", ATAK_PKG)
    await sleep(2000)
    this.adb("shell", "monkey", "-p", ATAK_PKG, "-c", "android.intent.category.LAUNCHER", "1")
    this.log(`ATAK restarted: ${reason}`)
  }

  stop(reason: string): void {
    if (!this.enabled) return
    this.adb("shell", "am", "force-stop", ATAK_PKG)
    this.log(`ATAK stopped: ${reason}`)
  }

  async checkpoint(name: string, settleSec: number = 20): Promise<void> {
    if (!this.enabled) return
    await sleep(settleSec * 1000)
    if (this.pause) {
      const proceed = path.join(this.dir, `continue-${name}`)
      this.log(`ATAK checkpoint ${name}: waiting for ${proceed}`)
      while (!fs.existsSync(proceed)) {
        await sleep(500)
      }
    }
    fs.writeFileSync(path.join(this.dir, `${name}.png`), this.adb("exec-out", "screencap", "-p"))
    this.log(`ATAK screenshot ${name}.png`)
  }
}

function pointRow(page: Page, name: string): Locator {
  return page.locator(".point-row", { has: page.locator("strong").getByText(name, { exact: true }) })
}

const tilePending = new WeakMap<Page, Set<Request>>()

function trackTiles(page: Page): void {
  const pending = new Set<Request>()
  tilePending.set(page, pending)
  page.on("request", (req) => {
    if (req.url().includes(MAP_ROUTES.basemap)) pending.add(req)
  })
  page.on("requestfinished", (req) => pending.delete(req))
  page.on("requestfailed", (req) => pending.delete(req))
}

async function snap(page: Page, filePath: string): Promise<void> {
  const statusEl = page.locator(LINK_STATUS_SELECTOR)
  for (let i = 0; i < 5; i += 1) {
    await expectLiveStatus(page, { timeoutMs: 10_000 })
    let quiet = 0
    const deadline = Date.now() + 15_000
    while (quiet < 4 && Date.now() < deadline) {
      await page.waitForTimeout(250)
      const pendingCount = tilePending.get(page)?.size ?? 0
      quiet = pendingCount === 0 ? quiet + 1 : 0
    }
    const text = ((await statusEl.textContent()) ?? "").trim()
    if ((LIVE_STATUS_LABELS as readonly string[]).includes(text)) {
      break
    }
  }
  await page.screenshot({ path: filePath })
}

async function armPin(page: Page, color: string): Promise<void> {
  await page.getByRole("button", { name: "Share a point" }).click()
  const choices = page.getByRole("region", { name: "Spot Map colors" })
  await expectText(choices.getByRole("button"), ["Red", "Blue", "Green", "Yellow", "White"])
  for (const choice of await choices.getByRole("button").all()) {
    const bounds = await choice.boundingBox()
    assert.ok(bounds !== null && bounds.width >= 44 && bounds.height >= 44, JSON.stringify(bounds))
  }
  await choices.getByRole("button", { name: color }).click()
  await expectCount(choices, 0)
  await expectCount(page.locator(".point-marker.draft"), 0)
}

async function dropPin(page: Page, color: string, x: number, y: number): Promise<Locator> {
  await page.mouse.click(x, y)
  const pin = page.locator(".point-marker.draft")
  await expectContainsText(pin.locator(".marker-label"), `${color} point `)
  await expectCss(pin, "position", "absolute")
  const bounds = await pin.boundingBox()
  assert.ok(bounds !== null && bounds.width >= 44 && bounds.height >= 44, JSON.stringify(bounds))
  const inspector = page.getByRole("region", { name: "Selected map point" })
  await expectContainsText(inspector.locator("strong"), `${color} point `)
  return inspector
}

interface GeometrySnapshot {
  readonly canvas: { readonly x: number; readonly y: number; readonly width: number; readonly height: number }
  readonly framebuffer: readonly [number, number]
  readonly pixel_ratio: number
  readonly tip: readonly [number, number]
  readonly anchor: readonly [number, number]
  readonly tracks: Record<string, readonly [number, number]>
}

async function readGeometry(page: Page): Promise<GeometrySnapshot> {
  return page.evaluate(() => {
    const rect = (selector: string) => {
      const el = document.querySelector(selector)
      if (!el) throw new Error(`Missing element ${selector}`)
      return el.getBoundingClientRect()
    }
    const canvas = document.querySelector<HTMLCanvasElement>(".maplibregl-canvas")
    if (!canvas) throw new Error("Missing .maplibregl-canvas")
    const { x, y, width, height } = canvas.getBoundingClientRect()
    const pin = rect(".draft .point-pin")
    const anchor = rect(".point-marker.draft")
    const tracks: Record<string, [number, number]> = {}
    for (const node of Array.from(document.querySelectorAll(".track-marker"))) {
      const box = node.getBoundingClientRect()
      const label = node.getAttribute("aria-label") ?? ""
      tracks[label] = [box.x + box.width / 2, box.y + box.height / 2]
    }
    return {
      canvas: { x, y, width, height },
      framebuffer: [canvas.width, canvas.height] as const,
      pixel_ratio: devicePixelRatio,
      tip: [pin.x + pin.width / 2, pin.bottom] as const,
      anchor: [anchor.x + anchor.width / 2, anchor.bottom] as const,
      tracks
    }
  })
}

function assertPixel(
  actual: readonly [number, number] | undefined,
  expected: readonly [number, number]
): void {
  assert.ok(actual !== undefined, `Expected pixel ${JSON.stringify(expected)}, got undefined`)
  assert.ok(
    Math.abs(actual[0] - expected[0]) <= 1 && Math.abs(actual[1] - expected[1]) <= 1,
    `Pixel mismatch: actual=${JSON.stringify(actual)} expected=${JSON.stringify(expected)}`
  )
}

async function resizeMap(page: Page, width: number, height: number): Promise<void> {
  await page.setViewportSize({ width, height })
  await page.waitForFunction(() => {
    const map = document.querySelector("#map")
    const canvas = map?.querySelector("canvas")
    if (!map || !canvas) return false
    return (
      canvas.style.width === `${map.clientWidth}px` &&
      canvas.style.height === `${map.clientHeight}px` &&
      canvas.width === Math.round(map.clientWidth * devicePixelRatio) &&
      canvas.height === Math.round(map.clientHeight * devicePixelRatio)
    )
  })
  const controls = await page.getByRole("group", { name: "Map tools" }).boundingBox()
  assert.ok(
    controls !== null && controls.x >= 0 && controls.x + controls.width <= width,
    JSON.stringify(controls)
  )
}

async function fetchSharing(harness: MapHarness, alias: string): Promise<Sharing> {
  const snapshot = await harness.getJson(alias, MAP_ROUTES.tracks, Snapshot)
  assert.ok(snapshot.sharing !== null && snapshot.sharing !== undefined, "Missing sharing in snapshot")
  return snapshot.sharing
}

async function visiblePoints(
  harness: MapHarness,
  alias: string
): Promise<Record<string, SharedPoint>> {
  const sharing = await fetchSharing(harness, alias)
  return Object.fromEntries(sharing.points.map((p) => [p.name, p]))
}

async function checkPlacement(
  page: Page,
  harness: MapHarness,
  evidence: string
): Promise<Record<string, GeometrySnapshot>> {
  await expectCount(page.locator(".track-marker"), 3, 6000)
  // Let the first camera fit finish before taking the reference click.
  await page.waitForTimeout(500)
  await page.mouse.click(830, 390)
  await expectCount(page.locator(".point-marker.draft"), 0)
  await page.getByRole("button", { name: "Share a point" }).click()
  await snap(page, path.join(evidence, "0-spot-map-choices.png"))
  await page.getByRole("button", { name: "Share a point" }).click()
  await armPin(page, "Blue")
  let draft = await dropPin(page, "Blue", 830, 390)
  const coords = draft.locator(".pin-coordinates")
  const before = await readGeometry(page)
  assertPixel(before.tip, [830, 390])
  assertPixel(before.anchor, [830, 390])
  const originalCoords = ((await coords.textContent()) ?? "").trim()
  await expectDisabled(draft.getByRole("button", { name: "Share", exact: true }))
  assert.deepEqual(await visiblePoints(harness, "coordinator"), {})
  await snap(page, path.join(evidence, "0-desktop-draft.png"))

  await resizeMap(page, 600, 650)
  const narrow = await readGeometry(page)
  const dx = narrow.canvas.x - before.canvas.x + (narrow.canvas.width - before.canvas.width) / 2
  const dy = narrow.canvas.y - before.canvas.y + (narrow.canvas.height - before.canvas.height) / 2
  assertPixel(narrow.tip, [830 + dx, 390 + dy])
  assertPixel(narrow.anchor, [830 + dx, 390 + dy])
  assert.equal(Object.keys(narrow.tracks).length, 3)
  for (const [label, [tx, ty]] of Object.entries(before.tracks)) {
    assertPixel(narrow.tracks[label], [tx + dx, ty + dy])
  }
  await expectText(coords, originalCoords)
  await snap(page, path.join(evidence, "0-resized-draft.png"))

  const [ax, ay] = narrow.anchor
  await page.mouse.move(ax, ay - 16)
  await page.mouse.down()
  await page.mouse.move(ax - 50, ay + 14, { steps: 8 })
  await page.mouse.up()
  await expectNotText(coords, originalCoords)
  const moved = await readGeometry(page)
  assertPixel(moved.tip, [ax - 50, ay + 30])
  await draft.getByRole("button", { name: "Discard" }).click()
  await expectCount(page.locator(".point-marker.draft"), 0)

  await resizeMap(page, 393, 650)
  await armPin(page, "White")
  const hhMapBox = await page.locator("#map").boundingBox()
  const hhToolsBox = await page.locator(".map-tools").boundingBox()
  assert.ok(hhMapBox !== null && hhToolsBox !== null)
  const hhClickX = Math.round(hhMapBox.x + hhMapBox.width * 0.68)
  const hhClickY = Math.round(
    Math.min(
      hhMapBox.y + hhMapBox.height - 48,
      Math.max(hhToolsBox.y + hhToolsBox.height + 24, hhMapBox.y + hhMapBox.height * 0.55)
    )
  )
  draft = await dropPin(page, "White", hhClickX, hhClickY)
  const handheld = await readGeometry(page)
  assertPixel(handheld.tip, [hhClickX, hhClickY])
  assert.equal(Object.keys(handheld.tracks).length, 3)
  await expectInViewport(draft.getByLabel("Expiry"))
  await expectInViewport(draft.getByRole("button", { name: "Share", exact: true }))
  await expectInViewport(draft.getByRole("button", { name: "Discard" }))
  await draft.getByRole("button", { name: "Discard" }).click()
  assert.deepEqual(await visiblePoints(harness, "coordinator"), {})

  await resizeMap(page, 1200, 760)
  await armPin(page, "Red")
  draft = await dropPin(page, "Red", 830, 390)
  const restored = await readGeometry(page)
  assertPixel(restored.tip, [830, 390])
  for (const [label, center] of Object.entries(before.tracks)) {
    assertPixel(restored.tracks[label], center)
  }

  const longChannel = "a".repeat(64)
  harness.operator("channel", "create", "--name", longChannel)
  harness.grant("coordinator", longChannel, "send")
  const channels = draft.getByLabel("Channel")
  await expectCount(channels.locator("option", { hasText: longChannel }), 1)
  await channels.selectOption(longChannel)
  const shareBtn = draft.getByRole("button", { name: `Share to ${longChannel}` })
  for (const [w, h] of [
    [1200, 760],
    [393, 650]
  ] as const) {
    await resizeMap(page, w, h)
    await expectEnabled(shareBtn)
    await expectInViewport(draft.getByRole("button", { name: "Discard" }), { ratio: 1 })
    const bounds = await shareBtn.boundingBox()
    const rail = await page.locator(".workspace-rail").boundingBox()
    assert.ok(bounds !== null && rail !== null)
    assert.ok(rail.x <= bounds.x && bounds.x + bounds.width <= rail.x + rail.width)
    assert.ok(rail.y <= bounds.y && bounds.y + bounds.height <= rail.y + rail.height)
  }
  harness.grant("coordinator", longChannel, "none")
  await expectCount(
    channels.locator("option:disabled", { hasText: `${longChannel} · No send access` }),
    1
  )
  await expectValue(channels, longChannel)
  await expectDisabled(draft.getByRole("button", { name: "Share", exact: true }))
  await draft.getByRole("button", { name: "Discard" }).click()
  await resizeMap(page, 1200, 760)

  await page.getByRole("button", { name: "Share a point" }).press("Enter")
  await page.getByRole("region", { name: "Spot Map colors" }).getByRole("button", { name: "Red" }).press("Enter")
  await expectFocused(page.locator(".maplibregl-canvas"))
  await page.keyboard.press("Enter")
  const pin = page.locator(".point-marker.draft")
  await expectFocused(pin)
  const keyboardPlacement = await readGeometry(page)
  const center: readonly [number, number] = [
    keyboardPlacement.canvas.x + keyboardPlacement.canvas.width / 2,
    keyboardPlacement.canvas.y + keyboardPlacement.canvas.height / 2
  ]
  assertPixel(keyboardPlacement.tip, center)
  const coordinates = draft.locator(".pin-coordinates")
  const beforeNudge = ((await coordinates.textContent()) ?? "").trim()
  await page.keyboard.press("ArrowRight")
  await expectNotText(coordinates, beforeNudge)
  const keyboardNudge = await readGeometry(page)
  assertPixel(keyboardNudge.tip, [center[0] + 8, center[1]])
  await draft.getByRole("button", { name: "Discard" }).click()
  return {
    desktop: before,
    resized: narrow,
    dragged: moved,
    handheld,
    restored,
    keyboard_placement: keyboardPlacement,
    keyboard_nudge: keyboardNudge
  }
}

async function shareViaUi(
  page: Page,
  name: string,
  color: string,
  x: number,
  y: number,
  lifetime: string,
  channel: string = "ops",
  screenshot?: string
): Promise<{
  readonly shown: { readonly label: string; readonly timestamp: string }
  readonly options: string[]
  readonly coordinates: readonly [number, number]
}> {
  await armPin(page, color)
  const draft = await dropPin(page, color, x, y)
  await draft.getByRole("button", { name: "Rename" }).click()
  await draft.getByLabel("Name").fill(name)
  await expectText(page.locator(".draft .marker-label"), name)
  const coordText = ((await draft.locator(".pin-coordinates").textContent()) ?? "").trim()
  const [latStr, lonStr] = coordText.split(", ")
  const coordinates: readonly [number, number] = [Number(latStr), Number(lonStr)]
  const options = await draft.getByLabel("Channel").locator("option").allInnerTexts()
  await draft.getByLabel("Channel").selectOption(channel)
  await draft.getByLabel("Expires after").selectOption({ label: lifetime })
  await expectEnabled(draft.getByRole("button", { name: `Share to ${channel}` }))
  if (screenshot) {
    await snap(page, screenshot)
  }

  const pending: Route[] = []
  await page.route(
    "**/map/api/points",
    (route) => {
      pending.push(route)
    },
    { times: 1 }
  )
  const reqPromise = page.waitForRequest("**/map/api/points")
  const shown = await page.evaluate(() => {
    const expiry = document.querySelector<HTMLTimeElement>(".share-expiry .expiry-utc")
    const submit = document.querySelector<HTMLButtonElement>(".share-submit")
    if (!expiry || !submit) throw new Error("Missing expiry or submit element")
    submit.click()
    return { label: expiry.textContent ?? "", timestamp: expiry.dateTime }
  })
  await reqPromise
  const sharing = draft.getByRole("button", { name: "Sharing…" })
  await expectDisabled(sharing)
  await expectAttribute(sharing, "aria-busy", "true")
  const held = pending.pop()
  assert.ok(held !== undefined)
  await held.continue()
  await expectText(page.locator(".workspace-toasts"), `Shared ${name} on ${channel}.`)
  return { shown, options, coordinates }
}

async function main(): Promise<void> {
  const parsed = parseArgs({
    args: process.argv.slice(2),
    allowPositionals: true,
    options: {
      evidence: { type: "string" },
      "placement-only": { type: "boolean", default: false },
      basemap: { type: "string" },
      "browser-channel": { type: "string" },
      openssl: { type: "string" },
      "native-ca-dir": { type: "string" },
      "native-client": { type: "string" },
      "cot-port": { type: "string" },
      adb: { type: "boolean", default: false },
      pause: { type: "boolean", default: false }
    }
  })

  const binaryArg = parsed.positionals[0]
  if (!binaryArg) throw new Error("Missing required positional argument: <binary>")
  if (!parsed.values.evidence) throw new Error("Missing required option: --evidence <DIR>")

  const nativeCaDir = parsed.values["native-ca-dir"]
    ? path.resolve(parsed.values["native-ca-dir"])
    : undefined
  const nativeClient = parsed.values["native-client"]
  const adbEnabled = Boolean(parsed.values.adb)
  if (Boolean(nativeCaDir) !== Boolean(nativeClient) || (adbEnabled && !nativeClient)) {
    throw new Error("--native-ca-dir and --native-client go together; --adb needs both")
  }
  if (!fs.existsSync(path.join(DEFAULT_ASSETS, "index.html"))) {
    throw new Error("Build the browser map first with `pnpm --dir tools/browser-map build`.")
  }

  const binary = path.resolve(binaryArg)
  const evidence = path.resolve(parsed.values.evidence)
  const basemap = parsed.values.basemap ? path.resolve(parsed.values.basemap) : undefined
  const browserChannel = parsed.values["browser-channel"]
  const openssl = opensslCommand(parsed.values.openssl)
  const placementOnly = Boolean(parsed.values["placement-only"])
  const cotPortArg = parsed.values["cot-port"] ? Number.parseInt(parsed.values["cot-port"], 10) : 0

  await fsp.mkdir(evidence, { recursive: true })
  const lines: string[] = []
  const log = (message: string): void => {
    const line = `${stamp()} ${message}`
    lines.push(line)
    console.log(line)
  }

  const native = new NativeAtak(evidence, log, adbEnabled, Boolean(parsed.values.pause))
  const results: Record<string, unknown> = { cases: {} }
  const cases = results.cases as Record<string, unknown>

  await using harness = await MapHarness.workspace(binary, {
    openssl,
    assets: DEFAULT_ASSETS,
    prefix: "rusty-tak-rt28j-"
  })

  harness.setup()
  if (nativeCaDir && nativeClient) {
    const combinedTrust =
      fs.readFileSync(path.join(harness.dir, "ca.pem"), "utf8") +
      fs.readFileSync(path.join(nativeCaDir, "ca.pem"), "utf8")
    fs.writeFileSync(path.join(harness.dir, "trust.pem"), combinedTrust, "utf8")
    harness.addExtraCa(path.join(nativeCaDir, "ca.pem"))
    harness.setTrustCa(path.join(nativeCaDir, "ca.pem"))
    harness.identities.native = harness.operator(
      "device",
      "create",
      "--cert",
      path.join(nativeCaDir, "certs", nativeClient, `${nativeClient}.pem`)
    )
  }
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
  if (nativeCaDir && nativeClient) {
    harness.grant("native", "ops", "receive")
  }

  const fixedCotPort = cotPortArg || (await freePort())
  const fixedMapPort = await freePort()

  const startOpts = {
    ...(basemap !== undefined ? { basemap } : {}),
    points: "points.sqlite",
    cotPort: fixedCotPort,
    mapPort: fixedMapPort,
    ...(nativeCaDir
      ? {
          serverCert: path.join(nativeCaDir, "certs", "localhost", "localhost.pem"),
          serverKey: path.join(nativeCaDir, "certs", "localhost", "localhost.nopass.key"),
          clientCa: "trust.pem"
        }
      : {})
  }

  const streams: Record<string, CotStream> = {}
  const connectStream = async (alias: string): Promise<CotStream> => {
    const s = await harness.openCotStream(alias)
    streams[alias] = s
    return s
  }

  try {
    await harness.start(startOpts)
    log(`Rusty TAK on CoT 127.0.0.1:${harness.cotPort}, map ${harness.mapOrigin}/map/`)

    const trackXml = TRACKS.map(([uid, label, lat, lon]) =>
      buildMarkerXml({ uid, callsign: label, lat, lon, staleSeconds: 120 })
    ).join("")
    await harness.publishCot("other_sender", trackXml, { pingUid: "rt28j-tracks-ping" })

    const consoleErrors: string[] = []
    const unavailable: string[] = []
    const failedPolls: string[] = []

    await using session = await harness.browserSession({
      ...(browserChannel !== undefined ? { channel: browserChannel } : {}),
      assertOnDispose: false
    })
    results.browser = `${browserChannel ?? "chromium"} ${session.browser.version()}`
    const origin = session.origin

    const pages: Record<string, Page> = {}
    for (const alias of ["coordinator", "viewer", "outsider"] as const) {
      const page = await session.openPage(alias, {
        viewport: { width: 1200, height: 760 },
        offlineOnly: true,
        blockMode: "internetdisconnected",
        goto: false,
        tag: alias
      })
      trackTiles(page)
      page.on("requestfailed", (req) => {
        if (req.url().endsWith(MAP_ROUTES.tracks)) {
          failedPolls.push(`${stamp()} ${alias}: ${req.failure()?.errorText ?? "failed"}`)
        }
      })
      page.on("response", (resp) => {
        if (resp.status() === 503) {
          unavailable.push(`${stamp()} ${alias}: ${resp.url().slice(origin.length)}`)
        }
      })
      page.on("console", (msg) => {
        if (
          msg.type() === "error" &&
          !msg.text().includes("net::ERR_") &&
          !msg.location().url.endsWith("/favicon.ico") &&
          !msg.text().includes("status of 503") &&
          !(msg.text().includes("(503)") && msg.text().includes(MAP_ROUTES.basemap))
        ) {
          consoleErrors.push(`${alias}: ${msg.text()}`)
        }
      })
      const navResp = await page.goto(session.url)
      assert.ok(navResp !== null && navResp.status() === 200)
      await expectLiveStatus(page)
      pages[alias] = page
    }

    const coordinator = pages.coordinator
    const viewer = pages.viewer
    const outsider = pages.outsider
    assert.ok(coordinator && viewer && outsider)

    for (const p of [viewer, outsider]) {
      await expectCount(p.getByRole("button", { name: "Share a point" }), 0)
    }

    cases.placement = await checkPlacement(coordinator, harness, evidence)
    log("Draft and three track markers followed the resized map; drag and a fresh narrow click landed on pixel")

    if (placementOnly) {
      assert.equal(consoleErrors.length, 0, JSON.stringify(consoleErrors))
      assert.equal(session.pageErrors.length, 0, JSON.stringify(session.pageErrors))
    } else {
      for (const alias of ["viewer", "outsider", "revoked", "other_sender"]) {
        await connectStream(alias)
      }
      await native.restart("connect to Rusty TAK before sharing")
      await native.checkpoint("0-connected", 15)
      await sleep(3000)

      // Share: expiry visible before sharing, exactly one channel with send access.
      const created: Record<string, SharedPoint> = {}
      let lastOptions: string[] = []
      const entries = Object.entries(POINTS) as Array<[PointName, (typeof POINTS)[PointName]]>
      for (let index = 0; index < entries.length; index += 1) {
        const entry = entries[index]
        assert.ok(entry !== undefined)
        const [name, [color, argb, label, lifetime]] = entry
        const { shown, options, coordinates } = await shareViaUi(
          coordinator,
          name,
          color,
          830 + 35 * index,
          390 + 34 * index,
          label,
          "ops",
          name === "RALLY" ? path.join(evidence, "1-share-draft.png") : undefined
        )
        lastOptions = options
        const point = (await visiblePoints(harness, "coordinator"))[name]
        assert.ok(point !== undefined, `Missing created point ${name}`)
        assert.equal(point.color, argb)
        assert.deepEqual(
          [Number(point.latitude.toFixed(6)), Number(point.longitude.toFixed(6))],
          coordinates
        )
        assert.ok(
          shown.label.endsWith(" UTC") && !shown.label.includes(shown.timestamp),
          JSON.stringify(shown)
        )
        assert.ok(Math.abs(point.expiresAt - epoch(shown.timestamp)) < 1e-6)
        const storedLifetime = point.expiresAt - point.createdAt
        assert.ok(
          lifetime - 5 < storedLifetime && storedLifetime <= lifetime + 1,
          JSON.stringify(point)
        )
        created[name] = point
        log(`Shared ${name} on ops from the browser; shown expiry ${shown.label}`)
      }
      assert.deepEqual(lastOptions, ["Choose one channel", "logistics", "ops"])
      const uids = Object.fromEntries(Object.entries(created).map(([n, p]) => [n, p.uid])) as Record<
        PointName,
        string
      >
      cases.share = {
        channel_choices: lastOptions,
        points: created
      }

      let viewerStream = streams.viewer
      assert.ok(viewerStream !== undefined)
      await viewerStream.wait(
        (s) => {
          const got = new Set(s.points().map((p) => p.uid))
          return Object.values(uids).every((uid) => got.has(uid))
        },
        10_000,
        "three points"
      )
      const live = Object.fromEntries(viewerStream.points().map((p) => [p.callsign ?? "", p]))
      for (const [name, point] of Object.entries(created)) {
        const event = live[name]
        assert.ok(event !== undefined && event.stale !== null)
        assert.deepEqual(
          [event.lat, event.lon],
          [Number(point.latitude.toFixed(6)), Number(point.longitude.toFixed(6))]
        )
        assert.equal(event.color, point.color)
        assert.equal(event.icon, `COT_MAPPING_SPOTMAP/b-m-p-s-m/${point.color}`)
        assert.ok(Math.abs(epoch(event.stale) - point.expiresAt) < 1e-3)
      }
      for (const alias of ["viewer", "coordinator"]) {
        assert.deepEqual(Object.keys(await visiblePoints(harness, alias)).sort(), Object.keys(POINTS).sort())
      }
      await viewer.getByRole("button", { name: PANEL_LABELS.points, exact: true }).click()
      await outsider.getByRole("button", { name: PANEL_LABELS.points, exact: true }).click()
      await expectCount(viewer.locator(".point-row"), 3)
      for (const [name, [color]] of entries) {
        const createdPt = created[name]
        assert.ok(createdPt !== undefined)
        await expectContainsText(pointRow(viewer, name), "ops")
        const expiry = pointRow(viewer, name).locator("time")
        const dt = await expiry.getAttribute("datetime")
        assert.ok(dt !== null)
        assert.ok(Math.abs(epoch(dt) - createdPt.expiresAt) < 1e-6)
        assert.equal((await expiry.innerText()).includes(dt), false)
        await expectAttribute(
          viewer.getByRole("button", { name: `Shared point ${name} on ops` }),
          "data-spot",
          `spot-${color.toLowerCase()}`
        )
      }
      await viewer.getByRole("button", { name: "Shared point RALLY on ops" }).click()
      const pointDetails = viewer.getByRole("region", { name: "Selected shared point" })
      await expectContainsText(pointDetails, "RALLY")
      await expectContainsText(pointDetails, "UTC")
      await expectCount(pointDetails.getByRole("button", { name: "Withdraw RALLY" }), 0)
      await pointDetails.getByRole("button", { name: "Close" }).click()
      await sleep(2000)
      assert.equal(streams.outsider?.events.length, 0)
      assert.deepEqual(await visiblePoints(harness, "outsider"), {})
      await expectVisible(outsider.getByText("No active shared points"))
      await coordinator.waitForTimeout(1000)
      await snap(coordinator, path.join(evidence, "2-coordinator-shared.png"))
      await snap(viewer, path.join(evidence, "3-viewer.png"))
      await snap(outsider, path.join(evidence, "4-outsider.png"))
      await native.checkpoint("1-shared")
      log("Viewer received all three points in the browser and stream; outsider saw none")

      // Denied requests.
      const base = {
        name: "DENIED",
        latitude: 34.99,
        longitude: -109.98,
        expiresAt: Date.now() / 1000 + 600
      }
      const withdrawPath = `${MAP_ROUTES.points}/${uids.WITHDRAW}/withdraw`
      const denialChecks: readonly (readonly [string, () => Promise<number>, number])[] = [
        ["receive_only_channel", async () => (await harness.post("coordinator", MAP_ROUTES.points, { ...base, channel: "intel" })).status, 403],
        ["two_channels", async () => (await harness.post("coordinator", MAP_ROUTES.points, { ...base, channel: ["ops", "logistics"] })).status, 400],
        ["unsupported_color", async () => (await harness.post("coordinator", MAP_ROUTES.points, { ...base, channel: "ops", color: 42 })).status, 400],
        ["no_channel", async () => (await harness.post("coordinator", MAP_ROUTES.points, base)).status, 400],
        ["viewer_without_send", async () => (await harness.post("viewer", MAP_ROUTES.points, { ...base, channel: "ops" })).status, 403],
        ["expiry_too_short", async () => (await harness.post("coordinator", MAP_ROUTES.points, { ...base, channel: "ops", expiresAt: Date.now() / 1000 + 10 })).status, 400],
        ["cross_origin", async () => (await harness.post("coordinator", MAP_ROUTES.points, { ...base, channel: "ops" }, { origin: "https://attacker.example" })).status, 403],
        ["form_content_type", async () => (await harness.post("coordinator", MAP_ROUTES.points, { ...base, channel: "ops" }, { headers: { "Content-Type": "text/plain" } })).status, 403],
        ["unregistered", async () => (await harness.post("unregistered", MAP_ROUTES.points, { ...base, channel: "ops" })).status, 403],
        ["withdraw_by_other_sender", async () => (await harness.post("other_sender", withdrawPath, {})).status, 403],
        ["withdraw_by_outsider", async () => (await harness.post("outsider", withdrawPath, {})).status, 404]
      ]
      const deniedSummary: Record<string, number> = {}
      for (const [label, fn, expectedStatus] of denialChecks) {
        const status = await fn()
        assert.equal(status, expectedStatus, `${label}: expected ${expectedStatus}, got ${status}`)
        deniedSummary[label] = status
      }
      assert.equal((await fetchSharing(harness, "coordinator")).points.length, 3)
      cases.denied = deniedSummary
      log("Denied creates and withdrawals refused; still three points")

      // Reconnect while active, and revocation while disconnected.
      await streams.revoked?.close()
      harness.grant("revoked", "ops", "none")
      await connectStream("revoked")
      await viewerStream.close()
      viewerStream = await connectStream("viewer")
      await viewerStream.wait(
        (s) => {
          const got = new Set(s.points().map((p) => p.uid))
          return Object.values(uids).every((uid) => got.has(uid)) && got.size === 3
        },
        10_000,
        "replay"
      )
      await sleep(2000)
      assert.equal(streams.revoked?.events.length, 0)
      assert.deepEqual(await visiblePoints(harness, "revoked"), {})
      log("Reconnected viewer recovered all three; viewer revoked while disconnected got nothing")

      // Creator loses send access: cannot withdraw, and the browser says so.
      await pointRow(coordinator, "WITHDRAW").click()
      const details = coordinator.getByRole("region", { name: "Selected shared point" })
      await expectContainsText(details, "WITHDRAW")
      harness.grant("coordinator", "ops", "receive")
      await expectContainsText(details, "Send access to ops is needed to withdraw")
      await expectCount(coordinator.getByRole("button", { name: "Withdraw WITHDRAW" }), 0)
      const lost = await harness.post("coordinator", withdrawPath, {})
      assert.equal(lost.status, 403)
      await snap(coordinator, path.join(evidence, "5-creator-without-send.png"))
      harness.grant("coordinator", "ops", "both")

      // Withdraw early, by the creator with send access (including stale-poll race check).
      await coordinator.getByRole("button", { name: "Withdraw WITHDRAW" }).click()
      const confirm = coordinator.getByRole("button", { name: "Confirm withdrawal of WITHDRAW" })
      await expectVisible(confirm)
      await details.getByRole("button", { name: "Cancel" }).click()
      await expectCount(confirm, 0)
      assert.ok("WITHDRAW" in (await visiblePoints(harness, "viewer")))

      // Temporarily put coordinator onto polling mode so we can intercept a live /map/api/tracks poll
      await coordinator.route("**/map/api/events", (route) =>
        route.fulfill({
          status: 200,
          headers: { "Content-Type": "text/event-stream", "Cache-Control": "no-store" },
          body: ""
        })
      )
      await coordinator.reload()
      await expectLiveStatus(coordinator, { transport: "polling", timeoutMs: 8000 })
      await coordinator.getByRole("button", { name: PANEL_LABELS.points, exact: true }).click()
      await pointRow(coordinator, "WITHDRAW").click()
      await coordinator.getByRole("button", { name: "Withdraw WITHDRAW" }).click()
      const confirmBtn = coordinator.getByRole("button", { name: "Confirm withdrawal of WITHDRAW" })
      await expectVisible(confirmBtn)

      const staleSnapshot = await harness.getJson("coordinator", MAP_ROUTES.tracks, Snapshot)
      assert.ok(staleSnapshot.sharing?.points.some((p) => p.uid === uids.WITHDRAW))

      await coordinator.evaluate(() => {
        const origFetch = window.fetch
        window.fetch = (input, init) => {
          if (input !== "/map/api/tracks") return origFetch(input, init)
          window.fetch = origFetch
          return new Promise<Response>((resolve) => {
            ;(window as unknown as { releaseMapPoll?: (snap: unknown) => void }).releaseMapPoll = (
              snapshot
            ) => {
              delete (window as unknown as { releaseMapPoll?: unknown }).releaseMapPoll
              resolve(Response.json(snapshot))
            }
          })
        }
      })
      await coordinator.waitForFunction(
        () => typeof (window as unknown as { releaseMapPoll?: unknown }).releaseMapPoll === "function"
      )
      const pendingWithdraw: Route[] = []
      await coordinator.route(
        "**/map/api/points/*/withdraw",
        (route) => {
          pendingWithdraw.push(route)
        },
        { times: 1 }
      )
      const withdrawReq = coordinator.waitForRequest("**/map/api/points/*/withdraw")
      await confirmBtn.click()
      await withdrawReq
      const withdrawing = details.getByRole("button", { name: "Withdrawing WITHDRAW" })
      await expectDisabled(withdrawing)
      await expectAttribute(withdrawing, "aria-busy", "true")
      const heldWithdraw = pendingWithdraw.pop()
      assert.ok(heldWithdraw !== undefined)
      await heldWithdraw.continue()
      await expectText(coordinator.locator(".workspace-toasts"), "Withdrew WITHDRAW.")
      assert.equal(await pointRow(coordinator, "WITHDRAW").count(), 0)
      assert.equal(await details.count(), 0)
      await coordinator.evaluate((snapshot) => {
        ;(window as unknown as { releaseMapPoll?: (s: unknown) => void }).releaseMapPoll?.(snapshot)
      }, staleSnapshot)
      await coordinator.waitForTimeout(200)
      assert.equal(await pointRow(coordinator, "WITHDRAW").count(), 0)
      assert.equal(await coordinator.getByRole("button", { name: "Shared point WITHDRAW on ops" }).count(), 0)
      await coordinator.unroute("**/map/api/events")

      for (const s of [viewerStream, streams.other_sender]) {
        assert.ok(s !== undefined)
        await s.wait((st) => st.removals().includes(uids.WITHDRAW), 10_000, "WITHDRAW removal")
      }
      await expectCount(pointRow(viewer, "WITHDRAW"), 0)
      assert.equal("WITHDRAW" in (await visiblePoints(harness, "viewer")), false)
      const repeatWithdraw = await harness.post("coordinator", withdrawPath, {})
      assert.equal(repeatWithdraw.status, 409)
      await snap(viewer, path.join(evidence, "6-viewer-after-withdraw.png"))
      await expectText(coordinator.locator(".workspace-toasts"), "", 6500)
      await native.checkpoint("2-withdrawn")
      log("Creator withdrew WITHDRAW; viewers received the removal")

      // Restart: active points come back with their original expiry.
      for (const s of Object.values(streams)) {
        await s.close()
      }
      await harness.restart()
      await expectLiveStatus(viewer, { timeoutMs: 15_000 })
      viewerStream = await connectStream("viewer")
      await viewerStream.wait(
        (s) => s.points().length === 2 && s.removals().includes(uids.WITHDRAW),
        10_000,
        "replay after restart"
      )
      const afterRestart = Object.fromEntries(viewerStream.points().map((p) => [p.callsign ?? "", p]))
      assert.deepEqual(Object.keys(afterRestart).sort(), ["EXPIRE", "RALLY"])
      for (const [name, ev] of Object.entries(afterRestart)) {
        const orig = created[name]
        assert.ok(orig !== undefined && ev.stale !== null)
        assert.ok(Math.abs(epoch(ev.stale) - orig.expiresAt) < 1e-3)
        assert.equal(ev.color, orig.color)
        assert.equal(ev.icon, live[name]?.icon)
        const vis = (await visiblePoints(harness, "viewer"))[name]
        assert.equal(vis?.expiresAt, orig.expiresAt)
        assert.equal(vis?.color, orig.color)
      }
      await expectCount(viewer.locator(".point-row"), 2)
      await native.checkpoint("3-after-restart", 30)
      log("After restart, EXPIRE and RALLY recovered with original expiry; WITHDRAW stayed withdrawn")

      // Expire.
      const expireAt = created.EXPIRE?.expiresAt
      assert.ok(expireAt !== undefined)
      const waitUntilNearExpiryMs = Math.max(0, (expireAt - Date.now() / 1000 - 3) * 1000)
      if (waitUntilNearExpiryMs > 0) {
        await viewer.waitForTimeout(waitUntilNearExpiryMs)
      }
      assert.ok("EXPIRE" in (await visiblePoints(harness, "viewer")))
      await viewerStream.wait((s) => s.removals().includes(uids.EXPIRE), 15_000, "EXPIRE removal")
      await expectCount(pointRow(viewer, "EXPIRE"), 0, 3000)
      assert.equal("EXPIRE" in (await visiblePoints(harness, "viewer")), false)
      await snap(viewer, path.join(evidence, "7-viewer-after-expiry.png"))
      await native.checkpoint("4-expired", 5)
      log("EXPIRE removal arrived after its stated expiry")

      // Late join, more than five minutes after publication.
      const rallyCreatedAt = created.RALLY?.createdAt
      assert.ok(rallyCreatedAt !== undefined)
      const waitLateMs = Math.max(0, (rallyCreatedAt + LATE_JOIN - Date.now() / 1000) * 1000)
      if (waitLateMs > 0) await sleep(waitLateMs)
      const late = await connectStream("late")
      await late.wait(
        (s) => s.points().length >= 1 && s.removals().length >= 2,
        10_000,
        "late join replay"
      )
      await sleep(1000)
      assert.deepEqual(
        late.points().map((p) => p.callsign),
        ["RALLY"]
      )
      await native.restart("reconnect more than five minutes after publication")
      await native.checkpoint("5-late-reconnect", 30)
      log("Late joiner received RALLY only")

      // Restart and reconnect after expiry and withdrawal do not restore either.
      for (const s of Object.values(streams)) {
        await s.close()
      }
      await harness.restart()
      await expectLiveStatus(viewer, { timeoutMs: 15_000 })
      viewerStream = await connectStream("viewer")
      await viewerStream.wait(
        (s) => s.points().length >= 1 && s.removals().length >= 2,
        10_000,
        "replay after second restart"
      )
      await sleep(1000)
      assert.deepEqual(
        viewerStream.points().map((p) => p.callsign),
        ["RALLY"]
      )
      assert.deepEqual(Object.keys(await visiblePoints(harness, "viewer")), ["RALLY"])
      await expectCount(viewer.locator(".point-row"), 1)
      await snap(viewer, path.join(evidence, "8-viewer-after-second-restart.png"))
      await native.checkpoint("6-after-second-restart", 30)
      log("After a second restart only RALLY is active")

      if (native.enabled) {
        native.stop("disconnect before revocation")
        harness.grant("native", "ops", "none")
        await native.restart("reconnect after receive revoked")
        await native.checkpoint("7-native-revoked", 30)
        harness.grant("native", "ops", "receive")
        await native.restart("reconnect after receive restored")
        await native.checkpoint("8-native-restored", 30)
      }

      cases.console_errors = consoleErrors
      cases.unavailable_responses = unavailable
      cases.failed_track_polls = failedPolls
      assert.equal(consoleErrors.length, 0, JSON.stringify(consoleErrors))
      assert.equal(session.pageErrors.length, 0, JSON.stringify(session.pageErrors))
    }
  } finally {
    for (const s of Object.values(streams)) {
      await s.close().catch(() => {})
    }
    await harness.stop()
    const serverLogPath = path.join(harness.dir, "server.log")
    if (fs.existsSync(serverLogPath)) {
      const filtered = fs
        .readFileSync(serverLogPath, "utf8")
        .split("\n")
        .filter((line) => line.includes("shared_point") || line.includes("point_store"))
        .join("\n")
      fs.writeFileSync(path.join(evidence, "server.log"), `${filtered}\n`, "utf8")
    }
  }

  results.log = lines
  fs.writeFileSync(path.join(evidence, "walkthrough.json"), `${JSON.stringify(results, null, 2)}\n`, "utf8")
  console.log("Walkthrough passed")
}

main().catch((err: unknown) => {
  process.stderr.write(`${err instanceof Error ? err.stack ?? err.message : String(err)}\n`)
  process.exitCode = 1
})
