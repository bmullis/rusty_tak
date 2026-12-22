import { describe, it } from "node:test"
import assert from "node:assert/strict"
import {
  MapViewport,
  buildGeofencesProjection,
  buildObjectsFeatureCollection,
  buildRingsProjection,
  buildRulerFeatureCollection,
  buildTrailsFeatureCollection,
  clampMercatorLat,
  computeFitBounds,
  computeTrackHeadingProjection,
  computeTrackSymbolKey,
  diffKeyedIds,
  emergencyOverlayKey,
  isVectorBasemap,
  resolveBasemapPlan,
  shouldPickObjectFeature
} from "./map_viewport.ts"
import type { MapBasemap, MapSharedPoint, MapTrack } from "./map_viewport.ts"

describe("MapViewport projection & diffing helpers", () => {
  it("diffs keyed marker IDs into added, updated, and removed buckets", () => {
    const diff = diffKeyedIds(["a", "b", "c"], ["b", "c", "d", "e"])
    assert.deepEqual(diff.added, ["d", "e"])
    assert.deepEqual(diff.updated, ["b", "c"])
    assert.deepEqual(diff.removed, ["a"])

    const empty = diffKeyedIds(["x"], [])
    assert.deepEqual(empty.added, [])
    assert.deepEqual(empty.updated, [])
    assert.deepEqual(empty.removed, ["x"])
  })

  it("gates object feature picking strictly when any interactive map tool is active", () => {
    const idle = {
      placingPoint: false,
      hasGeometryDraft: false,
      rulerActive: false,
      ringsPlacing: false,
      tocAnchorPlacing: false,
      geofenceDraftActive: false
    }
    assert.equal(shouldPickObjectFeature(idle), true)
    assert.equal(shouldPickObjectFeature({ ...idle, placingPoint: true }), false)
    assert.equal(shouldPickObjectFeature({ ...idle, hasGeometryDraft: true }), false)
    assert.equal(shouldPickObjectFeature({ ...idle, rulerActive: true }), false)
    assert.equal(shouldPickObjectFeature({ ...idle, ringsPlacing: true }), false)
    assert.equal(shouldPickObjectFeature({ ...idle, tocAnchorPlacing: true }), false)
    assert.equal(shouldPickObjectFeature({ ...idle, geofenceDraftActive: true }), false)
  })

  it("resolves offline raster and vector basemap plans with clamped Mercator bounds", () => {
    assert.deepEqual(resolveBasemapPlan(null, "https://localhost:8444"), {
      key: null,
      isVector: false
    })

    const raster: MapBasemap = {
      name: "Dark Topo",
      attribution: "OSM",
      tiles: "/map/tiles/{z}/{x}/{y}.png",
      bounds: [-185, -89, 185, 89],
      minzoom: 4,
      maxzoom: 14,
      format: "png",
      source: "mbtiles",
      center: [-109.992, 35.003, 18]
    }
    assert.equal(isVectorBasemap(raster), false)
    const plan = resolveBasemapPlan(raster, "https://localhost:8444")
    assert.equal(plan.isVector, false)
    assert.ok(plan.rasterSource !== undefined)
    // Must keep {z}/{x}/{y} placeholders unescaped
    assert.equal(plan.rasterSource.tiles[0], "https://localhost:8444/map/tiles/{z}/{x}/{y}.png")
    assert.deepEqual(plan.rasterSource.bounds, [-180, -85.051129, 180, 85.051129])
    // Center zoom clamps to [minzoom, maxzoom]
    assert.deepEqual(plan.initialCamera, {
      kind: "jump",
      center: [-109.992, 35.003],
      zoom: 14
    })

    // Without center, falls back to fit camera over clamped bounds
    const fitPlan = resolveBasemapPlan({ ...raster, center: null }, "https://localhost:8444")
    assert.deepEqual(fitPlan.initialCamera, {
      kind: "fit",
      bounds: [[-180, -85.051129], [180, 85.051129]]
    })

    // Vector .pbf basemaps omit rasterSource
    const vector: MapBasemap = { ...raster, format: "pbf", tileType: "vector" }
    assert.equal(isVectorBasemap(vector), true)
    const vectorPlan = resolveBasemapPlan(vector, "https://localhost:8444")
    assert.equal(vectorPlan.isVector, true)
    assert.equal(vectorPlan.rasterSource, undefined)
    assert.equal(clampMercatorLat(90), 85.051129)
    assert.equal(clampMercatorLat(-90), -85.051129)
  })

  it("projects shared polygons, routes, drafts, and selection state into diffable GeoJSON", () => {
    const points: MapSharedPoint[] = [
      {
        uid: "poly-1",
        name: "LZ Alpha",
        latitude: 35.01,
        longitude: -109.99,
        channel: "ops",
        createdAt: 1000,
        expiresAt: 4600,
        mine: true,
        canWithdraw: true,
        geometry: {
          kind: "polygon",
          vertices: [
            { latitude: 35.0, longitude: -110.0 },
            { latitude: 35.0, longitude: -109.98 },
            { latitude: 35.02, longitude: -109.98 }
          ]
        }
      },
      {
        uid: "route-1",
        name: "MSR Blue",
        latitude: 35.05,
        longitude: -109.95,
        channel: "ops",
        createdAt: 1000,
        expiresAt: 4600,
        mine: true,
        canWithdraw: true,
        geometry: {
          kind: "route",
          vertices: [
            { latitude: 35.04, longitude: -109.96 },
            { latitude: 35.06, longitude: -109.94 }
          ]
        }
      }
    ]

    const projA = buildObjectsFeatureCollection(points, null, "poly-1")
    const projB = buildObjectsFeatureCollection(points, null, "route-1")
    assert.notEqual(projA.key, projB.key)
    // 1 closed Polygon + 1 route LineString + 2 route vertex Points = 4 features
    assert.equal(projA.data.features.length, 4)
    assert.equal(projA.data.features[0].geometry.type, "Polygon")
    assert.equal(projA.data.features[0].properties?.selected, true)
    assert.equal(projB.data.features[0].properties?.selected, false)

    // Including a 2-vertex polygon draft adds a LineString + 2 vertex Points
    const withDraft = buildObjectsFeatureCollection(
      points,
      {
        kind: "polygon",
        vertices: [
          { latitude: 35.1, longitude: -110.1 },
          { latitude: 35.12, longitude: -110.08 }
        ]
      },
      null
    )
    assert.equal(withDraft.data.features.length, 7)
  })

  it("projects ruler polylines, range rings, geofences, and trails accurately", () => {
    const ruler0 = buildRulerFeatureCollection([])
    assert.equal(ruler0.data.features.length, 0)

    const ruler2 = buildRulerFeatureCollection([
      { latitude: 35.0, longitude: -110.0 },
      { latitude: 35.01, longitude: -109.99 }
    ])
    // 1 LineString + 2 indexed vertex Points
    assert.equal(ruler2.data.features.length, 3)
    assert.equal(ruler2.data.features[0].geometry.type, "LineString")

    const ringsEmpty = buildRingsProjection(null, [500, 1000])
    assert.equal(ringsEmpty.count, 0)
    assert.equal(ringsEmpty.labels.length, 0)

    const rings = buildRingsProjection({ latitude: 35.003, longitude: -109.992 }, [500, 1000, 5000])
    assert.equal(rings.count, 3)
    // 1 center Point + 3 ring Polygons
    assert.equal(rings.data.features.length, 4)
    assert.deepEqual(rings.labels.map((l) => l.text), ["500 m", "1 km", "5 km"])

    const geofences = buildGeofencesProjection(
      [{
        id: 7,
        name: "North Box",
        channel: "ops",
        enabled: true,
        vertices: [[35.0, -110.0], [35.0, -109.9], [35.1, -109.9]]
      }],
      new Set([7]),
      [[35.2, -109.8]]
    )
    assert.equal(geofences.labels.length, 1)
    assert.equal(geofences.labels[0].text, "North Box · ops")
    assert.equal(geofences.labels[0].breached, true)
    assert.equal(geofences.data.features.length, 2) // 1 saved polygon + 1 draft vertex point

    const trails = buildTrailsFeatureCollection([{
      type: "Feature",
      geometry: { type: "LineString", coordinates: [[-110.0, 35.0], [-109.99, 35.01]] },
      properties: {
        kind: "track",
        channel: "ops",
        uid: "u-1",
        callsign: "ALPHA-1",
        cotType: "a-f-G-U-C",
        affiliation: "friendly"
      }
    }])
    assert.equal(trails.data.features.length, 1)
    assert.ok(trails.key.includes("ALPHA-1"))
  })

  it("computes fit bounds, track symbol/heading diff keys, and supports headless lifecycle safety", () => {
    assert.equal(computeFitBounds([], [], [], null, null), null)

    const track: MapTrack = {
      id: "t-1",
      uid: "u-1",
      label: "ALPHA-1",
      cotType: "a-f-G-U-C",
      latitude: 35.003,
      longitude: -109.992,
      updatedAt: 1000,
      staleAt: 1300,
      receivedAt: 1000,
      current: true,
      speedMps: 12.5,
      courseDeg: 90
    }
    const bounds = computeFitBounds(
      [track],
      [],
      [{
        uid: "em-1",
        channel: "ops",
        callsign: "BRAVO-2",
        emergencyType: "911",
        cotType: "b-a-o-tbl",
        latitude: 35.1,
        longitude: -109.8,
        activatedAt: 1000,
        expiresAt: 2000
      }],
      { latitude: 34.9, longitude: -110.2 },
      null
    )
    assert.deepEqual(bounds, [-110.2, 34.9, -109.8, 35.1])
    assert.equal(emergencyOverlayKey({ channel: "ops", uid: "em-1" }), "ops:em-1")

    assert.equal(computeTrackSymbolKey(track, false), "a-f-G-U-C|false|false")
    assert.equal(computeTrackSymbolKey(track, true), "a-f-G-U-C|false|true")
    const movingHeading = computeTrackHeadingProjection(track)
    assert.equal(movingHeading.courseDeg, 90)
    assert.equal(movingHeading.key, "90|friendly|false")

    const stationaryHeading = computeTrackHeadingProjection({ ...track, speedMps: 0.1 })
    assert.equal(stationaryHeading.courseDeg, null)
    assert.equal(stationaryHeading.key, "")

    // Headless MapViewport safely buffers sync/subscribe/unmount before DOM mount
    const vp = new MapViewport()
    const unsub = vp.subscribe({ onPickedLocation: () => {} })
    vp.sync({
      tracks: [track],
      ruler: { points: [{ latitude: 35, longitude: -110 }], active: true },
      rings: { center: { latitude: 35, longitude: -110 }, radii: [500], placing: false },
      geofences: { rules: [], breachedRuleIds: [], draftVertices: null },
      trails: []
    })
    unsub()
    vp.unmount()
    vp.unmount()
  })
})
