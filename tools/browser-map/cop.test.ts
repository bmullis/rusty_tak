import { describe, it } from "node:test"
import assert from "node:assert/strict"
import {
  buildRangeRingPolygon,
  destinationPoint,
  distanceAndBearing,
  formatRangeRadius,
  formatZuluDtg,
  formatZuluTime,
  latLonToMgrs,
  measurePolyline,
  parseRangeRadii
} from "./mgrs.ts"
import { computePlaybackFrame } from "./playback.ts"
import { formatRetentionSummary, isSameOriginBrowserPlayable } from "./video_preview.ts"
import {
  SSE_BACKOFF_INITIAL_MS,
  SSE_BACKOFF_MAX_MS,
  formatConnectionStatus,
  sseBackoffDelayMs
} from "./sse_state.ts"
import {
  HEADING_MIN_SPEED_MPS,
  LOW_BATTERY_THRESHOLD_PCT,
  formatBattery,
  formatCourse,
  formatSpeed,
  hasMovingHeading,
  isLowBattery,
  normalizeCourseDeg,
  parseAnchorCoords,
  projectWatchlist,
  renderHeadingIndicator
} from "./telemetry.ts"
import {
  GEOFENCE_MAX_VERTICES,
  GEOFENCE_MIN_VERTICES,
  buildGeofenceGeoJson,
  formatGeofenceAffiliation,
  formatTransitionLabel,
  formatTriggerMode,
  polygonCentroid,
  unacknowledgedBreaches
} from "./geofence.ts"
import {
  AFFILIATION_COLORS,
  MIL_STD_THEME,
  classifyCotAffiliation,
  classifyCotDomain,
  createMilStdCotRenderer,
  defaultCotSymbolRenderer,
  describeCotSymbol,
  getCotSymbolRenderer,
  milStdCotSymbolRenderer,
  renderCotSymbol,
  setCotSymbolRenderer
} from "./cot_symbol.ts"

describe("latLonToMgrs", () => {
  it("matches known WGS84 reference vectors", () => {
    // Synthetic exercise site verified on Pixel 9 ATAK-CIV 5.5.1.8 (docs/backlog.md)
    assert.equal(latLonToMgrs(35.003, -109.992, 5), "12S WD 91979 73839")
    assert.equal(latLonToMgrs(35.003, -109.992, 4), "12S WD 9197 7383")
    assert.equal(latLonToMgrs(35.003, -109.992, 3), "12S WD 919 738")
    assert.equal(latLonToMgrs(35.003, -109.992, 1), "12S WD 9 7")

    // Equator / Prime Meridian (Zone 31N, 166021 E, 00000 N -> AA square)
    assert.equal(latLonToMgrs(0, 0, 5), "31N AA 66021 00000")

    // Southern hemisphere (Sydney Opera House, WGS84 UTM 56H 334900E 6252288N)
    assert.equal(latLonToMgrs(-33.8568, 151.2153, 5), "56H LH 34900 52288")

    // Southern hemisphere west (Buenos Aires, Zone 21H)
    const buenosAires = latLonToMgrs(-34.6037, -58.3816, 5)
    assert.match(buenosAires, /^21H UB \d{5} \d{5}$/, buenosAires)
  })

  it("handles Norway 32V and Svalbard 31X/33X/35X/37X zone exceptions", () => {
    // Bergen, Norway (60.3913 N, 5.3221 E) sits inside 3E..6E but belongs to widened 32V
    const bergen = latLonToMgrs(60.3913, 5.3221, 5)
    assert.ok(bergen.startsWith("32V "), `expected 32V for Bergen, got ${bergen}`)

    // Svalbard zone exceptions (72N..84N)
    assert.ok(latLonToMgrs(78.2232, 7.5, 5).startsWith("31X "), "0E..9E -> 31X")
    assert.ok(latLonToMgrs(78.2232, 15.6267, 5).startsWith("33X "), "9E..21E -> 33X (Longyearbyen)")
    assert.ok(latLonToMgrs(78.2232, 25.0, 5).startsWith("35X "), "21E..33E -> 35X")
    assert.ok(latLonToMgrs(78.2232, 36.0, 5).startsWith("37X "), "33E..42E -> 37X")
  })

  it("returns safe fallbacks outside UTM bounds or for non-finite inputs", () => {
    assert.equal(latLonToMgrs(85.0, 10.0), "UPS N (polar)")
    assert.equal(latLonToMgrs(-81.5, 10.0), "UPS S (polar)")
    assert.equal(latLonToMgrs(Number.NaN, 0), "INVALID")
    assert.equal(latLonToMgrs(35, Number.POSITIVE_INFINITY), "INVALID")
    assert.equal(latLonToMgrs(95, 0), "INVALID")
    assert.equal(latLonToMgrs(0, -181), "INVALID")
  })
})

describe("formatZuluDtg & formatZuluTime", () => {
  it("formats UTC dates as DDHHMMZ MON YY and HH:MM:SSZ", () => {
    assert.equal(formatZuluDtg(new Date("2026-12-20T13:05:42Z")), "201305Z DEC 26")
    assert.equal(formatZuluDtg(new Date("2026-01-03T00:00:00Z")), "030000Z JAN 26")
    assert.equal(formatZuluDtg(new Date("2030-07-09T23:59:59Z")), "092359Z JUL 30")
    assert.equal(formatZuluDtg(new Date(Number.NaN)), "-- ----Z --- --")

    assert.equal(formatZuluTime(new Date("2026-12-20T13:05:42Z")), "13:05:42Z")
    assert.equal(formatZuluTime(new Date("2026-01-03T00:00:00Z")), "00:00:00Z")
    assert.equal(formatZuluTime(new Date(Number.NaN)), "--:--:--Z")
  })
})

describe("distanceAndBearing & measurePolyline", () => {
  it("computes cardinal bearings, NATO 6400 mils, and wrap-around", () => {
    // Due North (~1 degree latitude = ~111.195 km, 0 deg, 0 mils)
    const north = distanceAndBearing(0, 0, 1, 0)
    assert.ok(Math.abs(north.meters - 111195.08) < 5, `meters=${north.meters}`)
    assert.ok(Math.abs(north.kilometers - 111.195) < 0.01)
    assert.ok(Math.abs(north.nauticalMiles - 60.04) < 0.1)
    assert.equal(Math.round(north.degrees), 0)
    assert.equal(north.natoMils, 0)

    // Due East at equator (90 deg, 1600 mils)
    const east = distanceAndBearing(0, 0, 0, 1)
    assert.equal(Math.round(east.degrees), 90)
    assert.equal(east.natoMils, 1600)

    // Due South (180 deg, 3200 mils)
    const south = distanceAndBearing(1, 0, 0, 0)
    assert.equal(Math.round(south.degrees), 180)
    assert.equal(south.natoMils, 3200)

    // Due West (270 deg, 4800 mils)
    const west = distanceAndBearing(0, 1, 0, 0)
    assert.equal(Math.round(west.degrees), 270)
    assert.equal(west.natoMils, 4800)

    // Very slightly west of North wraps cleanly below 360 deg / 6400 mils (never returns 6400)
    const nearNorth = distanceAndBearing(35.0, -110.0, 36.0, -110.00001)
    assert.ok(nearNorth.degrees >= 0 && nearNorth.degrees < 360)
    assert.ok(nearNorth.natoMils >= 0 && nearNorth.natoMils < 6400)
    assert.equal(nearNorth.natoMils, 0)

    // Coincident points return zero
    const zero = distanceAndBearing(35.003, -109.992, 35.003, -109.992)
    assert.deepEqual(zero, { meters: 0, kilometers: 0, nauticalMiles: 0, degrees: 0, natoMils: 0 })
  })

  it("accumulates multi-leg polylines accurately", () => {
    const poly = measurePolyline([
      { latitude: 0, longitude: 0 },
      { latitude: 0, longitude: 1 },
      { latitude: 1, longitude: 1 }
    ])
    assert.equal(poly.legCount, 2)
    assert.ok(Math.abs(poly.totalKilometers - 222.39) < 0.05)
    assert.ok(poly.lastLeg !== null)
    assert.equal(Math.round(poly.lastLeg.degrees), 0)
    assert.equal(poly.lastLeg.natoMils, 0)
  })
})

describe("cot_symbol classification & pluggable renderer", () => {
  type FakeNode = FakeElement | { readonly nodeType: 3; readonly textContent: string }
  interface FakeElement {
    readonly nodeType: 1
    readonly tagName: string
    readonly attrs: Map<string, string>
    readonly children: FakeNode[]
    textContent: string
    setAttribute(k: string, v: string): void
    getAttribute(k: string): string | null
    appendChild(child: FakeNode): FakeNode
  }

  function makeFakeDocument() {
    const makeEl = (tag: string): FakeElement => {
      const attrs = new Map<string, string>()
      const children: FakeNode[] = []
      return {
        nodeType: 1,
        tagName: tag,
        attrs,
        children,
        textContent: "",
        setAttribute(k: string, v: string) { attrs.set(k, v) },
        getAttribute(k: string) { return attrs.get(k) ?? null },
        appendChild(child: FakeNode) { children.push(child); return child }
      }
    }
    const doc = {
      createElementNS(ns: string, tag: string) {
        assert.equal(ns, "http://www.w3.org/2000/svg")
        return makeEl(tag)
      },
      createTextNode(text: string) {
        return { nodeType: 3 as const, textContent: text }
      }
    } as unknown as Document
    return { doc }
  }

  function findElements(root: FakeElement, predicate: (el: FakeElement) => boolean): FakeElement[] {
    const out: FakeElement[] = []
    if (predicate(root)) out.push(root)
    for (const child of root.children) {
      if (child.nodeType === 1) {
        out.push(...findElements(child, predicate))
      }
    }
    return out
  }

  it("classifies CoT affiliations and domains", () => {
    assert.equal(classifyCotAffiliation("a-f-G-U-C"), "friendly")
    assert.equal(classifyCotAffiliation("a-h-A-M-F"), "hostile")
    assert.equal(classifyCotAffiliation("a-n-S-X"), "neutral")
    assert.equal(classifyCotAffiliation("a-u-U-S"), "unknown")
    assert.equal(classifyCotAffiliation("a-p-G"), "other")
    assert.equal(classifyCotAffiliation("b-m-p-s-m"), "other")
    assert.equal(classifyCotAffiliation(""), "other")

    assert.equal(classifyCotDomain("a-f-A-M-F"), "air")
    assert.equal(classifyCotDomain("a-f-G"), "ground")
    assert.equal(classifyCotDomain("a-f-G-E-V"), "ground")
    assert.equal(classifyCotDomain("a-f-G-U-C"), "unit")
    assert.equal(classifyCotDomain("a-n-S-X"), "sea")
    assert.equal(classifyCotDomain("a-h-U-S"), "subsurface")
    assert.equal(classifyCotDomain("a-u-X"), "other")
    assert.equal(classifyCotDomain("b-m-p-s-m"), "other")
    assert.equal(AFFILIATION_COLORS.friendly, "#4ea1ff")
  })

  it("wires @mil-std-icons/core as the active default renderer with low-light theme and SIDC resolution", () => {
    assert.equal(getCotSymbolRenderer(), milStdCotSymbolRenderer)
    assert.equal(MIL_STD_THEME, "low-light")

    const { doc } = makeFakeDocument()

    const cases = [
      {
        cot: "a-f-G-U-C-I",
        sidc: "10031000001211000000",
        affiliation: "friendly",
        domain: "unit",
        label: "Friendly Infantry Unit",
        frameFill: "#2B5B70",
        frameStroke: "#8ECAE6"
      },
      {
        cot: "a-h-A-M-F-Q",
        sidc: "10060100001103000000",
        affiliation: "hostile",
        domain: "air",
        label: "Hostile Unmanned Aircraft",
        frameFill: "#6E2F34",
        frameStroke: "#E5989B"
      },
      {
        cot: "a-n-S",
        sidc: "10043000000000000000",
        affiliation: "neutral",
        domain: "sea",
        label: "Neutral Sea Surface Track",
        frameFill: "#2E5C45",
        frameStroke: "#8FD6B0"
      },
      {
        cot: "a-u-G",
        sidc: "10011000000000000000",
        affiliation: "unknown",
        domain: "ground",
        label: "Unknown Land Unit",
        frameFill: "#635929",
        frameStroke: "#E2D38B"
      }
    ] as const

    for (const tc of cases) {
      assert.equal(milStdCotSymbolRenderer.describe?.(tc.cot), tc.label)

      const svg = renderCotSymbol(tc.cot, { document: doc, size: 28 }) as unknown as FakeElement
      assert.equal(svg.tagName, "svg")
      assert.equal(svg.getAttribute("width"), "28")
      assert.equal(svg.getAttribute("height"), "28")
      assert.equal(svg.getAttribute("role"), "img")
      assert.equal(svg.getAttribute("aria-label"), tc.label)
      assert.equal(svg.getAttribute("data-renderer"), "mil-std-icons")
      assert.equal(svg.getAttribute("data-theme"), "low-light")
      assert.equal(svg.getAttribute("data-sidc"), tc.sidc)
      assert.equal(svg.getAttribute("data-affiliation"), tc.affiliation)
      assert.equal(svg.getAttribute("data-domain"), tc.domain)
      assert.equal(svg.getAttribute("data-cot-affiliation"), tc.affiliation)
      assert.equal(svg.getAttribute("data-cot-domain"), tc.domain)
      assert.equal(svg.getAttribute("data-stale"), "false")
      const cls = svg.getAttribute("class") ?? ""
      assert.ok(cls.includes("cot-symbol"), cls)
      assert.ok(cls.includes("cot-symbol-svg"), cls)
      assert.ok(!cls.includes("is-stale"), cls)
      assert.ok(!cls.includes("is-selected"), cls)

      // Verify low-light palette fills and strokes were applied via createElementNS (zero innerHTML)
      const frameEls = findElements(svg, (el) => {
        const layer = el.getAttribute("data-layer")
        return layer === "frame" || layer === "frame-fill" || layer === "frame-stroke"
      })
      assert.ok(frameEls.length >= 1, `expected frame layer for ${tc.cot}`)
      assert.ok(frameEls.some((el) => el.getAttribute("fill") === tc.frameFill), `expected fill ${tc.frameFill}`)
      assert.ok(frameEls.some((el) => el.getAttribute("stroke") === tc.frameStroke), `expected stroke ${tc.frameStroke}`)
    }
  })

  it("applies stale, selected, decorative, and accessible describe() states cleanly", () => {
    const { doc } = makeFakeDocument()

    assert.equal(
      milStdCotSymbolRenderer.describe?.("a-f-G-U-C-I", { label: "ALPHA-1", stale: true }),
      "Friendly Infantry Unit (ALPHA-1) stale"
    )
    assert.equal(
      milStdCotSymbolRenderer.describe?.("x-unknown", { stale: true }),
      "Other track stale"
    )

    const staleSelected = renderCotSymbol("a-h-A-M-F-Q", {
      document: doc,
      size: 24,
      stale: true,
      selected: true,
      decorative: true
    }) as unknown as FakeElement

    assert.equal(staleSelected.getAttribute("aria-hidden"), "true")
    assert.equal(staleSelected.getAttribute("aria-label"), null)
    assert.equal(staleSelected.getAttribute("role"), null)
    assert.equal(staleSelected.getAttribute("data-stale"), "true")
    const cls = staleSelected.getAttribute("class") ?? ""
    assert.ok(cls.includes("is-stale") && cls.includes("cot-stale"), cls)
    assert.ok(cls.includes("is-selected") && cls.includes("cot-selected"), cls)

    // Decorative mode must omit <title>, while stale adds dashed frame + stale badge and selection relies on CSS without a bounding-box rect
    assert.equal(findElements(staleSelected, (el) => el.tagName === "title").length, 0)
    const dashedFrames = findElements(
      staleSelected,
      (el) => (el.getAttribute("data-layer") === "frame" || el.getAttribute("data-layer") === "frame-stroke") &&
        Boolean(el.getAttribute("stroke-dasharray"))
    )
    assert.ok(dashedFrames.length >= 1)
    assert.equal(findElements(staleSelected, (el) => el.getAttribute("data-layer") === "selection-ring").length, 0)
    assert.equal(findElements(staleSelected, (el) => el.getAttribute("data-layer") === "stale-badge").length, 1)

    // Selected MIL-STD-2525 diamond sets .is-selected on root <svg> without injecting a square selection-ring <rect>
    const selectedHostile = milStdCotSymbolRenderer.render("a-h-G-U-C", {
      document: doc,
      selected: true
    }) as unknown as FakeElement
    const hostileCls = selectedHostile.getAttribute("class") ?? ""
    assert.ok(hostileCls.includes("is-selected"), hostileCls)
    assert.equal(
      findElements(selectedHostile, (el) => el.getAttribute("data-layer") === "selection-ring").length,
      0
    )
  })

  it("falls back gracefully to the built-in renderer for unknown, malformed, or unmapped CoT types", () => {
    const { doc } = makeFakeDocument()

    assert.equal(describeCotSymbol("a-f-A-M-F"), "Friendly Air track")
    assert.equal(describeCotSymbol("a-h-G-U-C", { stale: true }), "Hostile Unit track stale")
    assert.equal(describeCotSymbol("b-m-p-s-m"), "Other track")

    for (const unknownCot of ["", "x-unknown", "b-x-custom", "<script>alert(1)</script>"]) {
      const svg = renderCotSymbol(unknownCot, { document: doc, size: 22 }) as unknown as FakeElement
      assert.equal(svg.tagName, "svg")
      assert.equal(svg.getAttribute("data-renderer"), "fallback")
      assert.equal(svg.getAttribute("width"), "22")
      assert.equal(svg.getAttribute("height"), "22")
      assert.equal(svg.getAttribute("data-cot-affiliation"), "other")
      assert.equal(svg.getAttribute("data-cot-domain"), "other")
      assert.equal(svg.getAttribute("aria-label"), "Other track")
      assert.ok(svg.children.length >= 2)
    }

    // Built-in fallback renderer directly still renders zero-dependency SVG
    const fallbackFriendly = defaultCotSymbolRenderer.render("a-f-A-M-F", { document: doc, size: 28 }) as unknown as FakeElement
    assert.equal(fallbackFriendly.getAttribute("data-renderer"), "fallback")
    assert.equal(fallbackFriendly.getAttribute("aria-label"), "Friendly Air track")
    assert.equal((fallbackFriendly.children[0] as FakeElement).tagName, "rect")
    assert.equal((fallbackFriendly.children[0] as FakeElement).getAttribute("stroke"), "#4ea1ff")

    // Custom MIL-STD renderer factory supports theme override and still falls back safely
    const highContrast = createMilStdCotRenderer(defaultCotSymbolRenderer, { theme: "high-contrast" })
    const hcSvg = highContrast.render("a-f-G-U-C-I", { document: doc, size: 28 }) as unknown as FakeElement
    assert.equal(hcSvg.getAttribute("data-theme"), "high-contrast")

    // Verify pluggable renderer seam
    const original = getCotSymbolRenderer()
    let calledWith = ""
    setCotSymbolRenderer({
      render(cotType, opts) {
        calledWith = cotType
        return defaultCotSymbolRenderer.render(cotType, opts)
      }
    })
    try {
      renderCotSymbol("a-n-S", { document: doc })
      assert.equal(calledWith, "a-n-S")
    } finally {
      setCotSymbolRenderer(original)
    }
  })
})

describe("destinationPoint, buildRangeRingPolygon & radii parsing", () => {
  it("round-trips destinationPoint against distanceAndBearing on cardinal headings", () => {
    const originLat = 35.003
    const originLon = -109.992
    for (const [bearing, distance] of [
      [0, 500],
      [90, 1000],
      [180, 5000],
      [270, 2500],
      [45, 10000]
    ] as const) {
      const dest = destinationPoint(originLat, originLon, distance, bearing)
      const measured = distanceAndBearing(originLat, originLon, dest.latitude, dest.longitude)
      assert.ok(
        Math.abs(measured.meters - distance) < 1.0,
        `bearing=${bearing} expected=${distance} got=${measured.meters}`
      )
      const deltaDeg = Math.abs(((measured.degrees - bearing + 540) % 360) - 180)
      assert.ok(deltaDeg < 0.05, `bearing=${bearing} got=${measured.degrees}`)
    }

    // Zero or negative distance returns start point unchanged
    assert.deepEqual(destinationPoint(35, -110, 0, 90), { latitude: 35, longitude: -110 })
    assert.deepEqual(destinationPoint(35, -110, -100, 90), { latitude: 35, longitude: -110 })
  })

  it("builds a closed geodesic range ring polygon with uniform radius", () => {
    const centerLat = 35.003
    const centerLon = -109.992
    const ring = buildRangeRingPolygon(centerLat, centerLon, 1000, 64)
    assert.equal(ring.length, 65)
    assert.deepEqual(ring[0], ring[ring.length - 1])
    for (const [lon, lat] of ring) {
      const d = distanceAndBearing(centerLat, centerLon, lat, lon).meters
      assert.ok(Math.abs(d - 1000) < 1.0, `ring vertex radius drift: ${d}`)
    }

    // Invalid inputs return empty ring
    assert.deepEqual(buildRangeRingPolygon(35, -110, 0), [])
    assert.deepEqual(buildRangeRingPolygon(35, -110, -50), [])
    assert.deepEqual(buildRangeRingPolygon(Number.NaN, -110, 500), [])
  })

  it("formats and parses range radii strings cleanly", () => {
    assert.equal(formatRangeRadius(500), "500 m")
    assert.equal(formatRangeRadius(1000), "1 km")
    assert.equal(formatRangeRadius(2500), "2.5 km")
    assert.equal(formatRangeRadius(5000), "5 km")

    assert.deepEqual(parseRangeRadii("500m, 1km, 5km"), [500, 1000, 5000])
    assert.deepEqual(parseRangeRadii("5km, 500 m, 1 km, 1000m"), [500, 1000, 5000])
    assert.deepEqual(parseRangeRadii("1nm, 2km"), [1852, 2000])
    assert.equal(parseRangeRadii(""), null)
    assert.equal(parseRangeRadii("0m"), null)
    assert.equal(parseRangeRadii("abc"), null)
    assert.equal(parseRangeRadii("100m,200m,300m,400m,500m,600m,700m"), null)
  })
})

describe("computePlaybackFrame", () => {
  it("replays track positions and trails up to cursorMs while respecting COP filters", () => {
    const t0 = 1_766_200_000_000
    const records = [
      {
        channel: "ops", uid: "u-1", callsign: "ALPHA-1", cotType: "a-f-G-U-C",
        lat: 35.001, lon: -109.995, hae: 100, recordedAtMs: t0, staleAtMs: t0 + 180_000
      },
      {
        channel: "ops", uid: "u-1", callsign: "ALPHA-1", cotType: "a-f-G-U-C",
        lat: 35.005, lon: -109.990, hae: 100, recordedAtMs: t0 + 30_000, staleAtMs: t0 + 210_000
      },
      {
        channel: "recon", uid: "u-2", callsign: "BANDIT-1", cotType: "a-h-A-M-F",
        lat: 35.020, lon: -109.970, hae: 500, recordedAtMs: t0 + 15_000, staleAtMs: t0 + 180_000
      }
    ]
    const allFilters = { query: "", channelFilter: "", affiliationFilter: "all" as const, freshnessFilter: "all" as const }

    // At t0: only ALPHA-1 at first point, no trail yet
    const frame0 = computePlaybackFrame(records, t0, allFilters)
    assert.equal(frame0.tracks.length, 1)
    assert.equal(frame0.tracks[0].latitude, 35.001)
    assert.equal(frame0.trails.length, 0)

    // At t0 + 30s: both ALPHA-1 (moved, with 2-pt trail) and BANDIT-1
    const frame1 = computePlaybackFrame(records, t0 + 30_000, allFilters)
    assert.equal(frame1.tracks.length, 2)
    assert.equal(frame1.trails.length, 1)
    assert.equal(frame1.trails[0].geometry.coordinates.length, 2)
    assert.equal(frame1.trails[0].properties.affiliation, "friendly")

    // Channel filter isolates recon
    const reconOnly = computePlaybackFrame(records, t0 + 30_000, { ...allFilters, channelFilter: "recon" })
    assert.equal(reconOnly.tracks.length, 1)
    assert.equal(reconOnly.tracks[0].label, "BANDIT-1")
    assert.equal(reconOnly.trails.length, 0)
  })
})

describe("isSameOriginBrowserPlayable & formatRetentionSummary", () => {
  it("allows only same-origin HTTP/HTTPS stream URLs without embedded credentials", () => {
    const origin = "https://localhost:8444"
    assert.equal(isSameOriginBrowserPlayable("https://localhost:8444/streams/cam1.mp4", origin), true)
    assert.equal(isSameOriginBrowserPlayable("https://localhost:8444/hls/index.m3u8", origin), true)

    // Cross-origin HTTP/HTTPS must be rejected to preserve strict CSP media-src 'self'
    assert.equal(isSameOriginBrowserPlayable("https://media.example.org/hls/index.m3u8", origin), false)
    assert.equal(isSameOriginBrowserPlayable("https://localhost:9999/hls/index.m3u8", origin), false)
    assert.equal(isSameOriginBrowserPlayable("http://localhost:8444/hls/index.m3u8", origin), false)

    // Non-browser stream schemes must route to external ATAK/VLC copy cue
    assert.equal(isSameOriginBrowserPlayable("rtsp://localhost:8554/live/cam1", origin), false)
    assert.equal(isSameOriginBrowserPlayable("rtsps://localhost:8322/live/cam1", origin), false)
    assert.equal(isSameOriginBrowserPlayable("srt://10.0.0.5:9000?streamid=cam1", origin), false)
    assert.equal(isSameOriginBrowserPlayable("rtmp://10.0.0.5/live/cam1", origin), false)
    assert.equal(isSameOriginBrowserPlayable("udp://239.0.0.1:5000", origin), false)

    // Credentials, root-only, or malformed URLs are rejected
    assert.equal(isSameOriginBrowserPlayable("https://user:pass@localhost:8444/live.mp4", origin), false)
    assert.equal(isSameOriginBrowserPlayable("https://localhost:8444/", origin), false)
    assert.equal(isSameOriginBrowserPlayable("javascript:alert(1)", origin), false)
    assert.equal(isSameOriginBrowserPlayable("", origin), false)
  })

  it("formats store retention hours and emergency max-age seconds concisely", () => {
    assert.equal(formatRetentionSummary(168, null), "168 h (7 d)")
    assert.equal(formatRetentionSummary(12, null), "12 h")
    assert.equal(formatRetentionSummary(null, 86400), "24 h (86,400 s)")
    assert.equal(formatRetentionSummary(null, 3600), "1 h (3,600 s)")
    assert.equal(formatRetentionSummary(null, 900), "900 s")
    assert.equal(formatRetentionSummary(null, null), "—")
  })
})

describe("sse_state backoff & connection status labels", () => {
  it("computes bounded exponential backoff delays for SSE retries", () => {
    assert.equal(sseBackoffDelayMs(-1), SSE_BACKOFF_INITIAL_MS)
    assert.equal(sseBackoffDelayMs(0), 1000)
    assert.equal(sseBackoffDelayMs(1), 2000)
    assert.equal(sseBackoffDelayMs(2), 4000)
    assert.equal(sseBackoffDelayMs(3), 8000)
    assert.equal(sseBackoffDelayMs(4), 16000)
    assert.equal(sseBackoffDelayMs(5), SSE_BACKOFF_MAX_MS)
    assert.equal(sseBackoffDelayMs(20), SSE_BACKOFF_MAX_MS)
    assert.equal(sseBackoffDelayMs(Number.NaN), SSE_BACKOFF_INITIAL_MS)
  })

  it("formats distinct Field Atlas connection status labels", () => {
    assert.equal(formatConnectionStatus("live", "sse"), "Live · SSE")
    assert.equal(formatConnectionStatus("live", "polling"), "Live · Polling")
    assert.equal(formatConnectionStatus("reconnecting", "sse"), "Reconnecting")
    assert.equal(formatConnectionStatus("reconnecting", "polling"), "Reconnecting")
    assert.equal(formatConnectionStatus("offline", "polling"), "Offline")
    assert.equal(formatConnectionStatus("denied", "polling"), "Access denied")
  })
})

describe("telemetry formatting, anchor parsing, heading SVG & watchlist projection", () => {
  it("formats speed, course (deg + 6400 NATO mils), battery, and low-battery states safely", () => {
    assert.equal(formatSpeed(0), "0.0 m/s · 0.0 km/h")
    assert.equal(formatSpeed(12.5), "12.5 m/s · 45.0 km/h")
    assert.equal(formatSpeed(5000), "5000.0 m/s · 18000.0 km/h")
    assert.equal(formatSpeed(-0.1), null)
    assert.equal(formatSpeed(5000.1), null)
    assert.equal(formatSpeed(Number.NaN), null)
    assert.equal(formatSpeed(undefined), null)

    assert.equal(normalizeCourseDeg(360), 0)
    assert.equal(normalizeCourseDeg(0), 0)
    assert.equal(normalizeCourseDeg(270.5), 270.5)
    assert.equal(normalizeCourseDeg(-1), null)
    assert.equal(normalizeCourseDeg(360.1), null)

    assert.equal(formatCourse(0), "000° (0000 mils)")
    assert.equal(formatCourse(90), "090° (1600 mils)")
    assert.equal(formatCourse(180), "180° (3200 mils)")
    assert.equal(formatCourse(270), "270° (4800 mils)")
    assert.equal(formatCourse(360), "000° (0000 mils)")
    assert.equal(formatCourse(359.9), "000° (6398 mils)")
    assert.equal(formatCourse(359.99), "000° (0000 mils)")
    assert.equal(formatCourse(-5), null)
    assert.equal(formatCourse(Number.POSITIVE_INFINITY), null)
    assert.equal(formatCourse(undefined), null)

    assert.equal(formatBattery(100), "100%")
    assert.equal(formatBattery(18.4), "18%")
    assert.equal(formatBattery(0), "0%")
    assert.equal(formatBattery(-1), null)
    assert.equal(formatBattery(101), null)
    assert.equal(formatBattery(Number.NaN), null)
    assert.equal(formatBattery(undefined), null)

    assert.equal(LOW_BATTERY_THRESHOLD_PCT, 20)
    assert.equal(isLowBattery(20), true)
    assert.equal(isLowBattery(18), true)
    assert.equal(isLowBattery(0), true)
    assert.equal(isLowBattery(21), false)
    assert.equal(isLowBattery(100), false)
    assert.equal(isLowBattery(-5), false)
    assert.equal(isLowBattery(150), false)
    assert.equal(isLowBattery(undefined), false)

    assert.equal(HEADING_MIN_SPEED_MPS, 0.25)
    assert.equal(hasMovingHeading(0.26, 90), true)
    assert.equal(hasMovingHeading(0.25, 90), false)
    assert.equal(hasMovingHeading(0, 90), false)
    assert.equal(hasMovingHeading(10, undefined), false)
    assert.equal(hasMovingHeading(10, 360), true)
    assert.equal(hasMovingHeading(10, -1), false)
  })

  it("parses valid decimal lat/lon and MGRS TOC anchor coordinates and rejects out-of-range inputs", () => {
    assert.deepEqual(parseAnchorCoords("35.003, -109.992"), { latitude: 35.003, longitude: -109.992 })
    assert.deepEqual(parseAnchorCoords("  -33.8568   151.2153 "), { latitude: -33.8568, longitude: 151.2153 })
    assert.deepEqual(parseAnchorCoords("90, -180"), { latitude: 90, longitude: -180 })
    assert.deepEqual(parseAnchorCoords("-90, 180"), { latitude: -90, longitude: 180 })

    // Round-trip MGRS anchor parsing (Northern & Southern hemispheres)
    const northern = parseAnchorCoords("12S WD 91979 73839")
    assert.ok(northern !== null)
    assert.ok(Math.abs(northern.latitude - 35.003) < 0.0001, `lat=${northern.latitude}`)
    assert.ok(Math.abs(northern.longitude - (-109.992)) < 0.0001, `lon=${northern.longitude}`)

    const southern = parseAnchorCoords("56H LH 34900 52288")
    assert.ok(southern !== null)
    assert.ok(Math.abs(southern.latitude - (-33.8568)) < 0.0001, `lat=${southern.latitude}`)
    assert.ok(Math.abs(southern.longitude - 151.2153) < 0.0001, `lon=${southern.longitude}`)

    for (const invalid of [
      "",
      "   ",
      "90.1, 0",
      "-90.1, 0",
      "0, 180.1",
      "0, -180.1",
      "NaN, 0",
      "35.0, abc",
      "35.0",
      "99Z ZZ 12345 67890"
    ]) {
      assert.equal(parseAnchorCoords(invalid), null, `expected null for ${invalid}`)
    }
  })

  it("projects watchlist strictly against authorized live tracks and computes geodesic range & bearing", () => {
    const anchor = { latitude: 35.0, longitude: -110.0, label: "TOC-MAIN" }
    const tracks = [
      {
        id: "id-1",
        uid: "u-north",
        label: "ALPHA-1",
        cotType: "a-f-G-U-C",
        channels: ["ops"],
        latitude: 35.01,
        longitude: -110.0,
        updatedAt: 1700000000,
        staleAt: 1700000300,
        receivedAt: 1700000000,
        current: true,
        speedMps: 10.0,
        courseDeg: 90.0,
        batteryPct: 15
      },
      {
        id: "id-2",
        uid: "u-east",
        label: "BRAVO-2",
        cotType: "a-f-G-U-C",
        channels: ["recon"],
        latitude: 35.0,
        longitude: -109.99,
        updatedAt: 1700000000,
        staleAt: 1700000010,
        receivedAt: 1700000000,
        current: false,
        batteryPct: 85
      }
    ]

    const list = projectWatchlist(["u-north", "u-east", "u-revoked"], tracks, anchor)
    assert.equal(list.length, 2)
    assert.equal(list[0].track.uid, "u-north")
    assert.ok(list[0].rangeBearing !== null)
    assert.ok(Math.abs(list[0].rangeBearing.kilometers - 1.112) < 0.01)
    assert.equal(list[0].rangeText, "1.11 km")
    assert.equal(list[0].bearingText, "000° (0000 mils)")
    assert.equal(list[0].speedText, "10.0 m/s · 36.0 km/h")
    assert.equal(list[0].courseText, "090° (1600 mils)")
    assert.equal(list[0].batteryText, "15%")
    assert.equal(list[0].lowBattery, true)
    assert.equal(list[0].stale, false)

    assert.equal(list[1].track.uid, "u-east")
    assert.equal(list[1].bearingText, "090° (1600 mils)")
    assert.equal(list[1].lowBattery, false)
    assert.equal(list[1].stale, true)

    // Channel revocation removes BRAVO-2 from authorizedTracks -> immediately dropped
    const afterRevoke = projectWatchlist(["u-north", "u-east"], [tracks[0]], null)
    assert.equal(afterRevoke.length, 1)
    assert.equal(afterRevoke[0].track.uid, "u-north")
    assert.equal(afterRevoke[0].rangeBearing, null)
    assert.equal(afterRevoke[0].rangeText, null)
    assert.equal(afterRevoke[0].bearingText, null)
  })

  it("constructs heading indicator SVG via createElementNS with normalized rotation", () => {
    const attrs = new Map<string, string>()
    const makeEl = (tag: string) => {
      const elAttrs = new Map<string, string>()
      const children: unknown[] = []
      return {
        tagName: tag,
        attrs: elAttrs,
        children,
        setAttribute(k: string, v: string) { elAttrs.set(k, v) },
        getAttribute(k: string) { return elAttrs.get(k) ?? null },
        appendChild(c: unknown) { children.push(c); return c }
      }
    }
    const doc = {
      createElementNS(ns: string, tag: string) {
        assert.equal(ns, "http://www.w3.org/2000/svg")
        attrs.set(tag, ns)
        return makeEl(tag)
      }
    } as unknown as Document

    const svg = renderHeadingIndicator(135, { color: "#4ea1ff", document: doc }) as unknown as ReturnType<typeof makeEl>
    assert.equal(svg.tagName, "svg")
    assert.equal(svg.getAttribute("data-course-deg"), "135")
    assert.equal(svg.getAttribute("aria-hidden"), "true")
    const group = svg.children[0] as ReturnType<typeof makeEl>
    assert.equal(group.tagName, "g")
    assert.equal(group.getAttribute("transform"), "rotate(135 22 22)")
    const poly = group.children[0] as ReturnType<typeof makeEl>
    assert.equal(poly.tagName, "polygon")
    assert.equal(poly.getAttribute("fill"), "#4ea1ff")
  })
})

describe("geofence overlay & breach helpers", () => {
  it("computes polygon centroids, filters unacknowledged breaches, and builds closed GeoJSON features", () => {
    assert.equal(GEOFENCE_MIN_VERTICES, 3)
    assert.equal(GEOFENCE_MAX_VERTICES, 64)
    assert.equal(formatTriggerMode("enter"), "Enter")
    assert.equal(formatTriggerMode("exit"), "Exit")
    assert.equal(formatTriggerMode("both"), "Enter & Exit")
    assert.equal(formatGeofenceAffiliation("hostile"), "Hostile")
    assert.equal(formatTransitionLabel("enter"), "ENTER")
    assert.equal(formatTransitionLabel("exit"), "EXIT")

    const vertices: Array<[number, number]> = [
      [35.0, -110.0],
      [35.0, -109.9],
      [35.1, -109.9],
      [35.1, -110.0]
    ]
    const centroid = polygonCentroid(vertices)
    assert.ok(centroid !== null)
    assert.ok(Math.abs(centroid.latitude - 35.05) < 1e-6)
    assert.ok(Math.abs(centroid.longitude - (-109.95)) < 1e-6)
    assert.equal(polygonCentroid([]), null)

    const breaches = [
      { id: 1, ruleId: 10, acknowledgedAt: null },
      { id: 2, ruleId: 11, acknowledgedAt: 1766200100 }
    ]
    const active = unacknowledgedBreaches(breaches)
    assert.equal(active.length, 1)
    assert.equal(active[0].id, 1)

    const fc = buildGeofenceGeoJson(
      [
        { id: 10, name: "North Box", channel: "ops", enabled: true, vertices },
        { id: 11, name: "Too Small", channel: "ops", enabled: true, vertices: vertices.slice(0, 2) }
      ],
      new Set([10]),
      [[35.2, -109.8], [35.2, -109.7]]
    )
    // 1 valid saved polygon + 1 draft line + 2 draft vertex points
    assert.equal(fc.features.length, 4)
    assert.equal(fc.features[0].geometry.type, "Polygon")
    assert.equal(fc.features[0].properties.breached, true)
    assert.equal(fc.features[0].properties.draft, false)
    if (fc.features[0].geometry.type === "Polygon") {
      const ring = fc.features[0].geometry.coordinates[0]
      assert.equal(ring.length, 5)
      assert.deepEqual(ring[0], [-110.0, 35.0])
      assert.deepEqual(ring[0], ring[4])
    }
    assert.equal(fc.features[1].geometry.type, "LineString")
    assert.equal(fc.features[2].geometry.type, "Point")
    assert.equal(fc.features[3].geometry.type, "Point")
  })
})
