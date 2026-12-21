/**
 * Pure TypeScript helpers for channel-scoped geofence overlays and breach formatting.
 * Zero external runtime dependencies; tested directly under Node's test runner.
 */

export const GEOFENCE_MIN_VERTICES = 3
export const GEOFENCE_MAX_VERTICES = 64

export type GeofenceTrigger = "enter" | "exit" | "both"
export type GeofenceAffiliationFilter = "all" | "friendly" | "hostile" | "neutral" | "unknown"
export type GeofenceTransitionType = "enter" | "exit"

export interface GeofenceRuleLike {
  readonly id: number
  readonly name: string
  readonly channel: string
  readonly enabled: boolean
  readonly vertices: ReadonlyArray<readonly [number, number]>
}

export interface GeofenceBreachLike {
  readonly id: number
  readonly ruleId: number
  readonly acknowledgedAt: number | null
}

export interface GeofenceGeoJsonFeature {
  readonly type: "Feature"
  readonly properties: Record<string, string | number | boolean>
  readonly geometry:
    | { readonly type: "Polygon"; readonly coordinates: ReadonlyArray<ReadonlyArray<readonly [number, number]>> }
    | { readonly type: "LineString"; readonly coordinates: ReadonlyArray<readonly [number, number]> }
    | { readonly type: "Point"; readonly coordinates: readonly [number, number] }
}

export interface GeofenceGeoJsonCollection {
  readonly type: "FeatureCollection"
  readonly features: GeofenceGeoJsonFeature[]
}

export function formatTriggerMode(mode: GeofenceTrigger): string {
  switch (mode) {
    case "enter": return "Enter"
    case "exit": return "Exit"
    case "both": return "Enter & Exit"
  }
}

export function formatGeofenceAffiliation(aff: string): string {
  switch (aff) {
    case "all": return "All"
    case "friendly": return "Friendly"
    case "hostile": return "Hostile"
    case "neutral": return "Neutral"
    case "unknown": return "Unknown"
    default: return aff
  }
}

export function formatTransitionLabel(transition: GeofenceTransitionType): string {
  return transition === "enter" ? "ENTER" : "EXIT"
}

/**
 * Compute the arithmetic centroid of a `[lat, lon]` polygon vertex ring for
 * placing a label marker inside or near the polygon.
 */
export function polygonCentroid(
  vertices: ReadonlyArray<readonly [number, number]>
): { readonly latitude: number; readonly longitude: number } | null {
  if (vertices.length === 0) return null
  let latSum = 0
  let lonSum = 0
  let count = 0
  for (const [lat, lon] of vertices) {
    if (!Number.isFinite(lat) || !Number.isFinite(lon)) continue
    latSum += lat
    lonSum += lon
    count += 1
  }
  if (count === 0) return null
  return { latitude: latSum / count, longitude: lonSum / count }
}

/** Filter breaches to those still awaiting operator acknowledgement. */
export function unacknowledgedBreaches<T extends { readonly acknowledgedAt: number | null }>(
  breaches: ReadonlyArray<T>
): T[] {
  return breaches.filter((b) => b.acknowledgedAt === null)
}

/**
 * Build a MapLibre GeoJSON FeatureCollection for all saved geofence rules plus
 * an optional in-progress authoring polygon draft.
 */
export function buildGeofenceGeoJson(
  rules: ReadonlyArray<GeofenceRuleLike>,
  breachedRuleIds: ReadonlySet<number>,
  draftVertices: ReadonlyArray<readonly [number, number]> | null
): GeofenceGeoJsonCollection {
  const features: GeofenceGeoJsonFeature[] = []
  for (const rule of rules) {
    if (rule.vertices.length < GEOFENCE_MIN_VERTICES) continue
    const ring = rule.vertices.map(([lat, lon]) => [lon, lat] as const)
    const closed = [...ring, ring[0]]
    features.push({
      type: "Feature",
      properties: {
        ruleId: rule.id,
        name: rule.name,
        channel: rule.channel,
        enabled: rule.enabled,
        breached: breachedRuleIds.has(rule.id),
        draft: false
      },
      geometry: {
        type: "Polygon",
        coordinates: [closed]
      }
    })
  }
  if (draftVertices && draftVertices.length > 0) {
    const coords = draftVertices.map(([lat, lon]) => [lon, lat] as const)
    const props = { draft: true, enabled: true, breached: false }
    if (coords.length >= GEOFENCE_MIN_VERTICES) {
      features.push({
        type: "Feature",
        properties: props,
        geometry: {
          type: "Polygon",
          coordinates: [[...coords, coords[0]]]
        }
      })
    } else if (coords.length === 2) {
      features.push({
        type: "Feature",
        properties: props,
        geometry: {
          type: "LineString",
          coordinates: coords
        }
      })
    }
    for (const coord of coords) {
      features.push({
        type: "Feature",
        properties: props,
        geometry: {
          type: "Point",
          coordinates: coord
        }
      })
    }
  }
  return { type: "FeatureCollection", features }
}
