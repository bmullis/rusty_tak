#!/usr/bin/env node
/**
 * End-to-end Playwright verification for RT-38 Wave 3 (Trails, AAR Playback, Range Rings & Channel GeoChat).
 */
import assert from "node:assert/strict"
import {
  HANDHELD_VIEWPORT,
  MapHarness,
  assertMarkersPositionedAbsolutely,
  assertMinTargetHeight,
  assertNoOverflow,
  cotTimestamp,
  expectContainsText,
  expectCount,
  expectDisabled,
  expectEnabled,
  expectLiveStatus,
  expectText,
  expectVisible,
  parseScenarioArgs,
  sleep,
  xmlEscape
} from "../lib/map_harness.ts"

async function publishInboundChat(
  harness: MapHarness,
  alias: string,
  callsign: string,
  message: string,
  msgId: string
): Promise<void> {
  const now = new Date()
  const stale = new Date(now.getTime() + 300_000)
  const nowZ = cotTimestamp(now)
  const staleZ = cotTimestamp(stale)
  const xml =
    `<event version="2.0" uid="GeoChat.ATAK.${xmlEscape(msgId)}" type="b-t-f" time="${nowZ}" ` +
    `start="${nowZ}" stale="${staleZ}" how="h-g-i-g-o">` +
    `<point lat="0" lon="0" hae="9999999" ce="9999999" le="9999999"/>` +
    `<detail><__chat chatroom="All Chat Rooms" id="All Chat Rooms" messageId="${xmlEscape(msgId)}" ` +
    `senderCallsign="${xmlEscape(callsign)}"/>` +
    `<remarks to="All Chat Rooms" time="${nowZ}">${xmlEscape(message)}</remarks></detail></event>`
  await harness.publishCot(alias, xml, { pingUid: `chat-ping-${msgId}` })
}

async function runUnconfiguredCheck(harness: MapHarness, channel?: string): Promise<void> {
  await using browser = await harness.browserSession(channel !== undefined ? { channel } : undefined)
  const page = await browser.openPage("toc-operator")
  await expectLiveStatus(page, { timeoutMs: 6000 })

  // Playback button must be cleanly disabled without --history-store
  await expectDisabled(page.getByRole("button", { name: "Playback", exact: true }))

  // Layers popover must show disabled Trails buttons and unconfigured note
  await page.getByRole("button", { name: "Layers", exact: true }).click()
  const layers = page.getByRole("region", { name: "Map layers" })
  await expectVisible(layers)
  await expectContainsText(layers, "Track history not configured")
  await expectDisabled(layers.getByRole("button", { name: "1h", exact: true }))
}

async function runWave3Checks(harness: MapHarness, channel?: string): Promise<void> {
  await using opsCot = await harness.connectCot("ops-receiver", 4000)
  await using reconCot = await harness.connectCot("recon-readonly", 4000)
  await opsCot.heartbeatDrain("hb-ops-ready")
  await reconCot.heartbeatDrain("hb-recon-ready")

  await using browser = await harness.browserSession(channel !== undefined ? { channel } : undefined)
  // Primary TOC operator context (ops: both, recon: receive)
  const page = await browser.openPage("toc-operator")
  await expectCount(page.locator(".track-row"), 2, 6000)
  await assertNoOverflow(page, "desktop Wave 3 initial")

  // 1. Live Breadcrumb Trails (Off | 15m | 1h | 4h) + COP filter sync
  await page.getByRole("button", { name: "Layers", exact: true }).click()
  const layers = page.getByRole("region", { name: "Map layers" })
  await expectVisible(layers)
  await layers.getByRole("button", { name: "1h", exact: true }).click()
  await expectCount(page.locator('#map[data-trails-count="2"]'), 1, 5000)
  await expectContainsText(layers, "2 active trails")
  await page.keyboard.press("Escape")

  // Filtering by channel recon must reduce trails to 1
  await page.getByLabel("Filter by channel").selectOption("recon")
  await expectCount(page.locator('#map[data-trails-count="1"]'), 1, 3000)
  await page.getByRole("button", { name: "Reset filters" }).click()
  await expectCount(page.locator('#map[data-trails-count="2"]'), 1, 3000)

  // Turn trails back Off
  await page.getByRole("button", { name: "Layers", exact: true }).click()
  await page
    .getByRole("region", { name: "Map layers" })
    .getByRole("button", { name: "Off", exact: true })
    .click()
  await expectCount(page.locator('#map[data-trails-count="0"]'), 1, 3000)
  await page.keyboard.press("Escape")

  // 2. Exercise / AAR Timeline Playback Mode + uninterrupted live ingestion + Return to Live
  const playbackBtn = page.getByRole("button", { name: "Playback", exact: true })
  await expectEnabled(playbackBtn)
  await playbackBtn.click()

  const pbBar = page.getByRole("region", { name: "AAR timeline playback" })
  await expectVisible(pbBar, 5000)
  await expectContainsText(pbBar, "AAR PLAYBACK")
  await expectCount(page.locator('#map[data-trails-count="2"]'), 1, 5000)
  const tsText = (await pbBar.locator(".playback-timestamp").innerText()).trim()
  assert.match(tsText, /^\d{6}Z [A-Z]{3} \d{2} · \d{2}:\d{2}:\d{2}Z$/, `Bad playback ts: ${tsText}`)
  await assertNoOverflow(page, "desktop AAR playback")

  // Scrub to start of timeline (value=0): trails drop to 0
  const scrubber = pbBar.getByLabel("Playback timeline scrubber")
  await scrubber.fill("0")
  await scrubber.dispatchEvent("input")
  await expectCount(page.locator('#map[data-trails-count="0"]'), 1, 3000)

  // Switch speed to 10x and Play
  await pbBar.getByRole("button", { name: "10x", exact: true }).click()
  await pbBar.getByRole("button", { name: "Play", exact: true }).click()
  await page.waitForTimeout(400)

  // Publish a new live track while still in Playback mode to confirm live ingestion continues
  await harness.publishTrack("ops-sender", {
    uid: "w3-live-new",
    callsign: "LIVE-INGEST",
    cotType: "a-f-G-U-C",
    lat: 35.018,
    lon: -109.982,
    hae: 120,
    staleSeconds: 300
  })

  // Return to Live immediately restores live tracks including LIVE-INGEST
  await pbBar.getByRole("button", { name: "Return to Live", exact: true }).click()
  await expectCount(pbBar, 0)
  await expectVisible(page.locator(".track-row", { hasText: "LIVE-INGEST" }), 5000)

  // 3. Range Rings (Inspector shortcut, presets, custom radii, Clear Rings, map click + Esc, mutual exclusivity)
  await page.locator(".track-row", { hasText: "ALPHA-1" }).click()
  const trackInspector = page.getByRole("region", { name: "Selected track" })
  await expectVisible(trackInspector)
  await trackInspector.getByRole("button", { name: "Range Rings", exact: true }).click()

  const ringsPanel = page.getByRole("region", { name: "Range rings" })
  await expectVisible(ringsPanel)
  await expectContainsText(ringsPanel, "ALPHA-1")
  await expectCount(page.locator('#map[data-rings-count="3"]'), 1)
  await expectCount(page.locator(".range-ring-label"), 3)
  assert.deepEqual(await page.locator(".range-ring-label").allInnerTexts(), ["500 m", "1 km", "5 km"])
  await assertMarkersPositionedAbsolutely(page, "desktop Wave 3 with range ring labels", 6)

  // Preset update
  await ringsPanel.getByRole("button", { name: "1km / 2km / 5km", exact: true }).click()
  await expectText(page.locator(".range-ring-label").first(), "1 km")

  // Custom radii
  await ringsPanel.getByLabel("Range ring radii").fill("250m, 750m")
  await ringsPanel.getByRole("button", { name: "Apply", exact: true }).click()
  await expectCount(page.locator('#map[data-rings-count="2"]'), 1)
  assert.deepEqual(await page.locator(".range-ring-label").allInnerTexts(), ["250 m", "750 m"])

  // Clear Rings
  await ringsPanel.getByRole("button", { name: "Clear Rings", exact: true }).click()
  await expectCount(ringsPanel, 0)
  await expectCount(page.locator('#map[data-rings-count="0"]'), 1)

  // Toolbar Rings click + map click placement + Esc exit
  await page.getByRole("button", { name: "Rings", exact: true }).click()
  await expectVisible(ringsPanel)
  const mapBox = await page.locator("#map").boundingBox()
  assert.ok(mapBox !== null)
  await page.mouse.click(mapBox.x + mapBox.width * 0.58, mapBox.y + mapBox.height * 0.55)
  await expectCount(page.locator('#map[data-rings-count="2"]'), 1)
  await page.keyboard.press("Escape")
  await expectCount(ringsPanel, 0)
  await expectCount(page.locator('#map[data-rings-count="0"]'), 1)

  // Mutual exclusivity with Ruler
  await page.getByRole("button", { name: "Rings", exact: true }).click()
  await expectVisible(ringsPanel)
  await page.getByRole("button", { name: "Ruler", exact: true }).click()
  await expectCount(ringsPanel, 0)
  await expectVisible(page.getByRole("region", { name: "Distance and bearing ruler" }))
  await page.keyboard.press("Escape")
  await expectCount(page.getByRole("region", { name: "Distance and bearing ruler" }), 0)

  // 4. Channel GeoChat UI (inbound ATAK message, channel isolation, XSS-safe send, CoT b-t-f delivery)
  await page.getByRole("button", { name: /^Chat/ }).click()
  const chatPanel = page.getByRole("region", { name: "Channel GeoChat" })
  await expectVisible(chatPanel)
  await expectContainsText(chatPanel, "Inbound ATAK check-in")
  assert.equal((await chatPanel.innerText()).includes("SECRET_CHAT_DO_NOT_LEAK"), false)

  const chOptions = await chatPanel.getByLabel("Chat channel").locator("option").allInnerTexts()
  assert.deepEqual(chOptions, ["ops"])

  const xssMsg = '<img src=x onerror="window.__xss=1"> Hold at CP Alpha'
  await chatPanel.getByLabel("Chat callsign").fill("TOC-ACTUAL")
  await chatPanel.getByLabel("Chat message").fill(xssMsg)
  await expectContainsText(chatPanel.locator(".chat-counter"), `${xssMsg.length} / 500`)
  await chatPanel.getByRole("button", { name: "Send", exact: true }).click()
  await expectContainsText(page.locator(".toast"), "Sent GeoChat to ops.", 5000)
  await expectText(chatPanel.locator(".chat-message-body").last(), xssMsg)
  const xssRan = await page.evaluate(() => Boolean((window as unknown as { __xss?: unknown }).__xss))
  assert.equal(xssRan, false, "XSS executed!")

  // Verify live mTLS CoT fan-out: opsCot receives b-t-f, reconCot receives nothing
  const opsFrames = await opsCot.heartbeatDrain("hb-ops-after-ui-chat")
  assert.ok(
    opsFrames.includes('type="b-t-f"') && opsFrames.includes('senderCallsign="TOC-ACTUAL"'),
    opsFrames
  )
  assert.ok(opsFrames.includes("Hold at CP Alpha"), opsFrames)
  const reconFrames = await reconCot.heartbeatDrain("hb-recon-after-ui-chat")
  assert.ok(!reconFrames.includes("b-t-f") && !reconFrames.includes("Hold at CP Alpha"), reconFrames)

  // 5. Read-only viewer context (recon: receive only) sees read-only notice & zero ops messages
  const roPage = await browser.openPage("recon-readonly")
  await expectLiveStatus(roPage, { timeoutMs: 6000 })
  await roPage.getByRole("button", { name: /^Chat/ }).click()
  const roChat = roPage.getByRole("region", { name: "Channel GeoChat" })
  await expectContainsText(roChat, "Read-only access")
  const roText = await roChat.innerText()
  assert.equal(roText.includes("Hold at CP Alpha"), false)
  assert.equal(roText.includes("Inbound ATAK check-in"), false)
  await browser.closePage(roPage)

  // 6. Handheld (390x844) responsive checks across Chat, Range Rings, and AAR Playback
  await page.setViewportSize(HANDHELD_VIEWPORT)
  await assertNoOverflow(page, "handheld Chat")
  await assertMinTargetHeight(chatPanel.getByRole("button", { name: "Send", exact: true }), "handheld Chat Send")
  await assertMinTargetHeight(page.getByRole("button", { name: "Rings", exact: true }), "handheld Rings")
  await assertMinTargetHeight(page.getByRole("button", { name: "Playback", exact: true }), "handheld Playback")

  // Handheld Range Rings
  await page.getByRole("button", { name: "Rings", exact: true }).click()
  await expectVisible(ringsPanel)
  await assertNoOverflow(page, "handheld Range Rings")
  await page.keyboard.press("Escape")

  // Handheld AAR Playback
  await page.getByRole("button", { name: "Playback", exact: true }).click()
  await expectVisible(pbBar, 5000)
  await assertMinTargetHeight(pbBar.getByRole("button", { name: "Play", exact: true }), "handheld Playback Play")
  await assertMinTargetHeight(
    pbBar.getByRole("button", { name: "Return to Live", exact: true }),
    "handheld Return to Live"
  )
  await assertNoOverflow(page, "handheld AAR Playback")
  await pbBar.getByRole("button", { name: "Return to Live", exact: true }).click()
  await expectCount(pbBar, 0)
}

async function main(): Promise<void> {
  const args = parseScenarioArgs()

  // Pass 1: Unconfigured history store
  {
    await using harness = await MapHarness.workspace(args.binary, {
      openssl: args.openssl,
      assets: args.assets,
      prefix: "rusty-tak-wave3-unconf-"
    })
    harness.setup()
    harness.createChannels("ops")
    harness.device("toc-operator")
    harness.grant("toc-operator", "ops", "both")
    await using _running = await harness.running()
    await runUnconfiguredCheck(harness, args.browserChannel)
  }

  // Pass 2: Full Wave 3 configured pass
  {
    await using harness = await MapHarness.workspace(args.binary, {
      openssl: args.openssl,
      assets: args.assets,
      prefix: "rusty-tak-wave3-e2e-"
    })
    harness.setup()
    harness.createChannels("ops", "recon", "secret")
    for (const alias of [
      "toc-operator",
      "recon-readonly",
      "ops-receiver",
      "ops-sender",
      "recon-sender",
      "secret-sender"
    ]) {
      harness.device(alias)
    }
    harness.grant("toc-operator", "ops", "both")
    harness.grant("toc-operator", "recon", "receive")
    harness.grant("recon-readonly", "recon", "receive")
    harness.grant("ops-receiver", "ops", "receive")
    harness.grant("ops-sender", "ops", "send")
    harness.grant("recon-sender", "recon", "send")
    harness.grant("secret-sender", "secret", "send")

    await using _running = await harness.running({
      points: "points.sqlite",
      history: "history.sqlite",
      emergencies: "emergencies.sqlite",
      emergencyMaxAgeSecs: 3600
    })

    // Publish chronological trail points separated by ~0.6s for clear playback timeline span
    await harness.publishTrack("ops-sender", {
      uid: "w3-alpha",
      callsign: "ALPHA-1",
      cotType: "a-f-G-U-C",
      lat: 35.001,
      lon: -109.995,
      hae: 120,
      staleSeconds: 300
    })
    await harness.publishTrack("recon-sender", {
      uid: "w3-recon",
      callsign: "RECON-1",
      cotType: "a-n-S-X",
      lat: 34.992,
      lon: -110.008,
      hae: 120,
      staleSeconds: 300
    })
    await harness.publishTrack("secret-sender", {
      uid: "w3-secret",
      callsign: "SECRET-1",
      cotType: "a-h-A-M-F",
      lat: 35.03,
      lon: -109.96,
      hae: 120,
      staleSeconds: 300
    })
    await sleep(600)
    await harness.publishTrack("ops-sender", {
      uid: "w3-alpha",
      callsign: "ALPHA-1",
      cotType: "a-f-G-U-C",
      lat: 35.005,
      lon: -109.991,
      hae: 120,
      staleSeconds: 300
    })
    await harness.publishTrack("recon-sender", {
      uid: "w3-recon",
      callsign: "RECON-1",
      cotType: "a-n-S-X",
      lat: 34.996,
      lon: -110.004,
      hae: 120,
      staleSeconds: 300
    })
    await harness.publishTrack("secret-sender", {
      uid: "w3-secret",
      callsign: "SECRET-1",
      cotType: "a-h-A-M-F",
      lat: 35.035,
      lon: -109.955,
      hae: 120,
      staleSeconds: 300
    })
    await sleep(600)
    await harness.publishTrack("ops-sender", {
      uid: "w3-alpha",
      callsign: "ALPHA-1",
      cotType: "a-f-G-U-C",
      lat: 35.009,
      lon: -109.987,
      hae: 120,
      staleSeconds: 300
    })

    // Publish inbound ATAK GeoChat on ops and on secret (secret must stay isolated)
    await publishInboundChat(harness, "ops-sender", "BRAVO-2", "Inbound ATAK check-in", "in-ops-1")
    await publishInboundChat(
      harness,
      "secret-sender",
      "GHOST-9",
      "SECRET_CHAT_DO_NOT_LEAK",
      "in-sec-1"
    )

    await runWave3Checks(harness, args.browserChannel)
    console.log(
      "Wave 3 E2E (RT-38): unconfigured fallback, live breadcrumb trails + COP filter sync, AAR timeline playback + scrubber + Return to Live, geodesic range rings, channel GeoChat (XSS-safe + CoT b-t-f fan-out + read-only), and desktop+handheld responsive checks passed (0 console errors)."
    )
  }
}

main().catch((err: unknown) => {
  process.stderr.write(`${err instanceof Error ? err.stack ?? err.message : String(err)}\n`)
  process.exitCode = 1
})
