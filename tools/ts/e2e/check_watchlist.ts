#!/usr/bin/env node
/**
 * End-to-end Playwright verification for RT-42 Tactical Watchlist & CoT Telemetry.
 */
import assert from "node:assert/strict"
import type { Page } from "playwright"
import { Snapshot } from "../../browser-map/ui_contracts.ts"
import {
  HANDHELD_VIEWPORT,
  MAP_ROUTES,
  MapHarness,
  PANEL_LABELS,
  assertMarkersPositionedAbsolutely,
  assertMinTargetHeight,
  assertNoOverflow,
  expectAttribute,
  expectContainsText,
  expectCount,
  expectCss,
  expectText,
  expectVisible,
  parseScenarioArgs,
  sleep,
  waitForMarkersSettled
} from "../lib/map_harness.ts"

async function assertWatchlistMarkerGeometry(page: Page, label: string): Promise<number> {
  await assertMarkersPositionedAbsolutely(page, label, 6)

  // BRAVO-STATIC (35.000, -110.000) and DELTA-RECON (35.000, -109.980) share exact latitude 35.000
  // and are separated in DOM order by CHARLIE-PLAIN; their screen Y centers must match within 2px.
  const bravoBox = await page.locator('.track-marker[aria-label*="BRAVO-STATIC"]').boundingBox()
  const deltaBox = await page.locator('.track-marker[aria-label*="DELTA-RECON"]').boundingBox()
  const anchorBox = await page.locator(".toc-anchor-marker").boundingBox()
  assert.ok(
    bravoBox !== null && deltaBox !== null && anchorBox !== null,
    JSON.stringify({ bravoBox, deltaBox, anchorBox })
  )
  const bravoCx = bravoBox.x + bravoBox.width / 2
  const bravoCy = bravoBox.y + bravoBox.height / 2
  const deltaCx = deltaBox.x + deltaBox.width / 2
  const deltaCy = deltaBox.y + deltaBox.height / 2
  const anchorCx = anchorBox.x + anchorBox.width / 2
  const anchorCy = anchorBox.y + anchorBox.height / 2

  assert.ok(
    Math.abs(bravoCy - deltaCy) <= 2,
    `Same-latitude tracks BRAVO-STATIC (${bravoCy.toFixed(2)}) and DELTA-RECON (${deltaCy.toFixed(2)}) diverged vertically on ${label}`
  )
  // TOC Anchor was placed on BRAVO-STATIC (35.000, -110.000); centers must coincide within 2px.
  assert.ok(
    Math.abs(anchorCx - bravoCx) <= 2 && Math.abs(anchorCy - bravoCy) <= 2,
    `TOC Anchor (${anchorCx.toFixed(2)}, ${anchorCy.toFixed(2)}) drifted from BRAVO-STATIC (${bravoCx.toFixed(2)}, ${bravoCy.toFixed(2)}) on ${label}`
  )

  // Verify .marker-heading, .marker-symbol, and .marker-label stay centered on moving .track-marker
  const alpha = page.locator('.track-marker[aria-label*="ALPHA-MOVING"]')
  const alphaBox = await alpha.boundingBox()
  const headingBox = await alpha.locator(".marker-heading").boundingBox()
  const symbolBox = await alpha.locator(".marker-symbol").boundingBox()
  const labelBox = await alpha.locator(".marker-label").boundingBox()
  assert.ok(
    alphaBox !== null && headingBox !== null && symbolBox !== null && labelBox !== null,
    JSON.stringify({ alphaBox, headingBox, symbolBox, labelBox })
  )
  const aCx = alphaBox.x + alphaBox.width / 2
  const aCy = alphaBox.y + alphaBox.height / 2
  const hCx = headingBox.x + headingBox.width / 2
  const hCy = headingBox.y + headingBox.height / 2
  const sCx = symbolBox.x + symbolBox.width / 2
  const sCy = symbolBox.y + symbolBox.height / 2
  const lCx = labelBox.x + labelBox.width / 2
  assert.ok(
    Math.abs(hCx - aCx) <= 1.5 && Math.abs(hCy - aCy) <= 1.5,
    `.marker-heading not centered on .track-marker on ${label}: heading=(${hCx},${hCy}) marker=(${aCx},${aCy})`
  )
  assert.ok(
    Math.abs(sCx - aCx) <= 1.5 && Math.abs(sCy - aCy) <= 1.5,
    `.marker-symbol not centered on .track-marker on ${label}: symbol=(${sCx},${sCy}) marker=(${aCx},${aCy})`
  )
  assert.ok(
    Math.abs(lCx - aCx) <= 2 && labelBox.y >= symbolBox.y + symbolBox.height - 1,
    `.marker-label misaligned on moving .track-marker on ${label}: label=${JSON.stringify(labelBox)} symbol=${JSON.stringify(symbolBox)}`
  )

  // Verify .toc-anchor-svg and .toc-anchor-label stay centered on .toc-anchor-marker
  const tocSvgBox = await page.locator(".toc-anchor-marker .toc-anchor-svg").boundingBox()
  const tocLblBox = await page.locator(".toc-anchor-marker .toc-anchor-label").boundingBox()
  assert.ok(tocSvgBox !== null && tocLblBox !== null, JSON.stringify({ tocSvgBox, tocLblBox }))
  const tsCx = tocSvgBox.x + tocSvgBox.width / 2
  const tsCy = tocSvgBox.y + tocSvgBox.height / 2
  const tlCx = tocLblBox.x + tocLblBox.width / 2
  assert.ok(
    Math.abs(tsCx - anchorCx) <= 1.5 && Math.abs(tsCy - anchorCy) <= 1.5,
    `.toc-anchor-svg not centered on .toc-anchor-marker on ${label}`
  )
  assert.ok(
    Math.abs(tlCx - anchorCx) <= 2,
    `.toc-anchor-label not horizontally centered on .toc-anchor-marker on ${label}`
  )

  const dx = deltaCx - bravoCx
  assert.ok(dx > 10, `Expected DELTA-RECON east of BRAVO-STATIC on ${label}: dx=${dx.toFixed(2)}`)
  return dx
}

async function runWatchlistChecks(harness: MapHarness, channel?: string): Promise<void> {
  // 1. Verify /map/api/tracks exposes telemetry fields and enforces channel isolation
  const snapshot = await harness.getJson("toc-viewer", MAP_ROUTES.tracks, Snapshot)
  const byUid = Object.fromEntries(snapshot.tracks.map((t) => [t.uid, t]))
  assert.equal(byUid["wl-secret"], undefined)
  assert.equal(byUid["wl-alpha"]?.speedMps, 12.5)
  assert.equal(byUid["wl-alpha"]?.courseDeg, 90.0)
  assert.equal(byUid["wl-alpha"]?.batteryPct, 15)
  assert.equal(byUid["wl-bravo"]?.speedMps, 0.2)
  assert.equal(byUid["wl-bravo"]?.courseDeg, 180.0)
  assert.equal(byUid["wl-bravo"]?.batteryPct, 82)
  assert.equal(byUid["wl-charlie"]?.speedMps, undefined)
  assert.equal(byUid["wl-charlie"]?.courseDeg, undefined)
  assert.equal(byUid["wl-charlie"]?.batteryPct, undefined)
  assert.equal(byUid["wl-delta"]?.batteryPct, 20)
  assert.equal(byUid["wl-echo"]?.current, false)

  await using browser = await harness.browserSession(channel !== undefined ? { channel } : undefined)
  const page = await browser.openPage("toc-viewer")
  await expectCount(page.locator(".track-row"), 5, 6000)
  await expectCount(page.locator(".track-marker"), 5, 6000)
  await waitForMarkersSettled(page)
  await assertNoOverflow(page, "desktop initial")

  // 2. Verify heading indicators on moving markers and absence on stationary/plain markers
  const alphaMarker = page.locator('.track-marker[aria-label*="ALPHA-MOVING"]')
  const bravoMarker = page.locator('.track-marker[aria-label*="BRAVO-STATIC"]')
  const charlieMarker = page.locator('.track-marker[aria-label*="CHARLIE-PLAIN"]')
  const deltaMarker = page.locator('.track-marker[aria-label*="DELTA-RECON"]')

  await expectCount(alphaMarker.locator('svg.heading-indicator-svg[data-course-deg="90"]'), 1)
  await expectAttribute(alphaMarker.locator("svg.heading-indicator-svg g"), "transform", "rotate(90 22 22)")
  await expectCount(deltaMarker.locator('svg.heading-indicator-svg[data-course-deg="270"]'), 1)
  // Speed 0.2 <= 0.25 m/s must NOT show heading arrow
  await expectCount(bravoMarker.locator("svg.heading-indicator-svg"), 0)
  await expectCount(charlieMarker.locator("svg.heading-indicator-svg"), 0)

  // Dynamic heading lifecycle: stopping ALPHA-MOVING removes heading indicator cleanly
  await harness.publishTrack("ops-sender", {
    uid: "wl-alpha",
    callsign: "ALPHA-MOVING",
    cotType: "a-f-G-U-C-I",
    lat: 35.01,
    lon: -110.0,
    speed: "0.0",
    course: "90.0",
    battery: "15",
    staleSeconds: 300
  })
  await expectCount(alphaMarker.locator("svg.heading-indicator-svg"), 0, 3000)
  // Resuming movement restores heading indicator cleanly
  await harness.publishTrack("ops-sender", {
    uid: "wl-alpha",
    callsign: "ALPHA-MOVING",
    cotType: "a-f-G-U-C-I",
    lat: 35.01,
    lon: -110.0,
    speed: "12.5",
    course: "90.0",
    battery: "15",
    staleSeconds: 300
  })
  await expectCount(alphaMarker.locator('svg.heading-indicator-svg[data-course-deg="90"]'), 1, 3000)

  // 3. Track Inspector telemetry, low-battery warning badge, absent field omission & 44px actions
  await page.locator(".track-row", { hasText: "ALPHA-MOVING" }).click()
  const inspector = page.getByRole("region", { name: "Selected track" })
  await expectVisible(inspector)
  await expectContainsText(inspector.locator('[data-telemetry="speed"]'), "12.5 m/s · 45.0 km/h")
  await expectContainsText(inspector.locator('[data-telemetry="course"]'), "090° (1600 mils)")
  await expectContainsText(inspector.locator('[data-telemetry="battery"]'), "15%")
  const lowBadge = inspector.locator('[data-telemetry="battery"] .telemetry-badge.low-battery')
  await expectText(lowBadge, "LOW")
  await expectCss(lowBadge, "border-radius", "0px")

  const pinBtn = inspector.getByRole("button", { name: "Pin to Watchlist" })
  const anchorBtn = inspector.getByRole("button", { name: "Set as TOC Anchor" })
  await assertMinTargetHeight(pinBtn, "desktop inspector Pin to Watchlist")
  await assertMinTargetHeight(anchorBtn, "desktop inspector Set as TOC Anchor")
  await pinBtn.click()
  await expectVisible(inspector.getByRole("button", { name: "Unpin" }))

  // Track without telemetry omits Speed, Course, Battery rows cleanly
  await page.locator(".track-row", { hasText: "CHARLIE-PLAIN" }).click()
  await expectCount(inspector.locator('[data-telemetry="speed"]'), 0)
  await expectCount(inspector.locator('[data-telemetry="course"]'), 0)
  await expectCount(inspector.locator('[data-telemetry="battery"]'), 0)

  // Pin DELTA-RECON (low battery 20%, recon channel) and ECHO-STALE (overdue)
  await page.locator(".track-row", { hasText: "DELTA-RECON" }).click()
  await expectVisible(inspector.locator('[data-telemetry="battery"] .telemetry-badge.low-battery'))
  await inspector.getByRole("button", { name: "Pin to Watchlist" }).click()

  await page.locator(".track-row", { hasText: "ECHO-STALE" }).click()
  await inspector.getByRole("button", { name: "Pin to Watchlist" }).click()

  // Set TOC Anchor from BRAVO-STATIC (35.000, -110.000) via Inspector shortcut
  await page.locator(".track-row", { hasText: "BRAVO-STATIC" }).click()
  await expectContainsText(inspector.locator('[data-telemetry="battery"]'), "82%")
  await expectCount(inspector.locator('[data-telemetry="battery"] .telemetry-badge.low-battery'), 0)
  await inspector.getByRole("button", { name: "Set as TOC Anchor" }).click()
  await expectCount(page.locator('#map[data-toc-anchor="true"]'), 1)
  await expectCount(page.locator(".toc-anchor-marker"), 1)

  // Verify zero zoom drift across tracks & TOC anchor at initial, high, and low zoom
  await page.getByRole("button", { name: "Fit to map items" }).click()
  await waitForMarkersSettled(page)
  const dxInitial = await assertWatchlistMarkerGeometry(page, "desktop Watchlist initial zoom")
  const zoomIn = page.locator(".maplibregl-ctrl-zoom-in")
  const zoomOut = page.locator(".maplibregl-ctrl-zoom-out")
  await zoomIn.click()
  await waitForMarkersSettled(page)
  const dxHigh = await assertWatchlistMarkerGeometry(page, "desktop Watchlist zoomed in")
  assert.ok(
    dxHigh > dxInitial * 1.4,
    `Zoom-in did not scale horizontal track separation: initial=${dxInitial.toFixed(2)} high=${dxHigh.toFixed(2)}`
  )
  await zoomOut.click()
  await waitForMarkersSettled(page)
  await zoomOut.click()
  await waitForMarkersSettled(page)
  const dxLow = await assertWatchlistMarkerGeometry(page, "desktop Watchlist zoomed out")
  assert.ok(
    dxLow < dxInitial * 0.7,
    `Zoom-out did not shrink horizontal track separation: initial=${dxInitial.toFixed(2)} low=${dxLow.toFixed(2)}`
  )
  await zoomIn.click()
  await waitForMarkersSettled(page)

  // 4. Open Watchlist tab and verify range/bearing, low-battery, overdue cues, and square corners
  const watchlistTab = page.locator(".workspace-panels button", { hasText: PANEL_LABELS.watchlist })
  await assertMinTargetHeight(watchlistTab, "desktop Watchlist tab")
  await watchlistTab.click()
  const watchlistPanel = page.getByRole("region", { name: "TOC Watchlist" })
  await expectVisible(watchlistPanel)
  await expectText(watchlistTab.locator(".panel-count"), "3")

  const anchorCard = watchlistPanel.getByRole("region", { name: "TOC Anchor point" })
  await expectVisible(anchorCard)
  await expectContainsText(anchorCard, "BRAVO-STATIC")
  await expectCss(anchorCard, "border-radius", "0px")

  const alphaItem = watchlistPanel.locator('.watchlist-item[data-watchlist-uid="wl-alpha"]')
  await expectVisible(alphaItem)
  await expectCss(alphaItem, "border-radius", "0px")
  await expectCount(alphaItem.locator('svg.cot-symbol-svg[data-renderer="mil-std-icons"]'), 1)
  await expectContainsText(alphaItem, "ALPHA-MOVING")
  await expectContainsText(alphaItem, "ops")
  await expectContainsText(alphaItem.locator('[data-watchlist-metric="range-bearing"]'), "1.11 km")
  await expectContainsText(
    alphaItem.locator('[data-watchlist-metric="range-bearing"]'),
    "000° (0000 mils)"
  )
  await expectContainsText(
    alphaItem.locator('[data-watchlist-metric="movement"]'),
    "12.5 m/s · 45.0 km/h"
  )
  await expectContainsText(alphaItem.locator(".telemetry-badge.low-battery"), "LOW BAT 15%")
  await assertMinTargetHeight(alphaItem.locator(".watchlist-unpin-btn"), "desktop Watchlist Unpin")

  const deltaItem = watchlistPanel.locator('.watchlist-item[data-watchlist-uid="wl-delta"]')
  await expectVisible(deltaItem)
  await expectContainsText(deltaItem, "recon")
  await expectContainsText(
    deltaItem.locator('[data-watchlist-metric="range-bearing"]'),
    "090° (1600 mils)"
  )
  await expectContainsText(deltaItem.locator(".telemetry-badge.low-battery"), "LOW BAT 20%")

  const echoItem = watchlistPanel.locator('.watchlist-item[data-watchlist-uid="wl-echo"]')
  await expectVisible(echoItem)
  await expectAttribute(echoItem, "data-stale", "true")
  await expectContainsText(echoItem.locator(".telemetry-badge.overdue"), "OVERDUE")
  await assertNoOverflow(page, "desktop Watchlist")

  // 5. TOC Anchor controls: invalid validation, Lat/Lon input, Set on Map (mutually exclusive + Esc), Clear
  const coordInput = anchorCard.getByLabel("TOC Anchor coordinates")
  const setBtn = anchorCard.getByRole("button", { name: "Set", exact: true })
  await coordInput.fill("95.0, 200.0")
  await setBtn.click()
  await expectVisible(anchorCard.locator(".toc-anchor-error"))

  await coordInput.fill("35.005, -110.000")
  await setBtn.click()
  await expectCount(anchorCard.locator(".toc-anchor-error"), 0)
  await expectContainsText(alphaItem.locator('[data-watchlist-metric="range-bearing"]'), "556 m")

  // Set on Map click mode + mutual exclusivity with Ruler + Esc exit
  const setOnMapBtn = anchorCard.getByRole("button", { name: "Set on Map" })
  await assertMinTargetHeight(setOnMapBtn, "desktop Set on Map")
  await setOnMapBtn.click()
  await expectCount(page.locator(".map-tools.placing"), 1)
  await expectContainsText(page.locator(".map-instruction"), "place the TOC Anchor")

  // Activating Ruler exits TOC Anchor map placement mode
  await page.getByRole("button", { name: "Ruler", exact: true }).click()
  await expectVisible(page.getByRole("region", { name: "Distance and bearing ruler" }))
  await expectAttribute(anchorCard.getByRole("button", { name: "Set on Map" }), "aria-pressed", "false")
  await page.keyboard.press("Escape")
  await expectCount(page.getByRole("region", { name: "Distance and bearing ruler" }), 0)

  // Set on Map again -> Esc exits cleanly
  await setOnMapBtn.click()
  await expectCount(page.locator(".map-tools.placing"), 1)
  await page.keyboard.press("Escape")
  await expectCount(page.locator(".map-tools.placing"), 0)

  // Set on Map -> click map canvas places TOC Anchor
  await setOnMapBtn.click()
  const mapBox = await page.locator("#map").boundingBox()
  assert.ok(mapBox !== null)
  await page.mouse.click(mapBox.x + mapBox.width * 0.52, mapBox.y + mapBox.height * 0.48)
  await expectCount(page.locator(".map-tools.placing"), 0)
  await expectCount(page.locator(".toc-anchor-marker"), 1)

  // Clear Anchor removes marker and range/bearing readouts
  await anchorCard.getByRole("button", { name: "Clear Anchor" }).click()
  await expectCount(page.locator(".toc-anchor-marker"), 0)
  await expectCount(page.locator('#map[data-toc-anchor="true"]'), 0)
  await expectContainsText(alphaItem, "Set TOC Anchor for range & bearing")

  // Re-apply known anchor for handheld check
  await coordInput.fill("35.000, -110.000")
  await setBtn.click()
  await expectContainsText(alphaItem.locator('[data-watchlist-metric="range-bearing"]'), "1.11 km")

  // 6. Click-to-select/pan from Watchlist opens Track Inspector
  await alphaItem.locator(".watchlist-select-btn").click()
  await expectContainsText(page.getByRole("region", { name: "Selected track" }), "ALPHA-MOVING")
  await watchlistTab.click()

  // 7. Unpin button removes ECHO-STALE cleanly
  await echoItem.locator(".watchlist-unpin-btn").click()
  await expectCount(watchlistPanel.locator('.watchlist-item[data-watchlist-uid="wl-echo"]'), 0)
  await expectText(watchlistTab.locator(".panel-count"), "2")

  // 8. Handheld viewport (390x844): targets >= 44px, 0 horizontal overflow
  await page.setViewportSize(HANDHELD_VIEWPORT)
  await expectVisible(watchlistPanel)
  await assertNoOverflow(page, "handheld Watchlist")
  await assertMinTargetHeight(watchlistTab, "handheld Watchlist tab")
  await assertMinTargetHeight(anchorCard.getByRole("button", { name: "Set on Map" }), "handheld Set on Map")
  await assertMinTargetHeight(alphaItem.locator(".watchlist-unpin-btn"), "handheld Watchlist Unpin")

  // Check handheld Track Inspector telemetry with 0 overflow
  await alphaItem.locator(".watchlist-select-btn").click()
  await expectVisible(page.getByRole("region", { name: "Selected track" }))
  await assertNoOverflow(page, "handheld Track Inspector")
  await watchlistTab.click()

  // 9. Channel revocation immediately drops pinned DELTA-RECON from Watchlist & map
  harness.grant("toc-viewer", "recon", "none")
  await expectCount(watchlistPanel.locator('.watchlist-item[data-watchlist-uid="wl-delta"]'), 0, 4000)
  await expectText(watchlistTab.locator(".panel-count"), "1", 4000)
  await expectCount(page.locator('.track-marker[aria-label*="DELTA-RECON"]'), 0, 4000)
  await expectCount(watchlistPanel.locator('.watchlist-item[data-watchlist-uid="wl-alpha"]'), 1)
}

async function main(): Promise<void> {
  const args = parseScenarioArgs()
  await using harness = await MapHarness.workspace(args.binary, {
    openssl: args.openssl,
    assets: args.assets,
    prefix: "rusty-tak-watchlist-e2e-"
  })
  harness.setup()
  harness.createChannels("ops", "recon", "secret")
  for (const alias of ["toc-viewer", "ops-sender", "recon-sender", "secret-sender"]) {
    harness.device(alias)
  }
  harness.grant("toc-viewer", "ops", "both")
  harness.grant("toc-viewer", "recon", "receive")
  harness.grant("ops-sender", "ops", "send")
  harness.grant("recon-sender", "recon", "send")
  harness.grant("secret-sender", "secret", "send")

  await using _running = await harness.running()
  await harness.publishTrack("ops-sender", {
    uid: "wl-alpha",
    callsign: "ALPHA-MOVING",
    cotType: "a-f-G-U-C-I",
    lat: 35.01,
    lon: -110.0,
    speed: "12.5",
    course: "90.0",
    battery: "15",
    staleSeconds: 300
  })
  await harness.publishTrack("ops-sender", {
    uid: "wl-bravo",
    callsign: "BRAVO-STATIC",
    cotType: "a-f-G-U-C",
    lat: 35.0,
    lon: -110.0,
    speed: "0.2",
    course: "180.0",
    battery: "82",
    staleSeconds: 300
  })
  await harness.publishTrack("ops-sender", {
    uid: "wl-charlie",
    callsign: "CHARLIE-PLAIN",
    cotType: "a-h-A-M-F-Q",
    lat: 35.02,
    lon: -109.985,
    staleSeconds: 300
  })
  await harness.publishTrack("recon-sender", {
    uid: "wl-delta",
    callsign: "DELTA-RECON",
    cotType: "a-n-S",
    lat: 35.0,
    lon: -109.98,
    speed: "6.0",
    course: "270.0",
    battery: "20",
    staleSeconds: 300
  })
  await harness.publishTrack("ops-sender", {
    uid: "wl-echo",
    callsign: "ECHO-STALE",
    cotType: "a-u-G",
    lat: 35.005,
    lon: -110.01,
    speed: "3.0",
    course: "45.0",
    battery: "65",
    staleSeconds: 2
  })
  await harness.publishTrack("secret-sender", {
    uid: "wl-secret",
    callsign: "SECRET-GHOST",
    cotType: "a-h-G",
    lat: 35.015,
    lon: -109.97,
    speed: "15.0",
    course: "180.0",
    battery: "5",
    staleSeconds: 300
  })

  // Wait for ECHO-STALE to lapse past its 2-second CoT stale window
  await sleep(2600)
  await runWatchlistChecks(harness, args.browserChannel)
  console.log(
    "RT-42 Watchlist & Telemetry E2E: heading indicators, Inspector telemetry & low-battery badge, TOC anchor controls, Watchlist range/bearing & overdue cues, channel revocation removal, and desktop+handheld responsive checks passed (0 console errors)."
  )
}

main().catch((err: unknown) => {
  process.stderr.write(`${err instanceof Error ? err.stack ?? err.message : String(err)}\n`)
  process.exitCode = 1
})
