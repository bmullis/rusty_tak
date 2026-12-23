#!/usr/bin/env node
/**
 * End-to-end Playwright verification for RT-39 Wave 4 (Map Video Feeds Drawer & Admin Federation/Ingest Health).
 */
import assert from "node:assert/strict"
import dgram from "node:dgram"
import fs from "node:fs"
import path from "node:path"
import {
  HANDHELD_VIEWPORT,
  MapHarness,
  assertMinTargetHeight,
  assertNoOverflow,
  buildMarkerXml,
  expectContainsText,
  expectCount,
  expectCss,
  expectLiveStatus,
  expectText,
  expectVisible,
  parseScenarioArgs,
  sleep,
  type CotConnection
} from "../lib/map_harness.ts"

async function sendUdpCot(port: number, callsign: string): Promise<void> {
  const xml = Buffer.from(
    buildMarkerXml({
      uid: `udp-w4-${callsign}`,
      callsign,
      cotType: "a-f-G-U-C",
      lat: 35.012,
      lon: -109.988,
      hae: 100,
      staleSeconds: 300
    }),
    "utf8"
  )
  const malformed = Buffer.from("malformed-not-xml", "utf8")
  const sock = dgram.createSocket("udp4")
  try {
    await new Promise<void>((resolve, reject) => {
      sock.send(xml, port, "127.0.0.1", (err) => {
        if (err) reject(err)
        else resolve()
      })
    })
    await new Promise<void>((resolve, reject) => {
      sock.send(malformed, port, "127.0.0.1", (err) => {
        if (err) reject(err)
        else resolve()
      })
    })
  } finally {
    sock.close()
  }
}

async function openFederationPeer(harness: MapHarness, alias: string): Promise<CotConnection> {
  const conn = await harness.connectFederation(alias, 5000)
  const xml = buildMarkerXml({
    uid: "fed-w4-1",
    callsign: "FED-PEER",
    cotType: "a-f-G-U-C",
    lat: 35.015,
    lon: -109.985,
    hae: 100,
    staleSeconds: 300
  })
  await conn.write(xml)
  return conn
}

async function runUnconfiguredPass(harness: MapHarness, channel?: string): Promise<void> {
  await using browser = await harness.browserSession(channel !== undefined ? { channel } : undefined)

  // Non-admin viewer sees clean unconfigured Video drawer and gets 403 on /map/api/admin/health
  const viewer = await browser.openPage("viewer", { tag: "unconf-viewer" })
  await expectLiveStatus(viewer, { timeoutMs: 6000 })

  const resp = await viewer.context().request.get(`${browser.origin}/map/api/admin/health`, {
    headers: { Connection: "close" }
  })
  assert.equal(
    resp.status(),
    403,
    `expected 403 on /map/api/admin/health for non-admin, got ${resp.status()}`
  )

  await viewer.getByRole("button", { name: /^Video/ }).click()
  const drawer = viewer.getByRole("region", { name: "Video feeds" })
  await expectVisible(drawer)
  await expectContainsText(drawer.locator(".video-unconfigured"), "Video feeds not configured")
  await assertNoOverflow(viewer, "desktop unconfigured Video drawer")

  await viewer.setViewportSize(HANDHELD_VIEWPORT)
  await assertNoOverflow(viewer, "handheld unconfigured Video drawer")
  await browser.closePage(viewer)

  // Admin sees clean unconfigured Health view across desktop & handheld
  const page = await browser.openPage("admin-op", { tag: "unconf-admin" })
  await expectLiveStatus(page, { timeoutMs: 6000 })

  await page.getByRole("button", { name: "Admin", exact: true }).click()
  const nav = page.getByRole("navigation", { name: "Admin sections" })
  await nav.getByRole("button", { name: "Health", exact: true }).click()

  await expectVisible(page.getByRole("heading", { name: "Health", exact: true }))
  const fedCard = page.getByRole("region", { name: "Federation health" })
  const udpCard = page.getByRole("region", { name: "Loopback UDP ingest health" })
  const storesCard = page.getByRole("region", { name: "Stores and retention health" })
  await expectContainsText(fedCard, "Not configured")
  await expectContainsText(udpCard, "Not configured")
  await expectContainsText(storesCard, "1 / 9 configured")
  await expectContainsText(storesCard.locator('[data-store-key="devices"]'), "Configured")
  await expectContainsText(storesCard.locator('[data-store-key="videos"]'), "Not configured")
  await assertNoOverflow(page, "desktop unconfigured Health")

  await page.setViewportSize(HANDHELD_VIEWPORT)
  await assertNoOverflow(page, "handheld unconfigured Health")
}

async function runConfiguredPass(harness: MapHarness, channel?: string): Promise<void> {
  const origin = harness.mapOrigin
  // Register synthetic video feeds (RTSP, same-origin HTTPS, cross-origin HTTPS, inactive, and restricted channel)
  harness.cli(
    "video",
    "add",
    "--store",
    "videos.sqlite",
    "--uid",
    "cam-ops-rtsp",
    "--alias",
    "North Gate <RTSP>",
    "--url",
    "rtsp://10.20.0.10:8554/live/north",
    "--channel",
    "ops"
  )
  harness.cli(
    "video",
    "add",
    "--store",
    "videos.sqlite",
    "--uid",
    "cam-ops-local",
    "--alias",
    "Local TOC Preview",
    "--url",
    `${origin}/streams/local.mp4`,
    "--channel",
    "ops"
  )
  harness.cli(
    "video",
    "add",
    "--store",
    "videos.sqlite",
    "--uid",
    "cam-ops-xorigin",
    "--alias",
    "Cross-Origin HLS",
    "--url",
    "https://media.example.invalid/live/cam.m3u8",
    "--channel",
    "ops"
  )
  harness.cli(
    "video",
    "add",
    "--store",
    "videos.sqlite",
    "--uid",
    "cam-ops-off",
    "--alias",
    "Inactive Ops Cam",
    "--url",
    "rtsp://10.20.0.11:8554/off",
    "--channel",
    "ops",
    "--inactive"
  )
  harness.cli(
    "video",
    "add",
    "--store",
    "videos.sqlite",
    "--uid",
    "cam-secret",
    "--alias",
    "SECRET_FEED_DO_NOT_LEAK",
    "--url",
    "srt://10.20.0.12:9000/secret",
    "--channel",
    "secret"
  )

  await sendUdpCot(harness.udpPort, "UDP-W4")
  await using _fedConn = await openFederationPeer(harness, "fed-peer")
  // Give UDP ingest and federation peer a moment to record live state
  await sleep(300)

  await using browser = await harness.browserSession(channel !== undefined ? { channel } : undefined)

  // 1. Non-admin viewer (ops:receive only) tests Map Video Feeds drawer across desktop & handheld
  const viewer = await browser.openPage("viewer", {
    permissions: ["clipboard-read", "clipboard-write"],
    tag: "conf-viewer"
  })
  await expectLiveStatus(viewer, { timeoutMs: 6000 })

  await viewer.getByRole("button", { name: /^Video/ }).click()
  const drawer = viewer.getByRole("region", { name: "Video feeds" })
  await expectVisible(drawer)
  await expectCount(drawer.locator(".video-feed-card"), 3, 6000)

  const drawerText = await drawer.innerText()
  assert.ok(drawerText.includes("North Gate <RTSP>"))
  assert.ok(drawerText.includes("Local TOC Preview"))
  assert.ok(drawerText.includes("Cross-Origin HLS"))
  assert.ok(!drawerText.includes("Inactive Ops Cam"))
  assert.ok(!drawerText.includes("SECRET_FEED_DO_NOT_LEAK"))

  // RTSP card: external-player cue, no Preview button, 44px Copy URL + square corners
  const rtspCard = drawer.locator('[data-video-uid="cam-ops-rtsp"]')
  await expectContainsText(rtspCard, "Open in ATAK / VLC — Copy URL")
  await expectCount(rtspCard.getByRole("button", { name: /Preview/ }), 0)
  const copyBtn = rtspCard.getByRole("button", { name: "Copy URL for North Gate <RTSP>" })
  await assertMinTargetHeight(copyBtn, "desktop Video Copy URL")
  await expectCss(copyBtn, "border-radius", "0px")
  await copyBtn.click()
  await expectContainsText(viewer.locator(".toast"), "North Gate <RTSP>", 5000)

  // Cross-origin HTTPS card: external-player cue and NO Preview button (CSP preserved)
  const xoriginCard = drawer.locator('[data-video-uid="cam-ops-xorigin"]')
  await expectContainsText(xoriginCard, "Open in ATAK / VLC — Copy URL")
  await expectCount(xoriginCard.getByRole("button", { name: /Preview/ }), 0)

  // Same-origin HTTPS card: Preview toggle opens <video controls muted playsinline> with 0 console errors
  const localCard = drawer.locator('[data-video-uid="cam-ops-local"]')
  const previewBtn = localCard.getByRole("button", { name: "Preview Local TOC Preview" })
  await assertMinTargetHeight(previewBtn, "desktop Video Preview toggle")
  await previewBtn.click()
  const videoEl = localCard.locator("video.video-preview-player")
  await expectVisible(videoEl)
  assert.notEqual(await videoEl.getAttribute("controls"), null)
  assert.notEqual(await videoEl.getAttribute("muted"), null)
  assert.notEqual(await videoEl.getAttribute("playsinline"), null)
  assert.equal(await videoEl.getAttribute("src"), `${origin}/streams/local.mp4`)
  await localCard.getByRole("button", { name: "Hide preview Local TOC Preview" }).click()
  await expectCount(localCard.locator("video"), 0)
  await assertNoOverflow(viewer, "desktop configured Video drawer")

  // Handheld 390x844 Video drawer checks
  await viewer.setViewportSize(HANDHELD_VIEWPORT)
  await assertNoOverflow(viewer, "handheld configured Video drawer")
  await assertMinTargetHeight(copyBtn, "handheld Video Copy URL")
  await browser.closePage(viewer)

  // 2. Admin tests configured Health section across desktop & handheld
  const page = await browser.openPage("admin-op", { tag: "conf-admin" })
  await expectLiveStatus(page, { timeoutMs: 6000 })

  await page.getByRole("button", { name: "Admin", exact: true }).click()
  const nav = page.getByRole("navigation", { name: "Admin sections" })
  await nav.getByRole("button", { name: "Health", exact: true }).click()

  await expectVisible(page.getByRole("heading", { name: "Health", exact: true }))
  const fedCard = page.getByRole("region", { name: "Federation health" })
  await expectContainsText(fedCard, "Connected", 6000)
  await expectContainsText(fedCard, "XML (pinned mTLS)")
  await expectContainsText(fedCard, "ops")
  const fedPeerId = harness.identities["fed-peer"]
  assert.ok(fedPeerId)
  await expectContainsText(fedCard, fedPeerId)

  const udpCard = page.getByRole("region", { name: "Loopback UDP ingest health" })
  await expectContainsText(udpCard, "Configured")
  const sensorId = harness.identities["sensor"]
  assert.ok(sensorId)
  await expectContainsText(udpCard, sensorId)
  await expectText(udpCard.locator("dd.metric-value").nth(0), "1")
  await expectText(udpCard.locator("dd.metric-value").nth(2), "1")

  const storesCard = page.getByRole("region", { name: "Stores and retention health" })
  await expectContainsText(storesCard, "8 / 9 configured")
  await expectContainsText(storesCard.locator('[data-store-key="history"]'), "72 h (3 d)")
  await expectContainsText(storesCard.locator('[data-store-key="emergencies"]'), "1 h (3,600 s)")
  await expectContainsText(storesCard.locator('[data-store-key="videos"]'), "5 total · 4 active")
  await expectContainsText(storesCard.locator('[data-store-key="missions"]'), "Shared (devices)")
  await assertNoOverflow(page, "desktop configured Health")

  // Handheld 390x844 Health view checks
  await page.setViewportSize(HANDHELD_VIEWPORT)
  await assertNoOverflow(page, "handheld configured Health")
}

async function main(): Promise<void> {
  const args = parseScenarioArgs()

  // Pass 1: Unconfigured Video Store, UDP Ingest, Federation, and optional stores
  {
    await using harness = await MapHarness.workspace(args.binary, {
      openssl: args.openssl,
      assets: args.assets,
      prefix: "rusty-tak-wave4-unconf-"
    })
    harness.setup()
    harness.createChannels("ops")
    harness.device("admin-op", { admin: true })
    harness.device("viewer")
    harness.grant("admin-op", "ops", "both")
    harness.grant("viewer", "ops", "receive")
    await using _running = await harness.running()
    await runUnconfiguredPass(harness, args.browserChannel)
  }

  // Pass 2: Full Wave 4 configured pass
  {
    await using harness = await MapHarness.workspace(args.binary, {
      openssl: args.openssl,
      assets: args.assets,
      prefix: "rusty-tak-wave4-conf-"
    })
    harness.setup()
    harness.createChannels("ops", "secret")
    harness.device("admin-op", { admin: true })
    for (const alias of ["viewer", "sensor", "fed-peer"]) {
      harness.device(alias)
    }
    harness.grant("admin-op", "ops", "both")
    harness.grant("viewer", "ops", "receive")
    harness.grant("sensor", "ops", "send")
    harness.grant("fed-peer", "ops", "both")

    fs.writeFileSync(
      path.join(harness.dir, "enroll.secret"),
      "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
      "utf8"
    )
    harness.operator(
      "enrollment",
      "grant",
      "--name",
      "seed-kit",
      "--uid",
      "SEED-KIT",
      "--secret-file",
      "enroll.secret"
    )
    harness.cli("mission", "init", "--store", "devices.sqlite")
    harness.cli("package", "init", "--store", "packages.sqlite")
    harness.cli("profile", "init", "--store", "profiles.sqlite")
    harness.cli("plugin", "init", "--store", "plugins.sqlite")
    harness.cli("video", "init", "--store", "videos.sqlite")

    const sensorId = harness.identities["sensor"]
    const fedPeerId = harness.identities["fed-peer"]
    assert.ok(sensorId && fedPeerId)

    await using _running = await harness.running({
      httpsPort: 0,
      missions: true,
      packages: "packages.sqlite",
      profiles: "profiles.sqlite",
      plugins: "plugins.sqlite",
      videos: "videos.sqlite",
      history: "history.sqlite",
      historyRetentionHours: 72,
      emergencies: "emergencies.sqlite",
      emergencyMaxAgeSecs: 3600,
      udpIngest: ["127.0.0.1:0", sensorId],
      federation: {
        bind: "127.0.0.1:0",
        cert: "server.pem",
        key: "server.key",
        ca: "ca.pem",
        peer: fedPeerId,
        channel: "ops",
        hostname: "localhost"
      }
    })
    await runConfiguredPass(harness, args.browserChannel)
  }

  console.log(
    "Wave 4 (RT-39) Map Video Feeds Drawer & Admin Federation/Ingest Health Playwright checks passed."
  )
}

main().catch((err: unknown) => {
  process.stderr.write(`${err instanceof Error ? err.stack ?? err.message : String(err)}\n`)
  process.exitCode = 1
})
