/**
 * Pure-TypeScript CoT telemetry formatting, heading SVG builder, TOC Anchor
 * coordinate parsing (decimal Lat/Lon & MGRS), and authorized TOC Watchlist
 * projection (RT-42 / Wave 3 of ADR-0004).
 */

import { distanceAndBearing } from "./mgrs.ts"
import type { GeodesicMeasurement } from "./mgrs.ts"

export const LOW_BATTERY_THRESHOLD_PCT = 20
export const HEADING_MIN_SPEED_MPS = 0.25
export const MAX_SPEED_MPS = 5000

const SVG_NS = "http://www.w3.org/2000/svg"
const WGS84_A = 6378137.0
const WGS84_F = 1 / 298.257223563
const WGS84_E2 = WGS84_F * (2 - WGS84_F)
const WGS84_E_PRIME2 = WGS84_E2 / (1 - WGS84_E2)
const UTM_K0 = 0.9996
const RAD_TO_DEG = 180 / Math.PI
const LAT_BANDS = "CDEFGHJKLMNPQRSTUVWX"
const COL_LETTERS = "ABCDEFGHJKLMNPQRSTUVWXYZ"
const ROW_LETTERS = "ABCDEFGHJKLMNPQRSTUV"

export interface TelemetryTrackLike {
  readonly id: string
  readonly uid: string
  readonly label: string
  readonly cotType?: string | undefined
  readonly channels?: readonly string[] | undefined
  readonly latitude: number
  readonly longitude: number
  readonly updatedAt: number
  readonly staleAt: number
  readonly receivedAt: number
  readonly current: boolean
  readonly speedMps?: number | undefined
  readonly courseDeg?: number | undefined
  readonly batteryPct?: number | undefined
}

export interface TocAnchor {
  readonly latitude: number
  readonly longitude: number
  readonly label: string
}

export interface WatchlistEntry<T extends TelemetryTrackLike = TelemetryTrackLike> {
  readonly track: T
  readonly rangeBearing: GeodesicMeasurement | null
  readonly rangeText: string | null
  readonly bearingText: string | null
  readonly speedText: string | null
  readonly courseText: string | null
  readonly batteryText: string | null
  readonly lowBattery: boolean
  readonly stale: boolean
}

export function normalizeCourseDeg(courseDeg: number | undefined): number | null {
  if (typeof courseDeg !== "number" || !Number.isFinite(courseDeg) || courseDeg < 0 || courseDeg > 360) {
    return null
  }
  const normalized = ((courseDeg % 360) + 360) % 360
  return normalized === 0 ? 0 : normalized
}

export function hasMovingHeading(
  speedMps: number | undefined,
  courseDeg: number | undefined
): boolean {
  if (
    typeof speedMps !== "number"
    || !Number.isFinite(speedMps)
    || speedMps <= HEADING_MIN_SPEED_MPS
    || speedMps > MAX_SPEED_MPS
  ) {
    return false
  }
  return normalizeCourseDeg(courseDeg) !== null
}

/**
 * Format speed in m/s alongside km/h using fixed tabular precision.
 * Returns `null` when speed is absent or outside valid finite bounds (`0..=5000` m/s).
 */
export function formatSpeed(speedMps: number | undefined): string | null {
  if (
    typeof speedMps !== "number"
    || !Number.isFinite(speedMps)
    || speedMps < 0
    || speedMps > MAX_SPEED_MPS
  ) {
    return null
  }
  const mps = speedMps === 0 ? 0 : speedMps
  const kmh = mps * 3.6
  return `${mps.toFixed(1)} m/s · ${kmh.toFixed(1)} km/h`
}

/**
 * Format true course in 3-digit degrees (`000°–359°`) and 4-digit `6400` NATO mils.
 * Returns `null` when course is absent or outside `[0, 360]`.
 */
export function formatCourse(courseDeg: number | undefined): string | null {
  const normalized = normalizeCourseDeg(courseDeg)
  if (normalized === null) return null
  const deg = Math.round(normalized) % 360
  const mils = Math.round((normalized / 360) * 6400) % 6400
  return `${String(deg).padStart(3, "0")}° (${String(mils).padStart(4, "0")} mils)`
}

/**
 * Format battery percentage (`0%`–`100%`). Returns `null` for absent or invalid values.
 */
export function formatBattery(batteryPct: number | undefined): string | null {
  if (
    typeof batteryPct !== "number"
    || !Number.isFinite(batteryPct)
    || batteryPct < 0
    || batteryPct > 100
  ) {
    return null
  }
  return `${Math.round(batteryPct)}%`
}

/**
 * True when battery percentage is valid and at or below the low-battery threshold (default `20%`).
 */
export function isLowBattery(
  batteryPct: number | undefined,
  threshold = LOW_BATTERY_THRESHOLD_PCT
): boolean {
  if (
    typeof batteryPct !== "number"
    || !Number.isFinite(batteryPct)
    || batteryPct < 0
    || batteryPct > 100
  ) {
    return false
  }
  return Math.round(batteryPct) <= threshold
}

function formatRangeCompact(meters: number): string {
  if (!Number.isFinite(meters) || meters < 0) return "0 m"
  if (meters < 1000) return `${Math.round(meters)} m`
  return `${(meters / 1000).toFixed(2)} km`
}

function utmToLatLon(
  zone: number,
  southern: boolean,
  easting: number,
  northing: number
): { readonly latitude: number; readonly longitude: number } {
  const e1 = (1 - Math.sqrt(1 - WGS84_E2)) / (1 + Math.sqrt(1 - WGS84_E2))
  const x = easting - 500000.0
  const y = southern ? northing - 10000000.0 : northing
  const m = y / UTM_K0
  const e2 = WGS84_E2
  const e4 = e2 * e2
  const e6 = e4 * e2
  const mu = m / (WGS84_A * (1 - e2 / 4 - (3 * e4) / 64 - (5 * e6) / 256))

  const e12 = e1 * e1
  const e13 = e12 * e1
  const e14 = e12 * e12
  const phi1 = mu
    + ((3 * e1) / 2 - (27 * e13) / 32) * Math.sin(2 * mu)
    + ((21 * e12) / 16 - (55 * e14) / 32) * Math.sin(4 * mu)
    + ((151 * e13) / 96) * Math.sin(6 * mu)
    + ((1097 * e14) / 512) * Math.sin(8 * mu)

  const sinPhi1 = Math.sin(phi1)
  const cosPhi1 = Math.cos(phi1)
  const tanPhi1 = Math.tan(phi1)

  const denom = 1 - e2 * sinPhi1 * sinPhi1
  const n1 = WGS84_A / Math.sqrt(denom)
  const t1 = tanPhi1 * tanPhi1
  const c1 = WGS84_E_PRIME2 * cosPhi1 * cosPhi1
  const r1 = (WGS84_A * (1 - e2)) / Math.pow(denom, 1.5)
  const d = x / (n1 * UTM_K0)

  const d2 = d * d
  const d3 = d2 * d
  const d4 = d2 * d2
  const d5 = d4 * d
  const d6 = d4 * d2

  const latRad = phi1 - ((n1 * tanPhi1) / r1) * (
    d2 / 2
    - ((5 + 3 * t1 + 10 * c1 - 4 * c1 * c1 - 9 * WGS84_E_PRIME2) * d4) / 24
    + ((61 + 90 * t1 + 298 * c1 + 45 * t1 * t1 - 252 * WGS84_E_PRIME2 - 3 * c1 * c1) * d6) / 720
  )

  const lonOrigin = (zone - 1) * 6 - 180 + 3
  const lonRad = (
    d
    - ((1 + 2 * t1 + c1) * d3) / 6
    + ((5 - 2 * c1 + 28 * t1 - 3 * c1 * c1 + 8 * WGS84_E_PRIME2 + 24 * t1 * t1) * d5) / 120
  ) / cosPhi1

  return {
    latitude: latRad * RAD_TO_DEG,
    longitude: lonOrigin + lonRad * RAD_TO_DEG
  }
}

function parseMgrsAnchor(input: string): { readonly latitude: number; readonly longitude: number } | null {
  const upper = input.trim().toUpperCase()
  let zoneStr = ""
  let band = ""
  let col = ""
  let row = ""
  let eDigits = ""
  let nDigits = ""

  const spaced = /^(\d{1,2})([C-HJ-NP-X])\s*([A-HJ-NP-Z])([A-HJ-NP-V])\s+(\d{1,5})\s+(\d{1,5})$/.exec(upper)
  if (spaced) {
    if (spaced[5].length !== spaced[6].length) return null
    ;[, zoneStr, band, col, row, eDigits, nDigits] = spaced
  } else {
    const compact = /^(\d{1,2})([C-HJ-NP-X])\s*([A-HJ-NP-Z])([A-HJ-NP-V])\s*(\d{2}|\d{4}|\d{6}|\d{8}|\d{10})$/.exec(upper)
    if (!compact) return null
    const half = compact[5].length / 2
    ;[, zoneStr, band, col, row] = compact
    eDigits = compact[5].slice(0, half)
    nDigits = compact[5].slice(half)
  }

  const zone = Number(zoneStr)
  if (!Number.isInteger(zone) || zone < 1 || zone > 60) return null
  const bandIndex = LAT_BANDS.indexOf(band)
  const colIndex = COL_LETTERS.indexOf(col)
  const rowIndex = ROW_LETTERS.indexOf(row)
  if (bandIndex < 0 || colIndex < 0 || rowIndex < 0) return null

  const setStart = ((zone - 1) % 3) * 8
  const e100k = (((colIndex - setStart) % 24) + 24) % 24 + 1
  if (e100k < 1 || e100k > 8) return null

  const rowOffset = zone % 2 === 0 ? 5 : 0
  const n100kBase = (((rowIndex - rowOffset) % 20) + 20) % 20

  const eRem = Number(eDigits.padEnd(5, "0"))
  const nRem = Number(nDigits.padEnd(5, "0"))
  const easting = e100k * 100000 + eRem

  const minLat = -80 + bandIndex * 8
  const maxLat = band === "X" ? 84 : minLat + 8
  const southern = bandIndex < 10

  for (let cycle = 0; cycle <= 5; cycle += 1) {
    const northing = (cycle * 20 + n100kBase) * 100000 + nRem
    if (northing < 0 || northing > 10_000_000) continue
    const candidate = utmToLatLon(zone, southern, easting, northing)
    if (
      Number.isFinite(candidate.latitude)
      && Number.isFinite(candidate.longitude)
      && candidate.latitude >= minLat - 0.01
      && candidate.latitude <= maxLat + 0.01
      && candidate.latitude >= -80
      && candidate.latitude <= 84
      && candidate.longitude >= -180
      && candidate.longitude <= 180
    ) {
      return candidate
    }
  }
  return null
}

/**
 * Parse TOC Anchor coordinates from decimal `lat, lon` (validated within `-90..=90`, `-180..=180`)
 * or MGRS grid reference (e.g. `"12S WD 91979 73839"`).
 */
export function parseAnchorCoords(
  input: string
): { readonly latitude: number; readonly longitude: number } | null {
  const trimmed = input.trim()
  if (!trimmed) return null

  const decimal = /^([+-]?(?:\d+(?:\.\d+)?|\.\d+))\s*[,\s]\s*([+-]?(?:\d+(?:\.\d+)?|\.\d+))$/.exec(trimmed)
  if (decimal) {
    const latitude = Number(decimal[1])
    const longitude = Number(decimal[2])
    if (
      !Number.isFinite(latitude)
      || !Number.isFinite(longitude)
      || latitude < -90
      || latitude > 90
      || longitude < -180
      || longitude > 180
    ) {
      return null
    }
    return {
      latitude: latitude === 0 ? 0 : latitude,
      longitude: longitude === 0 ? 0 : longitude
    }
  }

  return parseMgrsAnchor(trimmed)
}

/**
 * Join pinned UIDs strictly against the viewer's currently authorized live track list.
 * Never retains or displays tracks that are absent from `authorizedTracks` (for example,
 * after channel revocation or device disablement). Computes live geodesic range & bearing
 * from `anchor` via `distanceAndBearing()`.
 */
export function projectWatchlist<T extends TelemetryTrackLike>(
  pinnedUids: readonly string[],
  authorizedTracks: readonly T[],
  anchor: TocAnchor | null
): WatchlistEntry<T>[] {
  if (pinnedUids.length === 0 || authorizedTracks.length === 0) return []
  const byUid = new Map<string, T[]>()
  for (const track of authorizedTracks) {
    let bucket = byUid.get(track.uid)
    if (!bucket) {
      bucket = []
      byUid.set(track.uid, bucket)
    }
    bucket.push(track)
  }

  const seenIds = new Set<string>()
  const entries: WatchlistEntry<T>[] = []
  for (const uid of pinnedUids) {
    const matches = byUid.get(uid)
    if (!matches) continue
    for (const track of matches) {
      if (seenIds.has(track.id)) continue
      seenIds.add(track.id)
      const rangeBearing = anchor
        ? distanceAndBearing(anchor.latitude, anchor.longitude, track.latitude, track.longitude)
        : null
      entries.push({
        track,
        rangeBearing,
        rangeText: rangeBearing ? formatRangeCompact(rangeBearing.meters) : null,
        bearingText: rangeBearing ? formatCourse(rangeBearing.degrees) : null,
        speedText: formatSpeed(track.speedMps),
        courseText: formatCourse(track.courseDeg),
        batteryText: formatBattery(track.batteryPct),
        lowBattery: isLowBattery(track.batteryPct),
        stale: !track.current
      })
    }
  }
  return entries
}

export interface HeadingIndicatorOptions {
  readonly color?: string | undefined
  readonly stale?: boolean | undefined
  readonly document?: Document | undefined
}

/**
 * Construct a low-light directional heading chevron SVG rotated clockwise to `courseDeg`
 * using safe `createElementNS` DOM nodes (zero `innerHTML`).
 */
export function renderHeadingIndicator(
  courseDeg: number,
  options?: HeadingIndicatorOptions
): SVGSVGElement {
  const doc = options?.document ?? globalThis.document
  if (!doc) {
    throw new Error("renderHeadingIndicator requires a DOM Document")
  }
  const normalized = normalizeCourseDeg(courseDeg) ?? 0
  const fill = options?.color ?? "#dedee4"
  const opacity = options?.stale ? "0.7" : "1"

  const svg = doc.createElementNS(SVG_NS, "svg")
  svg.setAttribute("viewBox", "0 0 44 44")
  svg.setAttribute("width", "44")
  svg.setAttribute("height", "44")
  svg.setAttribute("class", "heading-indicator-svg")
  svg.setAttribute("aria-hidden", "true")
  svg.setAttribute("data-course-deg", String(Math.round(normalized) % 360))

  const group = doc.createElementNS(SVG_NS, "g")
  group.setAttribute("transform", `rotate(${normalized} 22 22)`)

  const chevron = doc.createElementNS(SVG_NS, "polygon")
  chevron.setAttribute("points", "22,1 26.5,7.5 22,5.8 17.5,7.5")
  chevron.setAttribute("fill", fill)
  chevron.setAttribute("fill-opacity", opacity)
  chevron.setAttribute("stroke", "#101012")
  chevron.setAttribute("stroke-width", "1.4")
  chevron.setAttribute("stroke-linejoin", "miter")

  group.appendChild(chevron)
  svg.appendChild(group)
  return svg
}
