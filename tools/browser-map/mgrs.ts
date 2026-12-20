/**
 * Pure-TypeScript WGS84 -> UTM -> MGRS conversion, Zulu DTG formatting,
 * and spherical geodesic distance & true azimuth (degrees + 6400 NATO mils).
 */

export type MgrsPrecision = 1 | 2 | 3 | 4 | 5

export interface GeodesicMeasurement {
  readonly meters: number
  readonly kilometers: number
  readonly nauticalMiles: number
  readonly degrees: number
  readonly natoMils: number
}

export interface PolylineMeasurement {
  readonly totalMeters: number
  readonly totalKilometers: number
  readonly totalNauticalMiles: number
  readonly lastLeg: GeodesicMeasurement | null
  readonly legCount: number
}

const WGS84_A = 6378137.0
const WGS84_F = 1 / 298.257223563
const WGS84_E2 = WGS84_F * (2 - WGS84_F)
const WGS84_E_PRIME2 = WGS84_E2 / (1 - WGS84_E2)
const UTM_K0 = 0.9996
const MEAN_EARTH_RADIUS_M = 6371008.8
const METERS_PER_NAUTICAL_MILE = 1852.0

const LAT_BANDS = "CDEFGHJKLMNPQRSTUVWX"
const COL_LETTERS = "ABCDEFGHJKLMNPQRSTUVWXYZ"
const ROW_LETTERS = "ABCDEFGHJKLMNPQRSTUV"
const DTG_MONTHS = ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"] as const

const DEG_TO_RAD = Math.PI / 180
const RAD_TO_DEG = 180 / Math.PI

function utmZoneFor(lat: number, lon: number): number {
  let zone = Math.floor((lon + 180) / 6) + 1
  if (zone < 1) zone = 1
  if (zone > 60) zone = 60

  // Norway exception (zone 32V widened to 3E..12E)
  if (lat >= 56 && lat < 64 && lon >= 3 && lon < 12) {
    return 32
  }
  // Svalbard exceptions (zones 31X, 33X, 35X, 37X)
  if (lat >= 72 && lat <= 84) {
    if (lon >= 0 && lon < 9) return 31
    if (lon >= 9 && lon < 21) return 33
    if (lon >= 21 && lon < 33) return 35
    if (lon >= 33 && lon < 42) return 37
  }
  return zone
}

function latitudeBandFor(lat: number): string {
  const index = lat >= 72 ? 19 : Math.floor((lat + 80) / 8)
  return LAT_BANDS[Math.max(0, Math.min(19, index))]
}

/**
 * Convert WGS84 latitude/longitude (degrees) to an MGRS coordinate string.
 * Handles 80S..84N including Norway (32V) and Svalbard (31X/33X/35X/37X) zone exceptions,
 * and returns a clear fallback label outside UTM bounds or for non-finite inputs.
 */
export function latLonToMgrs(lat: number, lon: number, precision: MgrsPrecision = 5): string {
  if (!Number.isFinite(lat) || !Number.isFinite(lon) || lat < -90 || lat > 90 || lon < -180 || lon > 180) {
    return "INVALID"
  }
  if (lat < -80) return "UPS S (polar)"
  if (lat > 84) return "UPS N (polar)"

  const normLon = lon === 180 ? 180 : ((lon + 180) % 360 + 360) % 360 - 180
  const zone = utmZoneFor(lat, normLon)
  const band = latitudeBandFor(lat)

  const phi = lat * DEG_TO_RAD
  const lambda = normLon * DEG_TO_RAD
  const lonOrigin = (zone - 1) * 6 - 180 + 3
  const lambda0 = lonOrigin * DEG_TO_RAD

  const sinPhi = Math.sin(phi)
  const cosPhi = Math.cos(phi)
  const tanPhi = Math.tan(phi)

  const n = WGS84_A / Math.sqrt(1 - WGS84_E2 * sinPhi * sinPhi)
  const t = tanPhi * tanPhi
  const c = WGS84_E_PRIME2 * cosPhi * cosPhi
  const a = cosPhi * (lambda - lambda0)

  const e2 = WGS84_E2
  const e4 = e2 * e2
  const e6 = e4 * e2
  const m = WGS84_A * (
    (1 - e2 / 4 - (3 * e4) / 64 - (5 * e6) / 256) * phi
    - ((3 * e2) / 8 + (3 * e4) / 32 + (45 * e6) / 1024) * Math.sin(2 * phi)
    + ((15 * e4) / 256 + (45 * e6) / 1024) * Math.sin(4 * phi)
    - ((35 * e6) / 3072) * Math.sin(6 * phi)
  )

  const a2 = a * a
  const a3 = a2 * a
  const a4 = a2 * a2
  const a5 = a4 * a
  const a6 = a4 * a2

  const easting = UTM_K0 * n * (
    a
    + ((1 - t + c) * a3) / 6
    + ((5 - 18 * t + t * t + 72 * c - 58 * WGS84_E_PRIME2) * a5) / 120
  ) + 500000.0

  let northing = UTM_K0 * (
    m + n * tanPhi * (
      a2 / 2
      + ((5 - t + 9 * c + 4 * c * c) * a4) / 24
      + ((61 - 58 * t + t * t + 600 * c - 330 * WGS84_E_PRIME2) * a6) / 720
    )
  )
  if (lat < 0) {
    northing += 10000000.0
  }

  // Clamp tiny floating-point overshoot at exact 100 km boundaries
  const eFloor = Math.max(0, Math.floor(easting))
  const nFloor = Math.max(0, Math.floor(northing))
  const e100k = Math.floor(eFloor / 100000)
  const n100k = Math.floor(nFloor / 100000)

  const colIndex = ((((zone - 1) % 3) * 8 + (e100k - 1)) % 24 + 24) % 24
  const rowOffset = zone % 2 === 0 ? 5 : 0
  const rowIndex = ((n100k + rowOffset) % 20 + 20) % 20

  const col = COL_LETTERS[colIndex]
  const row = ROW_LETTERS[rowIndex]

  const eRem = String(eFloor % 100000).padStart(5, "0").slice(0, precision)
  const nRem = String(nFloor % 100000).padStart(5, "0").slice(0, precision)

  return `${zone}${band} ${col}${row} ${eRem} ${nRem}`
}

/**
 * Format a UTC Date-Time Group as `DDHHMMZ MON YY` (e.g. `201305Z DEC 26`).
 */
export function formatZuluDtg(date: Date): string {
  if (!Number.isFinite(date.getTime())) return "-- ----Z --- --"
  const day = String(date.getUTCDate()).padStart(2, "0")
  const hour = String(date.getUTCHours()).padStart(2, "0")
  const minute = String(date.getUTCMinutes()).padStart(2, "0")
  const month = DTG_MONTHS[date.getUTCMonth()]
  const year = String(date.getUTCFullYear() % 100).padStart(2, "0")
  return `${day}${hour}${minute}Z ${month} ${year}`
}

/**
 * Format a UTC time as `HH:MM:SSZ` (e.g. `13:05:42Z`).
 */
export function formatZuluTime(date: Date): string {
  if (!Number.isFinite(date.getTime())) return "--:--:--Z"
  const hour = String(date.getUTCHours()).padStart(2, "0")
  const minute = String(date.getUTCMinutes()).padStart(2, "0")
  const second = String(date.getUTCSeconds()).padStart(2, "0")
  return `${hour}:${minute}:${second}Z`
}

/**
 * Compute geodesic distance (meters, km, nm) and initial true azimuth
 * (degrees in [0, 360) and NATO 6400 mils in [0, 6400)) between two WGS84 coordinates.
 */
export function distanceAndBearing(
  lat1: number,
  lon1: number,
  lat2: number,
  lon2: number
): GeodesicMeasurement {
  if (
    !Number.isFinite(lat1) || !Number.isFinite(lon1)
    || !Number.isFinite(lat2) || !Number.isFinite(lon2)
  ) {
    return { meters: 0, kilometers: 0, nauticalMiles: 0, degrees: 0, natoMils: 0 }
  }
  if (lat1 === lat2 && lon1 === lon2) {
    return { meters: 0, kilometers: 0, nauticalMiles: 0, degrees: 0, natoMils: 0 }
  }

  const phi1 = lat1 * DEG_TO_RAD
  const phi2 = lat2 * DEG_TO_RAD
  const dPhi = (lat2 - lat1) * DEG_TO_RAD
  const dLambda = (lon2 - lon1) * DEG_TO_RAD

  const sinDPhi = Math.sin(dPhi / 2)
  const sinDLambda = Math.sin(dLambda / 2)
  const h = sinDPhi * sinDPhi + Math.cos(phi1) * Math.cos(phi2) * sinDLambda * sinDLambda
  const centralAngle = 2 * Math.atan2(Math.sqrt(h), Math.sqrt(Math.max(0, 1 - h)))
  const meters = MEAN_EARTH_RADIUS_M * centralAngle

  const y = Math.sin(dLambda) * Math.cos(phi2)
  const x = Math.cos(phi1) * Math.sin(phi2) - Math.sin(phi1) * Math.cos(phi2) * Math.cos(dLambda)
  const rawDegrees = Math.atan2(y, x) * RAD_TO_DEG
  const degrees = ((rawDegrees % 360) + 360) % 360
  const natoMils = Math.round((degrees / 360) * 6400) % 6400

  return {
    meters,
    kilometers: meters / 1000,
    nauticalMiles: meters / METERS_PER_NAUTICAL_MILE,
    degrees,
    natoMils
  }
}

export function measurePolyline(
  points: readonly { readonly latitude: number; readonly longitude: number }[]
): PolylineMeasurement {
  if (points.length < 2) {
    return { totalMeters: 0, totalKilometers: 0, totalNauticalMiles: 0, lastLeg: null, legCount: 0 }
  }
  let totalMeters = 0
  let lastLeg: GeodesicMeasurement | null = null
  for (let i = 1; i < points.length; i += 1) {
    const leg = distanceAndBearing(
      points[i - 1].latitude,
      points[i - 1].longitude,
      points[i].latitude,
      points[i].longitude
    )
    totalMeters += leg.meters
    lastLeg = leg
  }
  return {
    totalMeters,
    totalKilometers: totalMeters / 1000,
    totalNauticalMiles: totalMeters / METERS_PER_NAUTICAL_MILE,
    lastLeg,
    legCount: points.length - 1
  }
}

export interface GeoPoint {
  readonly latitude: number
  readonly longitude: number
}

/**
 * Compute the spherical geodesic destination point given a start WGS84 coordinate,
 * distance in meters, and initial true bearing in degrees clockwise from North.
 */
export function destinationPoint(
  lat: number,
  lon: number,
  distanceMeters: number,
  bearingDeg: number
): GeoPoint {
  if (
    !Number.isFinite(lat) || !Number.isFinite(lon)
    || !Number.isFinite(distanceMeters) || !Number.isFinite(bearingDeg)
    || distanceMeters <= 0
  ) {
    return { latitude: lat, longitude: lon }
  }
  const phi1 = lat * DEG_TO_RAD
  const lambda1 = lon * DEG_TO_RAD
  const theta = bearingDeg * DEG_TO_RAD
  const delta = distanceMeters / MEAN_EARTH_RADIUS_M

  const sinPhi1 = Math.sin(phi1)
  const cosPhi1 = Math.cos(phi1)
  const sinDelta = Math.sin(delta)
  const cosDelta = Math.cos(delta)

  const sinPhi2 = Math.max(-1, Math.min(1, sinPhi1 * cosDelta + cosPhi1 * sinDelta * Math.cos(theta)))
  const phi2 = Math.asin(sinPhi2)
  const lambda2 = lambda1 + Math.atan2(
    Math.sin(theta) * sinDelta * cosPhi1,
    cosDelta - sinPhi1 * sinPhi2
  )

  const lat2 = phi2 * RAD_TO_DEG
  const rawLon2 = lambda2 * RAD_TO_DEG
  const lon2 = rawLon2 === 180 ? 180 : (((rawLon2 + 180) % 360) + 360) % 360 - 180
  return { latitude: lat2, longitude: lon2 }
}

/**
 * Build a closed GeoJSON LinearRing (`[lon, lat][]`, length `steps + 1`)
 * approximating a geodesic circle of `radiusMeters` around `(lat, lon)`.
 */
export function buildRangeRingPolygon(
  lat: number,
  lon: number,
  radiusMeters: number,
  steps = 64
): [number, number][] {
  if (
    !Number.isFinite(lat) || !Number.isFinite(lon)
    || !Number.isFinite(radiusMeters) || radiusMeters <= 0
    || lat < -85 || lat > 85 || lon < -180 || lon > 180
  ) {
    return []
  }
  const count = Math.max(16, Math.min(360, Math.round(Number.isFinite(steps) ? steps : 64)))
  const ring: [number, number][] = []
  for (let i = 0; i < count; i += 1) {
    const bearing = (i / count) * 360
    const pt = destinationPoint(lat, lon, radiusMeters, bearing)
    ring.push([pt.longitude, pt.latitude])
  }
  if (ring.length > 0) {
    ring.push([ring[0][0], ring[0][1]])
  }
  return ring
}

/**
 * Format a range ring radius in meters into a compact tactical label (e.g. `500 m`, `1 km`, `2.5 km`).
 */
export function formatRangeRadius(meters: number): string {
  if (!Number.isFinite(meters) || meters <= 0) return "0 m"
  if (meters < 1000) return `${Math.round(meters)} m`
  const km = meters / 1000
  const formatted = Number.isInteger(km) ? String(km) : String(Number(km.toFixed(2)))
  return `${formatted} km`
}

const MIN_RING_METERS = 10
const MAX_RING_METERS = 500_000
const MAX_RING_COUNT = 6

/**
 * Parse a comma- or semicolon-separated list of range ring radii (e.g. `"500m, 1km, 5km"`,
 * `"500, 1000, 5000"`, `"1.5nm"`) into sorted unique positive meter values (1..=6 rings).
 * Returns `null` if the input contains invalid tokens or yields no valid radii.
 */
export function parseRangeRadii(raw: string): number[] | null {
  const parts = raw
    .split(/[,;]+/)
    .map((part) => part.trim())
    .filter((part) => part.length > 0)
  if (parts.length === 0 || parts.length > MAX_RING_COUNT) return null
  const values = new Set<number>()
  for (const part of parts) {
    const match = /^(\d+(?:\.\d+)?)\s*(m|km|nm)?$/i.exec(part)
    if (!match) return null
    const num = Number(match[1])
    if (!Number.isFinite(num) || num <= 0) return null
    const unit = (match[2] ?? "m").toLowerCase()
    const meters = unit === "km"
      ? num * 1000
      : unit === "nm"
        ? num * METERS_PER_NAUTICAL_MILE
        : num
    const rounded = Math.round(meters)
    if (rounded < MIN_RING_METERS || rounded > MAX_RING_METERS) return null
    values.add(rounded)
  }
  if (values.size === 0) return null
  return [...values].sort((a, b) => a - b)
}
