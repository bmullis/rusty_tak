#!/usr/bin/env node
/**
 * End-to-end Playwright verification for RT-36 TOC Tactical COP essentials.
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
  expectContainsText,
  expectCount,
  expectVisible,
  parseScenarioArgs,
  sleep,
  waitForMarkersSettled
} from "../lib/map_harness.ts"

function mercatorY(latDeg: number): number {
  return Math.log(Math.tan(Math.PI / 4 + ((latDeg * Math.PI) / 180) / 2))
}

async function assertCopMarkerGeometry(page: Page, label: string): Promise<number> {
  await assertMarkersPositionedAbsolutely(page, label, 7)

  const trackLats: readonly (readonly [string, number])[] = [
    ["BOGEY-1", 35.02],
    ["BANDIT-UAV", 35.015],
    ["STALE-UNIT", 35.008],
    ["ALPHA-INF", 35.003],
    ["CIV-SHIP", 34.99]
  ]
  const trackNames = trackLats.map(([name]) => name)

  // Sample ALPHA-INF, RALLY-NORTH, and all 5 track bounding rects atomically in one
  // animation frame so a MapLibre fitBounds/zoom tick cannot shift coordinates between IPCs.
  const sampled = await page.evaluate((names: readonly string[]) => {
    const rectOf = (selector: string) => {
      const el = document.querySelector<HTMLElement>(selector)
      if (!el) return null
      const r = el.getBoundingClientRect()
      return { x: r.x, y: r.y, width: r.width, height: r.height }
    }
    const tracks: Record<string, { x: number; y: number; width: number; height: number } | null> = {}
    for (const name of names) {
      tracks[name] = rectOf(`.track-marker[aria-label*="${name}"]`)
    }
    return {
      alphaBox: tracks["ALPHA-INF"] ?? null,
      rallyBox: rectOf('.point-marker[aria-label*="RALLY-NORTH"]'),
      tracks
    }
  }, trackNames)

  // Co-located track ALPHA-INF (center anchor) and shared point RALLY-NORTH (bottom anchor) at (35.003, -109.992)
  const { alphaBox, rallyBox, tracks } = sampled
  assert.ok(alphaBox !== null && rallyBox !== null, JSON.stringify({ alphaBox, rallyBox }))
  const alphaCx = alphaBox.x + alphaBox.width / 2
  const alphaCy = alphaBox.y + alphaBox.height / 2
  const rallyCx = rallyBox.x + rallyBox.width / 2
  const rallyBottom = rallyBox.y + rallyBox.height
  assert.ok(
    Math.abs(alphaCx - rallyCx) <= 2 && Math.abs(alphaCy - rallyBottom) <= 2,
    `Co-located track ALPHA-INF (${alphaCx.toFixed(2)}, ${alphaCy.toFixed(2)}) drifted from ` +
      `RALLY-NORTH (${rallyCx.toFixed(2)}, ${rallyBottom.toFixed(2)}) on ${label}`
  )

  // All 5 tracks must lie on exact Mercator latitude proportions (catches any N*44px stacking drift)
  const centersY: Record<string, number> = {}
  for (const [name] of trackLats) {
    const box = tracks[name] ?? null
    assert.ok(box !== null, `Missing bounding box for ${name} on ${label}`)
    centersY[name] = box.y + box.height / 2
  }

  const yNorth = centersY["BOGEY-1"]
  const ySouth = centersY["CIV-SHIP"]
  assert.ok(yNorth !== undefined && ySouth !== undefined)
  const span = ySouth - yNorth
  assert.ok(span > 20, `Unexpectedly small north-south pixel span on ${label}: ${span.toFixed(2)}px`)

  const mNorth = mercatorY(35.02)
  const mSouth = mercatorY(34.99)
  for (const [name, lat] of trackLats) {
    const frac = (mNorth - mercatorY(lat)) / (mNorth - mSouth)
    const expectedY = yNorth + span * frac
    const actualY = centersY[name]
    assert.ok(
      actualY !== undefined && Math.abs(actualY - expectedY) <= 2,
      `Track ${name} screen Y drifted on ${label}: actual=${String(actualY)} expected=${expectedY.toFixed(2)} allY=${JSON.stringify(centersY)}`
    )
  }
  return span
}

async function assertIconRailLayout(page: Page, label: string): Promise<void> {
  const nav = page.locator("nav.workspace-panels")
  const navMetrics = await nav.evaluate((el) => ({
    scrollWidth: el.scrollWidth,
    clientWidth: el.clientWidth
  }))
  assert.ok(
    navMetrics.scrollWidth <= navMetrics.clientWidth,
    `Horizontal overflow in nav.workspace-panels on ${label}: ${JSON.stringify(navMetrics)}`
  )
  const viewport = page.viewportSize()
  if (viewport !== null && viewport.width > 760) {
    const navBox = await nav.boundingBox()
    assert.ok(
      navBox !== null && Math.abs(navBox.width - 48) <= 1,
      `Expected 48px desktop icon rail on ${label}, got ${JSON.stringify(navBox)}`
    )
  }
  const buttons = nav.locator("button")
  const count = await buttons.count()
  assert.ok(count >= 5, `Expected icon-rail buttons on ${label}, found ${count}`)
  let visibleCount = 0
  let nonzeroPills = 0
  let zeroOmitted = 0
  for (let idx = 0; idx < count; idx += 1) {
    const btn = buttons.nth(idx)
    if (!(await btn.isVisible())) continue
    visibleCount += 1
    const box = await btn.boundingBox()
    const btnName = (await btn.getAttribute("aria-label")) || (await btn.innerText()).trim()
    assert.ok(
      box !== null && box.width >= 44 && box.height >= 44,
      `${label} icon-rail button ${btnName} below 44x44px: ${JSON.stringify(box)}`
    )
    const title = (await btn.getAttribute("title")) || ""
    const match = title.match(/\((\d+)\)$/)
    assert.ok(match !== null, `${label} icon-rail button ${btnName} missing count in title: ${title}`)
    const itemCount = Number.parseInt(match[1] ?? "0", 10)
    const pill = btn.locator(".panel-count")
    if (itemCount > 0) {
      nonzeroPills += 1
      assert.ok(
        (await pill.count()) === 1 && (await pill.isVisible()),
        `${label} icon-rail button ${btnName} expected visible .panel-count for count=${itemCount}`
      )
      assert.equal(
        (await pill.innerText()).trim(),
        String(itemCount),
        `${label} icon-rail button ${btnName} pill text mismatch`
      )
      const pillStyle = await pill.evaluate((el) => {
        const s = getComputedStyle(el)
        return { position: s.position, borderRadius: s.borderRadius }
      })
      assert.ok(
        pillStyle.position === "absolute" && pillStyle.borderRadius === "999px",
        `${label} icon-rail button ${btnName} expected corner pill style, got ${JSON.stringify(pillStyle)}`
      )
    } else {
      zeroOmitted += 1
      assert.equal(
        await pill.count(),
        0,
        `${label} icon-rail button ${btnName} must omit .panel-count when count=0`
      )
    }
  }
  assert.ok(visibleCount >= 5, `Expected visible icon-rail buttons on ${label}, found ${visibleCount}`)
  assert.ok(
    nonzeroPills >= 1 && zeroOmitted >= 1,
    `Expected both >0 pills and omitted 0 badges on ${label}, got nonzero=${nonzeroPills} zero=${zeroOmitted}`
  )
}

async function runCopChecks(harness: MapHarness, channel?: string): Promise<void> {
  // Verify /map/api/tracks exposes cotType and authorized channels without leaking 'secret'
  const snapshot = await harness.getJson("toc-viewer", MAP_ROUTES.tracks, Snapshot)
  assert.deepEqual(snapshot.channels, ["ops", "recon"])
  const byLabel = Object.fromEntries(snapshot.tracks.map((t) => [t.label, t]))
  assert.equal(byLabel["ALPHA-INF"]?.cotType, "a-f-G-U-C-I")
  assert.deepEqual(byLabel["ALPHA-INF"]?.channels, ["ops"])
  assert.equal(byLabel["BANDIT-UAV"]?.cotType, "a-h-A-M-F-Q")
  assert.equal(byLabel["CIV-SHIP"]?.cotType, "a-n-S")
  assert.deepEqual(byLabel["CIV-SHIP"]?.channels, ["recon"])
  assert.equal(byLabel["BOGEY-1"]?.cotType, "a-u-G")
  assert.equal(byLabel["STALE-UNIT"]?.current, false)
  assert.ok(snapshot.tracks.every((t) => !(t.channels ?? []).includes("secret")))

  await using browser = await harness.browserSession(channel !== undefined ? { channel } : undefined)
  const page = await browser.openPage("toc-viewer", {
    permissions: ["clipboard-read", "clipboard-write"]
  })
  await expectCount(page.locator(".track-row"), 5, 6000)
  await expectCount(page.locator(".track-marker"), 5, 6000)
  await assertNoOverflow(page, "desktop initial COP")
  await assertIconRailLayout(page, "desktop COP")
  await expectContainsText(page.locator(".rail-panel-title"), PANEL_LABELS.tracks)
  await expectContainsText(page.locator(".rail-panel-title"), "5")

  // 0. Regression: MapLibre marker positioning & zoom invariance (zero N*44px flow drift)
  const spanInitial = await assertCopMarkerGeometry(page, "desktop COP initial zoom")
  const zoomIn = page.locator(".maplibregl-ctrl-zoom-in")
  const zoomOut = page.locator(".maplibregl-ctrl-zoom-out")
  await zoomIn.click()
  await waitForMarkersSettled(page)
  const spanHigh = await assertCopMarkerGeometry(page, "desktop COP zoomed in")
  assert.ok(
    spanHigh > spanInitial * 1.4,
    `Zoom-in did not increase marker span: initial=${spanInitial.toFixed(2)} high=${spanHigh.toFixed(2)}`
  )
  await zoomOut.click()
  await waitForMarkersSettled(page)
  await zoomOut.click()
  await waitForMarkersSettled(page)
  const spanLow = await assertCopMarkerGeometry(page, "desktop COP zoomed out")
  assert.ok(
    spanLow < spanInitial * 0.7,
    `Zoom-out did not decrease marker span: initial=${spanInitial.toFixed(2)} low=${spanLow.toFixed(2)}`
  )
  await zoomIn.click()
  await waitForMarkersSettled(page)

  // 1. Live Zulu DTG clock in header
  const zulu = page.locator(".zulu-clock")
  await expectVisible(zulu)
  const zuluText = (await zulu.innerText()).trim()
  assert.match(zuluText, /^\d{6}Z [A-Z]{3} \d{2}$/, `Unexpected Zulu DTG: ${zuluText}`)

  // 2. Pluggable @mil-std-icons/core MIL-STD-2525 SVG symbology across a-f-G-U-C-I, a-h-A-M-F-Q, a-n-S, a-u-G & stale
  const symbolExpectations: readonly (readonly [string, string, string, string])[] = [
    ["friendly", "unit", "10031000001211000000", "Friendly Infantry Unit"],
    ["hostile", "air", "10060100001103000000", "Hostile Unmanned Aircraft"],
    ["neutral", "sea", "10043000000000000000", "Neutral Sea Surface Track"],
    ["unknown", "ground", "10011000000000000000", "Unknown Land Unit"]
  ]
  for (const [aff, domain, sidc, labelFragment] of symbolExpectations) {
    const markerSvg = page.locator(
      `.track-marker svg.cot-symbol-svg[data-renderer="mil-std-icons"]` +
        `[data-theme="low-light"][data-sidc="${sidc}"]` +
        `[data-affiliation="${aff}"][data-domain="${domain}"]` +
        `[data-cot-affiliation="${aff}"][data-cot-domain="${domain}"]`
    )
    await expectCount(markerSvg, 1)
    const box = await markerSvg.boundingBox()
    assert.ok(
      box !== null && box.width > 0 && box.height > 0,
      `Empty SVG box for ${aff}/${domain}: ${JSON.stringify(box)}`
    )
    await expectCount(page.locator(`.track-marker[aria-label*="${labelFragment}"]`), 1)
  }
  await expectCount(
    page.locator('.track-marker svg.cot-symbol-svg.is-stale[data-stale="true"][data-renderer="mil-std-icons"]'),
    1
  )
  await expectCount(page.locator('.track-row svg.cot-symbol.cot-symbol-svg[data-renderer="mil-std-icons"]'), 5)

  // 3. COP Summary counts (F 2, H 1, N 1, U 1, Stale 1)
  await expectContainsText(page.locator('.workspace-rail [data-cop-count="friendly"]'), "F 2")
  await expectContainsText(page.locator('.workspace-rail [data-cop-count="hostile"]'), "H 1")
  await expectContainsText(page.locator('.workspace-rail [data-cop-count="neutral"]'), "N 1")
  await expectContainsText(page.locator('.workspace-rail [data-cop-count="unknown"]'), "U 1")
  await expectContainsText(page.locator('.workspace-rail [data-cop-count="stale"]'), "Stale 1")

  // 4. COP Filters update BOTH rail rows and map markers without mutating server data
  const channelSelect = page.getByLabel("Filter by channel")
  const affSelect = page.getByLabel("Filter by affiliation")
  const freshSelect = page.getByLabel("Filter by freshness")

  await channelSelect.selectOption("recon")
  await expectCount(page.locator(".track-row"), 2)
  await expectCount(page.locator(".track-marker"), 2)
  await expectContainsText(page.locator('.workspace-rail [data-cop-count="neutral"]'), "N 1")
  await expectContainsText(page.locator('.workspace-rail [data-cop-count="unknown"]'), "U 1")
  await expectContainsText(page.locator('.workspace-rail [data-cop-count="friendly"]'), "F 0")

  await channelSelect.selectOption("")
  await affSelect.selectOption("hostile")
  await expectCount(page.locator(".track-row"), 1)
  await expectCount(page.locator(".track-marker"), 1)
  await expectContainsText(page.locator(".track-row"), "BANDIT-UAV")

  await affSelect.selectOption("all")
  await freshSelect.selectOption("stale")
  await expectCount(page.locator(".track-row"), 1)
  await expectCount(page.locator(".track-marker"), 1)
  await expectContainsText(page.locator(".track-row"), "STALE-UNIT")

  await page.getByRole("button", { name: "Reset filters" }).click()
  await expectCount(page.locator(".track-row"), 5)
  await expectCount(page.locator(".track-marker"), 5)

  // 5. Live MGRS HUD + click-to-copy + Track / Shared Point / Emergency Inspector MGRS
  const hudBtn = page.locator(".mgrs-hud-button")
  await expectVisible(hudBtn)
  const mapBox = await page.locator("#map").boundingBox()
  assert.ok(mapBox !== null)
  await page.mouse.move(mapBox.x + mapBox.width * 0.55, mapBox.y + mapBox.height * 0.45)
  await page.waitForTimeout(120)
  const hudMgrs = (await hudBtn.locator(".mgrs-hud-value").innerText()).trim()
  assert.match(hudMgrs, /^\d{1,2}[C-HJ-NP-X] [A-HJ-NP-Z]{2} \d{5} \d{5}$/, `Invalid HUD MGRS: ${hudMgrs}`)
  await hudBtn.click()
  await expectContainsText(page.locator(".toast"), `Copied MGRS ${hudMgrs}.`)

  // Track inspector MGRS (ALPHA-INF at 35.003, -109.992 -> 12S WD 91979 73839)
  await page.locator(".track-row", { hasText: "ALPHA-INF" }).click()
  const trackInspector = page.getByRole("region", { name: "Selected track" })
  await expectVisible(trackInspector)
  await expectContainsText(trackInspector, "12S WD 91979 73839")
  await expectContainsText(trackInspector, "Friendly · Unit")
  await expectContainsText(trackInspector, "a-f-G-U-C-I")
  await assertMinTargetHeight(trackInspector.locator(".inspector-copy-btn"), "desktop inspector Copy MGRS button")
  await expectVisible(trackInspector.getByRole("button", { name: "Measure from here" }))

  // Shared point inspector MGRS
  await page.getByRole("button", { name: PANEL_LABELS.points }).click()
  await expectContainsText(page.locator(".rail-panel-title"), PANEL_LABELS.points)
  await expectContainsText(page.locator(".rail-panel-title"), "1")
  await page.locator(".point-row", { hasText: "RALLY-NORTH" }).click()
  const pointInspector = page.getByRole("region", { name: "Selected shared point" })
  await expectVisible(pointInspector)
  await expectContainsText(pointInspector, "12S WD 91979 73839")
  await expectVisible(pointInspector.getByRole("button", { name: "Measure from here" }))

  // Active emergency inspector MGRS
  const banner = page.locator(".emergency-banner")
  await expectVisible(banner)
  await banner.locator(".emergency-item").first().click()
  const emgInspector = page.getByRole("region", { name: "Selected emergency" })
  await expectVisible(emgInspector)
  await expectContainsText(emgInspector, "SOS-ALPHA")
  await expectContainsText(emgInspector, "12S WD")
  await expectVisible(emgInspector.getByRole("button", { name: "Measure from here" }))

  // 6. Distance & Bearing Ruler: Measure from Inspector + multi-point click + Clear + Esc exit
  await emgInspector.getByRole("button", { name: "Measure from here" }).click()
  const rulerPanel = page.getByRole("region", { name: "Distance and bearing ruler" })
  await expectVisible(rulerPanel)
  await expectContainsText(rulerPanel, "1 pt")
  await page.mouse.click(mapBox.x + mapBox.width * 0.62, mapBox.y + mapBox.height * 0.42)
  await expectContainsText(rulerPanel, "2 pts")
  await expectContainsText(rulerPanel, "km")
  await expectContainsText(rulerPanel, "nm")
  await expectContainsText(rulerPanel, "mils")
  await page.mouse.click(mapBox.x + mapBox.width * 0.7, mapBox.y + mapBox.height * 0.52)
  await expectContainsText(rulerPanel, "3 pts")
  await expectContainsText(rulerPanel, "Total distance")
  await expectContainsText(rulerPanel, "Last leg")
  await rulerPanel.getByRole("button", { name: "Clear" }).click()
  await expectContainsText(rulerPanel, "0 pts")
  await page.keyboard.press("Escape")
  await expectCount(rulerPanel, 0)

  // Ruler toolbar toggle + mutual exclusivity with Share a point
  await page.getByRole("button", { name: "Ruler", exact: true }).click()
  await expectVisible(rulerPanel)
  await page.getByRole("button", { name: "Share a point" }).click()
  await expectCount(rulerPanel, 0)
  await expectVisible(page.getByRole("region", { name: "Spot Map colors" }))
  await page.keyboard.press("Escape")
  await expectCount(page.getByRole("region", { name: "Spot Map colors" }), 0)

  // 7. TOC Big Board (Wall-Display) mode toggle + Esc exit
  await page.getByRole("button", { name: "Big Board", exact: true }).click()
  await expectCount(page.locator(".workspace.big-board"), 1)
  await expectCount(page.locator(".workspace-rail"), 0)
  await expectCount(page.getByRole("button", { name: "Share a point" }), 0)
  await expectVisible(page.locator(".zulu-clock"))
  await expectVisible(page.getByRole("region", { name: "Big Board COP summary" }))
  await expectVisible(page.locator(".mgrs-hud-button"))
  await expectVisible(page.locator(".emergency-banner"))
  await assertNoOverflow(page, "desktop Big Board")

  await page.keyboard.press("Escape")
  await expectCount(page.locator(".workspace.big-board"), 0)
  await expectVisible(page.locator(".workspace-rail"))
  await expectVisible(page.getByRole("button", { name: "Share a point" }))

  // 8. Handheld viewport (390x844): targets >= 44px, 0 horizontal overflow across COP, Ruler, Big Board
  await page.setViewportSize(HANDHELD_VIEWPORT)
  await expectVisible(page.locator(".zulu-clock"))
  await expectVisible(page.locator(".mgrs-hud-button"))
  await assertNoOverflow(page, "handheld COP")
  await assertIconRailLayout(page, "handheld COP")

  for (const btnName of ["Ruler", "Big Board", "Layers"]) {
    await assertMinTargetHeight(
      page.getByRole("button", { name: btnName, exact: true }),
      `handheld ${btnName}`
    )
  }
  await assertMinTargetHeight(page.locator(".mgrs-hud-button"), "handheld MGRS HUD")
  await assertMinTargetHeight(page.getByLabel("Filter by affiliation"), "handheld affiliation select")

  // Handheld Ruler check (click open map canvas below map-tools overlay)
  await page.getByRole("button", { name: "Ruler", exact: true }).click()
  await expectVisible(rulerPanel)
  const hhMap = await page.locator("#map").boundingBox()
  const rpBox = await rulerPanel.boundingBox()
  assert.ok(hhMap !== null && rpBox !== null)
  const openY = Math.max(rpBox.y + rpBox.height + 12, hhMap.y + hhMap.height * 0.72)
  assert.ok(openY < hhMap.y + hhMap.height - 10, JSON.stringify({ hhMap, rpBox }))
  await page.mouse.click(hhMap.x + hhMap.width * 0.65, openY)
  await page.mouse.click(hhMap.x + hhMap.width * 0.85, openY)
  await expectContainsText(rulerPanel, "mils")
  await assertNoOverflow(page, "handheld Ruler")
  await page.keyboard.press("Escape")
  await expectCount(rulerPanel, 0)

  // Handheld Big Board check
  await page.getByRole("button", { name: "Big Board", exact: true }).click()
  await expectCount(page.locator(".workspace-rail"), 0)
  await expectVisible(page.getByRole("region", { name: "Big Board COP summary" }))
  await expectVisible(page.locator(".zulu-clock"))
  await expectVisible(page.locator(".mgrs-hud-button"))
  await expectVisible(page.locator(".emergency-banner"))
  await assertNoOverflow(page, "handheld Big Board")
  await page.keyboard.press("Escape")
  await expectVisible(page.locator(".workspace-rail"))
}

async function main(): Promise<void> {
  const args = parseScenarioArgs()
  await using harness = await MapHarness.workspace(args.binary, {
    openssl: args.openssl,
    assets: args.assets,
    prefix: "rusty-tak-cop-e2e-"
  })
  harness.setup()
  harness.createChannels("ops", "recon", "secret")
  for (const alias of ["toc-viewer", "ops-sender", "recon-sender"]) {
    harness.device(alias)
  }
  harness.grant("toc-viewer", "ops", "both")
  harness.grant("toc-viewer", "recon", "receive")
  harness.grant("ops-sender", "ops", "send")
  harness.grant("ops-sender", "secret", "send")
  harness.grant("recon-sender", "recon", "send")

  await using _running = await harness.running({
    points: "points.sqlite",
    emergencies: "emergencies.sqlite",
    emergencyMaxAgeSecs: 3600
  })

  await harness.publishTrack("ops-sender", {
    uid: "cop-f-inf",
    callsign: "ALPHA-INF",
    cotType: "a-f-G-U-C-I",
    lat: 35.003,
    lon: -109.992
  })
  await harness.publishTrack("ops-sender", {
    uid: "cop-h-uav",
    callsign: "BANDIT-UAV",
    cotType: "a-h-A-M-F-Q",
    lat: 35.015,
    lon: -109.98
  })
  await harness.publishTrack("recon-sender", {
    uid: "cop-n-sea",
    callsign: "CIV-SHIP",
    cotType: "a-n-S",
    lat: 34.99,
    lon: -110.01
  })
  await harness.publishTrack("recon-sender", {
    uid: "cop-u-gnd",
    callsign: "BOGEY-1",
    cotType: "a-u-G",
    lat: 35.02,
    lon: -110.005
  })
  await harness.publishTrack("ops-sender", {
    uid: "cop-stale",
    callsign: "STALE-UNIT",
    cotType: "a-f-G",
    lat: 35.008,
    lon: -109.97,
    staleSeconds: 2
  })
  await harness.publishEmergency("ops-sender", {
    uid: "cop-sos-1",
    callsign: "SOS-ALPHA",
    emergencyType: "911 Alert",
    lat: 35.01,
    lon: -109.99
  })

  const created = await harness.post("toc-viewer", MAP_ROUTES.points, {
    name: "RALLY-NORTH",
    channel: "ops",
    color: -65536,
    latitude: 35.003,
    longitude: -109.992,
    expiresAt: Math.floor(Date.now() / 1000) + 3600
  })
  assert.equal(created.status, 201, `Create point failed: ${created.status} ${created.text()}`)

  // Wait for STALE-UNIT to lapse past its 2-second CoT stale time
  await sleep(2600)
  await runCopChecks(harness, args.browserChannel)
  console.log(
    "COP E2E (RT-36): affiliation symbology, channel/affiliation/freshness filters, Zulu DTG clock, MGRS HUD/copy/inspectors, distance & bearing ruler, Big Board mode, and desktop+handheld responsive checks passed (0 console errors)."
  )
}

main().catch((err: unknown) => {
  process.stderr.write(`${err instanceof Error ? err.stack ?? err.message : String(err)}\n`)
  process.exitCode = 1
})
