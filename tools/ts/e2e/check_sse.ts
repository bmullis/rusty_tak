#!/usr/bin/env node
/**
 * End-to-end Playwright verification for RT-41 real-time SSE push, polling fallback, and Prometheus metrics.
 */
import assert from "node:assert/strict"
import {
  HANDHELD_VIEWPORT,
  LINK_STATUS_SELECTOR,
  MAP_ROUTES,
  MapHarness,
  PANEL_LABELS,
  assertNoOverflow,
  expectConnectionStatus,
  expectContainsText,
  expectCount,
  expectCss,
  expectLiveStatus,
  expectNotContainsText,
  expectVisible,
  formatConnectionStatus,
  httpGet,
  parseScenarioArgs
} from "../lib/map_harness.ts"

function parseMetric(body: string, prefix: string): number | null {
  for (const line of body.split("\n")) {
    if (line.startsWith(`${prefix} `)) {
      const parts = line.trim().split(/\s+/)
      const last = parts[parts.length - 1]
      return last !== undefined ? Number.parseInt(last, 10) : null
    }
  }
  return null
}

async function runChecks(harness: MapHarness, channel?: string): Promise<void> {
  // Ignore expected 403 console log from the revoked dual-viewer fallback check
  await using browser = await harness.browserSession({
    ...(channel !== undefined ? { channel } : {}),
    ignoreConsoleErrors: ["status of 403"]
  })

  // --- Pass 1: Live SSE Push, Channel Isolation, Playback Preservation & Revocation ---
  const opsPage = await browser.openPage("ops-viewer", { goto: false })
  const dualPage = await browser.openPage("dual-viewer", { goto: false })

  const tracksPollsWhileSse: string[] = []
  opsPage.on("request", (req) => {
    if (req.url().endsWith(MAP_ROUTES.tracks)) {
      tracksPollsWhileSse.push(req.url())
    }
  })

  const opsNav = await opsPage.goto(browser.url)
  assert.ok(opsNav !== null && opsNav.status() === 200)
  const dualNav = await dualPage.goto(browser.url)
  assert.ok(dualNav !== null && dualNav.status() === 200)

  await expectLiveStatus(opsPage, { transport: "sse", timeoutMs: 6000 })
  await expectLiveStatus(dualPage, { transport: "sse", timeoutMs: 6000 })
  await expectCss(opsPage.locator(LINK_STATUS_SELECTOR), "border-radius", "0px")
  await assertNoOverflow(opsPage, "desktop SSE live")

  // Verify loopback Prometheus metrics reflect both active SSE clients
  const metrics = await httpGet(harness.metricsPort, "/metrics")
  assert.equal(metrics.status, 200)
  assert.equal(metrics.headers["content-type"], "text/plain; version=0.0.4; charset=utf-8")
  assert.equal(metrics.headers["cache-control"], "no-store")
  const mBody = metrics.text()
  assert.equal(parseMetric(mBody, "rusty_tak_ready"), 1, mBody)
  assert.equal(parseMetric(mBody, "rusty_tak_sse_clients_active"), 2, mBody)

  // Publish tracks on ops and secret; verify sub-second SSE push + strict channel isolation
  tracksPollsWhileSse.length = 0
  await harness.publishTrack("ops-sender", {
    uid: "SSE-OPS-1",
    callsign: "OPS-SSE-1",
    cotType: "a-f-G-U-C",
    lat: 35.01,
    lon: -109.98,
    staleSeconds: 300
  })
  await harness.publishTrack("secret-sender", {
    uid: "SSE-SEC-1",
    callsign: "SEC-SSE-1",
    cotType: "a-h-G",
    lat: 35.02,
    lon: -109.95,
    staleSeconds: 300
  })

  await expectVisible(opsPage.getByRole("button", { name: "Select OPS-SSE-1 on map" }), 2000)
  await expectCount(opsPage.getByRole("button", { name: "Select SEC-SSE-1 on map" }), 0)
  await expectVisible(dualPage.getByRole("button", { name: "Select OPS-SSE-1 on map" }), 2000)
  await expectVisible(dualPage.getByRole("button", { name: "Select SEC-SSE-1 on map" }), 2000)
  assert.equal(
    tracksPollsWhileSse.length,
    0,
    `Unexpected /map/api/tracks polling while SSE is active: ${JSON.stringify(tracksPollsWhileSse)}`
  )

  // Push active emergency activation and cancellation over SSE
  await harness.publishEmergency("ops-sender", {
    uid: "SSE-EM-1",
    callsign: "OPS-SSE-1",
    staleSeconds: 300,
    cancel: false
  })
  await expectVisible(opsPage.locator(".emergency-banner"), 2000)
  await expectContainsText(opsPage.locator(".emergency-banner"), "911 Alert")
  await harness.publishEmergency("ops-sender", {
    uid: "SSE-EM-1",
    callsign: "OPS-SSE-1",
    staleSeconds: 300,
    cancel: true
  })
  await expectCount(opsPage.locator(".emergency-banner"), 0, 2000)

  // Push shared point over SSE
  const ptResp = await harness.post("ops-viewer", MAP_ROUTES.points, {
    name: "SSE-LZ-ALPHA",
    channel: "ops",
    latitude: 35.015,
    longitude: -109.975,
    color: -65536,
    expiresAt: Math.floor(Date.now() / 1000) + 3600
  })
  assert.equal(ptResp.status, 201)
  await opsPage.getByRole("button", { name: PANEL_LABELS.points }).click()
  await expectVisible(opsPage.getByRole("button", { name: "Shared point SSE-LZ-ALPHA on ops" }), 2000)
  await expectVisible(opsPage.locator(".point-row", { hasText: "SSE-LZ-ALPHA" }), 2000)

  // Push channel GeoChat over SSE
  const chatResp = await harness.post("ops-viewer", MAP_ROUTES.chat, {
    channel: "ops",
    callsign: "TOC-SSE",
    message: "SSE live push check"
  })
  assert.equal(chatResp.status, 201)
  await opsPage.getByRole("button", { name: PANEL_LABELS.chat }).click()
  await expectVisible(opsPage.getByText("SSE live push check"), 2000)

  // Return to Tracks tab and test AAR Playback protection against live SSE updates
  await opsPage.getByRole("button", { name: PANEL_LABELS.tracks }).click()
  const historyRespPromise = opsPage.waitForResponse(
    (resp) => resp.url().includes(MAP_ROUTES.history) && resp.status() === 200,
    { timeout: 5000 }
  )
  await opsPage.getByRole("button", { name: "Playback", exact: true }).click()
  await historyRespPromise
  await expectVisible(opsPage.getByRole("region", { name: "AAR timeline playback" }), 4000)
  await expectNotContainsText(opsPage.locator(".playback-meta"), "Loading history", 4000)
  await expectVisible(opsPage.getByRole("button", { name: "Return to Live" }))

  await harness.publishTrack("ops-sender", {
    uid: "SSE-OPS-2",
    callsign: "OPS-DURING-PB",
    cotType: "a-f-G-U-C",
    lat: 35.018,
    lon: -109.972,
    staleSeconds: 300
  })
  await opsPage.waitForTimeout(400)
  await expectVisible(opsPage.getByRole("region", { name: "AAR timeline playback" }))
  await expectCount(opsPage.getByRole("button", { name: "Select OPS-DURING-PB on map" }), 0)

  await opsPage.getByRole("button", { name: "Return to Live" }).click()
  await expectCount(opsPage.getByRole("region", { name: "AAR timeline playback" }), 0)
  await expectVisible(opsPage.getByRole("button", { name: "Select OPS-DURING-PB on map" }), 2000)

  // Handheld viewport check (390x844) in Live · SSE mode
  await opsPage.setViewportSize(HANDHELD_VIEWPORT)
  await expectLiveStatus(opsPage, { transport: "sse" })
  await assertNoOverflow(opsPage, "handheld SSE live")

  // Channel shrinkage immediately removes revoked channel items on dualPage
  harness.grant("dual-viewer", "secret", "none")
  await expectCount(dualPage.getByRole("button", { name: "Select SEC-SSE-1 on map" }), 0, 3000)
  await expectVisible(dualPage.getByRole("button", { name: "Select OPS-SSE-1 on map" }))

  // Immediate revocation closes dualPage SSE stream; fallback detects 403 -> Access denied
  harness.disableDevice("dual-viewer")
  await expectConnectionStatus(dualPage, "denied", { timeoutMs: 4000 })
  await expectCount(dualPage.locator(".track-marker"), 0)

  await browser.closePage(opsPage)
  await browser.closePage(dualPage)

  // --- Pass 2: Graceful Polling Fallback & Automatic SSE Recovery ---
  const fbPage = await browser.openPage("ops-viewer", { goto: false, tag: "ops-fallback" })
  const sseAttempts: number[] = []
  await fbPage.route("**/map/api/events", (route) => {
    sseAttempts.push(1)
    return route.fulfill({
      status: 200,
      headers: { "Content-Type": "text/event-stream", "Cache-Control": "no-store" },
      body: ""
    })
  })
  const fbNav = await fbPage.goto(browser.url)
  assert.ok(fbNav !== null && fbNav.status() === 200)
  await expectLiveStatus(fbPage, { transport: "polling", timeoutMs: 6000 })
  await expectCss(fbPage.locator(LINK_STATUS_SELECTOR), "border-radius", "0px")
  await assertNoOverflow(fbPage, "desktop polling fallback")

  // Verify status remains stably "Live · Polling" across background SSE retry attempts (no flicker)
  await fbPage.evaluate((selector) => {
    const win = window as unknown as { __statusHistory?: string[] }
    win.__statusHistory = []
    const el = document.querySelector(selector)
    if (el) {
      win.__statusHistory.push(el.textContent?.trim() ?? "")
      const obs = new MutationObserver(() => {
        win.__statusHistory?.push(el.textContent?.trim() ?? "")
      })
      obs.observe(el, { childList: true, characterData: true, subtree: true })
    }
  }, LINK_STATUS_SELECTOR)

  const deadline = Date.now() + 5000
  while (sseAttempts.length < 2 && Date.now() < deadline) {
    await fbPage.waitForTimeout(100)
  }
  assert.ok(sseAttempts.length >= 2, `expected background SSE retry, got ${sseAttempts.length}`)
  await fbPage.waitForTimeout(200)
  const history = await fbPage.evaluate(
    () => (window as unknown as { __statusHistory?: string[] }).__statusHistory ?? []
  )
  const pollingLabel = formatConnectionStatus("live", "polling")
  assert.ok(
    history.every((text) => text === pollingLabel),
    `status flickered during healthy polling SSE retry: ${JSON.stringify(history)}`
  )

  await harness.publishTrack("ops-sender", {
    uid: "SSE-POLL-1",
    callsign: "OPS-VIA-POLL",
    cotType: "a-f-G-U-C",
    lat: 35.025,
    lon: -109.968,
    staleSeconds: 300
  })
  await expectVisible(fbPage.getByRole("button", { name: "Select OPS-VIA-POLL on map" }), 4000)

  await fbPage.setViewportSize(HANDHELD_VIEWPORT)
  await expectLiveStatus(fbPage, { transport: "polling" })
  await assertNoOverflow(fbPage, "handheld polling fallback")

  // Restore SSE route and verify bounded exponential backoff upgrades back to Live · SSE
  await fbPage.unroute("**/map/api/events")
  await expectLiveStatus(fbPage, { transport: "sse", timeoutMs: 12_000 })
  await harness.publishTrack("ops-sender", {
    uid: "SSE-RECOVER-1",
    callsign: "OPS-RECOVERED",
    cotType: "a-f-G-U-C",
    lat: 35.028,
    lon: -109.965,
    staleSeconds: 300
  })
  await expectVisible(fbPage.getByRole("button", { name: "Select OPS-RECOVERED on map" }), 2000)
}

async function main(): Promise<void> {
  const args = parseScenarioArgs()
  await using harness = await MapHarness.workspace(args.binary, {
    openssl: args.openssl,
    assets: args.assets,
    prefix: "rusty-tak-sse-"
  })
  harness.setup()
  harness.createChannels("ops", "secret")
  for (const alias of ["ops-sender", "secret-sender", "ops-viewer", "dual-viewer"]) {
    harness.device(alias)
  }
  harness.grant("ops-sender", "ops", "send")
  harness.grant("secret-sender", "secret", "send")
  harness.grant("ops-viewer", "ops", "both")
  harness.grant("dual-viewer", "ops", "receive")
  harness.grant("dual-viewer", "secret", "receive")

  await using _running = await harness.running({
    points: "points.sqlite",
    emergencies: "emergencies.sqlite",
    history: "history.sqlite",
    metricsPort: 0
  })
  await runChecks(harness, args.browserChannel)
  console.log(
    "RT-41 real-time SSE push, polling fallback, and Prometheus metrics Playwright checks passed (desktop 1280x800 & handheld 390x844)."
  )
}

main().catch((err: unknown) => {
  process.stderr.write(`${err instanceof Error ? err.stack ?? err.message : String(err)}\n`)
  process.exitCode = 1
})
