import assert from "node:assert/strict"
import { EventEmitter } from "node:events"
import fsp from "node:fs/promises"
import type { IncomingMessage, ServerResponse } from "node:http"
import os from "node:os"
import path from "node:path"
import { PassThrough } from "node:stream"
import { describe, it } from "node:test"
import type tls from "node:tls"
import type { Locator, Page } from "playwright"
import sharp from "sharp"
import {
  SharedObjectCreated,
  Snapshot,
  formatConnectionStatus
} from "../../browser-map/ui_contracts.ts"
import { darkenTopo, imageFormat, main as prepareBasemapMain, tileRange } from "../prepare_basemap.ts"
import {
  CotConnection,
  CotStream,
  HttpResult,
  LINK_STATUS_ATTR,
  LINK_STATUS_LIVE_SELECTOR,
  LINK_STATUS_SELECTOR,
  LINK_TRANSPORT_ATTR,
  LIVE_STATUS_LABELS,
  MAP_ROUTES,
  PANEL_LABELS,
  buildEmergencyXml,
  buildMarkerXml,
  buildZipBuffer,
  cotTimestamp,
  expectConnectionStatus,
  expectLiveStatus,
  freePort,
  lonLatToXyz,
  makeSolidPng,
  parseCotEvent,
  readZipEntries,
  streamSseResponse,
  writeRasterMbtiles,
  writeVectorMbtiles
} from "./map_harness.ts"

describe("cotTimestamp", () => {
  it("always formats UTC timestamps with millisecond precision and a trailing Z", () => {
    const fixed = new Date("2026-12-23T14:05:09.123+05:30")
    const formatted = cotTimestamp(fixed)
    assert.equal(formatted, "2026-12-23T08:35:09.123Z")
    assert.match(formatted, /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/)
    assert.equal(formatted.endsWith("Z"), true)
    assert.equal(formatted.includes("+00:00"), false)
  })

  it("rejects invalid dates", () => {
    assert.throws(() => cotTimestamp(new Date("not-a-date")), RangeError)
  })
})

describe("buildMarkerXml and buildEmergencyXml", () => {
  it("escapes XML attributes, includes optional telemetry, and uses trailing Z timestamps", () => {
    const now = new Date("2026-12-23T12:00:00.000Z")
    const xml = buildMarkerXml({
      uid: 'unit-"1"&<x>',
      callsign: 'ALPHA <1> & "BRAVO"',
      lat: 35.002,
      lon: -109.994,
      cotType: "a-f-G-U-C",
      staleSeconds: 90,
      now,
      speed: 12.5,
      course: 270,
      battery: 85,
      extraDetail: "<remarks>test</remarks>"
    })
    assert.match(xml, /uid="unit-&quot;1&quot;&amp;&lt;x&gt;"/)
    assert.match(xml, /callsign="ALPHA &lt;1&gt; &amp; &quot;BRAVO&quot;"/)
    assert.match(xml, /time="2026-12-23T12:00:00\.000Z"/)
    assert.match(xml, /start="2026-12-23T12:00:00\.000Z"/)
    assert.match(xml, /stale="2026-12-23T12:01:30\.000Z"/)
    assert.match(xml, /<point lat="35\.002000" lon="-109\.994000"/)
    assert.match(xml, /<track speed="12\.5" course="270"\/>/)
    assert.match(xml, /<status battery="85"\/>/)
    assert.match(xml, /<remarks>test<\/remarks>/)
  })

  it("builds activation and cancellation emergency CoT frames", () => {
    const active = buildEmergencyXml({
      uid: "em-1",
      callsign: "ALPHA <911>",
      now: new Date("2026-12-23T12:00:00.000Z")
    })
    assert.match(active, /type="b-a-o-tbl"/)
    assert.match(active, /<emergency type="911 Alert">ALPHA &lt;911&gt;<\/emergency>/)

    const cancel = buildEmergencyXml({
      uid: "em-1",
      cancel: true,
      now: new Date("2026-12-23T12:00:00.000Z")
    })
    assert.match(cancel, /type="b-a-o-can"/)
    assert.match(cancel, /<emergency cancel="true"\/>/)
  })
})

describe("prepare_basemap helpers", () => {
  it("computes deterministic Web Mercator tileRange matching USGS exercise bounds", () => {
    // Exercise bounds from preview_map (-110.025, 34.975, -109.965, 35.028) across zooms 11..15
    let total = 0
    for (let z = 11; z <= 15; z += 1) {
      const r = tileRange(-110.025, 34.975, -109.965, 35.028, z)
      assert.ok(r.minX <= r.maxX)
      assert.ok(r.minY <= r.maxY)
      total += (r.maxX - r.minX + 1) * (r.maxY - r.minY + 1)
    }
    assert.equal(total, 64)

    // Zoom 0 always resolves to single tile (0, 0)
    assert.deepEqual(tileRange(-180, -85, 180, 85, 0), { minX: 0, maxX: 0, minY: 0, maxY: 0 })
  })

  it("detects PNG and JPEG magic bytes and rejects unknown buffers", () => {
    assert.equal(
      imageFormat(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00])),
      "png"
    )
    assert.equal(imageFormat(Buffer.from([0xff, 0xd8, 0xff, 0xe0, 0x00])), "jpg")
    assert.equal(imageFormat(Buffer.from("<html>error</html>", "utf8")), null)
    assert.equal(imageFormat(Buffer.from([0x89, 0x50])), null)
  })

  it("darkens PNG tiles for low light while preserving per-pixel alpha", async () => {
    // 2x1 RGBA test image:
    // pixel 0: pure white paper (255, 255, 255, 255) -> dark charcoal (~#111114 + 9% white)
    // pixel 1: dark blue ink (0, 40, 120, 128) -> light zinc + 9% blue tint, alpha=128 preserved
    const raw = Buffer.from([255, 255, 255, 255, 0, 40, 120, 128])
    const inputPng = await sharp(raw, { raw: { width: 2, height: 1, channels: 4 } })
      .png()
      .toBuffer()

    const darkPng = await darkenTopo(inputPng, "png")
    assert.equal(imageFormat(darkPng), "png")

    const { data, info } = await sharp(darkPng).raw().toBuffer({ resolveWithObject: true })
    assert.equal(info.width, 2)
    assert.equal(info.height, 1)
    assert.equal(info.channels, 4)

    // White paper -> dark: 0x11*0.91 + 255*0.09 = 15.47 + 22.95 = 38.42 -> ~38
    assert.ok((data[0] ?? 255) >= 35 && (data[0] ?? 255) <= 42, `expected dark r, got ${data[0]}`)
    assert.ok((data[1] ?? 255) >= 35 && (data[1] ?? 255) <= 42, `expected dark g, got ${data[1]}`)
    assert.ok((data[2] ?? 255) >= 38 && (data[2] ?? 255) <= 45, `expected dark b, got ${data[2]}`)
    assert.equal(data[3], 255)

    // Dark ink -> bright zinc with subtle blue bias and exact alpha 128 preserved
    assert.ok((data[4] ?? 0) > 150, `expected bright ink r, got ${data[4]}`)
    assert.ok((data[6] ?? 0) > (data[4] ?? 0), "expected subtle blue tint from 9% source blend")
    assert.equal(data[7], 128)
  })

  it("darkens JPEG tiles and emits valid JPEG output", async () => {
    const raw = Buffer.from([250, 250, 250, 10, 10, 10, 120, 180, 220, 200, 100, 50])
    const inputJpg = await sharp(raw, { raw: { width: 2, height: 2, channels: 3 } })
      .jpeg({ quality: 95 })
      .toBuffer()

    const darkJpg = await darkenTopo(inputJpg, "jpg")
    assert.equal(imageFormat(darkJpg), "jpg")
    const meta = await sharp(darkJpg).metadata()
    assert.equal(meta.format, "jpeg")
    assert.equal(meta.width, 2)
    assert.equal(meta.height, 2)
  })
})

describe("Effect Schema API contract decoding", () => {
  it("decodes valid /map/api/tracks snapshots and rejects invalid payloads", () => {
    const valid = new HttpResult(
      200,
      { "content-type": "application/json" },
      Buffer.from(
        JSON.stringify({
          tiles: null,
          basemap: null,
          tracks: [
            {
              id: "t1",
              uid: "atlas-west",
              label: "ATLAS NW",
              cotType: "a-f-G",
              channels: ["ops"],
              latitude: 35.007,
              longitude: -110.01,
              updatedAt: 1700000000,
              staleAt: 1700003600,
              receivedAt: 1700000000,
              current: true
            }
          ],
          channels: ["ops"],
          isAdmin: false
        })
      )
    )
    const snapshot = valid.decode(Snapshot)
    assert.equal(snapshot.tracks.length, 1)
    assert.equal(snapshot.tracks[0]?.label, "ATLAS NW")

    const invalid = new HttpResult(
      200,
      { "content-type": "application/json" },
      Buffer.from(JSON.stringify({ tiles: null, basemap: null, tracks: [{ id: 123 }] }))
    )
    assert.throws(() => invalid.decode(Snapshot))

    const created = new HttpResult(
      201,
      { "content-type": "application/json" },
      Buffer.from(JSON.stringify({ uid: "rt-map-object-1", expiresAt: 1700003600 }))
    ).decode(SharedObjectCreated)
    assert.equal(created.uid, "rt-map-object-1")
  })
})

describe("UI contracts & expectLiveStatus alignment", () => {
  function fakePage(attrs: Record<string, string | null>, text: string): Page {
    const locator = {
      async waitFor() {},
      async getAttribute(name: string) {
        return attrs[name] ?? null
      },
      async innerText() {
        return text
      }
    } as unknown as Locator

    return {
      locator(selector: string) {
        assert.equal(selector, LINK_STATUS_LIVE_SELECTOR)
        return locator
      }
    } as unknown as Page
  }

  it("matches shared ui_contracts constants and accepts Live · SSE / Live · Polling", async () => {
    assert.deepEqual(LIVE_STATUS_LABELS, [
      formatConnectionStatus("live", "sse"),
      formatConnectionStatus("live", "polling")
    ])
    assert.equal(PANEL_LABELS.objects, "Shared objects")
    assert.equal(MAP_ROUTES.objects, "/map/api/objects")

    await expectLiveStatus(
      fakePage({ [LINK_STATUS_ATTR]: "live", [LINK_TRANSPORT_ATTR]: "sse" }, "Live · SSE"),
      { transport: "sse" }
    )
    await expectLiveStatus(
      fakePage({ [LINK_STATUS_ATTR]: "live", [LINK_TRANSPORT_ATTR]: "polling" }, "Live · Polling"),
      { transport: "polling" }
    )
    await expectLiveStatus(
      fakePage({ [LINK_STATUS_ATTR]: "live", [LINK_TRANSPORT_ATTR]: "sse" }, "Live · SSE")
    )
  })

  it("rejects legacy 'Connected' text, wrong data-status, and mismatched transport", async () => {
    await assert.rejects(() =>
      expectLiveStatus(
        fakePage({ [LINK_STATUS_ATTR]: "live", [LINK_TRANSPORT_ATTR]: "sse" }, "Connected")
      )
    )
    await assert.rejects(() =>
      expectLiveStatus(
        fakePage(
          { [LINK_STATUS_ATTR]: "reconnecting", [LINK_TRANSPORT_ATTR]: "sse" },
          "Live · SSE"
        )
      )
    )
    await assert.rejects(() =>
      expectLiveStatus(
        fakePage({ [LINK_STATUS_ATTR]: "live", [LINK_TRANSPORT_ATTR]: "polling" }, "Live · Polling"),
        { transport: "sse" }
      )
    )
  })
})

describe("Lifecycle and error-handling guards", () => {
  it("refuses to reuse an existing <out>.partial staging directory", async () => {
    const tmpRoot = await fsp.mkdtemp(path.join(os.tmpdir(), "rt-48-staging-test-"))
    try {
      const outDir = path.join(tmpRoot, "tiles")
      const partialDir = `${outDir}.partial`
      await fsp.mkdir(partialDir)
      await fsp.writeFile(path.join(partialDir, "sentinel.txt"), "keep", "utf8")

      const code = await prepareBasemapMain([
        "--bounds=-110.025,34.975,-109.965,35.028",
        "--min-zoom",
        "11",
        "--max-zoom",
        "11",
        "--name",
        "Test Basemap",
        "--out",
        outDir
      ])
      assert.equal(code, 2)
      assert.equal(await fsp.readFile(path.join(partialDir, "sentinel.txt"), "utf8"), "keep")
    } finally {
      await fsp.rm(tmpRoot, { recursive: true, force: true })
    }
  })

  it("cleans up socket listeners when CotConnection.heartbeatDrain write fails", async () => {
    const asyncFailSocket = Object.assign(new EventEmitter(), {
      write(_data: Buffer, cb?: (err?: Error | null) => void) {
        queueMicrotask(() => cb?.(new Error("EPIPE")))
        return false
      }
    })
    const conn1 = new CotConnection(asyncFailSocket as unknown as tls.TLSSocket)
    // Idle error listener stays attached until close() so unexpected resets do not throw unhandled errors.
    assert.equal(asyncFailSocket.listenerCount("error"), 1)
    await assert.rejects(() => conn1.heartbeatDrain("ping-1", 5000), /EPIPE/)
    assert.equal(asyncFailSocket.listenerCount("data"), 0)
    assert.equal(asyncFailSocket.listenerCount("error"), 1)
    assert.equal(asyncFailSocket.listenerCount("close"), 0)
    assert.doesNotThrow(() => asyncFailSocket.emit("error", new Error("ECONNRESET")))

    const syncThrowSocket = Object.assign(new EventEmitter(), {
      write() {
        throw new Error("socket destroyed")
      }
    })
    const conn2 = new CotConnection(syncThrowSocket as unknown as tls.TLSSocket)
    await assert.rejects(() => conn2.heartbeatDrain("ping-2", 5000), /socket destroyed/)
    assert.equal(syncThrowSocket.listenerCount("data"), 0)
    assert.equal(syncThrowSocket.listenerCount("error"), 1)
    assert.equal(syncThrowSocket.listenerCount("close"), 0)
  })

  it("pauses socket between CotConnection.heartbeatDrain calls so intervening frames are preserved", async () => {
    const stream = new PassThrough()
    const conn = new CotConnection(stream as unknown as tls.TLSSocket)
    const first = await conn.heartbeatDrain("hb-1", 2000)
    assert.match(first, /uid="hb-1"/)
    assert.equal(stream.readableFlowing, false)

    // Intervening broadcast arrives while no heartbeatDrain is active
    stream.write('<event version="2.0" uid="chat-1" type="b-t-f"><detail/></event>')
    await new Promise((r) => setTimeout(r, 20))

    const second = await conn.heartbeatDrain("hb-2", 2000)
    assert.match(second, /uid="chat-1"/)
    assert.match(second, /uid="hb-2"/)
    assert.equal(stream.readableFlowing, false)
  })

  it("cleans up streamSseResponse listeners on upstream close and downstream error", async () => {
    const makePair = () => {
      let upstreamDestroyed = false
      let downstreamEnded = false
      const upstream = Object.assign(new EventEmitter(), {
        statusCode: 200,
        headers: { "content-type": "text/event-stream" },
        destroy() {
          upstreamDestroyed = true
        }
      })
      const downstream = Object.assign(new EventEmitter(), {
        writableEnded: false,
        destroyed: false,
        writeHead() {},
        flushHeaders() {},
        write() {
          return true
        },
        end() {
          downstreamEnded = true
          this.writableEnded = true
        }
      })
      return {
        upstream,
        downstream,
        isUpstreamDestroyed: () => upstreamDestroyed,
        isDownstreamEnded: () => downstreamEnded
      }
    }

    // Case 1: upstream emits "close" without "end"
    const p1 = makePair()
    const done1 = streamSseResponse(
      p1.upstream as unknown as IncomingMessage,
      p1.downstream as unknown as ServerResponse
    )
    p1.upstream.emit("close")
    await done1
    assert.equal(p1.isDownstreamEnded(), true)
    assert.equal(p1.upstream.listenerCount("data"), 0)
    assert.equal(p1.upstream.listenerCount("end"), 0)
    assert.equal(p1.upstream.listenerCount("close"), 0)
    assert.equal(p1.upstream.listenerCount("error"), 0)
    assert.equal(p1.downstream.listenerCount("close"), 0)
    assert.equal(p1.downstream.listenerCount("error"), 0)

    // Case 2: downstream emits "error"
    const p2 = makePair()
    const done2 = streamSseResponse(
      p2.upstream as unknown as IncomingMessage,
      p2.downstream as unknown as ServerResponse
    )
    p2.downstream.emit("error", new Error("ECONNRESET"))
    await done2
    assert.equal(p2.isUpstreamDestroyed(), true)
    assert.equal(p2.upstream.listenerCount("data"), 0)
    assert.equal(p2.upstream.listenerCount("end"), 0)
    assert.equal(p2.upstream.listenerCount("close"), 0)
    assert.equal(p2.upstream.listenerCount("error"), 0)
    assert.equal(p2.downstream.listenerCount("close"), 0)
    assert.equal(p2.downstream.listenerCount("error"), 0)
  })
})

describe("E2E binary, SQLite MBTiles, ZIP, and CoT stream helpers", () => {
  it("builds valid PNGs and round-trips ZIP archives (stored & deflated)", () => {
    const png = makeSolidPng(4, 4, [24, 30, 38])
    assert.equal(imageFormat(png), "png")

    const zipBuf = buildZipBuffer([
      ["manifest/manifest.xml", "<MissionPackageManifest/>"],
      ["prefs/field.pref", Buffer.from("<preferences/>", "utf8")]
    ])
    const entries = readZipEntries(zipBuf)
    assert.deepEqual([...entries.keys()], ["manifest/manifest.xml", "prefs/field.pref"])
    assert.equal(entries.get("manifest/manifest.xml")?.toString("utf8"), "<MissionPackageManifest/>")
    assert.equal(entries.get("prefs/field.pref")?.toString("utf8"), "<preferences/>")
  })

  it("writes raster and vector MBTiles fixtures with node:sqlite", async () => {
    const tmpDir = await fsp.mkdtemp(path.join(os.tmpdir(), "rt-49-mbtiles-test-"))
    try {
      const rasterPath = path.join(tmpDir, "raster.mbtiles")
      const sample = writeRasterMbtiles(rasterPath)
      assert.equal(sample.z, 12)
      assert.ok(sample.x > 0 && sample.y > 0)
      assert.deepEqual(lonLatToXyz(-110.02, 35.02, 12), { x: 796, y: 1622 })

      const vectorPath = path.join(tmpDir, "vector.mbtiles")
      const gz = writeVectorMbtiles(vectorPath)
      assert.equal(gz[0], 0x1f)
      assert.equal(gz[1], 0x8b)
    } finally {
      await fsp.rm(tmpDir, { recursive: true, force: true })
    }
  })

  it("parses CoT events and records split/concatenated frames in CotStream", async () => {
    const pointXml =
      '<event version="2.0" uid="rt-point-1" type="b-m-p-s-m" ' +
      'time="2026-12-23T12:00:00.000Z" start="2026-12-23T12:00:00.000Z" ' +
      'stale="2026-12-23T13:00:00.000Z" how="h-e">' +
      '<point lat="35.001000" lon="-109.992000" hae="0" ce="10" le="10"/>' +
      '<detail><contact callsign="RALLY &amp; GO"/><color argb="-16776961"/>' +
      '<usericon iconsetpath="COT_MAPPING_SPOTMAP/b-m-p-s-m/-16776961"/></detail></event>'
    const deleteXml =
      '<event version="2.0" uid="rt-point-1-delete" type="t-x-d-d" ' +
      'time="2026-12-23T12:05:00.000Z" start="2026-12-23T12:05:00.000Z" ' +
      'stale="2026-12-23T12:10:00.000Z" how="h-e">' +
      '<point lat="0" lon="0" hae="0" ce="0" le="0"/>' +
      '<detail><link uid="rt-point-1" relation="none" type="b-m-p-s-m"/><__forcedelete/></detail></event>'

    const parsed = parseCotEvent(Buffer.from(pointXml, "utf8"))
    assert.equal(parsed.uid, "rt-point-1")
    assert.equal(parsed.callsign, "RALLY & GO")
    assert.equal(parsed.color, -16776961)
    assert.equal(parsed.icon, "COT_MAPPING_SPOTMAP/b-m-p-s-m/-16776961")
    assert.equal(parsed.lat, 35.001)
    assert.equal(parsed.lon, -109.992)

    const fakeSocket = Object.assign(new EventEmitter(), {
      destroyed: false,
      end() {
        fakeSocket.destroyed = true
        fakeSocket.emit("close")
      },
      destroy() {
        fakeSocket.destroyed = true
      }
    })
    await using stream = new CotStream("viewer", fakeSocket as unknown as tls.TLSSocket)
    const combined = Buffer.from(pointXml + deleteXml, "utf8")
    fakeSocket.emit("data", combined.subarray(0, 80))
    fakeSocket.emit("data", combined.subarray(80))

    await stream.wait((s) => s.points().length === 1 && s.removals().length === 1, 1000)
    assert.equal(stream.frame("rt-point-1")?.callsign, "RALLY & GO")
    assert.deepEqual(stream.removals(), ["rt-point-1"])
    assert.equal(stream.frame("rt-point-1-delete")?.hasForceDelete, true)
  })

  it("allocates a free loopback port and checks non-live connection statuses", async () => {
    const port = await freePort()
    assert.ok(Number.isInteger(port) && port > 0)

    const makeMockPage = (statusAttr: string, text: string): Page => {
      const loc = {
        async isVisible() {
          return true
        },
        async getAttribute(name: string) {
          return name === LINK_STATUS_ATTR ? statusAttr : null
        },
        async innerText() {
          return text
        }
      } as unknown as Locator
      return {
        locator(selector: string) {
          assert.equal(selector, LINK_STATUS_SELECTOR)
          return loc
        }
      } as unknown as Page
    }

    assert.equal(
      await expectConnectionStatus(makeMockPage("reconnecting", "Reconnecting"), "reconnecting"),
      "Reconnecting"
    )
    assert.equal(
      await expectConnectionStatus(makeMockPage("denied", "Access denied"), "denied"),
      "Access denied"
    )
  })
})
