/**
 * Pure-TypeScript AAR timeline playback frame computation from `/map/api/history?format=json` records.
 */

export type PlaybackAffiliation = "friendly" | "hostile" | "neutral" | "unknown" | "other"

function affiliationForCotType(cotType: string): PlaybackAffiliation {
  const normalized = cotType.trim().toLowerCase()
  if (normalized.startsWith("a-f")) return "friendly"
  if (normalized.startsWith("a-h")) return "hostile"
  if (normalized.startsWith("a-n")) return "neutral"
  if (normalized.startsWith("a-u")) return "unknown"
  return "other"
}

export interface HistoryPointRecord {
  readonly channel: string
  readonly uid: string
  readonly callsign: string
  readonly cotType: string
  readonly lat: number
  readonly lon: number
  readonly hae: number | null
  readonly recordedAtMs: number
  readonly staleAtMs: number | null
}

export interface PlaybackTrack {
  readonly id: string
  readonly uid: string
  readonly label: string
  readonly cotType: string
  readonly channels: readonly string[]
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

export interface PlaybackTrailFeature {
  readonly type: "Feature"
  readonly geometry: {
    readonly type: "LineString"
    readonly coordinates: [number, number][]
  }
  readonly properties: {
    readonly kind: "track"
    readonly channel: string
    readonly uid: string
    readonly callsign: string
    readonly cotType: string
    readonly affiliation: PlaybackAffiliation
  }
}

export interface PlaybackFrame {
  readonly tracks: readonly PlaybackTrack[]
  readonly trails: readonly PlaybackTrailFeature[]
}

const DEFAULT_CURRENT_WINDOW_MS = 120_000

/**
 * Compute replayed track positions and cumulative trails at `cursorMs` from chronological
 * historical observations, respecting active COP channel, affiliation, and text filters.
 */
export function computePlaybackFrame(
  records: readonly HistoryPointRecord[],
  cursorMs: number,
  filters: {
    readonly query: string
    readonly channelFilter: string
    readonly affiliationFilter: "all" | PlaybackAffiliation
    readonly freshnessFilter: "all" | "live" | "stale"
  }
): PlaybackFrame {
  const q = filters.query.trim().toLowerCase()
  const grouped = new Map<string, HistoryPointRecord[]>()
  for (const rec of records) {
    if (rec.recordedAtMs > cursorMs) continue
    if (filters.channelFilter && rec.channel !== filters.channelFilter) continue
    const key = `${rec.channel}\u0000${rec.uid}`
    let list = grouped.get(key)
    if (!list) {
      list = []
      grouped.set(key, list)
    }
    list.push(rec)
  }

  const tracks: PlaybackTrack[] = []
  const trails: PlaybackTrailFeature[] = []

  for (const [key, list] of grouped) {
    const last = list[list.length - 1]
    const affiliation = affiliationForCotType(last.cotType)
    if (filters.affiliationFilter !== "all" && affiliation !== filters.affiliationFilter) continue
    if (q && !last.callsign.toLowerCase().includes(q) && !last.uid.toLowerCase().includes(q)) continue

    const staleAtMs = last.staleAtMs ?? (last.recordedAtMs + DEFAULT_CURRENT_WINDOW_MS)
    const current = staleAtMs > cursorMs && (cursorMs - last.recordedAtMs) < DEFAULT_CURRENT_WINDOW_MS
    if (filters.freshnessFilter === "live" && !current) continue
    if (filters.freshnessFilter === "stale" && current) continue

    tracks.push({
      id: `playback:${key}`,
      uid: last.uid,
      label: last.callsign,
      cotType: last.cotType,
      channels: [last.channel],
      latitude: last.lat,
      longitude: last.lon,
      updatedAt: last.recordedAtMs / 1000,
      staleAt: staleAtMs / 1000,
      receivedAt: last.recordedAtMs / 1000,
      current
    })

    if (list.length >= 2) {
      trails.push({
        type: "Feature",
        geometry: {
          type: "LineString",
          coordinates: list.map((pt) => [pt.lon, pt.lat])
        },
        properties: {
          kind: "track",
          channel: last.channel,
          uid: last.uid,
          callsign: last.callsign,
          cotType: last.cotType,
          affiliation
        }
      })
    }
  }

  tracks.sort((a, b) => Number(a.current) - Number(b.current) || a.label.localeCompare(b.label) || a.id.localeCompare(b.id))
  return { tracks, trails }
}
