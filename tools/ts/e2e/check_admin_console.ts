#!/usr/bin/env node
/**
 * End-to-end Playwright verification for the Operator Admin Console (Stages 1 & 2).
 */
import assert from "node:assert/strict"
import crypto from "node:crypto"
import fs from "node:fs"
import path from "node:path"
import {
  DESKTOP_VIEWPORT,
  HANDHELD_VIEWPORT,
  MAP_ROUTES,
  MapHarness,
  assertMinTargetHeight,
  assertNoOverflow,
  buildMarkerXml,
  buildZipBuffer,
  expectAttribute,
  expectContainsText,
  expectCount,
  expectCss,
  expectValue,
  expectVisible,
  parseScenarioArgs,
  readZipEntries,
  type CotConnection
} from "../lib/map_harness.ts"

function sha256Hex(data: Buffer): string {
  return crypto.createHash("sha256").update(data).digest("hex")
}

async function openLiveSession(
  harness: MapHarness,
  alias: string,
  callsign: string
): Promise<CotConnection> {
  const xml = buildMarkerXml({
    uid: `live-sess-${callsign}`,
    callsign,
    cotType: "a-f-G",
    lat: 35.004,
    lon: -109.991,
    hae: 0,
    ce: 0,
    le: 0,
    staleSeconds: 120
  })
  const conn = await harness.connectCot(alias, 3000)
  await conn.write(xml)
  await conn.heartbeatDrain(`live-sess-${callsign}-ping`)
  return conn
}

async function runStage1AndUnconfiguredChecks(harness: MapHarness, channel?: string): Promise<void> {
  // Prepare a fresh client certificate PEM to register via the Admin UI
  harness.device("dispatch-01", { registered: false })
  const dispatchPem = fs.readFileSync(path.join(harness.dir, "dispatch-01.pem"), "utf8")

  await using browser = await harness.browserSession(channel !== undefined ? { channel } : undefined)

  // 1. Non-admin browser context: NO Admin tab and 403 on every admin route
  const viewer = await browser.openPage("viewer")
  await expectVisible(viewer.getByRole("heading", { name: "Live map" }))
  await expectCount(viewer.getByRole("button", { name: "Admin", exact: true }), 0)
  await expectVisible(viewer.getByRole("button", { name: "Select FIELD-ONE on map" }))
  for (const endpoint of [
    "status",
    "sessions",
    "enrollment-templates",
    "missions",
    "packages",
    "profiles",
    "plugins",
    "videos",
    "history",
    "audit",
    "audit/export?format=jsonl"
  ]) {
    const resp = await viewer.context().request.get(`${browser.origin}/map/api/admin/${endpoint}`, {
      headers: { Connection: "close" }
    })
    assert.equal(
      resp.status(),
      403,
      `expected 403 for non-admin on ${endpoint}, got ${resp.status()}`
    )
  }

  // When history is unconfigured, /map/api/history returns 404 with configured:false and no Export button
  await expectCount(viewer.getByRole("button", { name: "Export" }), 0)
  const unconfiguredHistory = await viewer.context().request.get(`${browser.origin}${MAP_ROUTES.history}`, {
    headers: { Connection: "close" }
  })
  assert.equal(unconfiguredHistory.status(), 404)
  assert.equal((await unconfiguredHistory.json()).configured, false)
  await expectCount(viewer.locator(".emergency-banner"), 0)
  const unconfiguredEmergencies = await viewer
    .context()
    .request.get(`${browser.origin}${MAP_ROUTES.emergencies}`, {
      headers: { Connection: "close" }
    })
  assert.equal(unconfiguredEmergencies.status(), 404)
  assert.deepEqual(await unconfiguredEmergencies.json(), { configured: false, emergencies: [] })
  await browser.closePage(viewer)

  // 2. Admin browser context at desktop viewport (1280x800)
  const page = await browser.openPage("admin-op", { acceptDownloads: true, tag: "admin" })

  // Sees Map | Admin tabs and live track on Map
  const mapTab = page.getByRole("button", { name: "Map", exact: true })
  const adminTab = page.getByRole("button", { name: "Admin", exact: true })
  await expectVisible(mapTab)
  await expectVisible(adminTab)
  await expectVisible(page.getByRole("button", { name: "Select FIELD-ONE on map" }))

  // Switch to Admin -> Overview
  await adminTab.click()
  await expectVisible(page.getByRole("heading", { name: "Overview", exact: true }))
  await expectVisible(page.getByText("Ready", { exact: true }))
  await expectVisible(page.getByText("Traffic counters"))
  await expectVisible(page.getByRole("heading", { name: "Expiry radar" }))
  await expectVisible(page.getByText("Device certificates"))
  await expectVisible(page.getByText("Enrollment scopes"))
  await expectVisible(page.getByText("Policy inventory"))
  await expectVisible(page.getByRole("heading", { name: "Content & audit" }))
  await assertNoOverflow(page, "desktop overview")

  // Verify square corners & >= 44px controls
  await expectCss(adminTab, "border-radius", "0px")
  await assertMinTargetHeight(adminTab, "desktop Admin tab")

  // Switch back to Map -> map canvas/track preserved, then return to Admin
  await mapTab.click()
  await expectVisible(page.getByRole("button", { name: "Select FIELD-ONE on map" }))
  await adminTab.click()
  await expectVisible(page.getByRole("heading", { name: "Overview", exact: true }))

  const nav = page.getByRole("navigation", { name: "Admin sections" })

  // Verify clean "Not configured on this server" UI states when optional stores are omitted
  const unconfiguredSections: readonly (readonly [string, string])[] = [
    ["Missions", "Missions are not configured on this server."],
    ["Packages", "Data packages are not configured on this server."],
    ["Profiles", "Device profiles are not configured on this server."],
    ["Plugins", "ATAK plugins are not configured on this server."],
    ["Video Feeds", "Video feed catalog is not configured on this server."],
    ["History", "Track history is not configured on this server."]
  ]
  for (const [section, expectedText] of unconfiguredSections) {
    await nav.getByRole("button", { name: section }).click()
    await expectContainsText(page.locator(".admin-unconfigured"), expectedText)
    await assertNoOverflow(page, `desktop unconfigured ${section}`)
  }

  // Audit Log works even with unconfigured optional stores and captures the viewer 403
  await nav.getByRole("button", { name: "Audit Log" }).click()
  await expectVisible(page.getByRole("heading", { name: "Audit Log", exact: true }))
  await page.getByLabel("Filter by outcome").selectOption("forbidden")
  await expectVisible(page.locator(".audit-row").first())
  await page.locator(".audit-row").first().click()
  await expectVisible(page.getByText("Sanitized audit_v1 record."))

  const [dlJsonl] = await Promise.all([
    page.waitForEvent("download"),
    page.getByRole("button", { name: "Export JSONL" }).click()
  ])
  const jsonlPath = await dlJsonl.path()
  assert.ok(jsonlPath !== null)
  const jsonlText = fs.readFileSync(jsonlPath, "utf8")
  assert.ok(jsonlText.trim().length > 0, "expected non-empty JSONL audit export")
  for (const line of jsonlText.trim().split("\n")) {
    const rec = JSON.parse(line) as { outcome?: string }
    assert.equal(rec.outcome, "forbidden", line)
  }

  const [dlCsv] = await Promise.all([
    page.waitForEvent("download"),
    page.getByRole("button", { name: "Export CSV" }).click()
  ])
  const csvPath = await dlCsv.path()
  assert.ok(csvPath !== null)
  const csvText = fs.readFileSync(csvPath, "utf8")
  assert.ok(csvText.startsWith("seq,timestamp_ms,timestamp,event,outcome,actor,identity,session"))
  assert.ok(csvText.includes("forbidden"))
  await assertNoOverflow(page, "desktop unconfigured audit")

  // Live Sessions: connect field-unit, verify listed with callsign/encoding, force-disconnect cleanly
  {
    await using _liveConn = await openLiveSession(harness, "field-unit", "SESSION-LIVE-1")
    await nav.getByRole("button", { name: "Sessions" }).click()
    await expectVisible(page.getByRole("heading", { name: "Sessions", exact: true }))
    const sessionRow = page.locator(".session-row", { hasText: "SESSION-LIVE-1" })
    await expectVisible(sessionRow, 5000)
    await expectContainsText(sessionRow, "XML")
    await expectContainsText(sessionRow, "ops")
    await sessionRow.click()
    const sessionInspector = page.getByRole("region", { name: "Session SESSION-LIVE-1" })
    await expectVisible(sessionInspector)
    await sessionInspector.getByRole("button", { name: "Disconnect SESSION-LIVE-1" }).click()
    await expectVisible(page.getByText("Force-disconnect live session for SESSION-LIVE-1?"))
    await sessionInspector.getByRole("button", { name: "Confirm disconnect SESSION-LIVE-1" }).click()
    await expectContainsText(page.locator(".toast"), "Disconnected live session for SESSION-LIVE-1.")
    await expectCount(page.locator(".session-row", { hasText: "SESSION-LIVE-1" }), 0, 5000)
    await assertNoOverflow(page, "desktop sessions")
  }
  // Re-publishing proves field-unit certificate was NOT disabled by force-disconnect
  await harness.publishTrack("field-unit", {
    uid: "after-kick-track",
    callsign: "FIELD-AFTER-KICK",
    lat: 35.002,
    lon: -109.994
  })

  // Channels: create a new channel "recon"
  await nav.getByRole("button", { name: "Channels" }).click()
  await expectVisible(page.getByRole("heading", { name: "Channels", exact: true }))
  await page.getByRole("button", { name: "Create channel" }).click()
  await page.getByLabel("Channel name").fill("recon")
  await page
    .getByRole("region", { name: "Create channel" })
    .getByRole("button", { name: "Create channel" })
    .click()
  await expectContainsText(page.locator(".toast"), "Created channel recon.")
  await expectVisible(page.getByRole("region", { name: "Channel recon" }))

  // Devices: register local user "dispatch-01"
  await nav.getByRole("button", { name: "Devices" }).click()
  await expectVisible(page.getByRole("heading", { name: "Devices", exact: true }))
  await page.getByRole("button", { name: "Register local user" }).click()
  await page.getByLabel("User name").fill("dispatch-01")
  await page.getByLabel("Client certificate (PEM)").fill(dispatchPem)
  await page.getByRole("button", { name: "Register user" }).click()
  await expectContainsText(page.locator(".toast"), "Registered local user dispatch-01.")
  await expectVisible(page.getByRole("region", { name: "Device dispatch-01" }))

  // Edit channel grant on dispatch-01 -> set recon to both, then test remove confirmation
  const reconSelect = page.getByLabel("recon grant for dispatch-01")
  await reconSelect.selectOption("both")
  await expectContainsText(page.locator(".toast"), "Updated dispatch-01 on recon (both).")
  await expectValue(reconSelect, "both")

  // Removing channel access requires explicit confirmation
  await reconSelect.selectOption("none")
  await expectVisible(page.getByText("Remove dispatch-01 from recon?"))
  await page
    .getByRole("region", { name: "Device dispatch-01" })
    .getByRole("button", { name: "Cancel" })
    .click()
  await expectCount(page.getByText("Remove dispatch-01 from recon?"), 0)
  await expectValue(reconSelect, "both")

  await reconSelect.selectOption("none")
  await page.getByRole("button", { name: "Remove access" }).click()
  await expectContainsText(page.locator(".toast"), "Removed dispatch-01 from recon.")
  await expectValue(reconSelect, "none")

  // Disable & re-enable dispatch-01 with explicit confirmation
  await page.getByRole("button", { name: "Disable dispatch-01" }).click()
  await expectVisible(page.getByText("Disable dispatch-01?"))
  await page.getByRole("button", { name: "Confirm disable dispatch-01" }).click()
  await expectContainsText(page.locator(".toast"), "Disabled dispatch-01.")
  await expectContainsText(page.getByRole("region", { name: "Device dispatch-01" }), "Disabled")

  await page.getByRole("button", { name: "Enable dispatch-01" }).click()
  await expectContainsText(page.locator(".toast"), "Enabled dispatch-01.")
  await expectContainsText(page.getByRole("region", { name: "Device dispatch-01" }), "Enabled")

  // Check self-disable protection on current admin row
  await page.locator(".admin-row", { hasText: "You" }).click()
  await expectVisible(
    page.getByText("Your current admin certificate cannot be disabled from this session.")
  )

  // Bulk device operations: multi-select dispatch-01 + admin-op -> UI self-disable guard + API 409 rollback
  await page.getByLabel("Select dispatch-01 for bulk action").check()
  const adminCheck = page
    .locator(".device-select-row", { hasText: "You" })
    .locator('input[type="checkbox"]')
  await adminCheck.check()
  const bulkBar = page.getByRole("region", { name: "Bulk device actions" })
  await expectVisible(bulkBar)
  await expectContainsText(bulkBar, "2 devices selected")
  await expectContainsText(bulkBar, "Deselect your current admin certificate to bulk disable.")
  const adminId = harness.identities["admin-op"]
  assert.ok(adminId)
  const selfBulkResp = await page.context().request.post(
    `${browser.origin}/map/api/admin/devices/bulk-status`,
    {
      headers: {
        Origin: browser.origin,
        "Content-Type": "application/json",
        Connection: "close"
      },
      data: JSON.stringify({
        deviceIds: [adminId],
        enabled: false
      })
    }
  )
  assert.equal(selfBulkResp.status(), 409)
  await adminCheck.uncheck()
  await bulkBar.getByLabel("Bulk channel").selectOption("recon")
  await bulkBar.getByLabel("Bulk access mode").selectOption("receive")
  await bulkBar.getByRole("button", { name: "Apply grant" }).click()
  await expectContainsText(page.locator(".toast"), "Granted recon (receive) to 1 device.")
  await assertNoOverflow(page, "desktop devices")

  // Update dispatch-01 on recon from Channels Inspector
  await nav.getByRole("button", { name: "Channels" }).click()
  await page.locator(".admin-row", { hasText: "recon" }).click()
  const channelInspector = page.getByRole("region", { name: "Channel recon" })
  await expectContainsText(channelInspector, "dispatch-01")
  await channelInspector.getByLabel("Mode for dispatch-01 on recon").selectOption("both")
  await expectContainsText(page.locator(".toast"), "Updated dispatch-01 on recon (both).")
  await assertNoOverflow(page, "desktop channels")

  // Enrollment: create grant -> verify one-time secret reveal -> dismiss -> disable with confirmation
  await nav.getByRole("button", { name: "Enrollment" }).click()
  await expectVisible(page.getByRole("heading", { name: "Enrollment", exact: true }))
  await page.getByRole("button", { name: "Create enrollment grant" }).click()
  await page.getByLabel("Grant name").fill("kit-alpha")
  await page.getByLabel("Client UID (optional)").fill("ATAK-KIT-ALPHA")
  await page.getByRole("button", { name: "Create grant" }).click()
  await expectContainsText(page.locator(".toast"), "Created enrollment grant kit-alpha.")
  const secretRegion = page.getByRole("region", { name: "One-time enrollment secret" })
  await expectVisible(secretRegion)
  const secretText = (await secretRegion.locator(".secret-value").innerText()).trim()
  assert.match(secretText, /^[0-9a-f]{64}$/, secretText)
  await secretRegion.getByRole("button", { name: "Done" }).first().click()
  await expectCount(page.locator(".secret-value"), 0)

  // Select kit-alpha and disable with confirmation
  await page.locator(".admin-row", { hasText: "kit-alpha" }).click()
  const grantInspector = page.getByRole("region", { name: "Enrollment grant kit-alpha" })
  await expectVisible(grantInspector)
  await page.getByRole("button", { name: "Disable enrollment grant kit-alpha" }).click()
  await expectVisible(page.getByText("Disable enrollment grant kit-alpha?"))
  await page.getByRole("button", { name: "Confirm disable kit-alpha" }).click()
  await expectContainsText(page.locator(".toast"), "Disabled enrollment grant kit-alpha.")
  await expectContainsText(grantInspector, "Disabled")

  // Channel templates + batch enrollment + one-time manifest download + ATAK onboarding ZIP
  await page.getByRole("button", { name: "New template" }).click()
  const tplRegion = page.getByRole("region", { name: "Create channel template" })
  await expectVisible(tplRegion)
  await tplRegion.getByLabel("Template name").fill("platoon-e2e")
  await tplRegion.getByLabel("Template access for ops").selectOption("both")
  await tplRegion.getByLabel("Template access for recon").selectOption("receive")
  await tplRegion.getByRole("button", { name: "Save template" }).click()
  await expectContainsText(page.locator(".toast"), "Saved channel template platoon-e2e.")
  await expectVisible(page.locator(".template-row", { hasText: "platoon-e2e" }))

  await page.getByRole("button", { name: "Batch enroll" }).click()
  const batchRegion = page.getByRole("region", { name: "Batch enrollment" })
  await expectVisible(batchRegion)
  await batchRegion
    .getByLabel("Grants (one per line: name or name,uid)")
    .fill("batch-01\nbatch-02,UID-BATCH-02")
  await batchRegion.getByLabel("Channel template (optional)").selectOption("platoon-e2e")
  await batchRegion.getByRole("button", { name: "Create batch" }).click()
  await expectContainsText(page.locator(".toast"), "Created 2 enrollment grants.")
  const batchSecrets = page.getByRole("region", { name: "Batch enrollment secrets" })
  await expectVisible(batchSecrets)
  await expectCount(batchSecrets.locator(".secret-value"), 2)

  const [dlManifestJson] = await Promise.all([
    page.waitForEvent("download"),
    batchSecrets.getByRole("button", { name: "Download JSON" }).click()
  ])
  const manifestJsonPath = await dlManifestJson.path()
  assert.ok(manifestJsonPath !== null)
  const manifestData = JSON.parse(fs.readFileSync(manifestJsonPath, "utf8")) as {
    grants: Array<{ secret: string }>
  }
  assert.equal(manifestData.grants.length, 2)
  assert.ok(manifestData.grants.every((g) => /^[0-9a-f]{64}$/.test(g.secret)))

  const [dlManifestCsv] = await Promise.all([
    page.waitForEvent("download"),
    batchSecrets.getByRole("button", { name: "Download CSV" }).click()
  ])
  const manifestCsvPath = await dlManifestCsv.path()
  assert.ok(manifestCsvPath !== null)
  const manifestCsv = fs.readFileSync(manifestCsvPath, "utf8")
  assert.ok(manifestCsv.includes("batch-01") && manifestCsv.includes("UID-BATCH-02"))
  await batchSecrets.getByRole("button", { name: "Done" }).first().click()
  await expectCount(page.locator(".batch-secret-list"), 0)

  // Onboarding ZIP download
  await page.getByRole("button", { name: "Onboarding ZIP" }).click()
  const pkgRegion = page.getByRole("region", { name: "ATAK onboarding package" })
  await expectVisible(pkgRegion)
  await pkgRegion.getByLabel("Package name").fill("exercise-e2e")
  await pkgRegion.getByLabel("Server host / IP").fill("tak.exercise.test")
  const [dlZip] = await Promise.all([
    page.waitForEvent("download"),
    pkgRegion.getByRole("button", { name: "Download ZIP" }).click()
  ])
  const zipPath = await dlZip.path()
  assert.ok(zipPath !== null)
  const zipEntries = readZipEntries(fs.readFileSync(zipPath))
  assert.deepEqual([...zipEntries.keys()], [
    "MANIFEST/manifest.xml",
    "rusty-tak-exercise-e2e/truststore-exercise-e2e.p12",
    "rusty-tak-exercise-e2e/preference.pref"
  ])
  const prefBytes = zipEntries.get("rusty-tak-exercise-e2e/preference.pref")?.toString("utf8") ?? ""
  assert.ok(prefBytes.includes("tak.exercise.test:8089:ssl"))
  assert.ok(prefBytes.includes("8446"))

  // Delete template with inline confirmation
  await page.getByRole("button", { name: "Delete template platoon-e2e" }).click()
  await page.getByRole("button", { name: "Confirm delete template platoon-e2e" }).click()
  await expectContainsText(page.locator(".toast"), "Deleted channel template platoon-e2e.")
  await assertNoOverflow(page, "desktop enrollments")

  // 3. Handheld viewport (390x844): verify clean responsive stacking & 0 horizontal overflow
  await page.setViewportSize(HANDHELD_VIEWPORT)
  for (const section of [
    "Overview",
    "Sessions",
    "Devices",
    "Channels",
    "Enrollment",
    "Missions",
    "Packages",
    "Profiles",
    "Plugins",
    "Video Feeds",
    "History",
    "Audit Log"
  ]) {
    const navBtn = nav.getByRole("button", { name: section })
    await navBtn.click()
    await assertMinTargetHeight(navBtn, `handheld nav ${section}`)
    await assertNoOverflow(page, `handheld unconfigured ${section}`)
  }

  // Open a device inspector at handheld size and confirm 0 horizontal overflow
  await nav.getByRole("button", { name: "Devices" }).click()
  await page.locator(".admin-row", { hasText: "dispatch-01" }).click()
  await expectVisible(page.getByRole("region", { name: "Device dispatch-01" }))
  await assertNoOverflow(page, "handheld device inspector")

  // Return to Map at handheld size
  await mapTab.click()
  await expectVisible(page.getByRole("button", { name: "Select FIELD-ONE on map" }))
  await assertNoOverflow(page, "handheld map")
}

function seedStage2Stores(harness: MapHarness): { readonly apkHash: string } {
  const fieldId = harness.identities["field-unit"]
  assert.ok(fieldId)

  harness.operator("mission", "init")
  harness.operator(
    "mission",
    "bind",
    "--id",
    fieldId,
    "--uid",
    "UID-FIELD-01",
    "--username",
    "field-unit"
  )
  harness.cli("package", "init", "--store", "packages.sqlite")
  harness.cli("profile", "init", "--store", "profiles.sqlite")
  harness.cli("plugin", "init", "--store", "plugins.sqlite")

  const profZip = buildZipBuffer([
    ["manifest/manifest.xml", "<MissionPackageManifest/>"],
    ["prefs/field.pref", "<preferences/>"]
  ])
  const profFile = path.join(harness.dir, "north-kit.zip")
  fs.writeFileSync(profFile, profZip)
  harness.cli(
    "profile",
    "assign",
    "--store",
    "profiles.sqlite",
    "--devices",
    "devices.sqlite",
    "--id",
    fieldId,
    "--name",
    "north-field-kit",
    "--file",
    profFile
  )

  const apkBytes = buildZipBuffer([
    ["AndroidManifest.xml", "manifest"],
    ["classes.dex", "dex"]
  ])
  const apkHash = sha256Hex(apkBytes)
  const apkFile = path.join(harness.dir, "mesh-plugin.apk")
  fs.writeFileSync(apkFile, apkBytes)
  const iconFile = path.join(harness.dir, "mesh-icon.png")
  fs.writeFileSync(iconFile, Buffer.from("\x89PNG\r\n\x1a\nfake-icon", "binary"))
  const metaFile = path.join(harness.dir, "mesh-meta.json")
  fs.writeFileSync(
    metaFile,
    JSON.stringify({
      repository: "5.5.1",
      channel: "ops",
      package: "com.atakmap.android.mesh.plugin",
      filename: "mesh-plugin.apk",
      name: "Mesh Relay Plugin",
      version: "2.4.0",
      revision: 24,
      min_sdk: 26,
      description: "Local mesh telemetry bridge",
      tak_prerequisite: "com.atakmap.app@5.5.1.CIV",
      sha256: apkHash
    }),
    "utf8"
  )
  harness.cli(
    "plugin",
    "publish",
    "--store",
    "plugins.sqlite",
    "--metadata",
    metaFile,
    "--file",
    apkFile,
    "--icon",
    iconFile
  )
  return { apkHash }
}

async function seedLiveMissionAndPackage(harness: MapHarness): Promise<{ readonly pkgHash: string }> {
  const pkgZip = buildZipBuffer([["MANIFEST/manifest.xml", "<MissionPackageManifest/>"]])
  const pkgHash = sha256Hex(pkgZip)
  const boundary = "rustytake2eboundary"
  const body = Buffer.concat([
    Buffer.from(
      `--${boundary}\r\n` +
        `Content-Disposition: form-data; name="assetfile"; filename="team-overlay.zip"\r\n` +
        `Content-Type: application/zip\r\n\r\n`,
      "utf8"
    ),
    pkgZip,
    Buffer.from(`\r\n--${boundary}--\r\n`, "utf8")
  ])
  const upload = await harness.post(
    "field-unit",
    "/Marti/sync/missionupload?channel=ops&creatorUid=UID-FIELD-01",
    undefined,
    {
      body,
      headers: {
        Host: "localhost",
        "Content-Type": `multipart/form-data; boundary=${boundary}`
      },
      port: harness.httpsPort
    }
  )
  assert.equal(upload.status, 200, `package upload failed: ${upload.status} ${upload.text()}`)

  const created = await harness.put(
    "field-unit",
    "/Marti/api/missions/alpha-ops?creatorUid=UID-FIELD-01&group=ops&description=North+sector+sync",
    undefined,
    { headers: { Host: "localhost" }, port: harness.httpsPort }
  )
  assert.equal(created.status, 201, `mission create failed: ${created.status} ${created.text()}`)

  await harness.publishTrack("field-unit", {
    uid: "MKR-CP-1",
    callsign: "CHECKPOINT-1",
    cotType: "b-m-p-s-m",
    lat: 35.002,
    lon: -109.994
  })

  const attached = await harness.put(
    "field-unit",
    "/Marti/api/missions/alpha-ops/contents?creatorUid=UID-FIELD-01",
    { hashes: [pkgHash], uids: ["MKR-CP-1"] },
    { headers: { Host: "localhost" }, port: harness.httpsPort }
  )
  assert.equal(attached.status, 200, `mission contents attach failed: ${attached.status} ${attached.text()}`)
  return { pkgHash }
}

async function runStage2PopulatedChecks(
  harness: MapHarness,
  channel: string | undefined,
  hashes: { readonly apkHash: string; readonly pkgHash: string }
): Promise<void> {
  await using browser = await harness.browserSession(channel !== undefined ? { channel } : undefined)
  const page = await browser.openPage("admin-op")

  // Browser map renders accessible low-light emergency alert banner and dismisses on cancel
  await expectCount(page.locator(".emergency-banner"), 0)
  await harness.publishEmergency("field-unit", { uid: "e2e-sos-1" })
  const banner = page.locator(".emergency-banner")
  await expectVisible(banner, 5000)
  await expectAttribute(banner, "role", "alert")
  await expectAttribute(banner, "aria-live", "assertive")
  await expectCss(banner, "border-radius", "0px")
  await expectContainsText(banner, "ALPHA <911>")
  await expectContainsText(banner, "911 Alert")
  await expectContainsText(banner, "ops")
  await expectCount(page.locator(".emergency-marker"), 1)
  await assertNoOverflow(page, "desktop map emergency banner")
  await banner.locator(".emergency-item").first().click()

  // Verify emergency banner layout at handheld size before dismissing
  await page.setViewportSize(HANDHELD_VIEWPORT)
  await expectVisible(banner)
  await assertNoOverflow(page, "handheld map emergency banner")
  await page.setViewportSize(DESKTOP_VIEWPORT)

  // Cancel emergency and confirm automatic dismissal
  await harness.publishEmergency("field-unit", { uid: "e2e-sos-1", cancel: true })
  await expectCount(banner, 0, 5000)
  await expectCount(page.locator(".emergency-marker"), 0)

  // Browser map surfaces Export popover when --history-store is configured
  const exportBtn = page.getByRole("button", { name: "Export", exact: true })
  await expectVisible(exportBtn)
  await exportBtn.click()
  const exportRegion = page.getByRole("region", { name: "Export track history" })
  await expectVisible(exportRegion)
  await expectVisible(exportRegion.getByRole("button", { name: "Export KML" }))
  await expectVisible(exportRegion.getByRole("button", { name: "Export GeoJSON" }))
  await page.keyboard.press("Escape")
  await expectCount(exportRegion, 0)

  await page.getByRole("button", { name: "Admin", exact: true }).click()
  await expectVisible(page.getByRole("heading", { name: "Overview", exact: true }))
  await expectVisible(page.getByText("Configured mission store"))
  await assertNoOverflow(page, "desktop populated overview")

  const nav = page.getByRole("navigation", { name: "Admin sections" })

  // 1. Missions: inspect alpha-ops, verify subscriber + items, rebind channel ops -> recon
  await nav.getByRole("button", { name: "Missions" }).click()
  await expectVisible(page.getByRole("heading", { name: "Missions", exact: true }))
  await page.locator(".admin-row", { hasText: "alpha-ops" }).click()
  const missionInspector = page.getByRole("region", { name: "Mission alpha-ops" })
  await expectVisible(missionInspector)
  await expectContainsText(missionInspector, "North sector sync")
  await expectContainsText(missionInspector, "CHECKPOINT-1")
  await expectContainsText(missionInspector, "team-overlay.zip")
  await missionInspector.getByLabel("Channel for mission alpha-ops").selectOption("recon")
  await missionInspector.getByRole("button", { name: "Bind channel" }).click()
  await expectContainsText(page.locator(".toast"), "Bound mission alpha-ops to recon.")
  await expectVisible(missionInspector.locator(".status-pill", { hasText: "recon" }))
  await assertNoOverflow(page, "desktop populated missions")

  // 2. Data Packages: inspect team-overlay.zip and verify full SHA-256 hash
  await nav.getByRole("button", { name: "Packages" }).click()
  await expectVisible(page.getByRole("heading", { name: "Data Packages", exact: true }))
  await page.locator(".admin-row", { hasText: "team-overlay.zip" }).click()
  const pkgInspector = page.getByRole("region", { name: "Data package team-overlay.zip" })
  await expectVisible(pkgInspector)
  await expectContainsText(pkgInspector, hashes.pkgHash)
  await expectVisible(pkgInspector.getByRole("button", { name: "Copy hash" }))
  await assertNoOverflow(page, "desktop populated packages")

  // 3. Device Profiles: inspect north-field-kit and verify included ZIP entries
  await nav.getByRole("button", { name: "Profiles" }).click()
  await expectVisible(page.getByRole("heading", { name: "Device Profiles", exact: true }))
  await page.locator(".admin-row", { hasText: "north-field-kit" }).click()
  const profInspector = page.getByRole("region", { name: "Device profile north-field-kit" })
  await expectVisible(profInspector)
  await expectContainsText(profInspector, "manifest/manifest.xml")
  await expectContainsText(profInspector, "prefs/field.pref")
  await assertNoOverflow(page, "desktop populated profiles")

  // 4. Plugins: inspect Mesh Relay Plugin and verify package ID + SHA-256
  await nav.getByRole("button", { name: "Plugins" }).click()
  await expectVisible(page.getByRole("heading", { name: "Plugins", exact: true }))
  await page.locator(".admin-row", { hasText: "Mesh Relay Plugin" }).click()
  const plugInspector = page.getByRole("region", { name: "Plugin Mesh Relay Plugin" })
  await expectVisible(plugInspector)
  await expectContainsText(plugInspector, "com.atakmap.android.mesh.plugin")
  await expectContainsText(plugInspector, "2.4.0")
  await expectContainsText(plugInspector, hashes.apkHash)
  await assertNoOverflow(page, "desktop populated plugins")

  // 4b. Video Feeds: add a synthetic feed, verify /Marti/vcm visibility, toggle active, and delete
  await nav.getByRole("button", { name: "Video Feeds" }).click()
  await expectVisible(page.getByRole("heading", { name: "Video Feeds", exact: true }))
  await page.getByRole("button", { name: "Add feed" }).click()
  const addVideoRegion = page.getByRole("region", { name: "Add video feed" })
  await expectVisible(addVideoRegion)
  await addVideoRegion.getByLabel("Feed UID").fill("cam-north-e2e")
  await addVideoRegion.getByLabel("Alias").fill("North Gate <Test>")
  await addVideoRegion.getByLabel("Stream URL").fill("rtsp://10.10.0.50:8554/live/north")
  await addVideoRegion.getByLabel("Channel").selectOption("ops")
  await addVideoRegion.getByRole("button", { name: "Save feed" }).click()
  await expectContainsText(page.locator(".toast"), "Saved video feed North Gate <Test>.")
  const videoInspector = page.getByRole("region", { name: "Video feed North Gate <Test>" })
  await expectVisible(videoInspector)
  await expectContainsText(videoInspector, "rtsp://10.10.0.50:8554/live/north")

  let vcm = await harness.get("field-unit", "/Marti/vcm", {
    headers: { Host: "localhost" },
    port: harness.httpsPort
  })
  assert.ok(
    vcm.status === 200 && vcm.text().includes("cam-north-e2e") && vcm.text().includes("North Gate &lt;Test&gt;"),
    `Unexpected VCM: ${vcm.status} ${vcm.text()}`
  )

  await videoInspector.getByRole("button", { name: "Deactivate North Gate <Test>" }).click()
  await expectContainsText(page.locator(".toast"), "Deactivated North Gate <Test>.")
  vcm = await harness.get("field-unit", "/Marti/vcm", {
    headers: { Host: "localhost" },
    port: harness.httpsPort
  })
  assert.ok(vcm.status === 200 && !vcm.text().includes("cam-north-e2e"), `Expected deactivated feed omitted: ${vcm.text()}`)

  await videoInspector.getByRole("button", { name: "Activate North Gate <Test>", exact: true }).click()
  await expectContainsText(page.locator(".toast"), "Activated North Gate <Test>.")
  await page.getByRole("button", { name: "Add feed" }).click()
  await addVideoRegion.getByLabel("Feed UID").fill("cam-temp-del")
  await addVideoRegion.getByLabel("Alias").fill("Temp Delete Cam")
  await addVideoRegion.getByLabel("Stream URL").fill("https://media.example.test/hls/temp.m3u8")
  await addVideoRegion.getByLabel("Channel").selectOption("ops")
  await addVideoRegion.getByRole("button", { name: "Save feed" }).click()
  await expectContainsText(page.locator(".toast"), "Saved video feed Temp Delete Cam.")
  const delInspector = page.getByRole("region", { name: "Video feed Temp Delete Cam" })
  await delInspector.getByRole("button", { name: "Delete Temp Delete Cam" }).click()
  await expectVisible(page.getByText("Delete video feed Temp Delete Cam?"))
  await delInspector.getByRole("button", { name: "Confirm delete Temp Delete Cam" }).click()
  await expectContainsText(page.locator(".toast"), "Deleted video feed Temp Delete Cam.")
  await assertNoOverflow(page, "desktop populated videos")

  // 5. History: inspect recorded points, retention window, export triggers, and inline-confirmed prune
  await nav.getByRole("button", { name: "History" }).click()
  await expectVisible(page.getByRole("heading", { name: "History", exact: true }))
  await expectVisible(page.getByText("Storage & retention"))
  await expectVisible(page.getByText("24 hours"))
  await expectVisible(page.getByRole("button", { name: "Export KML" }))
  await expectVisible(page.getByRole("button", { name: "Export GeoJSON" }))
  await page.getByRole("button", { name: "Prune expired" }).click()
  await expectVisible(page.getByText("Prune expired track history records older than 24 hours?"))
  await page.getByRole("button", { name: "Confirm prune expired history" }).click()
  await expectContainsText(page.locator(".toast"), "Pruned 0 expired records")
  await assertNoOverflow(page, "desktop populated history")

  // 6. Audit Log: filter to operator_mission_channel + inspect record
  await nav.getByRole("button", { name: "Audit Log" }).click()
  await expectVisible(page.getByRole("heading", { name: "Audit Log", exact: true }))
  await page.getByLabel("Filter by event").selectOption("operator_mission_channel")
  await expectVisible(page.locator(".audit-row", { hasText: "operator_mission_channel" }).first())
  await page.locator(".audit-row", { hasText: "operator_mission_channel" }).first().click()
  await expectVisible(page.getByText("Sanitized audit_v1 record."))
  await page.getByRole("button", { name: "Clear" }).click()
  await assertNoOverflow(page, "desktop populated audit")

  // 7. Handheld viewport (390x844) across all populated Content & Audit views + inspectors
  await page.setViewportSize(HANDHELD_VIEWPORT)
  const populatedSections: readonly (readonly [string, string | false | null])[] = [
    ["Missions", "alpha-ops"],
    ["Packages", "team-overlay.zip"],
    ["Profiles", "north-field-kit"],
    ["Plugins", "Mesh Relay Plugin"],
    ["Video Feeds", "North Gate <Test>"],
    ["History", false],
    ["Audit Log", null]
  ]
  for (const [section, rowText] of populatedSections) {
    const navBtn = nav.getByRole("button", { name: section })
    await navBtn.click()
    await assertMinTargetHeight(navBtn, `handheld populated nav ${section}`)
    await assertNoOverflow(page, `handheld populated ${section}`)
    if (rowText === false) continue
    const row =
      typeof rowText === "string"
        ? page.locator(".admin-row", { hasText: rowText }).first()
        : page.locator(".audit-row").first()
    await row.click()
    await assertNoOverflow(page, `handheld populated ${section} inspector`)
  }
}

async function main(): Promise<void> {
  const args = parseScenarioArgs()
  await using harness = await MapHarness.workspace(args.binary, {
    openssl: args.openssl,
    assets: args.assets,
    prefix: "rusty-tak-admin-e2e-"
  })
  harness.setup()
  harness.createChannels("ops")
  harness.device("admin-op", { admin: true })
  harness.device("viewer")
  harness.device("field-unit")
  harness.grant("admin-op", "ops", "receive")
  harness.grant("viewer", "ops", "receive")
  harness.grant("field-unit", "ops", "both")

  // Pass 1: Stage 1 Core Operations + Stage 2 clean unconfigured states
  {
    await using _running = await harness.running()
    await harness.publishTrack("field-unit", {
      uid: "admin-console-track",
      callsign: "FIELD-ONE",
      lat: 35.002,
      lon: -109.994
    })
    await runStage1AndUnconfiguredChecks(harness, args.browserChannel)
  }

  // Pass 2: Restart with all Stage 2 optional stores + track history configured and seeded
  const seeded = seedStage2Stores(harness)
  {
    await using _running = await harness.running({
      httpsPort: 0,
      missions: true,
      packages: "packages.sqlite",
      profiles: "profiles.sqlite",
      plugins: "plugins.sqlite",
      videos: "videos.sqlite",
      history: "history.sqlite",
      historyRetentionHours: 24,
      emergencies: "emergencies.sqlite",
      emergencyMaxAgeSecs: 3600
    })
    await harness.publishTrack("field-unit", {
      uid: "history-track-1",
      callsign: "FIELD-HISTORY-1",
      lat: 35.002,
      lon: -109.994
    })
    const live = await seedLiveMissionAndPackage(harness)
    await runStage2PopulatedChecks(harness, args.browserChannel, { ...seeded, ...live })
    console.log(
      "Admin Console E2E (Stages 1 & 2 + Video Feeds + Track History): non-admin isolation, unconfigured states, Overview, Devices, Channels, Enrollment, Missions (channel bind), Packages, Profiles, Plugins, Video Feeds (add + toggle + /Marti/vcm + delete), History (export + prune), Audit Log, and desktop+handheld responsive checks passed (0 console errors)."
    )
  }
}

main().catch((err: unknown) => {
  process.stderr.write(`${err instanceof Error ? err.stack ?? err.message : String(err)}\n`)
  process.exitCode = 1
})
