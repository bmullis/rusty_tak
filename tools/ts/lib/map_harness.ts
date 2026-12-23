/**
 * Shared test harness, disposable OpenSSL 3 PKI setup, `rusty-tak` lifecycle,
 * typed mTLS HTTP/CoT helpers, streaming SSE proxy helper, and Playwright manager.
 */
import assert from "node:assert/strict"
import { execFileSync, spawn, type ChildProcess } from "node:child_process"
import fs from "node:fs"
import fsp from "node:fs/promises"
import type { IncomingMessage, ServerResponse } from "node:http"
import https from "node:https"
import os from "node:os"
import path from "node:path"
import readline from "node:readline"
import tls from "node:tls"
import { fileURLToPath } from "node:url"
import { parseArgs } from "node:util"
import { Schema } from "effect"
import {
  chromium,
  type Browser,
  type BrowserContext,
  type BrowserContextOptions,
  type Locator,
  type Page
} from "playwright"
import {
  LINK_STATUS_ATTR,
  LINK_STATUS_LIVE_SELECTOR,
  LINK_STATUS_SELECTOR,
  LINK_TRANSPORT_ATTR,
  LIVE_STATUS_LABELS,
  MAP_ROUTES,
  PANEL_LABELS,
  formatConnectionStatus,
  type ConnectionStatus,
  type FeedTransport
} from "../../browser-map/ui_contracts.ts"

export {
  LINK_STATUS_ATTR,
  LINK_STATUS_LIVE_SELECTOR,
  LINK_STATUS_SELECTOR,
  LINK_TRANSPORT_ATTR,
  LIVE_STATUS_LABELS,
  MAP_ROUTES,
  PANEL_LABELS,
  formatConnectionStatus
}
export type { ConnectionStatus, FeedTransport }

const LIB_DIR = path.dirname(fileURLToPath(import.meta.url))
export const TOOLS_TS_DIR = path.resolve(LIB_DIR, "..")
export const REPO_ROOT = path.resolve(TOOLS_TS_DIR, "..", "..")
export const BROWSER_MAP_DIR = path.join(REPO_ROOT, "tools", "browser-map")
export const DEFAULT_ASSETS = path.join(BROWSER_MAP_DIR, "dist")

export interface ViewportSize {
  readonly width: number
  readonly height: number
}

export const DESKTOP_VIEWPORT: ViewportSize = { width: 1280, height: 800 }
export const HANDHELD_VIEWPORT: ViewportSize = { width: 390, height: 844 }

export function xmlEscape(value: string): string {
  return value
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&apos;")
}

/**
 * Format a UTC timestamp with millisecond precision and a trailing `Z`,
 * as required by ATAK CoT parsers.
 */
export function cotTimestamp(when: Date = new Date()): string {
  const ms = when.getTime()
  if (!Number.isFinite(ms)) {
    throw new RangeError("cotTimestamp requires a finite Date")
  }
  const iso = when.toISOString()
  if (!iso.endsWith("Z")) {
    throw new Error(`Expected trailing Z in CoT timestamp, got ${iso}`)
  }
  return iso
}

export interface MarkerOptions {
  readonly uid: string
  readonly callsign: string
  readonly lat: number
  readonly lon: number
  readonly cotType?: string
  readonly hae?: number
  readonly ce?: number
  readonly le?: number
  readonly staleSeconds?: number
  readonly now?: Date
  readonly speed?: string | number
  readonly course?: string | number
  readonly battery?: string | number
  readonly extraDetail?: string
}

export function buildMarkerXml(options: MarkerOptions): string {
  const now = options.now ?? new Date()
  const staleSeconds = options.staleSeconds ?? 120
  const stale = new Date(now.getTime() + staleSeconds * 1000)
  const nowZ = cotTimestamp(now)
  const staleZ = cotTimestamp(stale)
  const cotType = options.cotType ?? "a-f-G"
  const hae = options.hae ?? 0
  const ce = options.ce ?? 10
  const le = options.le ?? 10
  const detailParts: string[] = [`<contact callsign="${xmlEscape(options.callsign)}"/>`]
  if (options.speed !== undefined || options.course !== undefined) {
    const attrs: string[] = []
    if (options.speed !== undefined) attrs.push(`speed="${xmlEscape(String(options.speed))}"`)
    if (options.course !== undefined) attrs.push(`course="${xmlEscape(String(options.course))}"`)
    detailParts.push(`<track ${attrs.join(" ")}/>`)
  }
  if (options.battery !== undefined) {
    detailParts.push(`<status battery="${xmlEscape(String(options.battery))}"/>`)
  }
  if (options.extraDetail) {
    detailParts.push(options.extraDetail)
  }
  return (
    `<event version="2.0" uid="${xmlEscape(options.uid)}" type="${xmlEscape(cotType)}" ` +
    `time="${nowZ}" start="${nowZ}" stale="${staleZ}" how="m-g">` +
    `<point lat="${options.lat.toFixed(6)}" lon="${options.lon.toFixed(6)}" ` +
    `hae="${hae}" ce="${ce}" le="${le}"/>` +
    `<detail>${detailParts.join("")}</detail></event>`
  )
}

export interface EmergencyOptions {
  readonly uid: string
  readonly callsign?: string
  readonly emergencyType?: string
  readonly lat?: number
  readonly lon?: number
  readonly staleSeconds?: number
  readonly cancel?: boolean
  readonly now?: Date
}

export function buildEmergencyXml(options: EmergencyOptions): string {
  const now = options.now ?? new Date()
  const staleSeconds = options.staleSeconds ?? 600
  const stale = new Date(now.getTime() + staleSeconds * 1000)
  const nowZ = cotTimestamp(now)
  const staleZ = cotTimestamp(stale)
  const callsign = xmlEscape(options.callsign ?? "ALPHA <911>")
  const emergencyType = xmlEscape(options.emergencyType ?? "911 Alert")
  const lat = options.lat ?? 35.015
  const lon = options.lon ?? -109.985
  const cotType = options.cancel ? "b-a-o-can" : "b-a-o-tbl"
  const detail = options.cancel
    ? `<contact callsign="${callsign}"/><emergency cancel="true"/>`
    : `<contact callsign="${callsign}"/><emergency type="${emergencyType}">${callsign}</emergency>`
  return (
    `<event version="2.0" uid="${xmlEscape(options.uid)}" type="${cotType}" ` +
    `time="${nowZ}" start="${nowZ}" stale="${staleZ}" how="m-g">` +
    `<point lat="${lat}" lon="${lon}" hae="0" ce="10" le="10"/>` +
    `<detail>${detail}</detail></event>`
  )
}

export function heartbeatPing(uid: string = "harness-ping"): Buffer {
  const now = new Date()
  const stale = new Date(now.getTime() + 60_000)
  const nowZ = cotTimestamp(now)
  const staleZ = cotTimestamp(stale)
  return Buffer.from(
    `<event version="2.0" uid="${xmlEscape(uid)}" type="t-x-c-t" how="m-g" ` +
      `time="${nowZ}" start="${nowZ}" stale="${staleZ}">` +
      `<point lat="0" lon="0" hae="0" ce="0" le="0"/><detail/></event>`,
    "utf8"
  )
}

function commandExists(candidate: string): boolean {
  if (candidate.includes(path.sep)) {
    try {
      fs.accessSync(candidate, fs.constants.X_OK)
      return true
    } catch {
      return false
    }
  }
  const pathEnv = process.env.PATH ?? ""
  for (const dir of pathEnv.split(path.delimiter)) {
    if (!dir) continue
    try {
      fs.accessSync(path.join(dir, candidate), fs.constants.X_OK)
      return true
    } catch {
      // keep searching
    }
  }
  return false
}

/**
 * Discover an OpenSSL 3 binary (preferring OpenSSL over macOS LibreSSL).
 */
export function opensslCommand(explicit?: string): string {
  const candidates = explicit
    ? [explicit]
    : [
        "openssl",
        "/opt/homebrew/opt/openssl@3/bin/openssl",
        "/usr/local/opt/openssl@3/bin/openssl"
      ]
  for (const candidate of candidates) {
    if (!commandExists(candidate)) continue
    try {
      const stdout = execFileSync(candidate, ["version"], { encoding: "utf8" })
      if (stdout.startsWith("OpenSSL ")) {
        return candidate
      }
    } catch {
      // keep searching
    }
  }
  throw new Error("Install OpenSSL 3 or pass --openssl /path/to/openssl.")
}

/**
 * Build the frozen browser map assets and locked `rusty-tak` debug binary,
 * returning the compiled `rusty-tak` binary path.
 */
export function buildRustyTak(): string {
  for (const tool of ["node", "pnpm", "cargo"]) {
    if (!commandExists(tool)) {
      throw new Error(`Install ${tool} before starting Rusty TAK. See tools/browser-map/README.md.`)
    }
  }
  execFileSync("pnpm", ["install", "--frozen-lockfile", "--ignore-scripts"], {
    cwd: BROWSER_MAP_DIR,
    stdio: ["ignore", process.stderr, process.stderr]
  })
  execFileSync("pnpm", ["build"], {
    cwd: BROWSER_MAP_DIR,
    stdio: ["ignore", process.stderr, process.stderr]
  })
  execFileSync("cargo", ["build", "--locked", "--bin", "rusty-tak"], {
    cwd: REPO_ROOT,
    stdio: ["ignore", process.stderr, process.stderr]
  })
  const metadataRaw = execFileSync(
    "cargo",
    ["metadata", "--no-deps", "--format-version", "1"],
    { cwd: REPO_ROOT, encoding: "utf8" }
  )
  const metadata = JSON.parse(metadataRaw) as { target_directory?: string }
  if (!metadata.target_directory) {
    throw new Error("cargo metadata did not report target_directory")
  }
  return path.join(metadata.target_directory, "debug", "rusty-tak")
}

const SSE_FORWARD_HEADERS = [
  "content-type",
  "cache-control",
  "x-accel-buffering",
  "content-security-policy",
  "referrer-policy",
  "x-content-type-options"
] as const

/**
 * Forward an upstream `text/event-stream` response incrementally without buffering.
 */
export async function streamSseResponse(
  upstream: IncomingMessage,
  downstream: ServerResponse
): Promise<void> {
  const headers: Record<string, string> = { connection: "close" }
  for (const name of SSE_FORWARD_HEADERS) {
    const value = upstream.headers[name]
    if (typeof value === "string" && value.length > 0) {
      headers[name] = value
    } else if (Array.isArray(value) && value.length > 0) {
      headers[name] = value.join(", ")
    }
  }
  downstream.writeHead(upstream.statusCode ?? 200, headers)
  downstream.flushHeaders()

  await new Promise<void>((resolve) => {
    let settled = false
    const finish = () => {
      if (settled) return
      settled = true
      upstream.removeListener("data", onData)
      upstream.removeListener("end", onEnd)
      upstream.removeListener("close", onEnd)
      upstream.removeListener("error", onError)
      downstream.removeListener("close", onDownstreamClose)
      downstream.removeListener("error", onDownstreamClose)
      resolve()
    }
    const onData = (chunk: Buffer) => {
      if (downstream.writableEnded || downstream.destroyed) {
        upstream.destroy()
        finish()
        return
      }
      downstream.write(chunk)
    }
    const onEnd = () => {
      if (!downstream.writableEnded && !downstream.destroyed) {
        downstream.end()
      }
      finish()
    }
    const onError = () => {
      if (!downstream.writableEnded && !downstream.destroyed) {
        downstream.end()
      }
      finish()
    }
    const onDownstreamClose = () => {
      upstream.destroy()
      finish()
    }
    upstream.on("data", onData)
    upstream.on("end", onEnd)
    upstream.on("close", onEnd)
    upstream.on("error", onError)
    downstream.on("close", onDownstreamClose)
    downstream.on("error", onDownstreamClose)
  })
}

export interface ScenarioArgs {
  readonly binary: string
  readonly assets: string
  readonly openssl: string
  readonly browserChannel?: string
  readonly browser: boolean
}

export function parseScenarioArgs(
  argv: readonly string[] = process.argv.slice(2),
  options?: { readonly browserFlag?: boolean }
): ScenarioArgs {
  const parsed = parseArgs({
    args: [...argv],
    allowPositionals: true,
    options: {
      openssl: { type: "string" },
      "browser-channel": { type: "string" },
      ...(options?.browserFlag ? { browser: { type: "boolean", default: false } } : {})
    }
  })
  const binaryArg = parsed.positionals[0]
  if (!binaryArg) {
    throw new Error("Missing required positional argument: <path-to-rusty-tak-binary>")
  }
  const binary = path.resolve(binaryArg)
  const assets = DEFAULT_ASSETS
  if (!fs.existsSync(path.join(assets, "index.html"))) {
    throw new Error("Build the browser map first with `pnpm --dir tools/browser-map build`.")
  }
  if (!fs.existsSync(binary)) {
    throw new Error("Build the server first with `cargo build --locked`.")
  }
  const browserChannel = parsed.values["browser-channel"]
  return {
    binary,
    assets,
    openssl: opensslCommand(parsed.values.openssl),
    ...(browserChannel !== undefined ? { browserChannel } : {}),
    browser: Boolean(parsed.values.browser)
  }
}

export class HttpResult {
  readonly status: number
  readonly headers: Readonly<Record<string, string>>
  readonly body: Buffer

  constructor(status: number, headers: Readonly<Record<string, string>>, body: Buffer) {
    this.status = status
    this.headers = headers
    this.body = body
  }

  text(): string {
    return this.body.toString("utf8")
  }

  json(): unknown {
    return JSON.parse(this.text())
  }

  decode<S extends Schema.ConstraintDecoder<unknown>>(schema: S): S["Type"] {
    return Schema.decodeUnknownSync(schema)(this.json())
  }
}

export class CotConnection implements AsyncDisposable {
  readonly socket: tls.TLSSocket

  constructor(socket: tls.TLSSocket) {
    this.socket = socket
  }

  async write(data: string | Buffer): Promise<void> {
    await new Promise<void>((resolve, reject) => {
      this.socket.write(data, (err) => {
        if (err) reject(err)
        else resolve()
      })
    })
  }

  /**
   * Send a session-local heartbeat ping on this CoT socket and read until echoed.
   */
  async heartbeatDrain(pingUid: string = "harness-ping", timeoutMs: number = 5000): Promise<string> {
    const ping = heartbeatPing(pingUid)
    const chunks: Buffer[] = []
    let combined = Buffer.alloc(0)
    return new Promise<string>((resolve, reject) => {
      let settled = false
      const cleanup = () => {
        clearTimeout(timer)
        this.socket.removeListener("data", onData)
        this.socket.removeListener("error", onError)
        this.socket.removeListener("close", onClose)
      }
      const succeed = (value: string) => {
        if (settled) return
        settled = true
        cleanup()
        resolve(value)
      }
      const fail = (err: Error) => {
        if (settled) return
        settled = true
        cleanup()
        reject(err)
      }
      const timer = setTimeout(() => {
        fail(new Error(`Timed out waiting for CoT heartbeat echo (${pingUid})`))
      }, timeoutMs)
      const onData = (chunk: Buffer) => {
        chunks.push(chunk)
        combined = Buffer.concat(chunks)
        if (combined.includes(ping)) {
          succeed(combined.toString("utf8"))
        }
      }
      const onError = (err: Error) => {
        fail(err)
      }
      const onClose = () => {
        fail(new Error("Disconnected before CoT heartbeat echo"))
      }
      this.socket.on("data", onData)
      this.socket.on("error", onError)
      this.socket.on("close", onClose)
      try {
        this.socket.write(ping, (err) => {
          if (err) fail(err)
        })
      } catch (err) {
        fail(err instanceof Error ? err : new Error(String(err)))
      }
    })
  }

  async close(): Promise<void> {
    if (this.socket.destroyed) return
    await new Promise<void>((resolve) => {
      const done = () => resolve()
      this.socket.once("close", done)
      this.socket.end()
      setTimeout(() => {
        if (!this.socket.destroyed) this.socket.destroy()
        resolve()
      }, 500).unref()
    })
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.close()
  }
}

export interface ExpectLiveStatusOptions {
  readonly timeoutMs?: number
  readonly transport?: FeedTransport
}

/**
 * Assert that the browser map's `.link-status` indicator reaches the live state
 * defined in `tools/browser-map/ui_contracts.ts`.
 */
export async function expectLiveStatus(
  page: Page,
  options?: ExpectLiveStatusOptions
): Promise<string> {
  const timeout = options?.timeoutMs ?? 10_000
  const statusEl = page.locator(LINK_STATUS_LIVE_SELECTOR)
  await statusEl.waitFor({ state: "visible", timeout })

  const dataStatus = await statusEl.getAttribute(LINK_STATUS_ATTR)
  assert.equal(dataStatus, "live", `Expected ${LINK_STATUS_ATTR}="live", got ${String(dataStatus)}`)

  const text = (await statusEl.innerText()).trim()
  if (options?.transport) {
    const dataTransport = await statusEl.getAttribute(LINK_TRANSPORT_ATTR)
    assert.equal(
      dataTransport,
      options.transport,
      `Expected ${LINK_TRANSPORT_ATTR}="${options.transport}", got ${String(dataTransport)}`
    )
    const expectedText = formatConnectionStatus("live", options.transport)
    assert.equal(text, expectedText, `Expected live status text "${expectedText}", got "${text}"`)
  } else {
    assert.ok(
      (LIVE_STATUS_LABELS as readonly string[]).includes(text),
      `Expected ${LINK_STATUS_SELECTOR} text to be one of [${LIVE_STATUS_LABELS.join(", ")}], got "${text}"`
    )
  }
  return text
}

export async function assertNoOverflow(page: Page, label: string): Promise<void> {
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth - window.innerWidth
  )
  assert.ok(overflow <= 1, `Horizontal overflow on ${label}: ${overflow}px`)
}

export async function assertMinTargetHeight(
  locator: Locator,
  label: string,
  minHeight: number = 44
): Promise<void> {
  const box = await locator.boundingBox()
  assert.ok(
    box !== null && box.height >= minHeight,
    `${label} height below ${minHeight}px: ${JSON.stringify(box)}`
  )
}

export async function waitForMarkersSettled(page: Page, timeoutMs: number = 3000): Promise<void> {
  const deadline = Date.now() + timeoutMs
  let prev: string[] | null = null
  while (true) {
    const current = await page.evaluate(() =>
      Array.from(document.querySelectorAll<HTMLElement>(".maplibregl-marker")).map(
        (el) => el.style.transform || ""
      )
    )
    if (
      prev !== null &&
      current.length > 0 &&
      current.length === prev.length &&
      current.every((val, idx) => val === prev?.[idx])
    ) {
      return
    }
    if (Date.now() >= deadline) return
    prev = current
    await page.waitForTimeout(120)
  }
}

export async function assertMarkersPositionedAbsolutely(
  page: Page,
  label: string,
  minCount: number = 1
): Promise<void> {
  await waitForMarkersSettled(page)
  const markers = await page.evaluate(() => {
    const mapEl = document.getElementById("map")
    if (!mapEl) throw new Error("#map element not found")
    const mapRect = mapEl.getBoundingClientRect()
    return Array.from(document.querySelectorAll<HTMLElement>(".maplibregl-marker")).map((el) => {
      const style = getComputedStyle(el)
      const rect = el.getBoundingClientRect()
      const transform = el.style.transform || ""
      const anchorMatch = transform.match(
        /translate\((-?\d+(?:\.\d+)?)%,\s*(-?\d+(?:\.\d+)?)%\)/
      )
      const pxMatch = transform.match(
        /translate\((-?\d+(?:\.\d+)?)px,\s*(-?\d+(?:\.\d+)?)px\)/
      )
      return {
        className: el.className,
        ariaLabel: el.getAttribute("aria-label") ?? "",
        position: style.position,
        offsetTop: el.offsetTop,
        offsetLeft: el.offsetLeft,
        relLeft: rect.left - mapRect.left,
        relTop: rect.top - mapRect.top,
        width: rect.width,
        height: rect.height,
        anchorPctX: anchorMatch ? Number(anchorMatch[1]) : 0,
        anchorPctY: anchorMatch ? Number(anchorMatch[2]) : 0,
        tx: pxMatch ? Number(pxMatch[1]) : null,
        ty: pxMatch ? Number(pxMatch[2]) : null
      }
    })
  })
  assert.ok(
    markers.length >= minCount,
    `Expected at least ${minCount} .maplibregl-marker elements on ${label}, found ${markers.length}`
  )
  for (const m of markers) {
    assert.equal(
      m.position,
      "absolute",
      `Marker on ${label} overrode MapLibre position: absolute: ${JSON.stringify(m)}`
    )
    assert.ok(
      m.offsetTop === 0 && m.offsetLeft === 0,
      `Marker on ${label} accumulated non-zero flow offset: ${JSON.stringify(m)}`
    )
    assert.ok(
      m.tx !== null && m.ty !== null,
      `Marker on ${label} missing MapLibre translate(x, y) transform: ${JSON.stringify(m)}`
    )
    if (m.width > 0 && m.height > 0) {
      const actualX = m.relLeft + (-m.anchorPctX / 100) * m.width
      const actualY = m.relTop + (-m.anchorPctY / 100) * m.height
      assert.ok(
        Math.abs(actualX - m.tx) <= 2 && Math.abs(actualY - m.ty) <= 2,
        `Marker bounding box drifted from MapLibre transform on ${label}: ` +
          `actual=(${actualX.toFixed(2)}, ${actualY.toFixed(2)}) ` +
          `expected=(${m.tx.toFixed(2)}, ${m.ty.toFixed(2)}) marker=${JSON.stringify(m)}`
      )
    }
  }
}

export interface OpenPageOptions {
  readonly viewport?: ViewportSize | null
  readonly acceptDownloads?: boolean
  readonly permissions?: readonly string[]
  readonly offlineOnly?: boolean
  readonly goto?: boolean
  readonly tag?: string
}

export interface BrowserSessionOptions {
  readonly channel?: string
  readonly headless?: boolean
  readonly args?: readonly string[]
  readonly ignoreConsoleErrors?: readonly string[]
  readonly assertOnDispose?: boolean
}

export class BrowserSession implements AsyncDisposable {
  readonly harness: MapHarness
  readonly browser: Browser
  readonly origin: string
  readonly url: string
  readonly consoleErrors: string[] = []
  readonly pageErrors: string[] = []
  private readonly contexts: BrowserContext[] = []
  private readonly ignoreConsoleErrors: readonly string[]
  private readonly assertOnDispose: boolean
  private readonly restoreCa: () => void
  private closed = false

  constructor(
    harness: MapHarness,
    browser: Browser,
    origin: string,
    restoreCa: () => void,
    options?: {
      readonly ignoreConsoleErrors?: readonly string[]
      readonly assertOnDispose?: boolean
    }
  ) {
    this.harness = harness
    this.browser = browser
    this.origin = origin
    this.url = `${origin}${MAP_ROUTES.root}`
    this.restoreCa = restoreCa
    this.ignoreConsoleErrors = options?.ignoreConsoleErrors ?? []
    this.assertOnDispose = options?.assertOnDispose ?? true
  }

  async openPage(alias: string | null, options?: OpenPageOptions): Promise<Page> {
    const contextOptions: BrowserContextOptions = {}
    const viewport = options?.viewport === undefined ? DESKTOP_VIEWPORT : options.viewport
    if (viewport === null) {
      contextOptions.viewport = null
    } else {
      contextOptions.viewport = { width: viewport.width, height: viewport.height }
    }
    if (options?.acceptDownloads) {
      contextOptions.acceptDownloads = true
    }
    if (options?.permissions) {
      contextOptions.permissions = [...options.permissions]
    }
    if (alias !== null) {
      contextOptions.clientCertificates = [
        {
          origin: this.origin,
          certPath: path.join(this.harness.dir, `${alias}.pem`),
          keyPath: path.join(this.harness.dir, `${alias}.key`)
        }
      ]
    }
    const context = await this.browser.newContext(contextOptions)
    this.contexts.push(context)

    if (options?.offlineOnly) {
      const origin = this.origin
      await context.route("**/*", (route) => {
        const reqUrl = route.request().url()
        if (
          reqUrl.startsWith(origin) ||
          reqUrl.startsWith("data:") ||
          reqUrl.startsWith("blob:")
        ) {
          return route.continue()
        }
        return route.abort("blockedbyclient")
      })
    }

    const page = await context.newPage()
    const label = options?.tag ?? alias ?? "anon"
    page.on("console", (msg) => {
      if (msg.type() === "error") {
        this.consoleErrors.push(`[${label}] ${msg.text()}`)
      }
    })
    page.on("pageerror", (err) => {
      this.pageErrors.push(`[${label}] ${err.message}`)
    })

    if (options?.goto !== false) {
      const response = await page.goto(this.url)
      assert.ok(
        response !== null && response.status() === 200,
        `GET ${this.url} failed for ${label}: ${response ? response.status() : "null"}`
      )
    }
    return page
  }

  async closePage(page: Page): Promise<void> {
    const context = page.context()
    const idx = this.contexts.indexOf(context)
    if (idx >= 0) {
      this.contexts.splice(idx, 1)
    }
    await context.close()
  }

  assertNoErrors(): void {
    const unexpectedConsole = this.consoleErrors.filter(
      (err) => !this.ignoreConsoleErrors.some((ignored) => err.includes(ignored))
    )
    assert.equal(
      unexpectedConsole.length,
      0,
      `Browser console errors: ${JSON.stringify(unexpectedConsole)}`
    )
    assert.equal(
      this.pageErrors.length,
      0,
      `Browser page errors: ${JSON.stringify(this.pageErrors)}`
    )
  }

  async closeAll(): Promise<void> {
    if (this.closed) return
    this.closed = true
    while (this.contexts.length > 0) {
      const context = this.contexts.pop()
      if (context) {
        await context.close().catch(() => {})
      }
    }
    await this.browser.close().catch(() => {})
    this.restoreCa()
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.closeAll()
    if (this.assertOnDispose) {
      this.assertNoErrors()
    }
  }
}

export interface FederationOptions {
  readonly bind: string
  readonly cert: string
  readonly key: string
  readonly ca: string
  readonly peer: string
  readonly channel: string
  readonly hostname?: string
  readonly connect?: string
  readonly transport?: string
}

export interface StartOptions {
  readonly tiles?: string
  readonly basemap?: string
  readonly mbtiles?: string
  readonly mapHost?: string
  readonly points?: string
  readonly cotPort?: number
  readonly mapPort?: number
  readonly httpsPort?: number
  readonly healthPort?: number
  readonly metricsPort?: number
  readonly missions?: boolean
  readonly packages?: string
  readonly profiles?: string
  readonly plugins?: string
  readonly videos?: string
  readonly history?: string
  readonly historyRetentionHours?: number
  readonly emergencies?: string
  readonly emergencyMaxAgeSecs?: number
  readonly geofences?: string
  readonly udpIngest?: readonly [bind: string, identity: string]
  readonly federation?: FederationOptions
  readonly serverCert?: string
  readonly serverKey?: string
  readonly clientCa?: string
}

export interface RequestOptions {
  readonly jsonBody?: unknown
  readonly body?: Buffer | string
  readonly headers?: Readonly<Record<string, string>>
  readonly port?: number
  readonly timeoutMs?: number
  readonly origin?: string | false
}

export interface WorkspaceOptions {
  readonly openssl?: string
  readonly assets?: string
  readonly prefix?: string
}

export class MapHarness implements AsyncDisposable {
  readonly dir: string
  readonly binary: string | null
  readonly openssl: string
  readonly assets: string | null
  readonly identities: Record<string, string> = {}
  private readonly ownedTempDir: boolean
  private startOptions: StartOptions = {}
  private server: ChildProcess | null = null
  cotPort = 0
  mapPort = 0
  httpsPort = 0
  healthPort = 0
  metricsPort = 0
  udpPort = 0
  federationPort = 0

  constructor(
    directory: string,
    binary: string | null = null,
    openssl?: string,
    assets: string | null = DEFAULT_ASSETS,
    ownedTempDir: boolean = false
  ) {
    this.dir = path.resolve(directory)
    this.binary = binary !== null ? path.resolve(binary) : null
    this.openssl = opensslCommand(openssl)
    this.assets = assets !== null ? path.resolve(assets) : null
    this.ownedTempDir = ownedTempDir
  }

  /**
   * Create a disposable temporary workspace backed by a `MapHarness`.
   * Use with `await using harness = await MapHarness.workspace(binary)`.
   */
  static async workspace(binary: string, options?: WorkspaceOptions): Promise<MapHarness> {
    const dir = await fsp.mkdtemp(path.join(os.tmpdir(), options?.prefix ?? "rusty-tak-map-"))
    return new MapHarness(
      dir,
      binary,
      options?.openssl,
      options?.assets ?? DEFAULT_ASSETS,
      true
    )
  }

  command(program: string | null, ...args: string[]): string {
    if (!program) {
      throw new Error("program path is required")
    }
    return execFileSync(program, args, {
      cwd: this.dir,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"]
    }).trim()
  }

  cli(...args: string[]): string {
    return this.command(this.binary, ...args)
  }

  operator(group: string, action: string, ...rest: string[]): string {
    return this.cli(group, action, "--store", "devices.sqlite", ...rest)
  }

  issue(name: string, extensions: string): void {
    const req = `${name}.csr`
    this.command(
      this.openssl,
      "req",
      "-new",
      "-nodes",
      "-newkey",
      "ec",
      "-pkeyopt",
      "ec_paramgen_curve:prime256v1",
      "-subj",
      `/CN=${name}`,
      "-keyout",
      `${name}.key`,
      "-out",
      req
    )
    const extPath = path.join(this.dir, `${name}.ext`)
    fs.writeFileSync(extPath, extensions, "utf8")
    this.command(
      this.openssl,
      "x509",
      "-req",
      "-in",
      req,
      "-CA",
      "ca.pem",
      "-CAkey",
      "ca.key",
      "-CAcreateserial",
      "-days",
      "1",
      "-extfile",
      extPath,
      "-out",
      `${name}.pem`
    )
  }

  setup(serverNames: readonly string[] = ["DNS:localhost"]): void {
    this.command(
      this.openssl,
      "req",
      "-x509",
      "-newkey",
      "ec",
      "-pkeyopt",
      "ec_paramgen_curve:prime256v1",
      "-nodes",
      "-days",
      "1",
      "-subj",
      "/CN=Browser Map Test CA",
      "-keyout",
      "ca.key",
      "-out",
      "ca.pem",
      "-addext",
      "basicConstraints=critical,CA:TRUE",
      "-addext",
      "keyUsage=critical,keyCertSign,cRLSign"
    )
    this.issue(
      "server",
      `extendedKeyUsage=serverAuth\nsubjectAltName=${serverNames.join(",")}\n`
    )
    this.operator("device", "init")
  }

  createChannels(...names: string[]): void {
    for (const name of names) {
      this.operator("channel", "create", "--name", name)
    }
  }

  device(
    alias: string,
    options?: { readonly registered?: boolean; readonly admin?: boolean }
  ): string | null {
    this.issue(alias, "extendedKeyUsage=clientAuth\n")
    const registered = options?.registered ?? true
    if (!registered) return null
    const identity = this.operator("device", "create", "--cert", `${alias}.pem`)
    this.identities[alias] = identity
    if (options?.admin) {
      this.setAdmin(alias, true)
    }
    return identity
  }

  setAdmin(alias: string, enabled: boolean = true): void {
    const id = this.identities[alias]
    if (!id) throw new Error(`Unknown device alias: ${alias}`)
    this.operator("device", "set-admin", "--id", id, "--enabled", enabled ? "true" : "false")
  }

  disableDevice(alias: string): void {
    const id = this.identities[alias]
    if (!id) throw new Error(`Unknown device alias: ${alias}`)
    this.operator("device", "disable", "--id", id)
  }

  grant(alias: string, channel: string, mode: string): void {
    const id = this.identities[alias]
    if (!id) throw new Error(`Unknown device alias: ${alias}`)
    this.operator("channel", "set", "--name", channel, "--id", id, "--mode", mode)
  }

  tlsOptions(alias: string | null): tls.ConnectionOptions {
    const opts: tls.ConnectionOptions = {
      ca: fs.readFileSync(path.join(this.dir, "ca.pem")),
      servername: "localhost",
      rejectUnauthorized: true
    }
    if (alias !== null) {
      opts.cert = fs.readFileSync(path.join(this.dir, `${alias}.pem`))
      opts.key = fs.readFileSync(path.join(this.dir, `${alias}.key`))
    }
    return opts
  }

  async start(options: StartOptions = {}): Promise<void> {
    if (!this.binary) throw new Error("MapHarness.binary is required to start rusty-tak")
    if (!this.assets) throw new Error("MapHarness.assets is required to start rusty-tak")
    this.startOptions = { ...options }

    const mapHost = options.mapHost ?? "127.0.0.1"
    const cotPort = options.cotPort ?? 0
    const mapPort = options.mapPort ?? 0
    const mapBind = mapHost.includes(":") ? `[${mapHost}]:${mapPort}` : `${mapHost}:${mapPort}`

    const args: string[] = [
      "--bind",
      `127.0.0.1:${cotPort}`,
      "--map-bind",
      mapBind,
      "--map-assets",
      this.assets,
      "--cert",
      options.serverCert ?? "server.pem",
      "--key",
      options.serverKey ?? "server.key",
      "--client-ca",
      options.clientCa ?? "ca.pem",
      "--device-store",
      "devices.sqlite"
    ]
    if (options.tiles) args.push("--map-tiles", options.tiles)
    if (options.basemap) args.push("--map-basemap", options.basemap)
    if (options.mbtiles) args.push("--map-mbtiles", options.mbtiles)
    if (options.points) {
      if (!fs.existsSync(path.join(this.dir, options.points))) {
        this.cli("point", "init", "--store", options.points)
      }
      args.push("--point-store", options.points)
    }
    if (options.httpsPort !== undefined) {
      args.push("--https-bind", `127.0.0.1:${options.httpsPort}`, "--enrollment-ca-key", "ca.key")
    }
    if (options.healthPort !== undefined) {
      args.push("--health-bind", `127.0.0.1:${options.healthPort}`)
    }
    if (options.metricsPort !== undefined) {
      args.push("--metrics-bind", `127.0.0.1:${options.metricsPort}`)
    }
    if (options.missions) args.push("--missions", "enabled")
    if (options.packages) {
      args.push("--package-store", options.packages, "--package-origin", "https://localhost:8443")
    }
    if (options.profiles) args.push("--profile-store", options.profiles)
    if (options.plugins) args.push("--plugin-store", options.plugins)
    if (options.videos) args.push("--video-store", options.videos)
    if (options.history) {
      args.push("--history-store", options.history)
      if (options.historyRetentionHours !== undefined) {
        args.push("--history-retention-hours", String(options.historyRetentionHours))
      }
    }
    if (options.emergencies) {
      args.push("--emergency-store", options.emergencies)
      if (options.emergencyMaxAgeSecs !== undefined) {
        args.push("--emergency-max-age-secs", String(options.emergencyMaxAgeSecs))
      }
    }
    if (options.geofences) args.push("--geofence-store", options.geofences)
    if (options.udpIngest) {
      args.push(
        "--udp-ingest",
        options.udpIngest[0],
        "--udp-ingest-identity",
        options.udpIngest[1]
      )
    }
    if (options.federation) {
      const f = options.federation
      args.push(
        "--federation-bind",
        f.bind,
        "--federation-cert",
        f.cert,
        "--federation-key",
        f.key,
        "--federation-ca",
        f.ca,
        "--federation-peer",
        f.peer,
        "--federation-channel",
        f.channel,
        "--federation-hostname",
        f.hostname ?? "localhost"
      )
      if (f.connect) args.push("--federation-connect", f.connect)
      if (f.transport) args.push("--federation-transport", f.transport)
    }

    const logPath = path.join(this.dir, "server.log")
    const stderrFd = fs.openSync(logPath, "a")
    const child = spawn(this.binary, args, {
      cwd: this.dir,
      stdio: ["ignore", "pipe", stderrFd]
    })
    fs.closeSync(stderrFd)
    this.server = child

    type PortField =
      | "federationPort"
      | "cotPort"
      | "udpPort"
      | "httpsPort"
      | "mapPort"
      | "healthPort"
      | "metricsPort"

    const expected: Array<readonly [string, PortField]> = []
    if (options.federation) expected.push(["Federation transport configured on ", "federationPort"])
    expected.push(["Listening on ", "cotPort"])
    if (options.udpIngest) expected.push(["UDP CoT ingest listening on ", "udpPort"])
    if (options.httpsPort !== undefined) expected.push(["HTTPS listening on ", "httpsPort"])
    expected.push(["Browser map listening on ", "mapPort"])
    if (options.healthPort !== undefined) expected.push(["Health probe listening on ", "healthPort"])
    if (options.metricsPort !== undefined) expected.push(["Metrics listening on ", "metricsPort"])

    const stdout = child.stdout
    if (!stdout) {
      await this.stop()
      throw new Error("Rusty TAK child stdout was not piped")
    }
    const rl = readline.createInterface({ input: stdout })

    let idx = 0
    try {
      await new Promise<void>((resolve, reject) => {
        const timer = setTimeout(() => {
          reject(new Error("Timed out waiting for Rusty TAK readiness lines"))
        }, 15_000)

        const cleanup = () => {
          clearTimeout(timer)
          rl.removeListener("line", onLine)
          rl.removeListener("close", onClose)
          child.removeListener("error", onError)
        }

        const onLine = (rawLine: string) => {
          const line = rawLine.trim()
          const target = expected[idx]
          if (!target) return
          const [prefix, field] = target
          if (!line.startsWith(prefix)) {
            cleanup()
            reject(new Error(`Unexpected readiness line "${line}" (expected prefix "${prefix}")`))
            return
          }
          const portStr = line.slice(line.lastIndexOf(":") + 1)
          const port = Number.parseInt(portStr, 10)
          if (!Number.isInteger(port) || port <= 0) {
            cleanup()
            reject(new Error(`Invalid port in readiness line "${line}"`))
            return
          }
          this[field] = port
          idx += 1
          if (idx === expected.length) {
            cleanup()
            // Keep draining stdout so the child never blocks on a full pipe.
            rl.on("line", () => {})
            resolve()
          }
        }

        const onClose = () => {
          cleanup()
          reject(new Error("Rusty TAK exited before reporting readiness"))
        }

        const onError = (err: Error) => {
          cleanup()
          reject(err)
        }

        rl.on("line", onLine)
        rl.on("close", onClose)
        child.on("error", onError)
      })
    } catch (err) {
      rl.close()
      await this.stop()
      const log = fs.existsSync(logPath) ? fs.readFileSync(logPath, "utf8") : ""
      throw new Error(
        `Rusty TAK failed to start (${err instanceof Error ? err.message : String(err)}): ${log}`
      )
    }
  }

  /**
   * Start Rusty TAK and return an `AsyncDisposable` handle for `await using`.
   */
  async running(options: StartOptions = {}): Promise<AsyncDisposable> {
    await this.start(options)
    return {
      [Symbol.asyncDispose]: async () => {
        await this.stop()
      }
    }
  }

  async restart(changes: Partial<StartOptions> = {}): Promise<void> {
    await this.stop()
    await this.start({ ...this.startOptions, ...changes })
  }

  get isRunning(): boolean {
    return this.server !== null && this.server.exitCode === null && this.server.signalCode === null
  }

  async stop(): Promise<void> {
    const child = this.server
    if (!child) return
    this.server = null
    if (child.exitCode !== null || child.signalCode !== null) return

    await new Promise<void>((resolve) => {
      let settled = false
      const done = () => {
        if (settled) return
        settled = true
        clearTimeout(killTimer)
        resolve()
      }
      child.once("exit", done)
      child.kill("SIGTERM")
      const killTimer = setTimeout(() => {
        if (child.exitCode === null && child.signalCode === null) {
          child.kill("SIGKILL")
        }
        setTimeout(done, 1000).unref()
      }, 5000)
      killTimer.unref()
    })
  }

  get mapOrigin(): string {
    return `https://localhost:${this.mapPort}`
  }

  async request(
    alias: string | null,
    method: string,
    requestPath: string,
    options?: RequestOptions
  ): Promise<HttpResult> {
    const targetPort = options?.port ?? this.mapPort
    const timeoutMs = options?.timeoutMs ?? 5000
    const headers: Record<string, string> = {
      Host: `localhost:${targetPort}`
    }
    let payload: Buffer | undefined
    if (options?.jsonBody !== undefined) {
      payload = Buffer.from(JSON.stringify(options.jsonBody), "utf8")
      headers["Content-Type"] = "application/json"
      if (options.port === undefined && options.origin !== false) {
        headers.Origin = options.origin ?? `https://localhost:${targetPort}`
      }
    } else {
      if (options?.body !== undefined) {
        payload = typeof options.body === "string" ? Buffer.from(options.body, "utf8") : options.body
      }
      if (method !== "GET" && options?.port === undefined && options?.origin !== false) {
        headers.Origin = options?.origin ?? `https://localhost:${targetPort}`
      }
    }
    if (options?.headers) {
      Object.assign(headers, options.headers)
    }
    if (payload !== undefined) {
      headers["Content-Length"] = String(payload.byteLength)
    }

    const tlsOpts = this.tlsOptions(alias)
    return new Promise<HttpResult>((resolve, reject) => {
      const req = https.request(
        {
          host: "127.0.0.1",
          port: targetPort,
          method,
          path: requestPath,
          headers,
          ca: tlsOpts.ca,
          cert: tlsOpts.cert,
          key: tlsOpts.key,
          servername: "localhost",
          rejectUnauthorized: true,
          timeout: timeoutMs
        },
        (res) => {
          const chunks: Buffer[] = []
          res.on("data", (chunk: Buffer) => chunks.push(chunk))
          res.on("end", () => {
            const respHeaders: Record<string, string> = {}
            for (const [k, v] of Object.entries(res.headers)) {
              if (typeof v === "string") respHeaders[k.toLowerCase()] = v
              else if (Array.isArray(v)) respHeaders[k.toLowerCase()] = v.join(", ")
            }
            resolve(new HttpResult(res.statusCode ?? 0, respHeaders, Buffer.concat(chunks)))
          })
          res.on("error", reject)
        }
      )
      req.on("timeout", () => {
        req.destroy(new Error(`HTTPS ${method} ${requestPath} timed out after ${timeoutMs}ms`))
      })
      req.on("error", reject)
      if (payload !== undefined) {
        req.write(payload)
      }
      req.end()
    })
  }

  get(alias: string | null, requestPath: string, options?: RequestOptions): Promise<HttpResult> {
    return this.request(alias, "GET", requestPath, options)
  }

  post(
    alias: string | null,
    requestPath: string,
    jsonBody?: unknown,
    options?: Omit<RequestOptions, "jsonBody">
  ): Promise<HttpResult> {
    return this.request(alias, "POST", requestPath, {
      ...options,
      ...(jsonBody !== undefined ? { jsonBody } : {})
    })
  }

  put(
    alias: string | null,
    requestPath: string,
    jsonBody?: unknown,
    options?: Omit<RequestOptions, "jsonBody">
  ): Promise<HttpResult> {
    return this.request(alias, "PUT", requestPath, {
      ...options,
      ...(jsonBody !== undefined ? { jsonBody } : {})
    })
  }

  delete(
    alias: string | null,
    requestPath: string,
    jsonBody?: unknown,
    options?: Omit<RequestOptions, "jsonBody">
  ): Promise<HttpResult> {
    return this.request(alias, "DELETE", requestPath, {
      ...options,
      ...(jsonBody !== undefined ? { jsonBody } : {})
    })
  }

  async getJson<S extends Schema.ConstraintDecoder<unknown>>(
    alias: string | null,
    requestPath: string,
    schema: S,
    options?: RequestOptions & { readonly expectedStatus?: number }
  ): Promise<S["Type"]> {
    const res = await this.get(alias, requestPath, options)
    const expected = options?.expectedStatus ?? 200
    assert.equal(
      res.status,
      expected,
      `GET ${requestPath} returned ${res.status} (expected ${expected}): ${res.text()}`
    )
    return res.decode(schema)
  }

  async postJson<S extends Schema.ConstraintDecoder<unknown>>(
    alias: string | null,
    requestPath: string,
    jsonBody: unknown,
    schema: S,
    options?: Omit<RequestOptions, "jsonBody"> & { readonly expectedStatus?: number }
  ): Promise<S["Type"]> {
    const res = await this.post(alias, requestPath, jsonBody, options)
    const expected = options?.expectedStatus ?? 201
    assert.equal(
      res.status,
      expected,
      `POST ${requestPath} returned ${res.status} (expected ${expected}): ${res.text()}`
    )
    return res.decode(schema)
  }

  async putJson<S extends Schema.ConstraintDecoder<unknown>>(
    alias: string | null,
    requestPath: string,
    jsonBody: unknown,
    schema: S,
    options?: Omit<RequestOptions, "jsonBody"> & { readonly expectedStatus?: number }
  ): Promise<S["Type"]> {
    const res = await this.put(alias, requestPath, jsonBody, options)
    const expected = options?.expectedStatus ?? 200
    assert.equal(
      res.status,
      expected,
      `PUT ${requestPath} returned ${res.status} (expected ${expected}): ${res.text()}`
    )
    return res.decode(schema)
  }

  async deleteJson<S extends Schema.ConstraintDecoder<unknown>>(
    alias: string | null,
    requestPath: string,
    schema: S,
    options?: RequestOptions & { readonly expectedStatus?: number }
  ): Promise<S["Type"]> {
    const res = await this.delete(alias, requestPath, options?.jsonBody, options)
    const expected = options?.expectedStatus ?? 200
    assert.equal(
      res.status,
      expected,
      `DELETE ${requestPath} returned ${res.status} (expected ${expected}): ${res.text()}`
    )
    return res.decode(schema)
  }

  async connectCot(alias: string, timeoutMs: number = 5000): Promise<CotConnection> {
    const tlsOpts = this.tlsOptions(alias)
    const socket = await new Promise<tls.TLSSocket>((resolve, reject) => {
      const sock = tls.connect({
        host: "127.0.0.1",
        port: this.cotPort,
        ca: tlsOpts.ca,
        cert: tlsOpts.cert,
        key: tlsOpts.key,
        servername: "localhost",
        rejectUnauthorized: true
      })
      const timer = setTimeout(() => {
        sock.destroy()
        reject(new Error(`Timed out connecting CoT TLS socket for ${alias}`))
      }, timeoutMs)
      sock.once("secureConnect", () => {
        clearTimeout(timer)
        resolve(sock)
      })
      sock.once("error", (err) => {
        clearTimeout(timer)
        reject(err)
      })
    })
    return new CotConnection(socket)
  }

  /**
   * Publish raw CoT XML and wait for a session-local heartbeat echo to synchronize ordering.
   */
  async publishCot(
    alias: string,
    eventXml: string,
    options?: { readonly pingUid?: string; readonly timeoutMs?: number }
  ): Promise<void> {
    const timeoutMs = options?.timeoutMs ?? 5000
    const pingUid = options?.pingUid ?? "harness-ping"
    await using conn = await this.connectCot(alias, timeoutMs)
    await conn.write(eventXml)
    await conn.heartbeatDrain(pingUid, timeoutMs)
  }

  async publishTrack(alias: string, options: MarkerOptions): Promise<void> {
    const xml = buildMarkerXml(options)
    await this.publishCot(alias, xml, { pingUid: `${options.uid}-ping` })
  }

  async publishEmergency(alias: string, options: EmergencyOptions): Promise<void> {
    const xml = buildEmergencyXml(options)
    await this.publishCot(alias, xml, { pingUid: `${options.uid}-ping` })
  }

  /**
   * Launch Playwright Chromium with ephemeral CA trust installed in Node TLS
   * and `NODE_EXTRA_CA_CERTS`, returning an `AsyncDisposable` `BrowserSession`.
   */
  async browserSession(options?: BrowserSessionOptions): Promise<BrowserSession> {
    const caPath = path.join(this.dir, "ca.pem")
    const caPem = fs.readFileSync(caPath, "utf8")
    const prevEnvCa = process.env.NODE_EXTRA_CA_CERTS
    const prevDefaultCas = tls.getCACertificates("default")

    process.env.NODE_EXTRA_CA_CERTS = caPath
    tls.setDefaultCACertificates([...prevDefaultCas, caPem])

    const restoreCa = () => {
      tls.setDefaultCACertificates(prevDefaultCas)
      if (prevEnvCa === undefined) {
        delete process.env.NODE_EXTRA_CA_CERTS
      } else {
        process.env.NODE_EXTRA_CA_CERTS = prevEnvCa
      }
    }

    try {
      const launchArgs: string[] = [...(options?.args ?? [])]
      if (!options?.channel && process.platform === "linux") {
        // Headless Linux runners lack a hardware GPU; enable SwiftShader for MapLibre GL WebGL.
        launchArgs.push(
          "--use-gl=angle",
          "--use-angle=swiftshader",
          "--enable-unsafe-swiftshader"
        )
      }
      const browser = await chromium.launch({
        ...(options?.channel !== undefined ? { channel: options.channel } : {}),
        ...(options?.headless !== undefined ? { headless: options.headless } : {}),
        ...(launchArgs.length > 0 ? { args: launchArgs } : {})
      })
      return new BrowserSession(this, browser, this.mapOrigin, restoreCa, {
        ...(options?.ignoreConsoleErrors !== undefined
          ? { ignoreConsoleErrors: options.ignoreConsoleErrors }
          : {}),
        ...(options?.assertOnDispose !== undefined
          ? { assertOnDispose: options.assertOnDispose }
          : {})
      })
    } catch (err) {
      restoreCa()
      throw err
    }
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.stop()
    if (this.ownedTempDir) {
      await fsp.rm(this.dir, { recursive: true, force: true })
    }
  }
}
