#!/usr/bin/env node
/**
 * End-to-end Playwright verification for RT-43 (Channel-Scoped Geofencing & Alert Rules Engine).
 */
import assert from "node:assert/strict"
import {
  DESKTOP_VIEWPORT,
  HANDHELD_VIEWPORT,
  MAP_ROUTES,
  MapHarness,
  assertMarkersPositionedAbsolutely,
  assertMinTargetHeight,
  assertNoOverflow,
  expectAttribute,
  expectContainsText,
  expectCount,
  expectCss,
  expectLiveStatus,
  expectText,
  expectVisible,
  parseScenarioArgs
} from "../lib/map_harness.ts"

async function runUnconfiguredPass(harness: MapHarness, channel?: string): Promise<void> {
  await using browser = await harness.browserSession(channel !== undefined ? { channel } : undefined)
  const page = await browser.openPage("ops-op")
  await expectLiveStatus(page, { timeoutMs: 6000 })

  await page.getByRole("button", { name: /^Geofences/ }).click()
  const panel = page.getByRole("region", { name: "Geofences" })
  await expectVisible(panel)
  await expectContainsText(panel.locator(".geofence-unconfigured"), "Geofences not configured")
  await expectCount(page.locator(".geofence-breach-banner"), 0)
  await assertNoOverflow(page, "desktop unconfigured Geofences")

  await page.setViewportSize(HANDHELD_VIEWPORT)
  await assertNoOverflow(page, "handheld unconfigured Geofences")
}

async function runConfiguredPass(harness: MapHarness, channel?: string): Promise<void> {
  // Seed one friendly anchor track near the exercise area so the map frames around (35.02, -109.98)
  await harness.publishTrack("ops-sender", {
    uid: "ANCHOR-1",
    callsign: "OPS-BASE",
    cotType: "a-f-G-U-C",
    lat: 35.02,
    lon: -109.98,
    staleSeconds: 300
  })

  // Ignore expected 503 console log from our simulated store-outage route check
  await using browser = await harness.browserSession({
    ...(channel !== undefined ? { channel } : {}),
    ignoreConsoleErrors: ["status of 503"]
  })
  const page = await browser.openPage("ops-op", { tag: "ops" })
  const secretPage = await browser.openPage("secret-viewer", { tag: "secret" })
  await expectLiveStatus(page, { timeoutMs: 6000 })
  await expectLiveStatus(secretPage, { timeoutMs: 6000 })

  // Open Geofences tab on ops-op and interactively create a rule on the map
  await page.getByRole("button", { name: /^Geofences/ }).click()
  const geoPanel = page.getByRole("region", { name: "Geofences" })
  await expectVisible(geoPanel)

  const newBtn = geoPanel.getByRole("button", { name: "New Rule", exact: true })
  await assertMinTargetHeight(newBtn, "desktop New Rule button")
  await expectCss(newBtn, "border-radius", "0px")
  await newBtn.click()

  const form = geoPanel.getByRole("form", { name: "New geofence rule" })
  await expectVisible(form)
  await expectContainsText(
    page.locator(".map-instruction"),
    "Click or tap the map to place geofence polygon vertices"
  )

  await form.getByLabel("Geofence name").fill("UI Draft Zone")
  await form.getByLabel("Geofence channel").selectOption("ops")
  await form.getByLabel("Trigger mode").selectOption("both")
  await form.getByLabel("Affiliation filter").selectOption("hostile")
  await form.getByLabel("Broadcast TAK CoT alert").check()

  // Place 4 vertices interactively on the map canvas
  const mapBox = await page.locator("#map").boundingBox()
  assert.ok(mapBox !== null, "Missing #map bounding box")
  const cx = mapBox.x + mapBox.width * 0.5
  const cy = mapBox.y + mapBox.height * 0.5
  for (const [dx, dy] of [
    [-80, -60],
    [80, -60],
    [80, 60],
    [-80, 60]
  ] as const) {
    await page.mouse.click(cx + dx, cy + dy)
  }

  await expectContainsText(form, "4 of 64 vertices")
  const saveBtn = form.getByRole("button", { name: "Save Rule", exact: true })
  await assertMinTargetHeight(saveBtn, "desktop Save Rule button")
  await saveBtn.click()

  await expectVisible(geoPanel.locator(".geofence-rule-card", { hasText: "UI Draft Zone" }), 5000)
  await expectAttribute(page.locator("#map"), "data-geofences-count", "1", 5000)
  await expectVisible(page.locator(".geofence-label", { hasText: "UI Draft Zone" }), 5000)
  await assertMarkersPositionedAbsolutely(page, "desktop Geofences with label", 2)

  // Toggle Disable -> Enable, then test inline-confirmed Delete on UI Draft Zone
  const draftCard = geoPanel.locator(".geofence-rule-card", { hasText: "UI Draft Zone" })
  const disableBtn = draftCard.getByRole("button", { name: "Disable UI Draft Zone" })
  await assertMinTargetHeight(disableBtn, "desktop Disable rule button")
  await disableBtn.click()
  await expectContainsText(draftCard, "Disabled", 5000)
  await draftCard.getByRole("button", { name: "Enable UI Draft Zone" }).click()
  await expectContainsText(draftCard, "Enabled", 5000)

  const deleteBtn = draftCard.getByRole("button", { name: "Delete UI Draft Zone" })
  await assertMinTargetHeight(deleteBtn, "desktop Delete rule button")
  await deleteBtn.click()
  await expectContainsText(draftCard, 'Delete geofence "UI Draft Zone"?')
  await draftCard.getByRole("button", { name: "Confirm delete UI Draft Zone" }).click()
  await expectCount(geoPanel.locator(".geofence-rule-card", { hasText: "UI Draft Zone" }), 0, 5000)

  // Create a deterministic coordinate geofence around (35.02, -109.98) so we can trigger a live breach
  const created = await harness.post("ops-op", MAP_ROUTES.geofences, {
    name: "North Perimeter",
    channel: "ops",
    triggerMode: "enter",
    affiliation: "hostile",
    broadcastCot: true,
    vertices: [
      [35.0, -110.0],
      [35.0, -109.96],
      [35.04, -109.96],
      [35.04, -110.0]
    ]
  })
  assert.equal(created.status, 201, `Create geofence failed: ${created.status} ${created.text()}`)
  await expectVisible(geoPanel.locator(".geofence-rule-card", { hasText: "North Perimeter" }), 5000)

  // Trigger a live hostile breach inside North Perimeter
  await harness.publishTrack("ops-sender", {
    uid: "BREACH-H1",
    callsign: "BANDIT-ALPHA",
    cotType: "a-h-G-U-C",
    lat: 35.02,
    lon: -109.98,
    staleSeconds: 300
  })

  // Accessible live breach banner appears sub-second over SSE!
  const banner = page.locator(".geofence-breach-banner")
  await expectVisible(banner, 4000)
  await expectAttribute(banner, "role", "alert")
  await expectAttribute(banner, "aria-live", "assertive")
  await expectCss(banner, "border-radius", "0px")
  await expectContainsText(banner, "North Perimeter")
  await expectContainsText(banner, "ENTER")
  await expectContainsText(banner, "BANDIT-ALPHA")

  const geoRailBtn = page.locator('.workspace-panels button[data-panel="geofences"]')
  await expectText(geoRailBtn.locator(".panel-count.is-alert"), "1", 4000)

  // Secret viewer MUST NOT see ops rule or ops breach
  await secretPage.getByRole("button", { name: /^Geofences/ }).click()
  await expectCount(secretPage.locator('.workspace-panels button[data-panel="geofences"] .panel-count'), 0)
  await expectCount(secretPage.locator(".geofence-breach-banner"), 0)
  await expectContainsText(
    secretPage.getByRole("region", { name: "Geofences" }),
    "No geofence rules on authorized channels"
  )
  await expectContainsText(
    secretPage.getByRole("region", { name: "Geofences" }),
    "No geofence breaches recorded"
  )

  // Verify Breach History shows the breach on ops-op
  const historyCard = geoPanel.locator(".geofence-breach-card", { hasText: "BANDIT-ALPHA" })
  await expectVisible(historyCard, 4000)
  await assertNoOverflow(page, "desktop configured Geofences with active breach")

  // Handheld viewport check (390x844) while banner + Geofences tab are visible
  await page.setViewportSize(HANDHELD_VIEWPORT)
  await expectVisible(banner)
  const ackBtn = banner.getByRole("button", { name: "Acknowledge North Perimeter breach" })
  await assertMinTargetHeight(ackBtn, "handheld Acknowledge button")
  await assertNoOverflow(page, "handheld configured Geofences with active breach")

  // Acknowledge breach -> banner clears, history marks Acknowledged, alert pill clears
  await ackBtn.click()
  await expectCount(banner, 0, 4000)
  await expectCount(geoRailBtn.locator(".panel-count.is-alert"), 0, 4000)
  await expectText(geoRailBtn.locator(".panel-count"), "1", 4000)
  await expectContainsText(historyCard, "Acknowledged", 4000)
  await expectContainsText(page.locator(".toast"), "Acknowledged North Perimeter breach", 4000)

  // Fail-closed UI regression: trigger a second unacknowledged breach, then simulate HTTP 503
  await page.setViewportSize(DESKTOP_VIEWPORT)
  await harness.publishTrack("ops-sender", {
    uid: "BREACH-H2",
    callsign: "BANDIT-BRAVO",
    cotType: "a-h-G-U-C",
    lat: 35.025,
    lon: -109.975,
    staleSeconds: 300
  })
  await expectVisible(banner, 4000)
  await expectContainsText(banner, "BANDIT-BRAVO")
  await expectAttribute(page.locator("#map"), "data-geofences-count", "1")
  await expectCount(page.locator(".geofence-label"), 1)

  await page.route("**/map/api/geofences*", (route) =>
    route.fulfill({
      status: 503,
      headers: { "Content-Type": "application/json", "Cache-Control": "no-store" },
      body: JSON.stringify({ error: "Geofence store is temporarily unavailable." })
    })
  )
  await page.getByRole("button", { name: /^Tracks/ }).click()
  await page.getByRole("button", { name: /^Geofences/ }).click()

  await expectContainsText(
    geoPanel.locator(".action-error"),
    "Geofence store is temporarily unavailable.",
    4000
  )
  await expectCount(banner, 0, 4000)
  await expectCount(geoPanel.locator(".geofence-rule-card"), 0, 4000)
  await expectAttribute(page.locator("#map"), "data-geofences-count", "0", 4000)
  await expectCount(page.locator(".geofence-label"), 0, 4000)

  // Unroute 503 and verify Geofences cleanly recover
  await page.unroute("**/map/api/geofences*")
  await page.getByRole("button", { name: /^Tracks/ }).click()
  await page.getByRole("button", { name: /^Geofences/ }).click()
  await expectCount(geoPanel.locator(".geofence-rule-card"), 1, 4000)
  await expectCount(geoPanel.locator(".action-error"), 0, 4000)
  await expectVisible(banner, 4000)
  await expectAttribute(page.locator("#map"), "data-geofences-count", "1", 4000)

  // Return to desktop & verify Admin Health shows Geofences store configured
  await page.getByRole("button", { name: "Admin", exact: true }).click()
  const nav = page.getByRole("navigation", { name: "Admin sections" })
  await nav.getByRole("button", { name: "Health", exact: true }).click()
  const storesCard = page.getByRole("region", { name: "Stores and retention health" })
  await expectContainsText(storesCard.locator('[data-store-key="geofences"]'), "Configured", 5000)
  await expectContainsText(
    storesCard.locator('[data-store-key="geofences"]'),
    "1 rules · 2 breaches",
    5000
  )
  await assertNoOverflow(page, "desktop Admin Health with geofences")
}

async function main(): Promise<void> {
  const args = parseScenarioArgs()

  // Pass 1: Unconfigured fallback
  {
    await using harness = await MapHarness.workspace(args.binary, {
      openssl: args.openssl,
      assets: args.assets,
      prefix: "rusty-tak-geo-unconf-"
    })
    harness.setup()
    harness.createChannels("ops")
    harness.device("ops-op")
    harness.grant("ops-op", "ops", "both")
    await using _running = await harness.running()
    await runUnconfiguredPass(harness, args.browserChannel)
  }

  // Pass 2: Full configured geofencing E2E
  {
    await using harness = await MapHarness.workspace(args.binary, {
      openssl: args.openssl,
      assets: args.assets,
      prefix: "rusty-tak-geo-conf-"
    })
    harness.setup()
    harness.createChannels("ops", "secret")
    harness.device("ops-op", { admin: true })
    harness.device("ops-sender")
    harness.device("secret-viewer")
    harness.grant("ops-op", "ops", "both")
    harness.grant("ops-sender", "ops", "send")
    harness.grant("secret-viewer", "secret", "receive")

    await using _running = await harness.running({ geofences: "geofences.sqlite", metricsPort: 0 })
    await runConfiguredPass(harness, args.browserChannel)
  }

  console.log(
    "RT-43 Channel-Scoped Geofencing & Alert Rules Playwright checks passed (desktop 1280x800 & handheld 390x844)."
  )
}

main().catch((err: unknown) => {
  process.stderr.write(`${err instanceof Error ? err.stack ?? err.message : String(err)}\n`)
  process.exitCode = 1
})
