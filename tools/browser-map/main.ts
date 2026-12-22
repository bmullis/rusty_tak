import { Command, Component, Subscription, UiSchema } from "@effect/ui"
import type { View } from "@effect/ui"
import { BrowserHost, Html } from "@effect/ui/html"
import { Effect, Layer, Schema, Stream } from "effect"
import "maplibre-gl/dist/maplibre-gl.css"
import workerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?worker&url"
import "./tokens.css"
import "./style.css"
import {
  AdminMessage, AdminState, adminEffectCommands, adminUpdate, downloadHistoryExport,
  initialAdminState, renderAdminWorkspace
} from "./admin.ts"
import {
  AFFILIATION_LABELS, DOMAIN_LABELS, classifyCotAffiliation, classifyCotDomain, renderCotSymbol
} from "./cot_symbol.ts"
import type { CotAffiliation, CotSymbolOptions } from "./cot_symbol.ts"
import {
  formatZuluDtg, formatZuluTime, latLonToMgrs, measurePolyline, parseRangeRadii
} from "./mgrs.ts"
import { computePlaybackFrame } from "./playback.ts"
import type { HistoryPointRecord, PlaybackTrailFeature } from "./playback.ts"
import { formatConnectionStatus, sseBackoffDelayMs } from "./sse_state.ts"
import {
  formatBattery, formatCourse, formatSpeed, isLowBattery, parseAnchorCoords, projectWatchlist
} from "./telemetry.ts"
import {
  GEOFENCE_MAX_VERTICES, GEOFENCE_MIN_VERTICES, formatGeofenceAffiliation,
  formatTransitionLabel, formatTriggerMode, unacknowledgedBreaches
} from "./geofence.ts"
import { isSameOriginBrowserPlayable } from "./video_preview.ts"
import {
  MapViewport, emergencyOverlayKey as emergencyKey, isVectorBasemap
} from "./map_viewport.ts"

const Track = Schema.Struct({
  id: Schema.String, uid: Schema.String, label: Schema.String,
  cotType: Schema.optional(Schema.String),
  channels: Schema.optional(Schema.Array(Schema.String)),
  latitude: Schema.Number, longitude: Schema.Number,
  updatedAt: Schema.Number, staleAt: Schema.Number, receivedAt: Schema.Number,
  current: Schema.Boolean,
  speedMps: Schema.optional(Schema.Number),
  courseDeg: Schema.optional(Schema.Number),
  batteryPct: Schema.optional(Schema.Number)
})
const TocAnchorSchema = Schema.Struct({
  latitude: Schema.Number,
  longitude: Schema.Number,
  label: Schema.String
})
type TocAnchorState = typeof TocAnchorSchema.Type
const Emergency = Schema.Struct({
  uid: Schema.String, channel: Schema.String, callsign: Schema.String,
  emergencyType: Schema.String, cotType: Schema.String,
  latitude: Schema.Number, longitude: Schema.Number,
  activatedAt: Schema.Number, expiresAt: Schema.Number
})
const Basemap = Schema.Struct({
  name: Schema.String, attribution: Schema.String, tiles: Schema.String,
  bounds: Schema.Array(Schema.Number), minzoom: Schema.Number, maxzoom: Schema.Number,
  format: Schema.optional(Schema.String),
  tileType: Schema.optional(Schema.String),
  source: Schema.optional(Schema.String),
  center: Schema.optional(Schema.NullOr(Schema.Array(Schema.Number))),
  description: Schema.optional(Schema.NullOr(Schema.String))
})
const SPOTS = [
  { color: -65536, name: "Red" },
  { color: -16776961, name: "Blue" },
  { color: -16711936, name: "Green" },
  { color: -256, name: "Yellow" },
  { color: -1, name: "White" }
] as const
const SpotColor = Schema.Literals(SPOTS.map((spot) => spot.color))
const spotName = (color: number) => (SPOTS.find((spot) => spot.color === color) ?? SPOTS[0]).name
const spotClass = (color: number) => `spot-${spotName(color).toLowerCase()}`
const Panel = Schema.Literals(["tracks", "watchlist", "geofences", "points", "objects", "chat", "videos"])
type Panel = typeof Panel.Type
const Selection = Schema.Struct({ panel: Panel, id: Schema.String })
type Selection = typeof Selection.Type
const TrailWindow = Schema.Literals(["off", "15m", "1h", "4h"])
type TrailWindow = typeof TrailWindow.Type
const TRAIL_WINDOWS = [["off", "Off"], ["15m", "15m"], ["1h", "1h"], ["4h", "4h"]] as const
const TRAIL_WINDOW_MS: Record<Exclude<TrailWindow, "off">, number> = {
  "15m": 15 * 60_000,
  "1h": 60 * 60_000,
  "4h": 4 * 60 * 60_000
}
const PlaybackWindow = Schema.Literals(["15m", "1h", "4h", "24h"])
type PlaybackWindow = typeof PlaybackWindow.Type
const PLAYBACK_WINDOWS = [["15m", "15m"], ["1h", "1h"], ["4h", "4h"], ["24h", "24h"]] as const
const PLAYBACK_WINDOW_MS: Record<PlaybackWindow, number> = {
  "15m": 15 * 60_000,
  "1h": 60 * 60_000,
  "4h": 4 * 60 * 60_000,
  "24h": 24 * 60 * 60_000
}
const PlaybackSpeed = Schema.Literals([1, 2, 10])
type PlaybackSpeed = typeof PlaybackSpeed.Type
const PLAYBACK_SPEEDS = [1, 2, 10] as const
const DEFAULT_RING_RADII: readonly number[] = [500, 1000, 5000]
const DEFAULT_RING_INPUT = "500m, 1km, 5km"
const RING_PRESETS = [
  { label: "500m / 1km / 5km", value: "500m, 1km, 5km", radii: [500, 1000, 5000] },
  { label: "1km / 2km / 5km", value: "1km, 2km, 5km", radii: [1000, 2000, 5000] },
  { label: "2km / 5km / 10km", value: "2km, 5km, 10km", radii: [2000, 5000, 10000] }
] as const
const ChatMessage = Schema.Struct({
  id: Schema.String,
  channel: Schema.String,
  channels: Schema.Array(Schema.String),
  callsign: Schema.String,
  message: Schema.String,
  sentAt: Schema.Number,
  source: Schema.String
})
type ChatMessage = typeof ChatMessage.Type
const ChatSnapshot = Schema.Struct({
  messages: Schema.Array(ChatMessage),
  channels: Schema.Array(Schema.String),
  sendChannels: Schema.Array(Schema.String),
  maxMessageLength: Schema.Number
})
type ChatSnapshot = typeof ChatSnapshot.Type
const readChatSnapshot = Schema.decodeUnknownSync(ChatSnapshot)
const MapVideoFeed = Schema.Struct({
  uid: Schema.String,
  alias: Schema.String,
  protocol: Schema.String,
  url: Schema.String,
  host: Schema.String,
  port: Schema.NullOr(Schema.Number),
  path: Schema.String,
  active: Schema.Boolean,
  channel: Schema.String,
  createdAt: Schema.String,
  updatedAt: Schema.String
})
type MapVideoFeed = typeof MapVideoFeed.Type
const MapVideosSnapshot = Schema.Struct({
  configured: Schema.Boolean,
  feeds: Schema.Array(MapVideoFeed)
})
type MapVideosSnapshot = typeof MapVideosSnapshot.Type
const readMapVideosSnapshot = Schema.decodeUnknownSync(MapVideosSnapshot)
const GeofenceTriggerMode = Schema.Literals(["enter", "exit", "both"])
type GeofenceTriggerMode = typeof GeofenceTriggerMode.Type
const GeofenceAffiliation = Schema.Literals(["all", "friendly", "hostile", "neutral", "unknown"])
type GeofenceAffiliation = typeof GeofenceAffiliation.Type
const GeofenceTransition = Schema.Literals(["enter", "exit"])
const GeofenceVertex = Schema.Tuple([Schema.Number, Schema.Number])
type GeofenceVertex = typeof GeofenceVertex.Type
const GeofenceRule = Schema.Struct({
  id: Schema.Number,
  name: Schema.String,
  channel: Schema.String,
  triggerMode: GeofenceTriggerMode,
  affiliation: GeofenceAffiliation,
  vertices: Schema.Array(GeofenceVertex),
  enabled: Schema.Boolean,
  broadcastCot: Schema.Boolean,
  createdAt: Schema.Number,
  updatedAt: Schema.Number,
  canManage: Schema.Boolean
})
type GeofenceRule = typeof GeofenceRule.Type
const GeofenceBreach = Schema.Struct({
  id: Schema.Number,
  ruleId: Schema.Number,
  ruleName: Schema.String,
  channel: Schema.String,
  uid: Schema.String,
  callsign: Schema.String,
  cotType: Schema.String,
  affiliation: Schema.String,
  transition: GeofenceTransition,
  latitude: Schema.Number,
  longitude: Schema.Number,
  occurredAt: Schema.Number,
  acknowledgedAt: Schema.NullOr(Schema.Number),
  acknowledgedBy: Schema.NullOr(Schema.String),
  canAcknowledge: Schema.Boolean
})
type GeofenceBreach = typeof GeofenceBreach.Type
const GeofencesSnapshot = Schema.Struct({
  configured: Schema.Boolean,
  rules: Schema.Array(GeofenceRule),
  breaches: Schema.Array(GeofenceBreach),
  sendChannels: Schema.Array(Schema.String)
})
type GeofencesSnapshot = typeof GeofencesSnapshot.Type
const GeofenceRulesResponse = Schema.Struct({
  configured: Schema.Boolean,
  rules: Schema.Array(GeofenceRule),
  sendChannels: Schema.optional(Schema.Array(Schema.String))
})
const GeofenceBreachesResponse = Schema.Struct({
  configured: Schema.Boolean,
  breaches: Schema.Array(GeofenceBreach)
})
const GeofenceDraft = Schema.Struct({
  name: Schema.String,
  channel: Schema.String,
  triggerMode: GeofenceTriggerMode,
  affiliation: GeofenceAffiliation,
  broadcastCot: Schema.Boolean,
  vertices: Schema.Array(GeofenceVertex)
})
type GeofenceDraft = typeof GeofenceDraft.Type
const readGeofencesSnapshot = Schema.decodeUnknownSync(GeofencesSnapshot)
const readGeofenceRulesResponse = Schema.decodeUnknownSync(GeofenceRulesResponse)
const readGeofenceBreachesResponse = Schema.decodeUnknownSync(GeofenceBreachesResponse)
const readGeofenceRule = Schema.decodeUnknownSync(GeofenceRule)
const readGeofenceBreach = Schema.decodeUnknownSync(GeofenceBreach)
const breachedRuleIdsFrom = (breaches: readonly GeofenceBreach[]) =>
  Array.from(new Set(unacknowledgedBreaches(breaches).map((b) => b.ruleId)))
const Location = Schema.Struct({ latitude: Schema.Number, longitude: Schema.Number })
const DraftMarker = Schema.Struct({ ...Location.fields, name: Schema.String, color: SpotColor })
const OBJECT_KINDS = ["polygon", "route", "location"] as const
const ObjectKind = Schema.Literals(OBJECT_KINDS)
const Geometry = Schema.Struct({ kind: ObjectKind, vertices: Schema.Array(Location) })
const MAX_VERTICES = 32
const OBJECT_TYPES = {
  polygon: { label: "Polygon", vertices: "vertices", singular: "vertex", symbol: "⬠", min: 3, max: MAX_VERTICES },
  route: { label: "Route", vertices: "waypoints", singular: "waypoint", symbol: "↝", min: 2, max: MAX_VERTICES },
  location: { label: "Location", vertices: "coordinates", singular: "location", symbol: "◇", min: 1, max: 1 }
} as const
const objectName = (kind: typeof ObjectKind.Type) => OBJECT_TYPES[kind].label
const SharedPoint = Schema.Struct({
  uid: Schema.String, name: Schema.String, latitude: Schema.Number, longitude: Schema.Number,
  channel: Schema.String, createdAt: Schema.Number, expiresAt: Schema.Number,
  color: Schema.optional(SpotColor), geometry: Schema.optional(Geometry),
  mine: Schema.Boolean, canWithdraw: Schema.Boolean
})
const Sharing = Schema.Struct({
  points: Schema.Array(SharedPoint), objects: Schema.optional(Schema.Array(SharedPoint)), shareChannels: Schema.Array(Schema.String),
  minLifetime: Schema.Number, maxLifetime: Schema.Number
})
const Snapshot = Schema.Struct({
  tiles: Schema.NullOr(Schema.String), basemap: Schema.NullOr(Basemap), tracks: Schema.Array(Track),
  channels: Schema.optional(Schema.Array(Schema.String)),
  emergencies: Schema.optional(Schema.Array(Emergency)),
  sharing: Schema.optional(Schema.NullOr(Sharing)),
  isAdmin: Schema.optional(Schema.Boolean),
  historyConfigured: Schema.optional(Schema.Boolean),
  videoConfigured: Schema.optional(Schema.Boolean),
  geofenceConfigured: Schema.optional(Schema.Boolean)
})
const AffiliationFilter = Schema.Literals(["all", "friendly", "hostile", "neutral", "unknown", "other"])
type AffiliationFilter = typeof AffiliationFilter.Type
const FreshnessFilter = Schema.Literals(["all", "live", "stale"])
type FreshnessFilter = typeof FreshnessFilter.Type
const CursorPosition = Schema.Struct({
  latitude: Schema.Number,
  longitude: Schema.Number,
  source: Schema.Literals(["cursor", "center"])
})
type CursorPosition = typeof CursorPosition.Type
const SharedFields = { name: Schema.String, channel: Schema.String }
const DraftFields = { ...SharedFields, lifetime: Schema.Number }
const Draft = Schema.Union([
  Schema.Struct({ ...DraftMarker.fields, ...DraftFields, kind: Schema.Literal("spot") }),
  Schema.Struct({ ...Geometry.fields, ...DraftFields })
])
const ShareRequest = Schema.Union([
  Schema.Struct({ ...DraftMarker.fields, ...SharedFields, expiresAt: Schema.Number }),
  Schema.Struct({ ...Geometry.fields, ...SharedFields, expiresAt: Schema.Number })
])
const ConnectionStatusSchema = Schema.Literals(["live", "reconnecting", "offline", "denied"])
const FeedTransportSchema = Schema.Literals(["sse", "polling"])
const Feed = Schema.Struct({ ...Snapshot.fields, status: ConnectionStatusSchema, transport: FeedTransportSchema })
type Track = typeof Track.Type
type Emergency = typeof Emergency.Type
type Basemap = typeof Basemap.Type
type SharedPoint = typeof SharedPoint.Type
type Draft = typeof Draft.Type
type Location = typeof Location.Type
const pointsPanel = (point: SharedPoint) => point.geometry ? "objects" : "points"
const sharedItems = (sharing: typeof Sharing.Type | null | undefined) =>
  [...sharing?.points ?? [], ...sharing?.objects ?? []]
const readSnapshot = Schema.decodeUnknownSync(Snapshot)
const empty = {
  tiles: null, basemap: null, tracks: [], channels: [] as readonly string[], emergencies: [] as readonly Emergency[],
  sharing: null, isAdmin: false, historyConfigured: false, videoConfigured: false, geofenceConfigured: false
}
// Expiry choices offered before sharing; the server accepts one minute to seven days.
const LIFETIMES = [
  [5 * 60, "5 minutes"], [15 * 60, "15 minutes"], [60 * 60, "1 hour"], [4 * 3600, "4 hours"],
  [12 * 3600, "12 hours"], [24 * 3600, "24 hours"], [7 * 86400, "7 days"]
] as const
// The displayed expiry and the request use the same clock sample.
const draftExpiry = (now: number, draft: Draft) => Math.floor(now / 1000) + draft.lifetime
async function postJson(path: string, body: unknown) {
  try {
    const response = await fetch(path, {
      method: "POST", headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body), signal: AbortSignal.timeout(5000)
    })
    if (response.ok) return null
    const reply = await response.json().catch(() => null) as { error?: string } | null
    return reply?.error ?? `Request refused (${response.status}).`
  } catch {
    return "Rusty TAK did not answer. Try again."
  }
}

// Last reports sort first so a teammate who stopped reporting is visible without searching.
const ordered = (list: readonly Track[]) => [...list].sort((a, b) =>
  Number(a.current) - Number(b.current) || a.label.localeCompare(b.label) || a.id.localeCompare(b.id))
const dateTimeOptions = {
  year: "numeric", month: "short", day: "numeric", hour: "numeric", minute: "2-digit", second: "2-digit"
} as const
const localDateTime = new Intl.DateTimeFormat(undefined, { ...dateTimeOptions, timeZoneName: "short" })
const utcDateTime = new Intl.DateTimeFormat(undefined, { ...dateTimeOptions, timeZone: "UTC" })
const localTime = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit", second: "2-digit" })
const relativeTime = new Intl.RelativeTimeFormat(undefined, { style: "short", numeric: "auto" })
const isoTime = (seconds: number) => new Date(seconds * 1000).toISOString()
const localLabel = (seconds: number) => localDateTime.format(seconds * 1000)
const utcLabel = (seconds: number) => `${utcDateTime.format(seconds * 1000)} UTC`
function relativeLabel(seconds: number, now: number) {
  const difference = seconds - now / 1000
  const magnitude = Math.abs(difference)
  if (magnitude < 60) return relativeTime.format(Math.round(difference), "second")
  if (magnitude < 3600) return relativeTime.format(Math.round(difference / 60), "minute")
  if (magnitude < 86400) return relativeTime.format(Math.round(difference / 3600), "hour")
  return relativeTime.format(Math.round(difference / 86400), "day")
}
function authorizedChannelList(channels: readonly string[] | undefined, list: readonly Track[]): string[] {
  const set = new Set<string>(channels ?? [])
  for (const track of list) {
    for (const ch of track.channels ?? []) set.add(ch)
  }
  return [...set].sort()
}

function filterTracks(
  list: readonly Track[],
  query: string,
  channelFilter: string,
  affiliationFilter: AffiliationFilter,
  freshnessFilter: FreshnessFilter
): Track[] {
  const q = query.trim().toLowerCase()
  return ordered(list.filter((track) => {
    if (q && !track.label.toLowerCase().includes(q) && !track.uid.toLowerCase().includes(q)) return false
    if (channelFilter && !(track.channels ?? []).includes(channelFilter)) return false
    if (affiliationFilter !== "all" && classifyCotAffiliation(track.cotType ?? "") !== affiliationFilter) return false
    if (freshnessFilter === "live" && !track.current) return false
    if (freshnessFilter === "stale" && track.current) return false
    return true
  }))
}

interface CopCounts {
  friendly: number
  hostile: number
  neutral: number
  unknown: number
  other: number
  stale: number
  total: number
}

function computeCopCounts(list: readonly Track[], channelFilter: string): CopCounts {
  const counts: CopCounts = { friendly: 0, hostile: 0, neutral: 0, unknown: 0, other: 0, stale: 0, total: 0 }
  for (const track of list) {
    if (channelFilter && !(track.channels ?? []).includes(channelFilter)) continue
    counts.total += 1
    const aff: CotAffiliation = classifyCotAffiliation(track.cotType ?? "")
    counts[aff] += 1
    if (!track.current) counts.stale += 1
  }
  return counts
}

function formatDistanceMeters(meters: number): string {
  return `${Math.round(meters).toLocaleString("en-US")} m`
}

function formatAzimuth(degrees: number, natoMils: number): string {
  const deg = String(Math.round(degrees) % 360).padStart(3, "0")
  const mils = String(natoMils).padStart(4, "0")
  return `${deg}° (${mils} mils)`
}
const initial = { ...empty, status: "reconnecting" as const, transport: "sse" as const }
// Keep the last live snapshot through brief poll hiccups before switching to Offline.
const OFFLINE_AFTER_FAILURES = 3
const POLL_FALLBACK_INTERVAL_MS = 1000

let rawLiveTrails: readonly PlaybackTrailFeature[] = []
let rawPlaybackRecords: readonly HistoryPointRecord[] = []

function filterLiveTrails(
  list: readonly PlaybackTrailFeature[],
  query: string,
  channelFilter: string,
  affiliationFilter: AffiliationFilter,
  freshnessFilter: FreshnessFilter,
  liveTracks: readonly Track[]
): PlaybackTrailFeature[] {
  const q = query.trim().toLowerCase()
  const freshnessByUid = new globalThis.Map<string, boolean>()
  for (const t of liveTracks) {
    freshnessByUid.set(t.uid, t.current)
  }
  return list.filter((feature) => {
    const p = feature.properties
    if (channelFilter && p.channel !== channelFilter) return false
    if (affiliationFilter !== "all" && p.affiliation !== affiliationFilter) return false
    if (q && !p.callsign.toLowerCase().includes(q) && !p.uid.toLowerCase().includes(q)) return false
    if (freshnessFilter !== "all" && freshnessByUid.has(p.uid)) {
      const isCurrent = freshnessByUid.get(p.uid) === true
      if (freshnessFilter === "live" && !isCurrent) return false
      if (freshnessFilter === "stale" && isCurrent) return false
    }
    return true
  })
}

const viewport = new MapViewport()
viewport.mount("map", workerUrl)
const unsubscribeViewport = viewport.subscribe({
  onPickedLocation: (detail) => {
    window.dispatchEvent(new CustomEvent("map-picked", { detail }))
  },
  onSelected: (detail) => {
    window.dispatchEvent(new CustomEvent("map-selected", { detail }))
  },
  onDraftMoved: (detail) => {
    window.dispatchEvent(new CustomEvent("draft-moved", { detail }))
  },
  onCursorMoved: (detail) => {
    window.dispatchEvent(new CustomEvent("cursor-moved", { detail }))
  },
  onEmergencyFocused: (detail) => {
    window.dispatchEvent(new CustomEvent("emergency-focused", { detail }))
  }
})
window.addEventListener("beforeunload", () => {
  unsubscribeViewport()
  viewport.unmount()
})

const Draw = Command.make("map/Draw", {
  args: {
    tiles: Snapshot.fields.tiles, basemap: Snapshot.fields.basemap, tracks: Snapshot.fields.tracks,
    emergencies: Schema.Array(Emergency),
    points: Schema.Array(SharedPoint), selection: Schema.NullOr(Selection)
  },
  mode: "switch"
}, (value) => Effect.sync(() => {
  viewport.sync({
    tiles: value.tiles,
    basemap: value.basemap,
    points: value.points,
    emergencies: value.emergencies,
    tracks: value.tracks,
    selection: value.selection
  })
  return Component.noop
}))
const FocusEmergency = Command.make("map/FocusEmergency", { args: Location.fields },
  ({ latitude, longitude }) => Effect.sync(() => {
    viewport.focusLocation(latitude, longitude, 14)
    return Component.noop
  }))
const PreviewPoint = Command.make("map/PreviewPoint", { args: { draft: Schema.NullOr(Draft), placing: Schema.optional(Schema.Boolean) } },
  ({ draft, placing }) => Effect.sync(() => {
    viewport.sync({ draft, placingPoint: placing ?? false })
    return Component.noop
  }))
const FocusCanvas = Command.make("map/FocusCanvas", { args: {} },
  () => Effect.sync(() => { viewport.focusCanvas(); return Component.noop }))
const Focus = Command.make("map/Focus", { args: { selection: Schema.NullOr(Selection) } },
  ({ selection }) => Effect.sync(() => {
    viewport.focusSelection(selection)
    return Component.noop
  }))
const Fit = Command.make("map/Fit", { args: {} },
  () => Effect.sync(() => { viewport.fitAll(); return Component.noop }))
const LayerStyle = Command.make("map/Imagery", { args: { enabled: Schema.Boolean } },
  ({ enabled }) => Effect.sync(() => {
    viewport.sync({ imagery: enabled })
    return Component.noop
  }))
const SetMapVisibility = Command.make("workspace/SetMapVisibility", { args: { hidden: Schema.Boolean } },
  ({ hidden }) => Effect.sync(() => {
    viewport.setHidden(hidden)
    return Component.noop
  }))
const SetBigBoard = Command.make("workspace/SetBigBoard", { args: { enabled: Schema.Boolean } },
  ({ enabled }) => Effect.sync(() => {
    viewport.setBigBoard(enabled)
    return Component.noop
  }))
const DrawRuler = Command.make("map/DrawRuler", {
  args: { points: Schema.Array(Location), active: Schema.Boolean }
}, ({ points: nextPoints, active }) => Effect.sync(() => {
  viewport.sync({ ruler: { points: nextPoints, active } })
  return Component.noop
}))
const DrawRings = Command.make("map/DrawRings", {
  args: { center: Schema.NullOr(Location), radii: Schema.Array(Schema.Number), placing: Schema.Boolean }
}, ({ center, radii, placing }) => Effect.sync(() => {
  viewport.sync({ rings: { center, radii, placing } })
  return Component.noop
}))
const DrawTocAnchor = Command.make("map/DrawTocAnchor", {
  args: { anchor: Schema.NullOr(TocAnchorSchema), placing: Schema.Boolean }
}, ({ anchor, placing }) => Effect.sync(() => {
  viewport.sync({ tocAnchor: { anchor, placing } })
  return Component.noop
}))
const DrawGeofences = Command.make("map/DrawGeofences", {
  args: {
    rules: Schema.Array(GeofenceRule),
    breachedRuleIds: Schema.Array(Schema.Number),
    draftVertices: Schema.NullOr(Schema.Array(GeofenceVertex))
  }
}, ({ rules, breachedRuleIds, draftVertices }) => Effect.sync(() => {
  viewport.sync({ geofences: { rules, breachedRuleIds, draftVertices } })
  return Component.noop
}))
const FocusGeofence = Command.make("map/FocusGeofence", {
  args: { vertices: Schema.Array(GeofenceVertex) }
}, ({ vertices }) => Effect.sync(() => {
  viewport.focusBounds(vertices, 72, 15)
  return Component.noop
}))
const DrawTrails = Command.make("map/DrawTrails", {
  args: {
    mode: Schema.Literals(["off", "live", "playback"]),
    query: Schema.String,
    channelFilter: Schema.String,
    affiliationFilter: AffiliationFilter,
    freshnessFilter: FreshnessFilter,
    liveTracks: Schema.Array(Track),
    playbackCursorMs: Schema.Number
  }
}, ({ mode, query, channelFilter, affiliationFilter, freshnessFilter, liveTracks, playbackCursorMs }) => Effect.sync(() => {
  if (mode === "off") {
    viewport.sync({ trails: [] })
    return Component.noop
  }
  if (mode === "playback") {
    const frame = computePlaybackFrame(rawPlaybackRecords, playbackCursorMs, {
      query, channelFilter, affiliationFilter, freshnessFilter
    })
    viewport.sync({ trails: frame.trails })
    return Component.noop
  }
  const filtered = filterLiveTrails(rawLiveTrails, query, channelFilter, affiliationFilter, freshnessFilter, liveTracks)
  viewport.sync({ trails: filtered })
  return Component.noop
}))

const Workspace = Schema.Literals(["map", "admin"])

const Message = UiSchema.TaggedEnum({
  Received: Feed.fields, SseDisconnected: {}, PollFailed: {}, ClockTick: { now: Schema.Number },
  Searched: { query: Schema.String },
  ChangedChannelFilter: { value: Schema.String },
  ChangedAffiliationFilter: { value: AffiliationFilter },
  ChangedFreshnessFilter: { value: FreshnessFilter },
  ClearedCopFilters: {},
  Selected: Selection.fields,
  OpenedPanel: { panel: Panel }, ClosedInspector: {}, RequestedWithdraw: {}, CancelledWithdraw: {},
  FocusedEmergency: { key: Schema.String, latitude: Schema.Number, longitude: Schema.Number },
  ClosedEmergencyInspector: {},
  CursorMoved: CursorPosition.fields,
  ClickedCopyMgrs: { mgrs: Schema.String },
  CopiedMgrsDone: { mgrs: Schema.String, ok: Schema.Boolean },
  ClickedRuler: {}, StartedRulerFrom: Location.fields, UndoRulerPoint: {}, ClearedRuler: {}, ExitedRuler: {},
  SelectedTrailWindow: { window: TrailWindow },
  TrailsRefreshTick: {},
  LiveTrailsLoaded: { count: Schema.Number },
  LiveTrailsFailed: {},
  ToggledPlayback: {},
  ChangedPlaybackWindow: { window: PlaybackWindow },
  PlaybackLoaded: { startMs: Schema.Number, endMs: Schema.Number, count: Schema.Number },
  PlaybackLoadFailed: { reason: Schema.String },
  ToggledPlaybackPlaying: {},
  ChangedPlaybackSpeed: { speed: PlaybackSpeed },
  ScrubbedPlayback: { cursorMs: Schema.Number },
  PlaybackTick: {},
  ReturnedToLive: {},
  ClickedRings: {},
  StartedRingsAt: { ...Location.fields, label: Schema.String },
  UpdatedRingsInput: { value: Schema.String },
  AppliedRingsInput: {},
  SelectedRingsPreset: { value: Schema.String, radii: Schema.Array(Schema.Number) },
  ClearedRings: {},
  DonePlacingRings: {},
  ToggledWatchlistPin: { uid: Schema.String, label: Schema.String },
  SelectedWatchlistTrack: { id: Schema.String },
  ClickedSetTocAnchorOnMap: {},
  CancelledTocAnchorPlacing: {},
  SetTocAnchor: TocAnchorSchema.fields,
  UpdatedTocAnchorInput: { value: Schema.String },
  AppliedTocAnchorInput: {},
  ClearedTocAnchor: {},
  ChatTick: {},
  ChatLoaded: { snapshot: ChatSnapshot },
  ChatLoadFailed: {},
  ChangedChatChannel: { channel: Schema.String },
  UpdatedChatCallsign: { value: Schema.String },
  UpdatedChatMessage: { value: Schema.String },
  SubmittedChat: {},
  SucceededSendChat: { message: ChatMessage },
  FailedSendChat: { reason: Schema.String },
  VideosLoaded: { snapshot: MapVideosSnapshot },
  VideosLoadFailed: {},
  ClickedCopyVideoUrl: { alias: Schema.String, url: Schema.String },
  CopiedVideoUrlDone: { alias: Schema.String, url: Schema.String, ok: Schema.Boolean },
  ToggledVideoPreview: { uid: Schema.String },
  GeofencesSynced: { snapshot: GeofencesSnapshot },
  GeofencesLoadFailed: {},
  ClickedNewGeofence: {},
  CancelledGeofenceDraft: {},
  UpdatedGeofenceDraftName: { value: Schema.String },
  ChangedGeofenceDraftChannel: { channel: Schema.String },
  ChangedGeofenceDraftTrigger: { triggerMode: GeofenceTriggerMode },
  ChangedGeofenceDraftAffiliation: { affiliation: GeofenceAffiliation },
  ToggledGeofenceDraftBroadcast: { broadcastCot: Schema.Boolean },
  UndoGeofenceVertex: {},
  ClearedGeofenceVertices: {},
  SubmittedGeofenceRule: {},
  SucceededCreateGeofenceRule: { rule: GeofenceRule },
  FailedGeofenceAction: { reason: Schema.String },
  ToggledGeofenceRule: { id: Schema.Number, name: Schema.String, enabled: Schema.Boolean },
  SucceededToggleGeofenceRule: { rule: GeofenceRule },
  RequestedDeleteGeofenceRule: { id: Schema.Number },
  CancelledDeleteGeofenceRule: {},
  ConfirmedDeleteGeofenceRule: { id: Schema.Number, name: Schema.String },
  SucceededDeleteGeofenceRule: { id: Schema.Number, name: Schema.String },
  FocusedGeofenceRule: { id: Schema.Number },
  FocusedGeofenceBreach: { latitude: Schema.Number, longitude: Schema.Number },
  ClickedAcknowledgeBreach: { id: Schema.Number, ruleName: Schema.String },
  SucceededAcknowledgeBreach: { breach: GeofenceBreach },
  ToggledBigBoard: {}, ExitedBigBoard: {},
  Fitted: {}, ClickedLayers: {}, ClickedExport: {}, ToggledImagery: {}, DismissedMenu: {},
  RequestedHistoryExport: { format: Schema.Literals(["kml", "geojson"]), uid: Schema.optional(Schema.String) },
  SucceededHistoryExport: { format: Schema.Literals(["kml", "geojson"]) },
  FailedHistoryExport: { reason: Schema.String },
  ClickedSharePoint: {}, ClickedShareObject: {}, ChoseObject: { kind: ObjectKind }, UndoVertex: {}, ChoseSpot: { color: SpotColor }, ClickedCancelShare: {}, PickedMapLocation: Location.fields,
  MovedDraft: Location.fields, ClickedRename: {}, UpdatedPointName: { value: Schema.String },
  ChangedChannel: { value: Schema.String },
  ChangedLifetime: { value: Schema.String }, SubmittedPoint: {},
  SucceededCreatePoint: { name: Schema.String, channel: Schema.String, panel: Panel },
  FailedCreatePoint: { reason: Schema.String },
  ClickedWithdraw: { uid: Schema.String, name: Schema.String },
  SucceededWithdrawPoint: { uid: Schema.String, name: Schema.String }, FailedWithdrawPoint: { reason: Schema.String },
  DismissedToast: {},
  SwitchedWorkspace: { workspace: Workspace },
  Admin: { message: AdminMessage }
})
const DismissToast = Command.make("workspace/DismissToast", { args: {}, mode: "switch" },
  () => Effect.sleep("5 seconds").pipe(Effect.as(Message.DismissedToast())))

const ExportMapHistory = Command.make("map/ExportHistory", {
  args: { format: Schema.Literals(["kml", "geojson"]), uid: Schema.optional(Schema.String) }
}, ({ format, uid }) =>
  Effect.promise(() => downloadHistoryExport(format, uid)).pipe(Effect.map((result) =>
    result.ok
      ? Message.SucceededHistoryExport({ format })
      : Message.FailedHistoryExport({ reason: result.error }))))

const CopyMgrs = Command.make("map/CopyMgrs", {
  args: { mgrs: Schema.String }
}, ({ mgrs }) =>
  Effect.promise(async () => {
    try {
      await navigator.clipboard.writeText(mgrs)
      return Message.CopiedMgrsDone({ mgrs, ok: true })
    } catch {
      return Message.CopiedMgrsDone({ mgrs, ok: false })
    }
  }))

const FetchLiveTrails = Command.make("map/FetchLiveTrails", {
  args: { window: Schema.Literals(["15m", "1h", "4h"]) },
  mode: "switch"
}, ({ window: win }) => Effect.promise(async () => {
  try {
    const since = new Date(Date.now() - TRAIL_WINDOW_MS[win]).toISOString()
    const response = await fetch(`/map/api/history?format=geojson&since=${encodeURIComponent(since)}&limit=5000`, {
      signal: AbortSignal.timeout(5000)
    })
    if (!response.ok) {
      rawLiveTrails = []
      return Message.LiveTrailsFailed()
    }
    const data = await response.json() as { features?: Array<{ geometry?: { type?: string; coordinates?: unknown }; properties?: Record<string, unknown> }> }
    const next: PlaybackTrailFeature[] = []
    for (const f of data.features ?? []) {
      if (f.geometry?.type !== "LineString" || !Array.isArray(f.geometry.coordinates)) continue
      const p = f.properties ?? {}
      if (p.kind !== "track") continue
      const coords: [number, number][] = []
      for (const c of f.geometry.coordinates) {
        if (Array.isArray(c) && typeof c[0] === "number" && typeof c[1] === "number") {
          coords.push([c[0], c[1]])
        }
      }
      if (coords.length < 2) continue
      const cotType = typeof p.cotType === "string" ? p.cotType : ""
      next.push({
        type: "Feature",
        geometry: { type: "LineString", coordinates: coords },
        properties: {
          kind: "track",
          channel: typeof p.channel === "string" ? p.channel : "",
          uid: typeof p.uid === "string" ? p.uid : "",
          callsign: typeof p.callsign === "string" ? p.callsign : "",
          cotType,
          affiliation: classifyCotAffiliation(cotType)
        }
      })
    }
    rawLiveTrails = next
    return Message.LiveTrailsLoaded({ count: next.length })
  } catch {
    return Message.LiveTrailsFailed()
  }
}))

const FetchPlaybackHistory = Command.make("map/FetchPlaybackHistory", {
  args: { window: PlaybackWindow },
  mode: "switch"
}, ({ window: win }) => Effect.promise(async () => {
  try {
    const now = Date.now()
    const since = new Date(now - PLAYBACK_WINDOW_MS[win]).toISOString()
    const response = await fetch(`/map/api/history?format=json&since=${encodeURIComponent(since)}&limit=5000`, {
      signal: AbortSignal.timeout(5000)
    })
    if (!response.ok) {
      const reply = await response.json().catch(() => null) as { error?: string } | null
      rawPlaybackRecords = []
      return Message.PlaybackLoadFailed({ reason: reply?.error ?? `History query failed (${response.status}).` })
    }
    const payload = await response.json() as {
      records?: Array<{
        channel?: string; uid?: string; callsign?: string; cotType?: string;
        lat?: number; lon?: number; hae?: number | null;
        recordedAt?: string; staleAt?: string | null
      }>
    }
    const parsed: HistoryPointRecord[] = []
    for (const r of payload.records ?? []) {
      if (typeof r.channel !== "string" || typeof r.uid !== "string" || typeof r.lat !== "number" || typeof r.lon !== "number" || typeof r.recordedAt !== "string") continue
      const recordedAtMs = Date.parse(r.recordedAt)
      if (!Number.isFinite(recordedAtMs)) continue
      const staleAtMs = typeof r.staleAt === "string" ? Date.parse(r.staleAt) : null
      parsed.push({
        channel: r.channel,
        uid: r.uid,
        callsign: typeof r.callsign === "string" && r.callsign ? r.callsign : r.uid,
        cotType: typeof r.cotType === "string" ? r.cotType : "",
        lat: r.lat,
        lon: r.lon,
        hae: typeof r.hae === "number" ? r.hae : null,
        recordedAtMs,
        staleAtMs: staleAtMs !== null && Number.isFinite(staleAtMs) ? staleAtMs : null
      })
    }
    parsed.sort((a, b) => a.recordedAtMs - b.recordedAtMs)
    rawPlaybackRecords = parsed
    if (parsed.length === 0) {
      return Message.PlaybackLoaded({ startMs: now - PLAYBACK_WINDOW_MS[win], endMs: now, count: 0 })
    }
    const first = parsed[0].recordedAtMs
    const last = parsed[parsed.length - 1].recordedAtMs
    const startMs = first === last ? last - 60_000 : first
    return Message.PlaybackLoaded({ startMs, endMs: last, count: parsed.length })
  } catch {
    return Message.PlaybackLoadFailed({ reason: "Unable to load track history." })
  }
}))

const LoadChat = Command.make("map/LoadChat", { args: {}, mode: "switch" }, () =>
  Effect.promise(async () => {
    try {
      const response = await fetch("/map/api/chat", { signal: AbortSignal.timeout(3000) })
      if (!response.ok) return Message.ChatLoadFailed()
      const snapshot = readChatSnapshot(await response.json())
      return Message.ChatLoaded({ snapshot })
    } catch {
      return Message.ChatLoadFailed()
    }
  }))

const LoadVideos = Command.make("map/LoadVideos", { args: {}, mode: "switch" }, () =>
  Effect.promise(async () => {
    try {
      const response = await fetch("/map/api/videos", { signal: AbortSignal.timeout(3000) })
      if (!response.ok) return Message.VideosLoadFailed()
      const snapshot = readMapVideosSnapshot(await response.json())
      return Message.VideosLoaded({ snapshot })
    } catch {
      return Message.VideosLoadFailed()
    }
  }))

const LoadGeofences = Command.make("map/LoadGeofences", { args: {}, mode: "switch" }, () =>
  Effect.promise(async () => {
    try {
      const [rulesRes, breachesRes] = await Promise.all([
        fetch("/map/api/geofences", { signal: AbortSignal.timeout(4000) }),
        fetch("/map/api/geofences/breaches", { signal: AbortSignal.timeout(4000) })
      ])
      if (!rulesRes.ok || !breachesRes.ok) return Message.GeofencesLoadFailed()
      const rulesData = readGeofenceRulesResponse(await rulesRes.json())
      const breachesData = readGeofenceBreachesResponse(await breachesRes.json())
      return Message.GeofencesSynced({
        snapshot: {
          configured: rulesData.configured && breachesData.configured,
          rules: rulesData.rules,
          breaches: breachesData.breaches,
          sendChannels: rulesData.sendChannels ?? []
        }
      })
    } catch {
      return Message.GeofencesLoadFailed()
    }
  }))

const CreateGeofenceRule = Command.make("map/CreateGeofenceRule", {
  args: {
    name: Schema.String,
    channel: Schema.String,
    triggerMode: GeofenceTriggerMode,
    affiliation: GeofenceAffiliation,
    vertices: Schema.Array(GeofenceVertex),
    broadcastCot: Schema.Boolean
  }
}, (payload) => Effect.promise(async () => {
  try {
    const response = await fetch("/map/api/geofences", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ ...payload, enabled: true }),
      signal: AbortSignal.timeout(5000)
    })
    if (response.ok) {
      const rule = readGeofenceRule(await response.json())
      return Message.SucceededCreateGeofenceRule({ rule })
    }
    const reply = await response.json().catch(() => null) as { error?: string } | null
    return Message.FailedGeofenceAction({ reason: reply?.error ?? `Geofence request refused (${response.status}).` })
  } catch {
    return Message.FailedGeofenceAction({ reason: "Rusty TAK did not answer. Try again." })
  }
}))

const ToggleGeofenceRule = Command.make("map/ToggleGeofenceRule", {
  args: { id: Schema.Number, enabled: Schema.Boolean }
}, ({ id, enabled }) => Effect.promise(async () => {
  try {
    const response = await fetch(`/map/api/geofences/${encodeURIComponent(String(id))}/toggle`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ enabled }),
      signal: AbortSignal.timeout(5000)
    })
    if (response.ok) {
      const rule = readGeofenceRule(await response.json())
      return Message.SucceededToggleGeofenceRule({ rule })
    }
    const reply = await response.json().catch(() => null) as { error?: string } | null
    return Message.FailedGeofenceAction({ reason: reply?.error ?? `Unable to update rule (${response.status}).` })
  } catch {
    return Message.FailedGeofenceAction({ reason: "Rusty TAK did not answer. Try again." })
  }
}))

const DeleteGeofenceRule = Command.make("map/DeleteGeofenceRule", {
  args: { id: Schema.Number, name: Schema.String }
}, ({ id, name }) => Effect.promise(async () => {
  try {
    const response = await fetch(`/map/api/geofences/${encodeURIComponent(String(id))}`, {
      method: "DELETE",
      headers: { "Content-Type": "application/json" },
      signal: AbortSignal.timeout(5000)
    })
    if (response.ok) {
      return Message.SucceededDeleteGeofenceRule({ id, name })
    }
    const reply = await response.json().catch(() => null) as { error?: string } | null
    return Message.FailedGeofenceAction({ reason: reply?.error ?? `Unable to delete rule (${response.status}).` })
  } catch {
    return Message.FailedGeofenceAction({ reason: "Rusty TAK did not answer. Try again." })
  }
}))

const AcknowledgeGeofenceBreach = Command.make("map/AcknowledgeGeofenceBreach", {
  args: { id: Schema.Number }
}, ({ id }) => Effect.promise(async () => {
  try {
    const response = await fetch(`/map/api/geofences/breaches/${encodeURIComponent(String(id))}/acknowledge`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({}),
      signal: AbortSignal.timeout(5000)
    })
    if (response.ok) {
      const breach = readGeofenceBreach(await response.json())
      return Message.SucceededAcknowledgeBreach({ breach })
    }
    const reply = await response.json().catch(() => null) as { error?: string } | null
    return Message.FailedGeofenceAction({ reason: reply?.error ?? `Unable to acknowledge breach (${response.status}).` })
  } catch {
    return Message.FailedGeofenceAction({ reason: "Rusty TAK did not answer. Try again." })
  }
}))

const CopyVideoUrl = Command.make("map/CopyVideoUrl", {
  args: { alias: Schema.String, url: Schema.String }
}, ({ alias, url }) =>
  Effect.promise(async () => {
    try {
      await navigator.clipboard.writeText(url)
      return Message.CopiedVideoUrlDone({ alias, url, ok: true })
    } catch {
      return Message.CopiedVideoUrlDone({ alias, url, ok: false })
    }
  }))

const SendChat = Command.make("map/SendChat", {
  args: { channel: Schema.String, message: Schema.String, callsign: Schema.optional(Schema.String) }
}, ({ channel, message, callsign }) =>
  Effect.promise(async () => {
    try {
      const body: Record<string, string> = { channel, message }
      if (callsign) body.callsign = callsign
      const response = await fetch("/map/api/chat", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
        signal: AbortSignal.timeout(5000)
      })
      if (response.ok) {
        const created = Schema.decodeUnknownSync(ChatMessage)(await response.json())
        return Message.SucceededSendChat({ message: created })
      }
      const reply = await response.json().catch(() => null) as { error?: string } | null
      return Message.FailedSendChat({ reason: reply?.error ?? `GeoChat refused (${response.status}).` })
    } catch {
      return Message.FailedSendChat({ reason: "Rusty TAK did not answer. Try again." })
    }
  }))

const CreatePoint = Command.make("map/CreatePoint", { args: { item: ShareRequest } }, ({ item }) => {
  const panel = "kind" in item ? "objects" : "points"
  return Effect.promise(() => postJson(`/map/api/${panel}`, item)).pipe(Effect.map((reason) =>
    reason === null
      ? Message.SucceededCreatePoint({ name: item.name, channel: item.channel, panel })
      : Message.FailedCreatePoint({ reason })))
})
const WithdrawPoint = Command.make("map/WithdrawPoint", {
  args: { uid: Schema.String, name: Schema.String, panel: Panel }
}, ({ uid, name, panel }) => Effect.promise(() => postJson(`/map/api/${panel}/${encodeURIComponent(uid)}/withdraw`, {}))
  .pipe(Effect.map((reason) => reason === null
    ? Message.SucceededWithdrawPoint({ uid, name })
    : Message.FailedWithdrawPoint({ reason }))))
type WorkspaceHtml = Html.H<typeof Message.Type>

function pendingLabel(h: WorkspaceHtml, label: string) {
  return [h.span.class("loading-indicator").attr("aria-hidden", "true"), label]
}

function timestamp(h: WorkspaceHtml, seconds: number, zone: "local" | "utc" = "local") {
  return h.time.attr("datetime", isoTime(seconds)).attr("title", utcLabel(seconds))
    .children(zone === "utc" ? utcLabel(seconds) : localLabel(seconds))
}

function svgElementToHtml(h: WorkspaceHtml, el: Element): View.Input<typeof Message.Type> {
  const attrs: Record<string, string> = {}
  for (const attr of Array.from(el.attributes)) {
    attrs[attr.name] = attr.value
  }
  const children: Array<View.Input<typeof Message.Type>> = []
  for (const node of Array.from(el.childNodes)) {
    if (node.nodeType === 1) {
      const child = svgElementToHtml(h, node as Element)
      if (child !== null) children.push(child)
    } else if (node.nodeType === 3 && node.textContent) {
      children.push(node.textContent)
    }
  }
  switch (el.tagName.toLowerCase()) {
    case "svg": return h.svg.attrs(attrs).children(...children)
    case "g": return h.g.attrs(attrs).children(...children)
    case "defs": return h.defs.attrs(attrs).children(...children)
    case "clippath": return h.clipPath.attrs(attrs).children(...children)
    case "mask": return h.mask.attrs(attrs).children(...children)
    case "text": return h.svgText.attrs(attrs).children(...children)
    case "tspan": return h.tspan.attrs(attrs).children(...children)
    case "path": return h.path.attrs(attrs)
    case "rect": return h.rect.attrs(attrs)
    case "polygon": return h.polygon.attrs(attrs)
    case "polyline": return h.polyline.attrs(attrs)
    case "line": return h.line.attrs(attrs)
    case "circle": return h.circle.attrs(attrs)
    case "ellipse": return h.ellipse.attrs(attrs)
    default: return null
  }
}

function renderCotSymbolView(h: WorkspaceHtml, cotType: string, options?: CotSymbolOptions) {
  return svgElementToHtml(h, renderCotSymbol(cotType, options))
}

function renderPanelIcon(h: WorkspaceHtml, kind: Panel): View.Input<typeof Message.Type> {
  const baseAttrs = {
    class: "panel-icon",
    viewBox: "0 0 24 24",
    width: "20",
    height: "20",
    fill: "none",
    stroke: "currentColor",
    "stroke-width": "1.75",
    "stroke-linecap": "square",
    "stroke-linejoin": "miter",
    "aria-hidden": "true"
  } as const
  switch (kind) {
    case "tracks":
      return h.svg.attrs(baseAttrs).children(
        h.circle.attrs({ cx: "12", cy: "12", r: "6.5" }),
        h.circle.attrs({ cx: "12", cy: "12", r: "1.75", fill: "currentColor", stroke: "none" }),
        h.line.attrs({ x1: "12", y1: "2.5", x2: "12", y2: "5.5" }),
        h.line.attrs({ x1: "12", y1: "18.5", x2: "12", y2: "21.5" }),
        h.line.attrs({ x1: "2.5", y1: "12", x2: "5.5", y2: "12" }),
        h.line.attrs({ x1: "18.5", y1: "12", x2: "21.5", y2: "12" })
      )
    case "watchlist":
      return h.svg.attrs(baseAttrs).children(
        h.path.attrs({ d: "M6 3.5h12v17L12 16l-6 4.5v-17Z" }),
        h.line.attrs({ x1: "9.5", y1: "9", x2: "14.5", y2: "9" })
      )
    case "geofences":
      return h.svg.attrs(baseAttrs).children(
        h.path.attrs({ d: "M12 3 4.5 6.2V12c0 4.6 3.2 7.6 7.5 9 4.3-1.4 7.5-4.4 7.5-9V6.2L12 3Z" }),
        h.line.attrs({ x1: "12", y1: "8.5", x2: "12", y2: "12.5" }),
        h.rect.attrs({ x: "11.1", y: "14.6", width: "1.8", height: "1.8", fill: "currentColor", stroke: "none" })
      )
    case "points":
      return h.svg.attrs(baseAttrs).children(
        h.path.attrs({ d: "M12 20.5s-6-5.4-6-10.5a6 6 0 1 1 12 0c0 5.1-6 10.5-6 10.5Z" }),
        h.circle.attrs({ cx: "12", cy: "10", r: "2.25" })
      )
    case "objects":
      return h.svg.attrs(baseAttrs).children(
        h.polygon.attrs({ points: "6,6.5 18,5.5 15.5,18 5.5,15.5" }),
        h.rect.attrs({ x: "4.2", y: "4.7", width: "3.6", height: "3.6", fill: "currentColor", stroke: "none" }),
        h.rect.attrs({ x: "16.2", y: "3.7", width: "3.6", height: "3.6", fill: "currentColor", stroke: "none" }),
        h.rect.attrs({ x: "13.7", y: "16.2", width: "3.6", height: "3.6", fill: "currentColor", stroke: "none" }),
        h.rect.attrs({ x: "3.7", y: "13.7", width: "3.6", height: "3.6", fill: "currentColor", stroke: "none" })
      )
    case "chat":
      return h.svg.attrs(baseAttrs).children(
        h.path.attrs({ d: "M4 5h16v11H9l-5 4V5Z" }),
        h.line.attrs({ x1: "8", y1: "9.2", x2: "16", y2: "9.2" }),
        h.line.attrs({ x1: "8", y1: "12.4", x2: "13", y2: "12.4" })
      )
    case "videos":
      return h.svg.attrs(baseAttrs).children(
        h.rect.attrs({ x: "3", y: "6.5", width: "12.5", height: "11" }),
        h.polygon.attrs({ points: "15.5,10 21,7 21,17 15.5,14" })
      )
  }
}

function renderPanelRailButton(
  h: WorkspaceHtml,
  kind: Panel,
  label: string,
  count: number,
  active: boolean,
  alert = false
) {
  return h.button
    .class("panel-rail-btn")
    .attr("type", "button")
    .attr("data-panel", kind)
    .attr("aria-pressed", `${active}`)
    .attr("aria-label", label)
    .attr("title", `${label} (${count})`)
    .on("click", Message.OpenedPanel({ panel: kind }))
    .children(
      renderPanelIcon(h, kind),
      h.span.class("visually-hidden").children(label),
      count > 0 && h.span.class("panel-count", alert && "is-alert").attr("aria-hidden", "true").children(String(count))
    )
}

function activePanelHeader(
  panel: Panel,
  counts: {
    readonly tracks: number
    readonly watchlist: number
    readonly geofences: number
    readonly points: number
    readonly objects: number
  }
): { readonly title: string; readonly count: number | null } {
  switch (panel) {
    case "tracks": return { title: "Tracks", count: counts.tracks }
    case "watchlist": return { title: "Watchlist", count: counts.watchlist }
    case "geofences": return { title: "Geofences", count: counts.geofences }
    case "points": return { title: "Shared points", count: counts.points }
    case "objects": return { title: "Shared objects", count: counts.objects }
    case "chat": return { title: "Channel GeoChat", count: null }
    case "videos": return { title: "Video Feeds", count: null }
  }
}

function copSummaryBadges(h: WorkspaceHtml, counts: CopCounts) {
  return h.div.class("cop-summary").attr("role", "group").attr("aria-label", "COP summary counts").children(
    h.span.class("cop-badge", "friendly").attr("data-cop-count", "friendly").attr("title", `Friendly: ${counts.friendly}`).children(
      h.span.class("cop-badge-dot").attr("aria-hidden", "true"), `F ${counts.friendly}`
    ),
    h.span.class("cop-badge", "hostile").attr("data-cop-count", "hostile").attr("title", `Hostile: ${counts.hostile}`).children(
      h.span.class("cop-badge-dot").attr("aria-hidden", "true"), `H ${counts.hostile}`
    ),
    h.span.class("cop-badge", "neutral").attr("data-cop-count", "neutral").attr("title", `Neutral: ${counts.neutral}`).children(
      h.span.class("cop-badge-dot").attr("aria-hidden", "true"), `N ${counts.neutral}`
    ),
    h.span.class("cop-badge", "unknown").attr("data-cop-count", "unknown").attr("title", `Unknown: ${counts.unknown}`).children(
      h.span.class("cop-badge-dot").attr("aria-hidden", "true"), `U ${counts.unknown}`
    ),
    h.span.class("cop-badge", "stale", counts.stale > 0 && "has-stale").attr("data-cop-count", "stale").attr("title", `Stale or overdue: ${counts.stale}`).children(
      h.span.class("cop-badge-dot").attr("aria-hidden", "true"), `Stale ${counts.stale}`
    )
  )
}

function mgrsFact(h: WorkspaceHtml, latitude: number, longitude: number, label: string) {
  const mgrs = latLonToMgrs(latitude, longitude, 5)
  return h.div(
    h.dt("MGRS"),
    h.dd.class("coordinates", "inspector-mgrs-row").children(
      h.span(mgrs),
      h.button.class("control", "quiet", "inspector-copy-btn")
        .attr("type", "button")
        .attr("aria-label", `Copy MGRS for ${label}`)
        .on("click", Message.ClickedCopyMgrs({ mgrs }))
        .children("Copy")
    )
  )
}

function inspectorHeading(h: WorkspaceHtml, title: string, leading?: View.Input<typeof Message.Type>) {
  return h.div.class("inspector-heading").children(
    h.h2.children(leading ?? null, h.span(title)),
    h.button.class("control", "quiet").on("click", Message.ClosedInspector()).children("Close")
  )
}

function trackDetails(h: WorkspaceHtml, track: Track, now: number, isPinned: boolean) {
  const cotType = track.cotType ?? ""
  const aff = AFFILIATION_LABELS[classifyCotAffiliation(cotType)]
  const dom = DOMAIN_LABELS[classifyCotDomain(cotType)]
  const channels = track.channels ?? []
  const speedText = formatSpeed(track.speedMps)
  const courseText = formatCourse(track.courseDeg)
  const batteryText = formatBattery(track.batteryPct)
  const lowBattery = isLowBattery(track.batteryPct)
  return h.section.class("inspector").attr("aria-label", "Selected track").children(
    inspectorHeading(h, track.label, renderCotSymbolView(h, cotType, { size: 22, stale: !track.current, decorative: true })),
    h.dl.class("inspector-facts").children(
      h.div(h.dt("Status"), h.dd(track.current ? "Current" : "No current report")),
      h.div(h.dt("Classification"), h.dd(dom === "Other" ? aff : `${aff} · ${dom}`)),
      cotType && h.div(h.dt("CoT type"), h.dd.class("coordinates").children(cotType)),
      channels.length > 0 && h.div(h.dt("Channels"), h.dd(channels.join(", "))),
      speedText && h.div.attr("data-telemetry", "speed").children(
        h.dt("Speed"),
        h.dd.class("coordinates", "telemetry-value").children(speedText)
      ),
      courseText && h.div.attr("data-telemetry", "course").children(
        h.dt("Course"),
        h.dd.class("coordinates", "telemetry-value").children(courseText)
      ),
      batteryText && h.div.attr("data-telemetry", "battery").children(
        h.dt("Battery"),
        h.dd.class("coordinates", "telemetry-value", "battery-fact").children(
          h.span(batteryText),
          lowBattery && h.span.class("telemetry-badge", "low-battery")
            .attr("role", "status")
            .attr("aria-label", `Low battery warning: ${batteryText}`)
            .children("LOW")
        )
      ),
      mgrsFact(h, track.latitude, track.longitude, track.label),
      h.div(h.dt("Position"), h.dd.class("coordinates").children(`${track.latitude.toFixed(6)}, ${track.longitude.toFixed(6)}`)),
      h.div.class("time-fact").children(h.dt("Last report"),
        h.dd(timestamp(h, track.updatedAt), h.small(timestamp(h, track.updatedAt, "utc")), h.small(relativeLabel(track.updatedAt, now)))
      ),
      h.div.class("time-fact").children(h.dt("CoT stale"),
        h.dd(timestamp(h, track.staleAt), h.small(timestamp(h, track.staleAt, "utc"))))
    ),
    h.div.class("inspector-actions").children(
      h.button.class("control", isPinned ? "quiet" : "primary", "inspector-pin-btn").attr("type", "button")
        .attr("aria-pressed", `${isPinned}`)
        .on("click", Message.ToggledWatchlistPin({ uid: track.uid, label: track.label }))
        .children(isPinned ? "Unpin" : "Pin to Watchlist"),
      h.button.class("control", "inspector-anchor-btn").attr("type", "button")
        .on("click", Message.SetTocAnchor({ latitude: track.latitude, longitude: track.longitude, label: track.label }))
        .children("Set as TOC Anchor"),
      h.button.class("control").attr("type", "button")
        .on("click", Message.StartedRulerFrom({ latitude: track.latitude, longitude: track.longitude }))
        .children("Measure from here"),
      h.button.class("control").attr("type", "button")
        .on("click", Message.StartedRingsAt({ latitude: track.latitude, longitude: track.longitude, label: track.label }))
        .children("Range Rings")
    )
  )
}

function emergencyDetails(h: WorkspaceHtml, emergency: Emergency, now: number) {
  return h.section.class("inspector").attr("aria-label", "Selected emergency").children(
    h.div.class("inspector-heading").children(
      h.h2.children(h.span.class("emergency-badge").attr("aria-hidden", "true").children("!"), h.span(emergency.callsign)),
      h.button.class("control", "quiet").on("click", Message.ClosedEmergencyInspector()).children("Close")
    ),
    h.dl.class("inspector-facts").children(
      h.div(h.dt("Alert"), h.dd.class("emergency-type").children(emergency.emergencyType)),
      h.div(h.dt("Channel"), h.dd(emergency.channel)),
      h.div(h.dt("CoT type"), h.dd.class("coordinates").children(emergency.cotType)),
      mgrsFact(h, emergency.latitude, emergency.longitude, emergency.callsign),
      h.div(h.dt("Position"), h.dd.class("coordinates").children(`${emergency.latitude.toFixed(6)}, ${emergency.longitude.toFixed(6)}`)),
      h.div.class("time-fact").children(h.dt("Activated"),
        h.dd(timestamp(h, emergency.activatedAt), h.small(timestamp(h, emergency.activatedAt, "utc")), h.small(relativeLabel(emergency.activatedAt, now)))),
      h.div.class("time-fact").children(h.dt("Expires"),
        h.dd(timestamp(h, emergency.expiresAt), h.small(timestamp(h, emergency.expiresAt, "utc"))))
    ),
    h.div.class("inspector-actions").children(
      h.button.class("control").attr("type", "button")
        .on("click", Message.StartedRulerFrom({ latitude: emergency.latitude, longitude: emergency.longitude }))
        .children("Measure from here"),
      h.button.class("control").attr("type", "button")
        .on("click", Message.StartedRingsAt({ latitude: emergency.latitude, longitude: emergency.longitude, label: emergency.callsign }))
        .children("Range Rings")
    )
  )
}

function pointDetails(h: WorkspaceHtml, point: SharedPoint, confirmWithdraw: boolean, pendingWithdrawal: string | null) {
  const withdrawing = pendingWithdrawal === point.uid
  const geometry = point.geometry
  const label = geometry ? objectName(geometry.kind) : "point"
  return h.section.class("inspector").attr("aria-label", `Selected shared ${label.toLowerCase()}`).children(
    inspectorHeading(h, point.name),
    h.dl.class("inspector-facts").children(
      geometry ? h.div(h.dt("Type"), h.dd(label))
        : h.div(h.dt("Spot Map color"), h.dd(spotName(point.color ?? SPOTS[0].color))),
      h.div(h.dt("Channel"), h.dd(point.channel)),
      mgrsFact(h, point.latitude, point.longitude, point.name),
      geometry && geometry.kind !== "location"
        ? h.div.class("geometry-fact").children(h.dt(geometry.kind === "route" ? "Waypoints" : "Vertices"), h.dd(coordinateList(h, geometry.vertices)))
        : h.div(h.dt("Position"), h.dd.class("coordinates").children(coordinates(point))),
      h.div.class("time-fact").children(h.dt("Expires"), h.dd(timestamp(h, point.expiresAt), h.small(timestamp(h, point.expiresAt, "utc"))))
    ),
    h.div.class("inspector-actions").children(
      h.button.class("control").attr("type", "button")
        .on("click", Message.StartedRulerFrom({ latitude: point.latitude, longitude: point.longitude }))
        .children("Measure from here"),
      h.button.class("control").attr("type", "button")
        .on("click", Message.StartedRingsAt({ latitude: point.latitude, longitude: point.longitude, label: point.name }))
        .children("Range Rings")
    ),
    point.mine && !point.canWithdraw && h.p.class("point-locked").children(`Send access to ${point.channel} is needed to withdraw`),
    (point.canWithdraw || withdrawing) && (confirmWithdraw || withdrawing
      ? h.div.class("inspector-confirm").children(
        h.p(`Withdraw this ${label.toLowerCase()} from ${point.channel}?`),
        h.div.class("inspector-actions").children(
          h.button.class("control", "danger", withdrawing && "is-pending").disabled(pendingWithdrawal !== null)
            .attr("aria-busy", `${withdrawing}`)
            .attr("aria-label", withdrawing ? `Withdrawing ${point.name}` : `Confirm withdrawal of ${point.name}`)
            .on("click", Message.ClickedWithdraw({ uid: point.uid, name: point.name }))
            .children(...(withdrawing ? pendingLabel(h, "Withdrawing…") : ["Withdraw"])),
          h.button.class("control").disabled(withdrawing).on("click", Message.CancelledWithdraw()).children("Cancel")
        )
      )
      : h.button.class("control", "danger").disabled(pendingWithdrawal !== null).attr("aria-label", `Withdraw ${point.name}`)
        .on("click", Message.RequestedWithdraw()).children("Withdraw"))
  )
}

const coordinates = (location: Location) =>
  `${location.latitude.toFixed(6)}, ${location.longitude.toFixed(6)}`
function coordinateList(h: WorkspaceHtml, vertices: readonly Location[]) {
  return h.ol.class("geometry-coordinates", "coordinates").children(
    ...vertices.map((vertex) => h.li(coordinates(vertex)))
  )
}

const Interface = Html.component({
  name: "MapWorkspace",
  model: Schema.Struct({
    ...Feed.fields, missedPolls: Schema.Number, query: Schema.String,
    channelFilter: Schema.String, affiliationFilter: AffiliationFilter, freshnessFilter: FreshnessFilter,
    panel: Panel, selection: Schema.NullOr(Selection), selectedEmergency: Schema.NullOr(Schema.String),
    cursor: CursorPosition, rulerActive: Schema.Boolean, rulerPoints: Schema.Array(Location), bigBoard: Schema.Boolean,
    trailWindow: TrailWindow, trailsLoading: Schema.Boolean, trailCount: Schema.Number,
    playbackActive: Schema.Boolean, playbackPlaying: Schema.Boolean, playbackLoading: Schema.Boolean,
    playbackWindow: PlaybackWindow, playbackSpeed: PlaybackSpeed,
    playbackStartMs: Schema.Number, playbackEndMs: Schema.Number, playbackCursorMs: Schema.Number,
    playbackRecordCount: Schema.Number, playbackError: Schema.String,
    ringsPlacing: Schema.Boolean, ringsCenter: Schema.NullOr(Location), ringsCenterLabel: Schema.String,
    ringsRadii: Schema.Array(Schema.Number), ringsInput: Schema.String, ringsError: Schema.String,
    pinnedUids: Schema.Array(Schema.String), lastSelectedTrackId: Schema.NullOr(Schema.String),
    tocAnchor: Schema.NullOr(TocAnchorSchema), tocAnchorPlacing: Schema.Boolean,
    tocAnchorInput: Schema.String, tocAnchorError: Schema.String,
    chatMessages: Schema.Array(ChatMessage), chatSendChannels: Schema.Array(Schema.String),
    chatMaxLength: Schema.Number, chatChannel: Schema.String, chatCallsign: Schema.String,
    chatDraftText: Schema.String, chatSending: Schema.Boolean, chatError: Schema.String,
    videoFeeds: Schema.Array(MapVideoFeed), previewVideoUid: Schema.NullOr(Schema.String),
    geofenceRules: Schema.Array(GeofenceRule),
    geofenceBreaches: Schema.Array(GeofenceBreach),
    geofenceSendChannels: Schema.Array(Schema.String),
    geofenceDraft: Schema.NullOr(GeofenceDraft),
    geofenceBusy: Schema.NullOr(Schema.String),
    geofenceConfirmDelete: Schema.NullOr(Schema.Number),
    geofenceError: Schema.String,
    imagery: Schema.Boolean,
    menu: Schema.NullOr(Schema.Literals(["spot", "objects", "layers", "export"])), placement: Schema.NullOr(SpotColor), renaming: Schema.Boolean,
    now: Schema.Number, draft: Schema.NullOr(Draft), sending: Schema.Boolean, exportingHistory: Schema.Boolean,
    confirmWithdraw: Schema.Boolean, withdrawing: Schema.NullOr(Schema.String),
    awaitingWithdrawalSnapshot: Schema.Array(Schema.String), actionError: Schema.String, toast: Schema.String,
    workspace: Workspace, admin: AdminState
  }),
  message: Message
}).make({
  init: () => ({
    ...initial, missedPolls: 0, query: "",
    channelFilter: "", affiliationFilter: "all", freshnessFilter: "all",
    panel: "tracks", selection: null, selectedEmergency: null,
    cursor: { latitude: 20, longitude: 0, source: "center" }, rulerActive: false, rulerPoints: [], bigBoard: false,
    trailWindow: "off", trailsLoading: false, trailCount: 0,
    playbackActive: false, playbackPlaying: false, playbackLoading: false,
    playbackWindow: "1h", playbackSpeed: 1,
    playbackStartMs: 0, playbackEndMs: 0, playbackCursorMs: 0,
    playbackRecordCount: 0, playbackError: "",
    ringsPlacing: false, ringsCenter: null, ringsCenterLabel: "",
    ringsRadii: [...DEFAULT_RING_RADII], ringsInput: DEFAULT_RING_INPUT, ringsError: "",
    pinnedUids: [], lastSelectedTrackId: null,
    tocAnchor: null, tocAnchorPlacing: false, tocAnchorInput: "", tocAnchorError: "",
    chatMessages: [], chatSendChannels: [], chatMaxLength: 500,
    chatChannel: "", chatCallsign: "", chatDraftText: "", chatSending: false, chatError: "",
    videoFeeds: [], previewVideoUid: null,
    geofenceRules: [], geofenceBreaches: [], geofenceSendChannels: [],
    geofenceDraft: null, geofenceBusy: null, geofenceConfirmDelete: null, geofenceError: "",
    imagery: true, now: Date.now(),
    menu: null, placement: null, draft: null, renaming: false, sending: false, exportingHistory: false,
    confirmWithdraw: false, withdrawing: null, awaitingWithdrawalSnapshot: [], actionError: "", toast: "",
    workspace: "map", admin: initialAdminState
  }),
  update: {
    ClockTick: ($, { now }) => $.evolve({ now }),
    Received: ($, value) => {
      const snapshot = value.sharing ?? null
      const isAdmin = value.status === "live" && Boolean(value.isAdmin)
      const lostAdmin = $.model.workspace === "admin" && !isAdmin
      const becameLive = value.status === "live" && $.model.status !== "live"
      const historyConfigured = value.status === "live" && Boolean(value.historyConfigured)
      const videoConfigured = value.status === "live" && Boolean(value.videoConfigured)
      const geofenceConfigured = value.status === "live" && Boolean(value.geofenceConfigured)
      // A poll can start before withdrawal commits and finish after the response.
      const awaitingWithdrawalSnapshot = value.status === "denied"
        ? []
        : snapshot
          ? $.model.awaitingWithdrawalSnapshot.filter((uid) => sharedItems(snapshot).some((point) => point.uid === uid))
          : $.model.awaitingWithdrawalSnapshot
      const sharing = snapshot && {
        ...snapshot, points: snapshot.points.filter(({ uid }) => !awaitingWithdrawalSnapshot.includes(uid)),
        objects: snapshot.objects?.filter(({ uid }) => !awaitingWithdrawalSnapshot.includes(uid))
      }
      const authorizedChannels = authorizedChannelList(value.channels, value.tracks)
      const channelFilter = $.model.channelFilter && !authorizedChannels.includes($.model.channelFilter)
        ? ""
        : $.model.channelFilter
      const playbackActive = $.model.playbackActive && historyConfigured
      const trailWindow = historyConfigured ? $.model.trailWindow : "off"
      if (!historyConfigured) rawLiveTrails = []
      const visibleTracks = playbackActive
        ? computePlaybackFrame(rawPlaybackRecords, $.model.playbackCursorMs, {
          query: $.model.query,
          channelFilter,
          affiliationFilter: $.model.affiliationFilter,
          freshnessFilter: $.model.freshnessFilter
        }).tracks
        : filterTracks(
          value.tracks,
          $.model.query,
          channelFilter,
          $.model.affiliationFilter,
          $.model.freshnessFilter
        )
      const previous = $.model.selection
      const point = previous && sharedItems(sharing).find(({ uid }) => uid === previous.id)
      const selectionVisible = previous?.panel === "tracks"
        ? visibleTracks.some(({ id }) => id === previous.id)
        : Boolean(point)
      const selection = value.status === "offline" || value.status === "reconnecting" || selectionVisible ? previous : null
      // A draft is private. Losing a channel grant gates submission without
      // clearing the selected channel or discarding work.
      const keepDraft = value.status !== "denied"
      const canPlace = value.status === "offline" || value.status === "reconnecting" || Boolean(sharing?.shareChannels.length)
      const emergencies = value.emergencies ?? []
      const selectedEmergency = $.model.selectedEmergency && emergencies.some((e) => emergencyKey(e) === $.model.selectedEmergency)
        ? $.model.selectedEmergency
        : null
      const nextPanel = value.status === "live" && !sharing && ($.model.panel === "points" || $.model.panel === "objects")
        ? "tracks"
        : $.model.panel
      const authorizedUidSet = new Set(value.tracks.map((t) => t.uid))
      const pinnedUids = value.status === "denied"
        ? []
        : value.status === "live"
          ? $.model.pinnedUids.filter((uid) => authorizedUidSet.has(uid))
          : $.model.pinnedUids
      const lastSelectedTrackId = value.status === "denied"
        ? null
        : value.status === "live"
          ? ($.model.lastSelectedTrackId && value.tracks.some((t) => t.id === $.model.lastSelectedTrackId)
            ? $.model.lastSelectedTrackId
            : null)
          : $.model.lastSelectedTrackId
      const trailMode = playbackActive ? "playback" : trailWindow !== "off" ? "live" : "off"
      const trailCount = trailMode === "live"
        ? filterLiveTrails(rawLiveTrails, $.model.query, channelFilter, $.model.affiliationFilter, $.model.freshnessFilter, value.tracks).length
        : 0
      let update = $.evolve({
        tracks: value.tracks, channels: value.channels ?? [], channelFilter,
        emergencies, selectedEmergency,
        tiles: value.tiles, basemap: value.basemap, sharing, selection, awaitingWithdrawalSnapshot,
        pinnedUids, lastSelectedTrackId,
        isAdmin,
        historyConfigured,
        videoConfigured,
        geofenceConfigured,
        trailWindow,
        trailCount,
        playbackActive,
        playbackPlaying: playbackActive && $.model.playbackPlaying,
        workspace: lostAdmin ? "map" : $.model.workspace,
        admin: lostAdmin ? initialAdminState : $.model.admin,
        panel: nextPanel,
        status: value.status, transport: value.transport, missedPolls: 0, now: Date.now(),
        draft: keepDraft ? $.model.draft : null, placement: canPlace ? $.model.placement : null,
        menu: (!canPlace && $.model.menu !== "layers" && $.model.menu !== "export")
          || (!historyConfigured && $.model.menu === "export")
          ? null
          : $.model.menu,
        renaming: keepDraft && $.model.renaming,
        confirmWithdraw: Boolean(point?.canWithdraw && $.model.confirmWithdraw),
        ...(value.status === "denied"
          ? {
            chatMessages: [], chatSendChannels: [], videoFeeds: [], previewVideoUid: null,
            geofenceRules: [], geofenceBreaches: [], geofenceSendChannels: [],
            geofenceDraft: null, geofenceConfirmDelete: null, geofenceError: ""
          }
          : {
            ...(!videoConfigured ? { videoFeeds: [], previewVideoUid: null } : {}),
            ...(!geofenceConfigured
              ? {
                geofenceRules: [], geofenceBreaches: [], geofenceSendChannels: [],
                geofenceDraft: null, geofenceConfirmDelete: null, geofenceError: ""
              }
              : {})
          })
      }).run(Draw.make({
        tracks: visibleTracks, emergencies, tiles: value.tiles, basemap: value.basemap,
        selection, points: sharedItems(sharing)
      })).run(DrawTrails.make({
        mode: trailMode,
        query: $.model.query,
        channelFilter,
        affiliationFilter: $.model.affiliationFilter,
        freshnessFilter: $.model.freshnessFilter,
        liveTracks: value.tracks,
        playbackCursorMs: $.model.playbackCursorMs
      }))
      if (value.status === "denied" || !geofenceConfigured) {
        update = update.run(DrawGeofences.make({ rules: [], breachedRuleIds: [], draftVertices: null }))
      }
      if (becameLive) {
        if (value.transport === "polling") {
          update = update.run(LoadChat.make({}))
          if (geofenceConfigured) update = update.run(LoadGeofences.make({}))
        }
        if (videoConfigured) update = update.run(LoadVideos.make({}))
      }
      if (lostAdmin) update = update.run(SetMapVisibility.make({ hidden: false }))
      return (!keepDraft && $.model.draft) || (!canPlace && $.model.placement !== null)
        ? update.run(PreviewPoint.make({ draft: null })) : update
    },
    SseDisconnected: ($) => {
      if (
        $.model.status === "denied"
        || $.model.status === "offline"
        || ($.model.status === "live" && $.model.transport === "polling")
      ) {
        return $.model
      }
      return $.evolve({ status: "reconnecting", transport: "polling", now: Date.now() })
    },
    PollFailed: ($) => {
      const missedPolls = $.model.missedPolls + 1
      if ($.model.status !== "offline" && missedPolls < OFFLINE_AFTER_FAILURES) {
        return $.evolve({ status: "reconnecting", transport: "polling", missedPolls, now: Date.now() })
      }
      // Once genuinely offline, show Offline and clear live server items
      // while keeping the basemap loaded and any private draft intact.
      const { tiles, basemap, selection } = $.model
      rawLiveTrails = []
      return $.evolve({
        tracks: [], channels: [], emergencies: [], selectedEmergency: null, sharing: null,
        lastSelectedTrackId: null,
        status: "offline", transport: "polling", missedPolls, now: Date.now(),
        playbackActive: false, playbackPlaying: false, trailWindow: "off", trailCount: 0,
        videoFeeds: [], previewVideoUid: null,
        geofenceRules: [], geofenceBreaches: [], geofenceSendChannels: [], geofenceConfirmDelete: null,
        confirmWithdraw: false
      }).run(Draw.make({ tracks: [], emergencies: [], tiles, basemap, selection, points: [] }))
        .run(DrawGeofences.make({ rules: [], breachedRuleIds: [], draftVertices: $.model.geofenceDraft?.vertices ?? null }))
        .run(DrawTrails.make({
          mode: "off", query: "", channelFilter: "", affiliationFilter: "all", freshnessFilter: "all",
          liveTracks: [], playbackCursorMs: 0
        }))
    },
    ClickedSharePoint: ($) => $.evolve({
      menu: $.model.menu === "spot" ? null : "spot", placement: null, actionError: "",
      rulerActive: false, rulerPoints: [], ringsPlacing: false, tocAnchorPlacing: false, geofenceDraft: null, playbackActive: false, playbackPlaying: false
    }).run(PreviewPoint.make({ draft: null }))
      .run(DrawRuler.make({ points: [], active: false }))
      .run(DrawRings.make({ center: $.model.ringsCenter, radii: $.model.ringsRadii, placing: false }))
      .run(DrawTocAnchor.make({ anchor: $.model.tocAnchor, placing: false }))
      .run(DrawGeofences.make({ rules: $.model.geofenceRules, breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches), draftVertices: null })),
    ClickedShareObject: ($) => $.evolve({
      menu: $.model.menu === "objects" ? null : "objects", placement: null, actionError: "",
      rulerActive: false, rulerPoints: [], ringsPlacing: false, tocAnchorPlacing: false, geofenceDraft: null, playbackActive: false, playbackPlaying: false
    }).run(PreviewPoint.make({ draft: null }))
      .run(DrawRuler.make({ points: [], active: false }))
      .run(DrawRings.make({ center: $.model.ringsCenter, radii: $.model.ringsRadii, placing: false }))
      .run(DrawTocAnchor.make({ anchor: $.model.tocAnchor, placing: false }))
      .run(DrawGeofences.make({ rules: $.model.geofenceRules, breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches), draftVertices: null })),
    ChoseObject: ($, { kind }) => {
      const channels = $.model.sharing?.shareChannels
      if (!channels?.length || $.model.draft) return $.model
      const now = Date.now()
      const draft = { kind, vertices: [], name: `${objectName(kind)} · ${localTime.format(now)}`,
        channel: channels.length === 1 ? channels[0] : "", lifetime: 3600 }
      return $.evolve({
        menu: null, placement: null, draft, now,
        rulerActive: false, rulerPoints: [], ringsPlacing: false, tocAnchorPlacing: false, geofenceDraft: null, playbackActive: false, playbackPlaying: false
      })
        .run(PreviewPoint.make({ draft }))
        .run(DrawRuler.make({ points: [], active: false }))
        .run(DrawRings.make({ center: $.model.ringsCenter, radii: $.model.ringsRadii, placing: false }))
        .run(DrawTocAnchor.make({ anchor: $.model.tocAnchor, placing: false }))
        .run(DrawGeofences.make({ rules: $.model.geofenceRules, breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches), draftVertices: null }))
        .run(FocusCanvas.make({}))
    },
    UndoVertex: ($) => {
      const { draft, sending } = $.model
      if (!draft || draft.kind === "spot" || sending) return $.model
      const next = { ...draft, vertices: draft.vertices.slice(0, -1) }
      return $.evolve({ draft: next, actionError: "" }).run(PreviewPoint.make({ draft: next }))
    },
    ChoseSpot: ($, { color }) => $.evolve({
      menu: null, placement: color,
      rulerActive: false, rulerPoints: [], ringsPlacing: false, tocAnchorPlacing: false, geofenceDraft: null, playbackActive: false, playbackPlaying: false
    })
      .run(PreviewPoint.make({ draft: null, placing: true }))
      .run(DrawRuler.make({ points: [], active: false }))
      .run(DrawRings.make({ center: $.model.ringsCenter, radii: $.model.ringsRadii, placing: false }))
      .run(DrawTocAnchor.make({ anchor: $.model.tocAnchor, placing: false }))
      .run(DrawGeofences.make({ rules: $.model.geofenceRules, breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches), draftVertices: null }))
      .run(FocusCanvas.make({})),
    ClickedCancelShare: ($) => $.evolve({ draft: null, menu: null, placement: null, renaming: false, actionError: "" })
      .run(PreviewPoint.make({ draft: null })),
    PickedMapLocation: ($, { latitude, longitude }) => {
      const location = { latitude, longitude }
      if ($.model.geofenceDraft !== null) {
        if ($.model.geofenceBusy !== null
          || Math.abs(location.latitude) > 85.051129
          || Math.abs(location.longitude) > 180
          || $.model.geofenceDraft.vertices.length >= GEOFENCE_MAX_VERTICES) {
          return $.model
        }
        const vertices: GeofenceVertex[] = [...$.model.geofenceDraft.vertices, [location.latitude, location.longitude]]
        const geofenceDraft = { ...$.model.geofenceDraft, vertices }
        return $.evolve({ geofenceDraft, geofenceError: "", menu: null }).run(DrawGeofences.make({
          rules: $.model.geofenceRules,
          breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches),
          draftVertices: vertices
        }))
      }
      if ($.model.tocAnchorPlacing) {
        if (Math.abs(location.latitude) > 85.051129 || Math.abs(location.longitude) > 180) {
          return $.model
        }
        const anchor = { latitude: location.latitude, longitude: location.longitude, label: "TOC Anchor" }
        return $.evolve({
          tocAnchor: anchor,
          tocAnchorPlacing: false,
          tocAnchorInput: `${location.latitude.toFixed(5)}, ${location.longitude.toFixed(5)}`,
          tocAnchorError: "",
          menu: null,
          toast: "TOC Anchor placed on map."
        }).run(DrawTocAnchor.make({ anchor, placing: false })).run(DismissToast.make({}))
      }
      if ($.model.ringsPlacing) {
        if (Math.abs(location.latitude) > 85.051129 || Math.abs(location.longitude) > 180) {
          return $.model
        }
        return $.evolve({
          ringsCenter: location,
          ringsCenterLabel: "Map point",
          ringsPlacing: false,
          menu: null
        }).run(DrawRings.make({ center: location, radii: $.model.ringsRadii, placing: false }))
      }
      if ($.model.rulerActive) {
        if (Math.abs(location.latitude) > 85.051129 || Math.abs(location.longitude) > 180 || $.model.rulerPoints.length >= 64) {
          return $.model
        }
        const rulerPoints = [...$.model.rulerPoints, location]
        return $.evolve({ rulerPoints, menu: null }).run(DrawRuler.make({ points: rulerPoints, active: true }))
      }
      const { draft: current, placement, sharing, sending } = $.model
      const channels = sharing?.shareChannels
      if (current && current.kind !== "spot") {
        if (sending || Math.abs(location.latitude) > 85.051129 || Math.abs(location.longitude) > 180
          || (current.kind !== "location" && current.vertices.length >= OBJECT_TYPES[current.kind].max)) return $.model
        const vertices = current.kind === "location" ? [location] : [...current.vertices, location]
        const draft = { ...current, vertices }
        return $.evolve({ draft, actionError: "" }).run(PreviewPoint.make({ draft }))
      }
      if (placement === null) return $.model.menu ? $.evolve({ menu: null }) : $.model
      if (!channels?.length || Math.abs(location.longitude) > 180) return $.model
      const now = Date.now()
      const draft = {
        ...location, kind: "spot" as const, name: `${spotName(placement)} point · ${localTime.format(now)}`, color: placement,
        channel: channels.length === 1 ? channels[0] : "", lifetime: 60 * 60
      }
      return $.evolve({ draft, placement: null, now }).run(PreviewPoint.make({ draft }))
    },
    MovedDraft: ($, location) => {
      if ($.model.draft?.kind !== "spot" || $.model.sending) return $.model
      const draft = { ...$.model.draft, ...location }
      return $.evolve({ draft }).run(PreviewPoint.make({ draft }))
    },
    ClickedRename: ($) => $.evolve({ renaming: true }),
    UpdatedPointName: ($, { value }) => {
      if (!$.model.draft) return $.model
      const draft = { ...$.model.draft, name: value }
      return $.evolve({ draft }).run(PreviewPoint.make({ draft }))
    },
    ChangedChannel: ($, { value }) => $.model.draft === null ? $.model : $.evolve({ draft: { ...$.model.draft, channel: value } }),
    ChangedLifetime: ($, { value }) => $.model.draft === null ? $.model : $.evolve({ draft: { ...$.model.draft, lifetime: Number(value) } }),
    SubmittedPoint: ($) => {
      const { draft, sharing, sending, now } = $.model
      if (!draft?.name.trim() || sending || !sharing?.shareChannels.includes(draft.channel)) return $.model
      const { name, channel } = draft
      const expiresAt = draftExpiry(now, draft)
      if (draft.kind !== "spot" && draft.vertices.length < OBJECT_TYPES[draft.kind].min) return $.model
      const item = draft.kind === "spot"
        ? { name: name.trim(), channel, expiresAt, color: draft.color, latitude: draft.latitude, longitude: draft.longitude }
        : { name: name.trim(), channel, expiresAt, kind: draft.kind, vertices: draft.vertices }
      return $.evolve({ sending: true, actionError: "", toast: "" }).run(CreatePoint.make({ item }))
    },
    SucceededCreatePoint: ($, { name, channel, panel }) => $.evolve({
      sending: false, draft: null, renaming: false, panel, selection: null, confirmWithdraw: false,
      toast: `Shared ${name} on ${channel}.`
    }).run(DismissToast.make({})).run(PreviewPoint.make({ draft: null })).run(Focus.make({ selection: null })),
    FailedCreatePoint: ($, { reason }) => $.evolve({ sending: false, actionError: reason }),
    RequestedWithdraw: ($) => $.evolve({ confirmWithdraw: true }),
    CancelledWithdraw: ($) => $.evolve({ confirmWithdraw: false }),
    ClickedWithdraw: ($, { uid, name }) => {
      const point = sharedItems($.model.sharing).find((item) => item.uid === uid)
      if (!$.model.confirmWithdraw || $.model.withdrawing !== null || !point?.canWithdraw) return $.model
      return $.evolve({ actionError: "", toast: "", withdrawing: uid }).run(WithdrawPoint.make({ uid, name, panel: pointsPanel(point) }))
    },
    SucceededWithdrawPoint: ($, { uid, name }) => {
      const { tracks, emergencies, tiles, basemap, sharing, selection, awaitingWithdrawalSnapshot } = $.model
      const remaining = sharing && {
        ...sharing, points: sharing.points.filter((point) => point.uid !== uid),
        objects: sharing.objects?.filter((point) => point.uid !== uid)
      }
      const selected = selection?.panel !== "tracks" && selection?.id === uid ? null : selection
      const visibleTracks = filterTracks(
        tracks,
        $.model.query,
        $.model.channelFilter,
        $.model.affiliationFilter,
        $.model.freshnessFilter
      )
      return $.evolve({
        sharing: remaining, selection: selected, withdrawing: null, confirmWithdraw: false,
        awaitingWithdrawalSnapshot: [...awaitingWithdrawalSnapshot, uid], toast: `Withdrew ${name}.`
      }).run(Draw.make({
        tracks: visibleTracks, emergencies: emergencies ?? [], tiles, basemap, selection: selected, points: sharedItems(remaining)
      }))
        .run(DismissToast.make({}))
    },
    FailedWithdrawPoint: ($, { reason }) => $.evolve({ withdrawing: null, confirmWithdraw: false, actionError: reason }),
    DismissedToast: ($) => $.evolve({ toast: "" }),
    Searched: ($, { query }) => {
      const visibleTracks = $.model.playbackActive
        ? computePlaybackFrame(rawPlaybackRecords, $.model.playbackCursorMs, {
          query,
          channelFilter: $.model.channelFilter,
          affiliationFilter: $.model.affiliationFilter,
          freshnessFilter: $.model.freshnessFilter
        }).tracks
        : filterTracks(
          $.model.tracks,
          query,
          $.model.channelFilter,
          $.model.affiliationFilter,
          $.model.freshnessFilter
        )
      const trailMode = $.model.playbackActive ? "playback" : $.model.trailWindow !== "off" ? "live" : "off"
      const trailCount = trailMode === "live"
        ? filterLiveTrails(rawLiveTrails, query, $.model.channelFilter, $.model.affiliationFilter, $.model.freshnessFilter, $.model.tracks).length
        : $.model.trailCount
      return $.evolve({ query, selection: null, trailCount }).run(Draw.make({
        tracks: visibleTracks, emergencies: $.model.emergencies ?? [],
        tiles: $.model.tiles, basemap: $.model.basemap, selection: null, points: sharedItems($.model.sharing)
      })).run(DrawTrails.make({
        mode: trailMode, query, channelFilter: $.model.channelFilter,
        affiliationFilter: $.model.affiliationFilter, freshnessFilter: $.model.freshnessFilter,
        liveTracks: $.model.tracks, playbackCursorMs: $.model.playbackCursorMs
      })).run(Focus.make({ selection: null }))
    },
    ChangedChannelFilter: ($, { value }) => {
      const visibleTracks = $.model.playbackActive
        ? computePlaybackFrame(rawPlaybackRecords, $.model.playbackCursorMs, {
          query: $.model.query,
          channelFilter: value,
          affiliationFilter: $.model.affiliationFilter,
          freshnessFilter: $.model.freshnessFilter
        }).tracks
        : filterTracks(
          $.model.tracks,
          $.model.query,
          value,
          $.model.affiliationFilter,
          $.model.freshnessFilter
        )
      const selection = $.model.selection?.panel === "tracks" && !visibleTracks.some((t) => t.id === $.model.selection?.id)
        ? null
        : $.model.selection
      const trailMode = $.model.playbackActive ? "playback" : $.model.trailWindow !== "off" ? "live" : "off"
      const trailCount = trailMode === "live"
        ? filterLiveTrails(rawLiveTrails, $.model.query, value, $.model.affiliationFilter, $.model.freshnessFilter, $.model.tracks).length
        : $.model.trailCount
      return $.evolve({ channelFilter: value, selection, trailCount }).run(Draw.make({
        tracks: visibleTracks, emergencies: $.model.emergencies ?? [],
        tiles: $.model.tiles, basemap: $.model.basemap, selection, points: sharedItems($.model.sharing)
      })).run(DrawTrails.make({
        mode: trailMode, query: $.model.query, channelFilter: value,
        affiliationFilter: $.model.affiliationFilter, freshnessFilter: $.model.freshnessFilter,
        liveTracks: $.model.tracks, playbackCursorMs: $.model.playbackCursorMs
      }))
    },
    ChangedAffiliationFilter: ($, { value }) => {
      const visibleTracks = $.model.playbackActive
        ? computePlaybackFrame(rawPlaybackRecords, $.model.playbackCursorMs, {
          query: $.model.query,
          channelFilter: $.model.channelFilter,
          affiliationFilter: value,
          freshnessFilter: $.model.freshnessFilter
        }).tracks
        : filterTracks(
          $.model.tracks,
          $.model.query,
          $.model.channelFilter,
          value,
          $.model.freshnessFilter
        )
      const selection = $.model.selection?.panel === "tracks" && !visibleTracks.some((t) => t.id === $.model.selection?.id)
        ? null
        : $.model.selection
      const trailMode = $.model.playbackActive ? "playback" : $.model.trailWindow !== "off" ? "live" : "off"
      const trailCount = trailMode === "live"
        ? filterLiveTrails(rawLiveTrails, $.model.query, $.model.channelFilter, value, $.model.freshnessFilter, $.model.tracks).length
        : $.model.trailCount
      return $.evolve({ affiliationFilter: value, selection, trailCount }).run(Draw.make({
        tracks: visibleTracks, emergencies: $.model.emergencies ?? [],
        tiles: $.model.tiles, basemap: $.model.basemap, selection, points: sharedItems($.model.sharing)
      })).run(DrawTrails.make({
        mode: trailMode, query: $.model.query, channelFilter: $.model.channelFilter,
        affiliationFilter: value, freshnessFilter: $.model.freshnessFilter,
        liveTracks: $.model.tracks, playbackCursorMs: $.model.playbackCursorMs
      }))
    },
    ChangedFreshnessFilter: ($, { value }) => {
      const visibleTracks = $.model.playbackActive
        ? computePlaybackFrame(rawPlaybackRecords, $.model.playbackCursorMs, {
          query: $.model.query,
          channelFilter: $.model.channelFilter,
          affiliationFilter: $.model.affiliationFilter,
          freshnessFilter: value
        }).tracks
        : filterTracks(
          $.model.tracks,
          $.model.query,
          $.model.channelFilter,
          $.model.affiliationFilter,
          value
        )
      const selection = $.model.selection?.panel === "tracks" && !visibleTracks.some((t) => t.id === $.model.selection?.id)
        ? null
        : $.model.selection
      const trailMode = $.model.playbackActive ? "playback" : $.model.trailWindow !== "off" ? "live" : "off"
      const trailCount = trailMode === "live"
        ? filterLiveTrails(rawLiveTrails, $.model.query, $.model.channelFilter, $.model.affiliationFilter, value, $.model.tracks).length
        : $.model.trailCount
      return $.evolve({ freshnessFilter: value, selection, trailCount }).run(Draw.make({
        tracks: visibleTracks, emergencies: $.model.emergencies ?? [],
        tiles: $.model.tiles, basemap: $.model.basemap, selection, points: sharedItems($.model.sharing)
      })).run(DrawTrails.make({
        mode: trailMode, query: $.model.query, channelFilter: $.model.channelFilter,
        affiliationFilter: $.model.affiliationFilter, freshnessFilter: value,
        liveTracks: $.model.tracks, playbackCursorMs: $.model.playbackCursorMs
      }))
    },
    ClearedCopFilters: ($) => {
      const visibleTracks = $.model.playbackActive
        ? computePlaybackFrame(rawPlaybackRecords, $.model.playbackCursorMs, {
          query: "", channelFilter: "", affiliationFilter: "all", freshnessFilter: "all"
        }).tracks
        : filterTracks($.model.tracks, "", "", "all", "all")
      const trailMode = $.model.playbackActive ? "playback" : $.model.trailWindow !== "off" ? "live" : "off"
      const trailCount = trailMode === "live"
        ? filterLiveTrails(rawLiveTrails, "", "", "all", "all", $.model.tracks).length
        : $.model.trailCount
      return $.evolve({
        query: "", channelFilter: "", affiliationFilter: "all", freshnessFilter: "all", trailCount
      }).run(Draw.make({
        tracks: visibleTracks, emergencies: $.model.emergencies ?? [],
        tiles: $.model.tiles, basemap: $.model.basemap, selection: $.model.selection, points: sharedItems($.model.sharing)
      })).run(DrawTrails.make({
        mode: trailMode, query: "", channelFilter: "", affiliationFilter: "all", freshnessFilter: "all",
        liveTracks: $.model.tracks, playbackCursorMs: $.model.playbackCursorMs
      }))
    },
    OpenedPanel: ($, { panel }) => {
      const next = $.evolve({ panel, selection: null, selectedEmergency: null, confirmWithdraw: false, actionError: "" })
        .run(Focus.make({ selection: null }))
      if (panel === "chat" && $.model.status === "live") return next.run(LoadChat.make({}))
      if (panel === "videos" && $.model.status === "live") return next.run(LoadVideos.make({}))
      if (panel === "geofences" && $.model.status === "live" && $.model.geofenceConfigured) return next.run(LoadGeofences.make({}))
      return next
    },
    ClosedInspector: ($) => $.evolve({ selection: null, selectedEmergency: null, confirmWithdraw: false, actionError: "" }).run(Focus.make({ selection: null })),
    Selected: ($, selection) => $.model.draft ? $.model : $.evolve({
      panel: selection.panel,
      selection,
      lastSelectedTrackId: selection.panel === "tracks" ? selection.id : $.model.lastSelectedTrackId,
      selectedEmergency: null, menu: null, confirmWithdraw: false, actionError: ""
    }).run(Focus.make({ selection })),
    FocusedEmergency: ($, { key, latitude, longitude }) => $.evolve({
      menu: null,
      selectedEmergency: key,
      selection: null,
      panel: "tracks"
    }).run(Focus.make({ selection: null })).run(FocusEmergency.make({ latitude, longitude })),
    ClosedEmergencyInspector: ($) => $.evolve({ selectedEmergency: null }),
    CursorMoved: ($, cursor) => $.evolve({ cursor }),
    ClickedCopyMgrs: ($, { mgrs }) => $.evolve({}).run(CopyMgrs.make({ mgrs })),
    CopiedMgrsDone: ($, { mgrs, ok }) => $.evolve({
      toast: ok ? `Copied MGRS ${mgrs}.` : `Clipboard unavailable. MGRS: ${mgrs}`
    }).run(DismissToast.make({})),
    ClickedRuler: ($) => {
      if ($.model.rulerActive) {
        return $.evolve({ rulerActive: false, rulerPoints: [] })
          .run(DrawRuler.make({ points: [], active: false }))
      }
      return $.evolve({
        rulerActive: true, ringsPlacing: false, tocAnchorPlacing: false, geofenceDraft: null, menu: null, placement: null, draft: null, renaming: false, actionError: ""
      }).run(PreviewPoint.make({ draft: null, placing: false }))
        .run(DrawRings.make({ center: $.model.ringsCenter, radii: $.model.ringsRadii, placing: false }))
        .run(DrawTocAnchor.make({ anchor: $.model.tocAnchor, placing: false }))
        .run(DrawGeofences.make({ rules: $.model.geofenceRules, breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches), draftVertices: null }))
        .run(DrawRuler.make({ points: $.model.rulerPoints, active: true }))
        .run(FocusCanvas.make({}))
    },
    StartedRulerFrom: ($, location) => {
      const rulerPoints = [location]
      return $.evolve({
        rulerActive: true, rulerPoints, ringsPlacing: false, tocAnchorPlacing: false, geofenceDraft: null, menu: null, placement: null, draft: null, renaming: false, actionError: ""
      }).run(PreviewPoint.make({ draft: null, placing: false }))
        .run(DrawRings.make({ center: $.model.ringsCenter, radii: $.model.ringsRadii, placing: false }))
        .run(DrawTocAnchor.make({ anchor: $.model.tocAnchor, placing: false }))
        .run(DrawGeofences.make({ rules: $.model.geofenceRules, breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches), draftVertices: null }))
        .run(DrawRuler.make({ points: rulerPoints, active: true }))
        .run(FocusCanvas.make({}))
    },
    UndoRulerPoint: ($) => {
      const rulerPoints = $.model.rulerPoints.slice(0, -1)
      return $.evolve({ rulerPoints }).run(DrawRuler.make({ points: rulerPoints, active: $.model.rulerActive }))
    },
    ClearedRuler: ($) => $.evolve({ rulerPoints: [] })
      .run(DrawRuler.make({ points: [], active: $.model.rulerActive })),
    ExitedRuler: ($) => $.evolve({ rulerActive: false, rulerPoints: [] })
      .run(DrawRuler.make({ points: [], active: false })),
    SelectedTrailWindow: ($, { window: win }) => {
      if (win === "off" || !$.model.historyConfigured || $.model.status !== "live") {
        rawLiveTrails = []
        return $.evolve({ trailWindow: "off", trailsLoading: false, trailCount: 0 }).run(DrawTrails.make({
          mode: $.model.playbackActive ? "playback" : "off",
          query: $.model.query,
          channelFilter: $.model.channelFilter,
          affiliationFilter: $.model.affiliationFilter,
          freshnessFilter: $.model.freshnessFilter,
          liveTracks: $.model.tracks,
          playbackCursorMs: $.model.playbackCursorMs
        }))
      }
      return $.evolve({ trailWindow: win, trailsLoading: true })
        .run(FetchLiveTrails.make({ window: win }))
    },
    TrailsRefreshTick: ($) => {
      if ($.model.workspace !== "map" || $.model.status !== "live" || !$.model.historyConfigured
        || $.model.playbackActive || $.model.trailWindow === "off") return $.model
      return $.evolve({}).run(FetchLiveTrails.make({ window: $.model.trailWindow }))
    },
    LiveTrailsLoaded: ($) => {
      const trailMode = $.model.playbackActive ? "playback" : $.model.trailWindow !== "off" ? "live" : "off"
      const trailCount = trailMode === "live"
        ? filterLiveTrails(rawLiveTrails, $.model.query, $.model.channelFilter, $.model.affiliationFilter, $.model.freshnessFilter, $.model.tracks).length
        : 0
      return $.evolve({ trailsLoading: false, trailCount }).run(DrawTrails.make({
        mode: trailMode,
        query: $.model.query,
        channelFilter: $.model.channelFilter,
        affiliationFilter: $.model.affiliationFilter,
        freshnessFilter: $.model.freshnessFilter,
        liveTracks: $.model.tracks,
        playbackCursorMs: $.model.playbackCursorMs
      }))
    },
    LiveTrailsFailed: ($) => $.evolve({ trailsLoading: false, trailCount: 0 }).run(DrawTrails.make({
      mode: $.model.playbackActive ? "playback" : "off",
      query: $.model.query,
      channelFilter: $.model.channelFilter,
      affiliationFilter: $.model.affiliationFilter,
      freshnessFilter: $.model.freshnessFilter,
      liveTracks: $.model.tracks,
      playbackCursorMs: $.model.playbackCursorMs
    })),
    ToggledPlayback: ($) => {
      if ($.model.playbackActive) {
        const visibleTracks = filterTracks(
          $.model.tracks, $.model.query, $.model.channelFilter, $.model.affiliationFilter, $.model.freshnessFilter
        )
        const trailMode = $.model.trailWindow !== "off" ? "live" : "off"
        return $.evolve({
          playbackActive: false, playbackPlaying: false, playbackLoading: false, playbackError: "", selection: null
        }).run(Draw.make({
          tracks: visibleTracks, emergencies: $.model.emergencies ?? [],
          tiles: $.model.tiles, basemap: $.model.basemap, selection: null, points: sharedItems($.model.sharing)
        })).run(DrawTrails.make({
          mode: trailMode, query: $.model.query, channelFilter: $.model.channelFilter,
          affiliationFilter: $.model.affiliationFilter, freshnessFilter: $.model.freshnessFilter,
          liveTracks: $.model.tracks, playbackCursorMs: 0
        }))
      }
      if (!$.model.historyConfigured || $.model.status !== "live") return $.model
      return $.evolve({
        playbackActive: true, playbackPlaying: false, playbackLoading: true, playbackError: "",
        tocAnchorPlacing: false, geofenceDraft: null,
        menu: null, placement: null, draft: null, renaming: false, selection: null, selectedEmergency: null
      }).run(PreviewPoint.make({ draft: null, placing: false }))
        .run(DrawTocAnchor.make({ anchor: $.model.tocAnchor, placing: false }))
        .run(DrawGeofences.make({ rules: $.model.geofenceRules, breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches), draftVertices: null }))
        .run(FetchPlaybackHistory.make({ window: $.model.playbackWindow }))
    },
    ChangedPlaybackWindow: ($, { window: win }) => {
      if (!$.model.playbackActive || !$.model.historyConfigured) return $.model
      return $.evolve({ playbackWindow: win, playbackPlaying: false, playbackLoading: true, playbackError: "" })
        .run(FetchPlaybackHistory.make({ window: win }))
    },
    PlaybackLoaded: ($, { startMs, endMs, count }) => {
      if (!$.model.playbackActive) return $.model
      const cursorMs = endMs
      const frame = computePlaybackFrame(rawPlaybackRecords, cursorMs, {
        query: $.model.query,
        channelFilter: $.model.channelFilter,
        affiliationFilter: $.model.affiliationFilter,
        freshnessFilter: $.model.freshnessFilter
      })
      return $.evolve({
        playbackLoading: false, playbackPlaying: false, playbackStartMs: startMs,
        playbackEndMs: endMs, playbackCursorMs: cursorMs, playbackRecordCount: count,
        playbackError: "", selection: null
      }).run(Draw.make({
        tracks: frame.tracks, emergencies: $.model.emergencies ?? [],
        tiles: $.model.tiles, basemap: $.model.basemap, selection: null, points: sharedItems($.model.sharing)
      })).run(DrawTrails.make({
        mode: "playback", query: $.model.query, channelFilter: $.model.channelFilter,
        affiliationFilter: $.model.affiliationFilter, freshnessFilter: $.model.freshnessFilter,
        liveTracks: $.model.tracks, playbackCursorMs: cursorMs
      }))
    },
    PlaybackLoadFailed: ($, { reason }) => $.evolve({
      playbackLoading: false, playbackPlaying: false, playbackError: reason, playbackRecordCount: 0
    }),
    ToggledPlaybackPlaying: ($) => {
      if (!$.model.playbackActive || $.model.playbackRecordCount === 0) return $.model
      if ($.model.playbackPlaying) {
        return $.evolve({ playbackPlaying: false })
      }
      const restart = $.model.playbackCursorMs >= $.model.playbackEndMs
      const nextCursor = restart ? $.model.playbackStartMs : $.model.playbackCursorMs
      const frame = computePlaybackFrame(rawPlaybackRecords, nextCursor, {
        query: $.model.query,
        channelFilter: $.model.channelFilter,
        affiliationFilter: $.model.affiliationFilter,
        freshnessFilter: $.model.freshnessFilter
      })
      return $.evolve({ playbackPlaying: true, playbackCursorMs: nextCursor }).run(Draw.make({
        tracks: frame.tracks, emergencies: $.model.emergencies ?? [],
        tiles: $.model.tiles, basemap: $.model.basemap, selection: $.model.selection, points: sharedItems($.model.sharing)
      })).run(DrawTrails.make({
        mode: "playback", query: $.model.query, channelFilter: $.model.channelFilter,
        affiliationFilter: $.model.affiliationFilter, freshnessFilter: $.model.freshnessFilter,
        liveTracks: $.model.tracks, playbackCursorMs: nextCursor
      }))
    },
    ChangedPlaybackSpeed: ($, { speed }) => $.evolve({ playbackSpeed: speed }),
    ScrubbedPlayback: ($, { cursorMs }) => {
      if (!$.model.playbackActive) return $.model
      const clamped = Math.max($.model.playbackStartMs, Math.min($.model.playbackEndMs, cursorMs))
      const frame = computePlaybackFrame(rawPlaybackRecords, clamped, {
        query: $.model.query,
        channelFilter: $.model.channelFilter,
        affiliationFilter: $.model.affiliationFilter,
        freshnessFilter: $.model.freshnessFilter
      })
      return $.evolve({ playbackCursorMs: clamped, playbackPlaying: false }).run(Draw.make({
        tracks: frame.tracks, emergencies: $.model.emergencies ?? [],
        tiles: $.model.tiles, basemap: $.model.basemap, selection: $.model.selection, points: sharedItems($.model.sharing)
      })).run(DrawTrails.make({
        mode: "playback", query: $.model.query, channelFilter: $.model.channelFilter,
        affiliationFilter: $.model.affiliationFilter, freshnessFilter: $.model.freshnessFilter,
        liveTracks: $.model.tracks, playbackCursorMs: clamped
      }))
    },
    PlaybackTick: ($) => {
      if (!$.model.playbackActive || !$.model.playbackPlaying || $.model.playbackEndMs <= $.model.playbackStartMs) {
        return $.model
      }
      const stepMs = 250 * $.model.playbackSpeed
      const nextCursor = Math.min($.model.playbackEndMs, $.model.playbackCursorMs + stepMs)
      const finished = nextCursor >= $.model.playbackEndMs
      const frame = computePlaybackFrame(rawPlaybackRecords, nextCursor, {
        query: $.model.query,
        channelFilter: $.model.channelFilter,
        affiliationFilter: $.model.affiliationFilter,
        freshnessFilter: $.model.freshnessFilter
      })
      return $.evolve({ playbackCursorMs: nextCursor, playbackPlaying: !finished }).run(Draw.make({
        tracks: frame.tracks, emergencies: $.model.emergencies ?? [],
        tiles: $.model.tiles, basemap: $.model.basemap, selection: $.model.selection, points: sharedItems($.model.sharing)
      })).run(DrawTrails.make({
        mode: "playback", query: $.model.query, channelFilter: $.model.channelFilter,
        affiliationFilter: $.model.affiliationFilter, freshnessFilter: $.model.freshnessFilter,
        liveTracks: $.model.tracks, playbackCursorMs: nextCursor
      }))
    },
    ReturnedToLive: ($) => {
      if (!$.model.playbackActive) return $.model
      const visibleTracks = filterTracks(
        $.model.tracks, $.model.query, $.model.channelFilter, $.model.affiliationFilter, $.model.freshnessFilter
      )
      const trailMode = $.model.trailWindow !== "off" ? "live" : "off"
      return $.evolve({
        playbackActive: false, playbackPlaying: false, playbackLoading: false, playbackError: "", selection: null
      }).run(Draw.make({
        tracks: visibleTracks, emergencies: $.model.emergencies ?? [],
        tiles: $.model.tiles, basemap: $.model.basemap, selection: null, points: sharedItems($.model.sharing)
      })).run(DrawTrails.make({
        mode: trailMode, query: $.model.query, channelFilter: $.model.channelFilter,
        affiliationFilter: $.model.affiliationFilter, freshnessFilter: $.model.freshnessFilter,
        liveTracks: $.model.tracks, playbackCursorMs: 0
      }))
    },
    ClickedRings: ($) => {
      if ($.model.ringsPlacing) {
        return $.evolve({ ringsPlacing: false })
          .run(DrawRings.make({ center: $.model.ringsCenter, radii: $.model.ringsRadii, placing: false }))
      }
      return $.evolve({
        ringsPlacing: true, rulerActive: false, rulerPoints: [], tocAnchorPlacing: false, geofenceDraft: null,
        menu: null, placement: null, draft: null, renaming: false, actionError: "", ringsError: ""
      }).run(PreviewPoint.make({ draft: null, placing: false }))
        .run(DrawRuler.make({ points: [], active: false }))
        .run(DrawTocAnchor.make({ anchor: $.model.tocAnchor, placing: false }))
        .run(DrawGeofences.make({ rules: $.model.geofenceRules, breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches), draftVertices: null }))
        .run(DrawRings.make({ center: $.model.ringsCenter, radii: $.model.ringsRadii, placing: true }))
        .run(FocusCanvas.make({}))
    },
    StartedRingsAt: ($, { latitude, longitude, label }) => {
      const center = { latitude, longitude }
      return $.evolve({
        ringsCenter: center,
        ringsCenterLabel: label,
        ringsPlacing: false,
        ringsError: "",
        rulerActive: false,
        rulerPoints: [],
        tocAnchorPlacing: false,
        geofenceDraft: null,
        menu: null,
        placement: null,
        draft: null,
        renaming: false,
        actionError: ""
      }).run(PreviewPoint.make({ draft: null, placing: false }))
        .run(DrawRuler.make({ points: [], active: false }))
        .run(DrawTocAnchor.make({ anchor: $.model.tocAnchor, placing: false }))
        .run(DrawGeofences.make({ rules: $.model.geofenceRules, breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches), draftVertices: null }))
        .run(DrawRings.make({ center, radii: $.model.ringsRadii, placing: false }))
        .run(FocusEmergency.make({ latitude, longitude }))
    },
    UpdatedRingsInput: ($, { value }) => $.evolve({ ringsInput: value, ringsError: "" }),
    AppliedRingsInput: ($) => {
      const parsed = parseRangeRadii($.model.ringsInput)
      if (!parsed) {
        return $.evolve({ ringsError: "Enter 1–6 radii (e.g. 500m, 1km, 5km)." })
      }
      return $.evolve({ ringsRadii: parsed, ringsError: "" })
        .run(DrawRings.make({ center: $.model.ringsCenter, radii: parsed, placing: $.model.ringsPlacing }))
    },
    SelectedRingsPreset: ($, { value, radii }) => $.evolve({
      ringsInput: value,
      ringsRadii: radii,
      ringsError: ""
    }).run(DrawRings.make({ center: $.model.ringsCenter, radii, placing: $.model.ringsPlacing })),
    ClearedRings: ($) => $.evolve({
      ringsPlacing: false, ringsCenter: null, ringsCenterLabel: "", ringsError: ""
    }).run(DrawRings.make({ center: null, radii: $.model.ringsRadii, placing: false })),
    DonePlacingRings: ($) => $.evolve({ ringsPlacing: false })
      .run(DrawRings.make({ center: $.model.ringsCenter, radii: $.model.ringsRadii, placing: false })),
    ToggledWatchlistPin: ($, { uid, label }) => {
      const exists = $.model.pinnedUids.includes(uid)
      if (exists) {
        return $.evolve({
          pinnedUids: $.model.pinnedUids.filter((item) => item !== uid),
          toast: `Removed ${label} from Watchlist.`
        }).run(DismissToast.make({}))
      }
      if (!$.model.tracks.some((t) => t.uid === uid)) return $.model
      return $.evolve({
        pinnedUids: [...$.model.pinnedUids, uid],
        toast: `Pinned ${label} to Watchlist.`
      }).run(DismissToast.make({}))
    },
    SelectedWatchlistTrack: ($, { id }) => {
      if ($.model.draft) return $.model
      const target = $.model.tracks.find((t) => t.id === id)
      if (!target) return $.model
      const currentVisible = filterTracks(
        $.model.tracks,
        $.model.query,
        $.model.channelFilter,
        $.model.affiliationFilter,
        $.model.freshnessFilter
      )
      const needsFilterReset = !currentVisible.some((t) => t.id === id)
      const selection = { panel: "tracks" as const, id }
      if (needsFilterReset) {
        const allVisible = filterTracks($.model.tracks, "", "", "all", "all")
        return $.evolve({
          panel: "tracks",
          selection,
          lastSelectedTrackId: id,
          selectedEmergency: null,
          menu: null,
          confirmWithdraw: false,
          actionError: "",
          query: "",
          channelFilter: "",
          affiliationFilter: "all",
          freshnessFilter: "all",
          playbackActive: false,
          playbackPlaying: false
        }).run(Draw.make({
          tracks: allVisible,
          emergencies: $.model.emergencies ?? [],
          tiles: $.model.tiles,
          basemap: $.model.basemap,
          selection,
          points: sharedItems($.model.sharing)
        })).run(Focus.make({ selection }))
      }
      return $.evolve({
        panel: "tracks",
        selection,
        lastSelectedTrackId: id,
        selectedEmergency: null,
        menu: null,
        confirmWithdraw: false,
        actionError: ""
      }).run(Focus.make({ selection }))
    },
    ClickedSetTocAnchorOnMap: ($) => {
      if ($.model.tocAnchorPlacing) {
        return $.evolve({ tocAnchorPlacing: false })
          .run(DrawTocAnchor.make({ anchor: $.model.tocAnchor, placing: false }))
      }
      return $.evolve({
        tocAnchorPlacing: true,
        tocAnchorError: "",
        rulerActive: false,
        rulerPoints: [],
        ringsPlacing: false,
        geofenceDraft: null,
        menu: null,
        placement: null,
        draft: null,
        renaming: false,
        actionError: ""
      }).run(PreviewPoint.make({ draft: null, placing: false }))
        .run(DrawRuler.make({ points: [], active: false }))
        .run(DrawRings.make({ center: $.model.ringsCenter, radii: $.model.ringsRadii, placing: false }))
        .run(DrawGeofences.make({ rules: $.model.geofenceRules, breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches), draftVertices: null }))
        .run(DrawTocAnchor.make({ anchor: $.model.tocAnchor, placing: true }))
        .run(FocusCanvas.make({}))
    },
    CancelledTocAnchorPlacing: ($) => $.evolve({ tocAnchorPlacing: false })
      .run(DrawTocAnchor.make({ anchor: $.model.tocAnchor, placing: false })),
    SetTocAnchor: ($, { latitude, longitude, label }) => {
      if (!Number.isFinite(latitude) || !Number.isFinite(longitude) || latitude < -90 || latitude > 90 || longitude < -180 || longitude > 180) {
        return $.model
      }
      const anchor = { latitude, longitude, label: label.trim() || "TOC Anchor" }
      return $.evolve({
        tocAnchor: anchor,
        tocAnchorPlacing: false,
        tocAnchorInput: `${latitude.toFixed(5)}, ${longitude.toFixed(5)}`,
        tocAnchorError: "",
        toast: `TOC Anchor set to ${anchor.label}.`
      }).run(DrawTocAnchor.make({ anchor, placing: false })).run(DismissToast.make({}))
    },
    UpdatedTocAnchorInput: ($, { value }) => $.evolve({ tocAnchorInput: value, tocAnchorError: "" }),
    AppliedTocAnchorInput: ($) => {
      const parsed = parseAnchorCoords($.model.tocAnchorInput)
      if (!parsed) {
        return $.evolve({
          tocAnchorError: "Enter decimal lat, lon (e.g. 35.003, -109.992) or MGRS."
        })
      }
      const anchor = { latitude: parsed.latitude, longitude: parsed.longitude, label: "TOC Anchor" }
      return $.evolve({
        tocAnchor: anchor,
        tocAnchorPlacing: false,
        tocAnchorError: "",
        toast: "TOC Anchor updated."
      }).run(DrawTocAnchor.make({ anchor, placing: false })).run(DismissToast.make({}))
    },
    ClearedTocAnchor: ($) => $.evolve({
      tocAnchor: null,
      tocAnchorPlacing: false,
      tocAnchorInput: "",
      tocAnchorError: "",
      toast: "Cleared TOC Anchor."
    }).run(DrawTocAnchor.make({ anchor: null, placing: false })).run(DismissToast.make({})),
    ChatTick: ($) => {
      if ($.model.workspace !== "map" || $.model.status !== "live") return $.model
      if ($.model.transport === "sse") {
        return $.model.videoConfigured ? $.evolve({}).run(LoadVideos.make({})) : $.model
      }
      let next = $.evolve({}).run(LoadChat.make({}))
      if ($.model.videoConfigured) next = next.run(LoadVideos.make({}))
      if ($.model.geofenceConfigured) next = next.run(LoadGeofences.make({}))
      return next
    },
    ChatLoaded: ($, { snapshot }) => {
      const sendChannels = snapshot.sendChannels
      const chatChannel = $.model.chatChannel && sendChannels.includes($.model.chatChannel)
        ? $.model.chatChannel
        : (sendChannels[0] ?? "")
      return $.evolve({
        chatMessages: snapshot.messages,
        chatSendChannels: sendChannels,
        chatMaxLength: snapshot.maxMessageLength,
        chatChannel
      })
    },
    ChatLoadFailed: ($) => $.model,
    ChangedChatChannel: ($, { channel }) => $.evolve({ chatChannel: channel, chatError: "" }),
    UpdatedChatCallsign: ($, { value }) => $.evolve({ chatCallsign: value, chatError: "" }),
    UpdatedChatMessage: ($, { value }) => $.evolve({ chatDraftText: value, chatError: "" }),
    SubmittedChat: ($) => {
      const channel = $.model.chatChannel || ($.model.chatSendChannels[0] ?? "")
      const message = $.model.chatDraftText.trim()
      const callsign = $.model.chatCallsign.trim()
      if ($.model.chatSending || !channel || !$.model.chatSendChannels.includes(channel) || !message) {
        return $.model
      }
      if (Array.from(message).length > $.model.chatMaxLength) {
        return $.evolve({ chatError: `Message exceeds ${$.model.chatMaxLength} characters.` })
      }
      return $.evolve({ chatSending: true, chatError: "", toast: "" })
        .run(SendChat.make({
          channel,
          message,
          ...(callsign ? { callsign } : {})
        }))
    },
    SucceededSendChat: ($, { message }) => {
      const existing = $.model.chatMessages.some((m) => m.id === message.id)
      const chatMessages = existing
        ? $.model.chatMessages
        : [...$.model.chatMessages, message].slice(-200)
      return $.evolve({
        chatSending: false,
        chatDraftText: "",
        chatError: "",
        chatMessages,
        toast: `Sent GeoChat to ${message.channel}.`
      }).run(DismissToast.make({})).run(LoadChat.make({}))
    },
    FailedSendChat: ($, { reason }) => $.evolve({ chatSending: false, chatError: reason }),
    VideosLoaded: ($, { snapshot }) => {
      const previewStillValid = $.model.previewVideoUid !== null
        && snapshot.feeds.some((f) => f.uid === $.model.previewVideoUid)
      return $.evolve({
        videoConfigured: snapshot.configured,
        videoFeeds: snapshot.feeds,
        previewVideoUid: previewStillValid ? $.model.previewVideoUid : null
      })
    },
    VideosLoadFailed: ($) => $.evolve({ videoFeeds: [], previewVideoUid: null }),
    ClickedCopyVideoUrl: ($, { alias, url }) => $.evolve({}).run(CopyVideoUrl.make({ alias, url })),
    CopiedVideoUrlDone: ($, { alias, url, ok }) => $.evolve({
      toast: ok ? `Copied stream URL for ${alias}.` : `Clipboard unavailable. URL: ${url}`
    }).run(DismissToast.make({})),
    ToggledVideoPreview: ($, { uid }) => $.evolve({
      previewVideoUid: $.model.previewVideoUid === uid ? null : uid
    }),
    GeofencesSynced: ($, { snapshot }) => {
      const geofenceConfirmDelete = $.model.geofenceConfirmDelete !== null
        && snapshot.rules.some((r) => r.id === $.model.geofenceConfirmDelete)
        ? $.model.geofenceConfirmDelete
        : null
      const draftVertices = snapshot.configured ? ($.model.geofenceDraft?.vertices ?? null) : null
      return $.evolve({
        geofenceConfigured: snapshot.configured,
        geofenceRules: snapshot.rules,
        geofenceBreaches: snapshot.breaches,
        geofenceSendChannels: snapshot.sendChannels,
        geofenceConfirmDelete,
        geofenceError: "",
        ...(!snapshot.configured ? { geofenceDraft: null } : {})
      }).run(DrawGeofences.make({
        rules: snapshot.rules,
        breachedRuleIds: breachedRuleIdsFrom(snapshot.breaches),
        draftVertices
      }))
    },
    GeofencesLoadFailed: ($) => $.evolve({
      geofenceRules: [],
      geofenceBreaches: [],
      geofenceSendChannels: [],
      geofenceConfirmDelete: null,
      geofenceError: "Geofence store is temporarily unavailable."
    }).run(DrawGeofences.make({
      rules: [],
      breachedRuleIds: [],
      draftVertices: $.model.geofenceDraft?.vertices ?? null
    })),
    ClickedNewGeofence: ($) => {
      if (!$.model.geofenceConfigured || $.model.geofenceSendChannels.length === 0) return $.model
      const draft: GeofenceDraft = {
        name: "",
        channel: $.model.geofenceSendChannels[0] ?? "",
        triggerMode: "enter",
        affiliation: "all",
        broadcastCot: false,
        vertices: []
      }
      return $.evolve({
        panel: "geofences",
        geofenceDraft: draft,
        geofenceConfirmDelete: null,
        geofenceError: "",
        rulerActive: false,
        rulerPoints: [],
        ringsPlacing: false,
        tocAnchorPlacing: false,
        playbackActive: false,
        playbackPlaying: false,
        menu: null,
        placement: null,
        draft: null,
        renaming: false,
        actionError: ""
      }).run(PreviewPoint.make({ draft: null, placing: false }))
        .run(DrawRuler.make({ points: [], active: false }))
        .run(DrawRings.make({ center: $.model.ringsCenter, radii: $.model.ringsRadii, placing: false }))
        .run(DrawTocAnchor.make({ anchor: $.model.tocAnchor, placing: false }))
        .run(DrawGeofences.make({
          rules: $.model.geofenceRules,
          breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches),
          draftVertices: []
        }))
    },
    CancelledGeofenceDraft: ($) => $.evolve({
      geofenceDraft: null,
      geofenceError: ""
    }).run(DrawGeofences.make({
      rules: $.model.geofenceRules,
      breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches),
      draftVertices: null
    })),
    UpdatedGeofenceDraftName: ($, { value }) => $.model.geofenceDraft === null
      ? $.model
      : $.evolve({ geofenceDraft: { ...$.model.geofenceDraft, name: value }, geofenceError: "" }),
    ChangedGeofenceDraftChannel: ($, { channel }) => $.model.geofenceDraft === null
      ? $.model
      : $.evolve({ geofenceDraft: { ...$.model.geofenceDraft, channel }, geofenceError: "" }),
    ChangedGeofenceDraftTrigger: ($, { triggerMode }) => $.model.geofenceDraft === null
      ? $.model
      : $.evolve({ geofenceDraft: { ...$.model.geofenceDraft, triggerMode }, geofenceError: "" }),
    ChangedGeofenceDraftAffiliation: ($, { affiliation }) => $.model.geofenceDraft === null
      ? $.model
      : $.evolve({ geofenceDraft: { ...$.model.geofenceDraft, affiliation }, geofenceError: "" }),
    ToggledGeofenceDraftBroadcast: ($, { broadcastCot }) => $.model.geofenceDraft === null
      ? $.model
      : $.evolve({ geofenceDraft: { ...$.model.geofenceDraft, broadcastCot }, geofenceError: "" }),
    UndoGeofenceVertex: ($) => {
      if ($.model.geofenceDraft === null || $.model.geofenceBusy !== null) return $.model
      const vertices = $.model.geofenceDraft.vertices.slice(0, -1)
      return $.evolve({
        geofenceDraft: { ...$.model.geofenceDraft, vertices },
        geofenceError: ""
      }).run(DrawGeofences.make({
        rules: $.model.geofenceRules,
        breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches),
        draftVertices: vertices
      }))
    },
    ClearedGeofenceVertices: ($) => {
      if ($.model.geofenceDraft === null || $.model.geofenceBusy !== null) return $.model
      return $.evolve({
        geofenceDraft: { ...$.model.geofenceDraft, vertices: [] },
        geofenceError: ""
      }).run(DrawGeofences.make({
        rules: $.model.geofenceRules,
        breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches),
        draftVertices: []
      }))
    },
    SubmittedGeofenceRule: ($) => {
      const draft = $.model.geofenceDraft
      if (!draft || $.model.geofenceBusy !== null) return $.model
      const name = draft.name.trim()
      if (!name || !draft.channel || draft.vertices.length < GEOFENCE_MIN_VERTICES) return $.model
      return $.evolve({ geofenceBusy: "create", geofenceError: "", toast: "" }).run(CreateGeofenceRule.make({
        name,
        channel: draft.channel,
        triggerMode: draft.triggerMode,
        affiliation: draft.affiliation,
        vertices: draft.vertices,
        broadcastCot: draft.broadcastCot
      }))
    },
    SucceededCreateGeofenceRule: ($, { rule }) => {
      const rules = [...$.model.geofenceRules.filter((r) => r.id !== rule.id), rule]
      return $.evolve({
        geofenceBusy: null,
        geofenceDraft: null,
        geofenceError: "",
        geofenceRules: rules,
        toast: `Created geofence ${rule.name} on ${rule.channel}.`
      }).run(DrawGeofences.make({
        rules,
        breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches),
        draftVertices: null
      })).run(LoadGeofences.make({})).run(DismissToast.make({}))
    },
    FailedGeofenceAction: ($, { reason }) => $.evolve({
      geofenceBusy: null,
      geofenceConfirmDelete: null,
      geofenceError: reason
    }),
    ToggledGeofenceRule: ($, { id, enabled }) => {
      if ($.model.geofenceBusy !== null) return $.model
      return $.evolve({
        geofenceBusy: `toggle:${id}`,
        geofenceConfirmDelete: null,
        geofenceError: "",
        toast: ""
      }).run(ToggleGeofenceRule.make({ id, enabled }))
    },
    SucceededToggleGeofenceRule: ($, { rule }) => {
      const rules = $.model.geofenceRules.map((r) => r.id === rule.id ? rule : r)
      return $.evolve({
        geofenceBusy: null,
        geofenceError: "",
        geofenceRules: rules,
        toast: rule.enabled ? `Enabled geofence ${rule.name}.` : `Disabled geofence ${rule.name}.`
      }).run(DrawGeofences.make({
        rules,
        breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches),
        draftVertices: $.model.geofenceDraft?.vertices ?? null
      })).run(LoadGeofences.make({})).run(DismissToast.make({}))
    },
    RequestedDeleteGeofenceRule: ($, { id }) => $.evolve({
      geofenceConfirmDelete: id,
      geofenceError: ""
    }),
    CancelledDeleteGeofenceRule: ($) => $.evolve({ geofenceConfirmDelete: null }),
    ConfirmedDeleteGeofenceRule: ($, { id, name }) => {
      if ($.model.geofenceBusy !== null) return $.model
      return $.evolve({
        geofenceBusy: `delete:${id}`,
        geofenceError: "",
        toast: ""
      }).run(DeleteGeofenceRule.make({ id, name }))
    },
    SucceededDeleteGeofenceRule: ($, { id, name }) => {
      const rules = $.model.geofenceRules.filter((r) => r.id !== id)
      return $.evolve({
        geofenceBusy: null,
        geofenceConfirmDelete: null,
        geofenceError: "",
        geofenceRules: rules,
        toast: `Deleted geofence ${name}.`
      }).run(DrawGeofences.make({
        rules,
        breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches),
        draftVertices: $.model.geofenceDraft?.vertices ?? null
      })).run(LoadGeofences.make({})).run(DismissToast.make({}))
    },
    FocusedGeofenceRule: ($, { id }) => {
      const rule = $.model.geofenceRules.find((r) => r.id === id)
      if (!rule) return $.model
      return $.evolve({ menu: null }).run(FocusGeofence.make({ vertices: rule.vertices }))
    },
    FocusedGeofenceBreach: ($, { latitude, longitude }) => $.evolve({ menu: null })
      .run(FocusEmergency.make({ latitude, longitude })),
    ClickedAcknowledgeBreach: ($, { id }) => {
      if ($.model.geofenceBusy !== null) return $.model
      return $.evolve({
        geofenceBusy: `ack:${id}`,
        geofenceError: "",
        toast: ""
      }).run(AcknowledgeGeofenceBreach.make({ id }))
    },
    SucceededAcknowledgeBreach: ($, { breach }) => {
      const breaches = $.model.geofenceBreaches.map((b) => b.id === breach.id ? breach : b)
      return $.evolve({
        geofenceBusy: null,
        geofenceError: "",
        geofenceBreaches: breaches,
        toast: `Acknowledged ${breach.ruleName} breach.`
      }).run(DrawGeofences.make({
        rules: $.model.geofenceRules,
        breachedRuleIds: breachedRuleIdsFrom(breaches),
        draftVertices: $.model.geofenceDraft?.vertices ?? null
      })).run(LoadGeofences.make({})).run(DismissToast.make({}))
    },
    ToggledBigBoard: ($) => {
      const next = !$.model.bigBoard
      if (next) {
        return $.evolve({
          bigBoard: true, menu: null, placement: null, draft: null, geofenceDraft: null, renaming: false, actionError: ""
        }).run(PreviewPoint.make({ draft: null, placing: false }))
          .run(DrawGeofences.make({ rules: $.model.geofenceRules, breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches), draftVertices: null }))
          .run(SetBigBoard.make({ enabled: true }))
      }
      return $.evolve({ bigBoard: false }).run(SetBigBoard.make({ enabled: false }))
    },
    ExitedBigBoard: ($) => $.evolve({ bigBoard: false }).run(SetBigBoard.make({ enabled: false })),
    Fitted: ($) => $.evolve({ menu: null }).run(Fit.make({})),
    ClickedLayers: ($) => $.evolve({ menu: $.model.menu === "layers" ? null : "layers", placement: null })
      .run(PreviewPoint.make({ draft: $.model.draft })),
    ClickedExport: ($) => $.evolve({ menu: $.model.menu === "export" ? null : "export", placement: null, actionError: "" })
      .run(PreviewPoint.make({ draft: $.model.draft })),
    RequestedHistoryExport: ($, { format, uid }) => {
      if ($.model.exportingHistory || !$.model.historyConfigured) return $.model
      return $.evolve({ menu: null, exportingHistory: true, actionError: "", toast: "" })
        .run(ExportMapHistory.make({ format, uid }))
    },
    SucceededHistoryExport: ($, { format }) => $.evolve({
      exportingHistory: false,
      toast: `Exported track history (${format === "kml" ? "KML" : "GeoJSON"}).`
    }).run(DismissToast.make({})),
    FailedHistoryExport: ($, { reason }) => $.evolve({
      exportingHistory: false,
      actionError: reason
    }),
    DismissedMenu: ($) => {
      if ($.model.menu !== null || $.model.placement !== null) {
        return $.evolve({ menu: null, placement: null }).run(PreviewPoint.make({ draft: $.model.draft }))
      }
      if ($.model.geofenceDraft !== null) {
        return $.evolve({ geofenceDraft: null, geofenceError: "" }).run(DrawGeofences.make({
          rules: $.model.geofenceRules,
          breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches),
          draftVertices: null
        }))
      }
      if ($.model.tocAnchorPlacing) {
        return $.evolve({ tocAnchorPlacing: false })
          .run(DrawTocAnchor.make({ anchor: $.model.tocAnchor, placing: false }))
      }
      if ($.model.rulerActive || $.model.rulerPoints.length > 0) {
        return $.evolve({ rulerActive: false, rulerPoints: [] })
          .run(DrawRuler.make({ points: [], active: false }))
      }
      if ($.model.ringsPlacing || $.model.ringsCenter !== null) {
        return $.evolve({ ringsPlacing: false, ringsCenter: null, ringsCenterLabel: "", ringsError: "" })
          .run(DrawRings.make({ center: null, radii: $.model.ringsRadii, placing: false }))
      }
      if ($.model.playbackActive) {
        const visibleTracks = filterTracks(
          $.model.tracks, $.model.query, $.model.channelFilter, $.model.affiliationFilter, $.model.freshnessFilter
        )
        const trailMode = $.model.trailWindow !== "off" ? "live" : "off"
        return $.evolve({
          playbackActive: false, playbackPlaying: false, playbackLoading: false, playbackError: "", selection: null
        }).run(Draw.make({
          tracks: visibleTracks, emergencies: $.model.emergencies ?? [],
          tiles: $.model.tiles, basemap: $.model.basemap, selection: null, points: sharedItems($.model.sharing)
        })).run(DrawTrails.make({
          mode: trailMode, query: $.model.query, channelFilter: $.model.channelFilter,
          affiliationFilter: $.model.affiliationFilter, freshnessFilter: $.model.freshnessFilter,
          liveTracks: $.model.tracks, playbackCursorMs: 0
        }))
      }
      if ($.model.bigBoard) {
        return $.evolve({ bigBoard: false }).run(SetBigBoard.make({ enabled: false }))
      }
      return $.model
    },
    ToggledImagery: ($) => {
      const enabled = !$.model.imagery
      return $.evolve({ imagery: enabled }).run(LayerStyle.make({ enabled }))
    },
    SwitchedWorkspace: ($, { workspace }) => {
      if (workspace === "admin" && !$.model.isAdmin) return $.model
      if (workspace === $.model.workspace) return $.model
      if (workspace === "admin") {
        const entered = adminUpdate($.model.admin, AdminMessage.EnteredWorkspace())
        let update = $.evolve({
          workspace: "admin",
          menu: null,
          placement: null,
          bigBoard: false,
          rulerActive: false,
          rulerPoints: [],
          ringsPlacing: false,
          tocAnchorPlacing: false,
          geofenceDraft: null,
          playbackPlaying: false,
          admin: entered.state
        }).run(SetMapVisibility.make({ hidden: true }))
          .run(DrawRuler.make({ points: [], active: false }))
          .run(DrawRings.make({ center: $.model.ringsCenter, radii: $.model.ringsRadii, placing: false }))
          .run(DrawTocAnchor.make({ anchor: $.model.tocAnchor, placing: false }))
          .run(DrawGeofences.make({ rules: $.model.geofenceRules, breachedRuleIds: breachedRuleIdsFrom($.model.geofenceBreaches), draftVertices: null }))
        for (const cmd of adminEffectCommands(entered.effects, (message) => Message.Admin({ message }))) {
          update = update.run(cmd)
        }
        if ($.model.bigBoard) update = update.run(SetBigBoard.make({ enabled: false }))
        return update
      }
      const left = adminUpdate($.model.admin, AdminMessage.LeftWorkspace())
      return $.evolve({
        workspace: "map",
        admin: left.state
      }).run(SetMapVisibility.make({ hidden: false }))
    },
    Admin: ($, { message }) => {
      if (message._tag === "Tick" && ($.model.workspace !== "admin" || !$.model.isAdmin)) {
        return $.model
      }
      const result = adminUpdate($.model.admin, message)
      if (result.revokedAdmin) {
        return $.evolve({
          workspace: "map",
          isAdmin: false,
          admin: initialAdminState
        }).run(SetMapVisibility.make({ hidden: false }))
      }
      let update = $.evolve({
        admin: result.state,
        ...(result.toast !== undefined ? { toast: result.toast } : {})
      })
      if (result.dismissToast) {
        update = update.run(DismissToast.make({}))
      }
      for (const cmd of adminEffectCommands(result.effects, (m) => Message.Admin({ message: m }))) {
        update = update.run(cmd)
      }
      return update
    }
  },
  subscriptions: () => [
    Subscription.make("feed", null, () => Stream.fromEventListener<CustomEvent<typeof Message.Type>>(window, "feed-message")
      .pipe(Stream.map(({ detail }) => detail))),
    Subscription.make("clock", null, () => Stream.tick("1 second").pipe(
      Stream.map(() => Message.ClockTick({ now: Date.now() }))
    )),
    Subscription.make("admin-refresh", null, () => Stream.tick("5 seconds").pipe(
      Stream.map(() => Message.Admin({ message: AdminMessage.Tick() }))
    )),
    Subscription.make("trails-refresh", null, () => Stream.tick("10 seconds").pipe(
      Stream.map(() => Message.TrailsRefreshTick())
    )),
    Subscription.make("playback-tick", null, () => Stream.tick("250 millis").pipe(
      Stream.map(() => Message.PlaybackTick())
    )),
    Subscription.make("chat-refresh", null, () => Stream.tick("2 seconds").pipe(
      Stream.map(() => Message.ChatTick())
    )),
    Subscription.make("map-selected", null, () => Stream.fromEventListener<CustomEvent<Selection>>(window, "map-selected")
      .pipe(Stream.map(({ detail }) => Message.Selected(detail)))),
    Subscription.make("dismiss-menu", null, () => Stream.fromEventListener<KeyboardEvent>(window, "keydown")
      .pipe(Stream.filter(({ key }) => key === "Escape"), Stream.map(() => Message.DismissedMenu()))),
    Subscription.make("map-picked", null, () => Stream.fromEventListener<CustomEvent<{ latitude: number, longitude: number }>>(window, "map-picked")
      .pipe(Stream.map(({ detail }) => Message.PickedMapLocation(detail)))),
    Subscription.make("draft-moved", null, () => Stream.fromEventListener<CustomEvent<typeof Location.Type>>(window, "draft-moved")
      .pipe(Stream.map(({ detail }) => Message.MovedDraft(detail)))),
    Subscription.make("cursor-moved", null, () => Stream.fromEventListener<CustomEvent<CursorPosition>>(window, "cursor-moved")
      .pipe(Stream.map(({ detail }) => Message.CursorMoved(detail)))),
    Subscription.make("emergency-focused", null, () => Stream.fromEventListener<CustomEvent<{ key: string, latitude: number, longitude: number }>>(window, "emergency-focused")
      .pipe(Stream.map(({ detail }) => Message.FocusedEmergency(detail))))
  ],
  view: (h, model) => {
    const { sharing, selection, draft, panel } = model
    const emergencies = model.emergencies ?? []
    const unackedGeofenceBreaches = unacknowledgedBreaches(model.geofenceBreaches)
    const breachedRuleIdSet = new Set(unackedGeofenceBreaches.map((b) => b.ruleId))
    const activePlaybackFrame = model.playbackActive
      ? computePlaybackFrame(rawPlaybackRecords, model.playbackCursorMs, {
        query: model.query,
        channelFilter: model.channelFilter,
        affiliationFilter: model.affiliationFilter,
        freshnessFilter: model.freshnessFilter
      })
      : null
    const sourceTracks = model.playbackActive
      ? computePlaybackFrame(rawPlaybackRecords, model.playbackCursorMs, {
        query: "", channelFilter: "", affiliationFilter: "all", freshnessFilter: "all"
      }).tracks
      : model.tracks
    const authorizedChannels = authorizedChannelList(model.channels, sourceTracks)
    const copCounts = computeCopCounts(sourceTracks, model.channelFilter)
    const visibleTracks = activePlaybackFrame
      ? activePlaybackFrame.tracks
      : filterTracks(
        model.tracks,
        model.query,
        model.channelFilter,
        model.affiliationFilter,
        model.freshnessFilter
      )
    const hasActiveFilters = Boolean(
      model.query.trim() || model.channelFilter || model.affiliationFilter !== "all" || model.freshnessFilter !== "all"
    )
    const sharedPoints = [...(sharing?.points ?? [])].sort((a, b) => a.expiresAt - b.expiresAt)
    const track = selection?.panel === "tracks" && visibleTracks.find(({ id }) => id === selection.id)
    const liveAuthorizedTracks = model.status === "denied" || model.status === "offline" ? [] : model.tracks
    const watchlistEntries = projectWatchlist(model.pinnedUids, liveAuthorizedTracks, model.tocAnchor)
    const selectedAnchorCandidate = (selection?.panel === "tracks"
      ? liveAuthorizedTracks.find((t) => t.id === selection.id)
      : model.lastSelectedTrackId
        ? liveAuthorizedTracks.find((t) => t.id === model.lastSelectedTrackId)
        : undefined) ?? null
    const selectedEmergencyObj = model.selectedEmergency
      ? emergencies.find((e) => emergencyKey(e) === model.selectedEmergency) ?? null
      : null
    const objects = [...sharing?.objects ?? []].sort((a, b) => a.expiresAt - b.expiresAt)
    const listed = panel === "objects" ? objects : sharedPoints
    const point = (panel === "points" || panel === "objects") && selection?.panel === panel && listed.find(({ uid }) => uid === selection.id)
    const sharedLabel = panel === "objects" ? "Shared objects" : "Shared points"
    const lapsed = visibleTracks.filter((t) => !t.current).length
    const channels = sharing?.shareChannels ?? []
    const objectDraft = draft && draft.kind !== "spot" ? OBJECT_TYPES[draft.kind] : null
    const expiry = draft && draftExpiry(model.now, draft)
    const canShare = draft !== null && channels.includes(draft.channel)
    const placement = channels.length > 0 ? model.placement : null
    const pickerOpen = !model.bigBoard && channels.length > 0 && model.menu === "spot"
    const objectPickerOpen = !model.bigBoard && channels.length > 0 && model.menu === "objects"
    const layersOpen = model.menu === "layers"
    const exportOpen = !model.bigBoard && Boolean(model.historyConfigured) && model.status === "live" && model.menu === "export"
    const layerName = model.basemap?.name ?? (model.tiles ? "Server imagery" : null)
    const withdrawing = model.withdrawing !== null
    const pending = model.sending ? "Sharing…" : withdrawing ? "Withdrawing…" : null
    const showPendingToast = pending && (model.sending ? !draft : !point || point.uid !== model.withdrawing)

    const inAdmin = model.workspace === "admin" && Boolean(model.isAdmin)
    const inBigBoard = !inAdmin && model.bigBoard
    const zuluDtg = formatZuluDtg(new Date(model.now))
    const cursorMgrs = latLonToMgrs(model.cursor.latitude, model.cursor.longitude, 5)
    const rulerMeasurement = measurePolyline(model.rulerPoints)
    const rulerOpen = model.rulerActive || model.rulerPoints.length > 0
    const ringsOpen = model.ringsPlacing || model.ringsCenter !== null
    const playbackSpanMs = Math.max(0, model.playbackEndMs - model.playbackStartMs)
    const playbackSliderValue = playbackSpanMs > 0
      ? Math.round(((model.playbackCursorMs - model.playbackStartMs) / playbackSpanMs) * 1000)
      : 1000
    const playbackCursorDate = new Date(model.playbackCursorMs || model.now)
    const playbackDtg = formatZuluDtg(playbackCursorDate)
    const playbackTimeZ = formatZuluTime(playbackCursorDate)
    const chatCharCount = Array.from(model.chatDraftText.trim()).length
    const panelHeader = activePanelHeader(panel, {
      tracks: sourceTracks.length,
      watchlist: watchlistEntries.length,
      geofences: model.geofenceRules.length,
      points: sharedPoints.length,
      objects: objects.length
    })

    return h.div.class("interface-frame", inAdmin && "admin-active", inBigBoard && "big-board-active", model.playbackActive && "playback-active").children(
      h.header.class("top-bar").children(
        h.div.class("brand").children(
          h.span.class("brand-mark").attr("aria-hidden", "true").children(h.span()),
          h.span.class("brand-name").children("Rusty TAK")
        ),
        model.isAdmin
          ? h.nav.class("workspace-nav").attr("aria-label", "Workspace").children(
            h.button.attr("aria-current", !inAdmin ? "page" : "false")
              .on("click", Message.SwitchedWorkspace({ workspace: "map" })).children("Map"),
            h.button.attr("aria-current", inAdmin ? "page" : "false")
              .on("click", Message.SwitchedWorkspace({ workspace: "admin" })).children("Admin")
          )
          : h.h1("Live map"),
        h.div.class("top-bar-status").children(
          h.time.class("zulu-clock")
            .attr("datetime", new Date(model.now).toISOString())
            .attr("aria-label", `Zulu time ${zuluDtg}`)
            .attr("title", "UTC Date-Time Group (DDHHMMZ MON YY)")
            .children(zuluDtg),
          h.div.class("link-status", model.status, model.status === "live" && model.transport)
            .attr("role", "status")
            .attr("data-status", model.status)
            .attr("data-transport", model.transport)
            .children(
              h.span.class("status-light"),
              formatConnectionStatus(model.status, model.transport)
            )
        )
      ),
      inAdmin && renderAdminWorkspace(
        h,
        model.admin,
        { timestamp, pendingLabel, now: model.now },
        (message) => Message.Admin({ message })
      ),
      !inAdmin && !inBigBoard && h.aside.class("workspace-rail", draft !== null && "draft-active").attr("aria-label", "Map items").children(
        !draft && h.nav.class("workspace-panels").attr("aria-label", "Browse map items").children(
          renderPanelRailButton(h, "tracks", "Tracks", sourceTracks.length, panel === "tracks"),
          renderPanelRailButton(h, "watchlist", "Watchlist", watchlistEntries.length, panel === "watchlist"),
          renderPanelRailButton(
            h,
            "geofences",
            "Geofences",
            unackedGeofenceBreaches.length > 0 ? unackedGeofenceBreaches.length : model.geofenceRules.length,
            panel === "geofences",
            unackedGeofenceBreaches.length > 0
          ),
          (sharing || panel === "points") && renderPanelRailButton(h, "points", "Shared points", sharedPoints.length, panel === "points"),
          (sharing?.objects || panel === "objects") && renderPanelRailButton(h, "objects", "Shared objects", objects.length, panel === "objects"),
          renderPanelRailButton(h, "chat", "Chat", model.chatMessages.length, panel === "chat"),
          renderPanelRailButton(h, "videos", "Video", model.videoFeeds.length, panel === "videos")
        ),
        h.div.class("workspace-drawer").children(
          !draft && h.div.class("rail-panel-header").children(
            h.h2.class("rail-panel-title").children(
              panelHeader.title,
              panelHeader.count !== null && h.span.class("rail-panel-title-count").children(` · ${panelHeader.count}`)
            )
          ),
          !draft && panel === "tracks" && h.div.class("rail-search").children(
          h.input.attr("type", "search").class("field").attr("placeholder", "Search tracks").attr("aria-label", "Search tracks")
            .value(model.query).on("input", ({ value }) => Message.Searched({ query: value })),
          copSummaryBadges(h, copCounts),
          h.div.class("cop-filters").attr("role", "group").attr("aria-label", "COP track filters").children(
            h.select.class("field", "cop-filter-select").attr("aria-label", "Filter by channel")
              .on("change", ({ value }) => Message.ChangedChannelFilter({ value })).children(
                h.option.attr("value", "").selected(model.channelFilter === "").children("All ch"),
                ...authorizedChannels.map((ch) =>
                  h.option.attr("value", ch).selected(model.channelFilter === ch).children(ch))
              ),
            h.select.class("field", "cop-filter-select").attr("aria-label", "Filter by affiliation")
              .on("change", ({ value }) => Message.ChangedAffiliationFilter({ value: value as AffiliationFilter })).children(
                h.option.attr("value", "all").selected(model.affiliationFilter === "all").children("All aff"),
                h.option.attr("value", "friendly").selected(model.affiliationFilter === "friendly").children("Friendly"),
                h.option.attr("value", "hostile").selected(model.affiliationFilter === "hostile").children("Hostile"),
                h.option.attr("value", "neutral").selected(model.affiliationFilter === "neutral").children("Neutral"),
                h.option.attr("value", "unknown").selected(model.affiliationFilter === "unknown").children("Unknown"),
                h.option.attr("value", "other").selected(model.affiliationFilter === "other").children("Other")
              ),
            h.select.class("field", "cop-filter-select").attr("aria-label", "Filter by freshness")
              .on("change", ({ value }) => Message.ChangedFreshnessFilter({ value: value as FreshnessFilter })).children(
                h.option.attr("value", "all").selected(model.freshnessFilter === "all").children("All"),
                h.option.attr("value", "live").selected(model.freshnessFilter === "live").children("Live"),
                h.option.attr("value", "stale").selected(model.freshnessFilter === "stale").children("Stale")
              )
          ),
          hasActiveFilters && h.div.class("cop-filter-meta").children(
            h.span(`Showing ${visibleTracks.length} of ${sourceTracks.length}`),
            h.button.class("control", "quiet", "cop-filter-reset").attr("type", "button")
              .on("click", Message.ClearedCopFilters()).children("Reset filters")
          )
        ),
        h.div.class("rail-content").children(
          model.actionError && h.p.class("action-error").attr("role", "alert").children(model.actionError),
          draft && expiry !== null && h.section.class("inspector", "pin-inspector").attr("aria-label", draft.kind === "spot" ? "Selected map point" : `Draft ${objectName(draft.kind).toLowerCase()}`)
            .attr("aria-busy", `${model.sending}`).children(
            h.div.class("draft-fields").children(
              h.div.class("inspector-heading").children(
                h.h2.children(draft.kind === "spot" && h.span.class("spot-swatch", spotClass(draft.color)).attr("aria-hidden", "true"),
                  h.strong(draft.name)),
                !model.renaming && h.button.class("control", "quiet").disabled(model.sending)
                  .on("click", Message.ClickedRename()).children("Rename")
              ),
              model.renaming && h.label.children("Name",
                h.input.class("field").attr("maxlength", "64").value(draft.name).disabled(model.sending)
                  .on("input", ({ value }) => Message.UpdatedPointName({ value }))),
              draft.kind === "spot" ? h.div.class("point-position").children(
                h.small.class("spot-description").children(`Spot Map · ${spotName(draft.color)}`),
                h.small.class("pin-coordinates", "coordinates").children(coordinates(draft))
              ) : h.div.class("geometry-fields").children(
                draft.kind === "location"
                  ? h.small.class("pin-coordinates", "coordinates").children(
                    draft.vertices[0] ? coordinates(draft.vertices[0]) : "Choose a location on the map")
                  : h.div.class("geometry-fields").children(
                    h.small.class("spot-description").children(
                      `${draft.vertices.length} of ${objectDraft?.max} ${objectDraft?.vertices} · at least ${objectDraft?.min}`),
                    draft.vertices.length > 0 && coordinateList(h, draft.vertices)
                  ),
                h.button.class("control", "quiet").disabled(model.sending || !draft.vertices.length)
                  .on("click", Message.UndoVertex()).children(draft.kind === "location" ? "Clear location" : `Undo last ${objectDraft?.singular}`)
              ),
              h.div.class("share-options").children(
                h.label.children("Channel",
                  h.select.class("field").disabled(model.sending || !channels.length)
                    .on("change", ({ value }) => Message.ChangedChannel({ value })).children(
                      h.option.attr("value", "").selected(!draft.channel).children(channels.length ? "Choose one channel" : "No send access"),
                      Boolean(draft.channel && !canShare) && h.option.attr("value", draft.channel)
                        .selected(true).disabled(true).children(`${draft.channel} · No send access`),
                      ...channels.map(channel => h.option.attr("value", channel).selected(channel === draft.channel).children(channel))
                    )),
                h.label.children("Expires after",
                  h.select.class("field").disabled(model.sending).on("change", ({ value }) => Message.ChangedLifetime({ value })).children(
                    ...LIFETIMES.map(([seconds, label]) =>
                      h.option.attr("value", String(seconds)).selected(draft.lifetime === seconds).children(label))
                  ))
              )
            ),
            h.div.class("draft-footer").children(
              h.div.class("share-expiry").attr("aria-label", "Expiry").children(
                h.span("Expires ", timestamp(h, expiry)),
                h.time.class("expiry-utc").attr("datetime", isoTime(expiry)).children(utcLabel(expiry))
              ),
              h.div.class("inspector-actions").children(
                h.button.class("control", "primary", "share-submit", model.sending && "is-pending")
                  .attr("aria-busy", `${model.sending}`).disabled(model.sending || !canShare || !draft.name.trim() || (draft.kind !== "spot" && draft.vertices.length < OBJECT_TYPES[draft.kind].min))
                  .on("click", Message.SubmittedPoint())
                  .children(...(model.sending ? pendingLabel(h, "Sharing…") : [canShare ? `Share to ${draft.channel}` : "Share"])),
                h.button.class("control").disabled(model.sending).on("click", Message.ClickedCancelShare()).children("Discard")
              )
            )
          ),
          !draft && panel === "tracks" && h.section.attr("aria-label", "Tracks").children(
            selectedEmergencyObj && emergencyDetails(h, selectedEmergencyObj, model.now),
            track && trackDetails(h, track, model.now, model.pinnedUids.includes(track.uid)),
            lapsed > 0 && h.p.class("lapsed-summary").children(`${lapsed} without a current report`),
            h.div.class("item-list").children(
              visibleTracks.length === 0 && h.p.class("empty").children(sourceTracks.length ? "No matching tracks" : "No visible tracks"),
              ...visibleTracks.map((track) => {
                const cotType = track.cotType ?? ""
                const affiliation = classifyCotAffiliation(cotType)
                const chLabel = track.channels?.length ? track.channels.join(", ") : ""
                const lowBat = isLowBattery(track.batteryPct)
                const batLabel = formatBattery(track.batteryPct)
                return h.button
                  .class("item-row", "track-row", !track.current && "aged")
                  .attr("data-affiliation", affiliation)
                  .attr("aria-pressed", `${selection?.panel === "tracks" && selection.id === track.id}`)
                  .on("click", Message.Selected({ panel: "tracks", id: track.id }))
                  .children(
                    h.span.class("item-symbol", "track-icon").attr("aria-hidden", "true").children(
                      renderCotSymbolView(h, cotType, { size: 22, stale: !track.current, decorative: true })
                    ),
                    h.span.class("item-body").children(
                      h.span.class("track-row-title").children(
                        h.strong(track.label),
                        lowBat && batLabel && h.span.class("telemetry-badge", "low-battery")
                          .attr("aria-label", `Low battery ${batLabel}`)
                          .children(`BAT ${batLabel}`)
                      ),
                      track.current
                        ? h.small.class("coordinates").children(
                          latLonToMgrs(track.latitude, track.longitude, 5),
                          chLabel && " · ",
                          chLabel && h.span.class("cop-channel-pill").children(chLabel)
                        )
                        : h.small.class("last-report").children(
                          h.span("No current report"),
                          timestamp(h, track.updatedAt)
                        )
                    )
                  )
              })
            )
          ),
          !draft && panel === "watchlist" && h.section.class("watchlist-panel").attr("aria-label", "TOC Watchlist").children(
            h.div.class("toc-anchor-card").attr("role", "region").attr("aria-label", "TOC Anchor point").children(
              h.div.class("toc-anchor-head").children(
                h.strong("TOC Anchor"),
                h.span.class("toc-anchor-state", model.tocAnchor && "is-set")
                  .children(model.tocAnchor ? "Active" : "Not set")
              ),
              model.tocAnchor
                ? h.div.class("toc-anchor-readout").children(
                  h.strong.class("toc-anchor-name").children(model.tocAnchor.label),
                  h.span.class("coordinates").children(latLonToMgrs(model.tocAnchor.latitude, model.tocAnchor.longitude, 5)),
                  h.small.class("coordinates").children(`${model.tocAnchor.latitude.toFixed(5)}, ${model.tocAnchor.longitude.toFixed(5)}`)
                )
                : h.p.class("toc-anchor-hint").children(
                  "Set a TOC reference point to compute live geodesic range and bearing for pinned units."
                ),
              h.div.class("toc-anchor-actions").children(
                h.button.class("control", model.tocAnchorPlacing && "primary").attr("type", "button")
                  .attr("aria-pressed", `${model.tocAnchorPlacing}`)
                  .on("click", Message.ClickedSetTocAnchorOnMap())
                  .children(model.tocAnchorPlacing ? "Cancel Map Pick" : "Set on Map"),
                h.button.class("control").attr("type", "button")
                  .disabled(selectedAnchorCandidate === null)
                  .on("click", selectedAnchorCandidate
                    ? Message.SetTocAnchor({
                      latitude: selectedAnchorCandidate.latitude,
                      longitude: selectedAnchorCandidate.longitude,
                      label: selectedAnchorCandidate.label
                    })
                    : Message.ClearedTocAnchor())
                  .children(selectedAnchorCandidate ? `From ${selectedAnchorCandidate.label}` : "Set from Selected"),
                model.tocAnchor && h.button.class("control", "quiet").attr("type", "button")
                  .on("click", Message.ClearedTocAnchor())
                  .children("Clear Anchor")
              ),
              h.div.class("toc-anchor-input-row").children(
                h.input.class("field", "toc-anchor-input").attr("type", "text")
                  .attr("aria-label", "TOC Anchor coordinates")
                  .attr("placeholder", "Lat, Lon or MGRS")
                  .value(model.tocAnchorInput)
                  .on("input", ({ value }) => Message.UpdatedTocAnchorInput({ value })),
                h.button.class("control").attr("type", "button")
                  .on("click", Message.AppliedTocAnchorInput())
                  .children("Set")
              ),
              model.tocAnchorError && h.p.class("action-error", "toc-anchor-error").attr("role", "alert").children(model.tocAnchorError)
            ),
            h.div.class("watchlist-list").children(
              watchlistEntries.length === 0 && h.div.class("watchlist-empty").children(
                h.p.class("empty").children("No pinned units"),
                h.p.class("watchlist-empty-hint").children(
                  "Select a unit in Tracks and choose Pin to Watchlist to monitor range, bearing, battery, and freshness."
                )
              ),
              ...watchlistEntries.map((entry) => {
                const cotType = entry.track.cotType ?? ""
                const chLabel = entry.track.channels?.length ? entry.track.channels.join(", ") : ""
                const movementParts = [entry.speedText, entry.courseText].filter(Boolean)
                return h.article
                  .class("watchlist-item", entry.stale && "is-stale", entry.lowBattery && "is-low-battery")
                  .attr("data-watchlist-uid", entry.track.uid)
                  .attr("data-low-battery", `${entry.lowBattery}`)
                  .attr("data-stale", `${entry.stale}`)
                  .children(
                    h.button.class("watchlist-select-btn").attr("type", "button")
                      .attr("aria-label", `Select pinned unit ${entry.track.label}`)
                      .on("click", Message.SelectedWatchlistTrack({ id: entry.track.id }))
                      .children(
                        h.div.class("watchlist-item-head").children(
                          h.span.class("item-symbol", "track-icon").attr("aria-hidden", "true").children(
                            renderCotSymbolView(h, cotType, { size: 22, stale: entry.stale, decorative: true })
                          ),
                          h.div.class("watchlist-item-title").children(
                            h.strong(entry.track.label),
                            chLabel && h.span.class("cop-channel-pill").children(chLabel)
                          )
                        ),
                        (entry.stale || entry.batteryText !== null) && h.div.class("watchlist-badges").children(
                          entry.stale && h.span.class("telemetry-badge", "overdue")
                            .attr("role", "status")
                            .children(`OVERDUE · ${relativeLabel(entry.track.updatedAt, model.now)}`),
                          entry.lowBattery && entry.batteryText
                            ? h.span.class("telemetry-badge", "low-battery")
                              .attr("role", "status")
                              .attr("aria-label", `Low battery warning: ${entry.batteryText}`)
                              .children(`LOW BAT ${entry.batteryText}`)
                            : entry.batteryText && h.span.class("telemetry-badge", "battery-ok")
                              .children(`BAT ${entry.batteryText}`)
                        ),
                        h.div.class("watchlist-metrics").children(
                          entry.rangeText && entry.bearingText
                            ? h.div.class("watchlist-metric-row").attr("data-watchlist-metric", "range-bearing").children(
                              h.span.class("watchlist-metric-label").children("TOC"),
                              h.span.class("coordinates").children(`${entry.rangeText} · ${entry.bearingText}`)
                            )
                            : h.small.class("watchlist-no-anchor").children("Set TOC Anchor for range & bearing"),
                          movementParts.length > 0 && h.div.class("watchlist-metric-row").attr("data-watchlist-metric", "movement").children(
                            h.span.class("watchlist-metric-label").children("Track"),
                            h.span.class("coordinates").children(movementParts.join(" · "))
                          )
                        )
                      ),
                    h.div.class("watchlist-item-actions").children(
                      h.button.class("control", "quiet", "watchlist-unpin-btn").attr("type", "button")
                        .attr("aria-label", `Unpin ${entry.track.label} from Watchlist`)
                        .on("click", Message.ToggledWatchlistPin({ uid: entry.track.uid, label: entry.track.label }))
                        .children("Unpin")
                    )
                  )
              })
            )
          ),
          !draft && panel === "geofences" && h.section.class("geofence-panel").attr("aria-label", "Geofences").children(
            !model.geofenceConfigured
              ? h.div.class("geofence-unconfigured").children(
                h.strong("Geofences not configured"),
                h.p("Geofencing and alert rules are not configured on this server. Start Rusty TAK with --geofence-store PATH and --device-store PATH.")
              )
              : [
                model.geofenceError && h.p.class("action-error").attr("role", "alert").children(model.geofenceError),
                h.div.class("geofence-toolbar").children(
                  h.strong(`Rules (${model.geofenceRules.length})`),
                  model.geofenceSendChannels.length > 0 && !model.geofenceDraft && h.button
                    .class("control", "primary", "geofence-new-btn")
                    .attr("type", "button")
                    .disabled(model.geofenceBusy !== null)
                    .on("click", Message.ClickedNewGeofence())
                    .children("New Rule")
                ),
                model.geofenceSendChannels.length === 0 && h.p.class("chat-readonly-notice").children(
                  "Read-only access. A channel send grant or administrator role is required to create, modify, or acknowledge geofences."
                ),
                model.geofenceDraft && h.div.class("geofence-draft-card").attr("role", "form").attr("aria-label", "New geofence rule").children(
                  h.label.children(
                    "Rule name",
                    h.input.class("field", "geofence-name-input").attr("type", "text")
                      .attr("aria-label", "Geofence name")
                      .attr("placeholder", "e.g. North Perimeter")
                      .attr("maxlength", "96")
                      .disabled(model.geofenceBusy !== null)
                      .value(model.geofenceDraft.name)
                      .on("input", ({ value }) => Message.UpdatedGeofenceDraftName({ value }))
                  ),
                  h.div.class("geofence-draft-grid").children(
                    h.label.children(
                      "Channel",
                      h.select.class("field", "geofence-channel-select").attr("aria-label", "Geofence channel")
                        .disabled(model.geofenceBusy !== null)
                        .on("change", ({ value }) => Message.ChangedGeofenceDraftChannel({ channel: value }))
                        .children(
                          ...model.geofenceSendChannels.map((ch) =>
                            h.option.attr("value", ch).selected(ch === model.geofenceDraft!.channel).children(ch))
                        )
                    ),
                    h.label.children(
                      "Trigger",
                      h.select.class("field", "geofence-trigger-select").attr("aria-label", "Trigger mode")
                        .disabled(model.geofenceBusy !== null)
                        .on("change", ({ value }) => Message.ChangedGeofenceDraftTrigger({ triggerMode: value as GeofenceTriggerMode }))
                        .children(
                          h.option.attr("value", "enter").selected(model.geofenceDraft.triggerMode === "enter").children("Enter"),
                          h.option.attr("value", "exit").selected(model.geofenceDraft.triggerMode === "exit").children("Exit"),
                          h.option.attr("value", "both").selected(model.geofenceDraft.triggerMode === "both").children("Enter & Exit")
                        )
                    )
                  ),
                  h.label.children(
                    "Affiliation filter",
                    h.select.class("field", "geofence-affiliation-select").attr("aria-label", "Affiliation filter")
                      .disabled(model.geofenceBusy !== null)
                      .on("change", ({ value }) => Message.ChangedGeofenceDraftAffiliation({ affiliation: value as GeofenceAffiliation }))
                      .children(
                        h.option.attr("value", "all").selected(model.geofenceDraft.affiliation === "all").children("All tracks"),
                        h.option.attr("value", "friendly").selected(model.geofenceDraft.affiliation === "friendly").children("Friendly"),
                        h.option.attr("value", "hostile").selected(model.geofenceDraft.affiliation === "hostile").children("Hostile"),
                        h.option.attr("value", "neutral").selected(model.geofenceDraft.affiliation === "neutral").children("Neutral"),
                        h.option.attr("value", "unknown").selected(model.geofenceDraft.affiliation === "unknown").children("Unknown")
                      )
                  ),
                  h.label.class("geofence-checkbox-label").children(
                    h.input.attr("type", "checkbox")
                      .attr("aria-label", "Broadcast TAK CoT alert")
                      .disabled(model.geofenceBusy !== null)
                      .checked(model.geofenceDraft.broadcastCot)
                      .on("change", ({ checked }) => Message.ToggledGeofenceDraftBroadcast({ broadcastCot: Boolean(checked) })),
                    "Broadcast TAK CoT alert (b-a-g)"
                  ),
                  h.div.class("geofence-vertex-status").children(
                    h.span(`${model.geofenceDraft.vertices.length} of ${GEOFENCE_MAX_VERTICES} vertices · min ${GEOFENCE_MIN_VERTICES}`),
                    h.span("Click map to place")
                  ),
                  h.div.class("geofence-vertex-actions").children(
                    h.button.class("control", "quiet").attr("type", "button")
                      .disabled(model.geofenceBusy !== null || model.geofenceDraft.vertices.length === 0)
                      .on("click", Message.UndoGeofenceVertex()).children("Undo vertex"),
                    h.button.class("control", "quiet").attr("type", "button")
                      .disabled(model.geofenceBusy !== null || model.geofenceDraft.vertices.length === 0)
                      .on("click", Message.ClearedGeofenceVertices()).children("Clear")
                  ),
                  h.div.class("geofence-rule-actions").children(
                    h.button.class("control", "primary", "geofence-save-btn", model.geofenceBusy === "create" && "is-pending")
                      .attr("type", "button")
                      .attr("aria-busy", `${model.geofenceBusy === "create"}`)
                      .disabled(
                        model.geofenceBusy !== null
                        || !model.geofenceDraft.name.trim()
                        || !model.geofenceDraft.channel
                        || model.geofenceDraft.vertices.length < GEOFENCE_MIN_VERTICES
                      )
                      .on("click", Message.SubmittedGeofenceRule())
                      .children(...(model.geofenceBusy === "create" ? pendingLabel(h, "Saving…") : ["Save Rule"])),
                    h.button.class("control").attr("type", "button")
                      .disabled(model.geofenceBusy !== null)
                      .on("click", Message.CancelledGeofenceDraft())
                      .children("Cancel")
                  )
                ),
                h.div.class("geofence-rule-list").children(
                  model.geofenceRules.length === 0 && h.p.class("empty").children("No geofence rules on authorized channels"),
                  ...model.geofenceRules.map((rule) => {
                    const toggling = model.geofenceBusy === `toggle:${rule.id}`
                    const deleting = model.geofenceBusy === `delete:${rule.id}`
                    const confirming = model.geofenceConfirmDelete === rule.id
                    const breached = breachedRuleIdSet.has(rule.id)
                    return h.article
                      .class("geofence-rule-card", !rule.enabled && "is-disabled", breached && "is-breached")
                      .attr("data-geofence-rule-id", String(rule.id))
                      .children(
                        h.button.class("geofence-rule-focus").attr("type", "button")
                          .attr("aria-label", `Focus geofence ${rule.name} on map`)
                          .on("click", Message.FocusedGeofenceRule({ id: rule.id }))
                          .children(
                            h.div.class("geofence-rule-head").children(
                              h.strong.class("geofence-rule-name").children(rule.name),
                              h.span.class("chat-channel-badge").children(rule.channel)
                            ),
                            h.div.class("geofence-pills").children(
                              h.span.class("geofence-pill", rule.enabled && "is-enabled")
                                .children(rule.enabled ? "Enabled" : "Disabled"),
                              h.span.class("geofence-pill").children(formatTriggerMode(rule.triggerMode)),
                              h.span.class("geofence-pill").children(formatGeofenceAffiliation(rule.affiliation)),
                              rule.broadcastCot && h.span.class("geofence-pill").children("CoT b-a-g"),
                              h.span.class("geofence-pill").children(`${rule.vertices.length} pts`)
                            )
                          ),
                        rule.canManage && (confirming || deleting
                          ? h.div.class("inspector-confirm").children(
                            h.p(`Delete geofence "${rule.name}"?`),
                            h.div.class("geofence-rule-actions").children(
                              h.button.class("control", "danger", deleting && "is-pending").attr("type", "button")
                                .disabled(model.geofenceBusy !== null)
                                .attr("aria-busy", `${deleting}`)
                                .attr("aria-label", `Confirm delete ${rule.name}`)
                                .on("click", Message.ConfirmedDeleteGeofenceRule({ id: rule.id, name: rule.name }))
                                .children(...(deleting ? pendingLabel(h, "Deleting…") : ["Confirm Delete"])),
                              h.button.class("control").attr("type", "button")
                                .disabled(deleting)
                                .on("click", Message.CancelledDeleteGeofenceRule())
                                .children("Cancel")
                            )
                          )
                          : h.div.class("geofence-rule-actions").children(
                            h.button.class("control", "quiet", toggling && "is-pending").attr("type", "button")
                              .disabled(model.geofenceBusy !== null)
                              .attr("aria-busy", `${toggling}`)
                              .attr("aria-label", `${rule.enabled ? "Disable" : "Enable"} ${rule.name}`)
                              .on("click", Message.ToggledGeofenceRule({ id: rule.id, name: rule.name, enabled: !rule.enabled }))
                              .children(...(toggling ? pendingLabel(h, "Updating…") : [rule.enabled ? "Disable" : "Enable"])),
                            h.button.class("control", "danger").attr("type", "button")
                              .disabled(model.geofenceBusy !== null)
                              .attr("aria-label", `Delete ${rule.name}`)
                              .on("click", Message.RequestedDeleteGeofenceRule({ id: rule.id }))
                              .children("Delete")
                          ))
                      )
                  })
                ),
                h.div.class("geofence-section-heading").children(
                  h.strong(`Breach History (${model.geofenceBreaches.length})`),
                  unackedGeofenceBreaches.length > 0 && h.span.class("geofence-pill", "is-exit")
                    .children(`${unackedGeofenceBreaches.length} active`)
                ),
                h.div.class("geofence-history-list").children(
                  model.geofenceBreaches.length === 0 && h.p.class("empty").children("No geofence breaches recorded"),
                  ...model.geofenceBreaches.map((breach) => {
                    const acked = breach.acknowledgedAt !== null
                    const acking = model.geofenceBusy === `ack:${breach.id}`
                    const occurredDate = new Date(breach.occurredAt * 1000)
                    return h.article
                      .class("geofence-breach-card", acked && "is-acked")
                      .attr("data-geofence-breach-id", String(breach.id))
                      .children(
                        h.button.class("geofence-rule-focus").attr("type", "button")
                          .attr("aria-label", `Focus breach ${breach.ruleName} by ${breach.callsign}`)
                          .on("click", Message.FocusedGeofenceBreach({ latitude: breach.latitude, longitude: breach.longitude }))
                          .children(
                            h.div.class("geofence-rule-head").children(
                              h.strong.class("geofence-rule-name").children(breach.ruleName),
                              h.div.class("geofence-pills").children(
                                h.span.class("geofence-pill", breach.transition === "enter" ? "is-enter" : "is-exit")
                                  .children(formatTransitionLabel(breach.transition)),
                                h.span.class("chat-channel-badge").children(breach.channel)
                              )
                            ),
                            h.div.class("geofence-breach-card-meta").children(
                              h.strong(breach.callsign),
                              h.span("·"),
                              h.span(formatGeofenceAffiliation(breach.affiliation)),
                              h.span("·"),
                              h.time.attr("datetime", occurredDate.toISOString()).attr("title", utcLabel(breach.occurredAt))
                                .children(formatZuluTime(occurredDate))
                            ),
                            h.small.class("coordinates").children(latLonToMgrs(breach.latitude, breach.longitude, 5))
                          ),
                        acked
                          ? h.div.class("geofence-pills").children(
                            h.span.class("geofence-pill", "is-acked").children("Acknowledged")
                          )
                          : breach.canAcknowledge && h.button
                            .class("control", "primary", "geofence-breach-ack-btn", acking && "is-pending")
                            .attr("type", "button")
                            .disabled(model.geofenceBusy !== null)
                            .attr("aria-busy", `${acking}`)
                            .attr("aria-label", `Acknowledge breach ${breach.ruleName} by ${breach.callsign}`)
                            .on("click", Message.ClickedAcknowledgeBreach({ id: breach.id, ruleName: breach.ruleName }))
                            .children(...(acking ? pendingLabel(h, "Acknowledging…") : ["Acknowledge"]))
                      )
                  })
                )
              ]
          ),
          !draft && (panel === "points" || panel === "objects") && h.section.attr("aria-label", sharedLabel).children(
            point && pointDetails(h, point, model.confirmWithdraw, model.withdrawing),
            h.div.class("item-list").children(
              ...listed.map((point) => h.button.class("item-row", point.geometry ? "object-row" : "point-row").attr("data-uid", point.uid)
                .attr("aria-pressed", `${selection?.panel === panel && selection.id === point.uid}`)
                .on("click", Message.Selected({ panel, id: point.uid }))
                .children(
                  h.span.class("item-symbol", point.geometry ? "object-icon" : "point-icon",
                    point.geometry ? `object-${point.geometry.kind}` : spotClass(point.color ?? SPOTS[0].color))
                    .attr("aria-hidden", "true").children(point.geometry ? OBJECT_TYPES[point.geometry.kind].symbol : "▼"),
                  h.span.class("item-body").children(
                    h.strong(point.name),
                    h.small(point.geometry ? objectName(point.geometry.kind) : spotName(point.color ?? SPOTS[0].color), " · ", point.channel),
                    h.small("Expires ", timestamp(h, point.expiresAt))
                  )
                )),
              listed.length === 0 && h.p.class("empty").children(`No active ${sharedLabel.toLowerCase()}`)
            )
          ),
          !draft && panel === "chat" && h.section.class("chat-panel").attr("aria-label", "Channel GeoChat").children(
            h.div.class("chat-feed").attr("role", "log").attr("aria-live", "polite").children(
              model.chatMessages.length === 0 && h.p.class("empty").children("No recent channel messages"),
              ...model.chatMessages.map((msg) => {
                const msgDate = new Date(msg.sentAt * 1000)
                return h.article.class("chat-message").attr("data-chat-id", msg.id).children(
                  h.div.class("chat-message-head").children(
                    h.strong.class("chat-sender").children(msg.callsign),
                    h.span.class("chat-channel-badge").children(msg.channel),
                    h.time.class("chat-time")
                      .attr("datetime", msgDate.toISOString())
                      .attr("title", utcLabel(msg.sentAt))
                      .children(formatZuluTime(msgDate))
                  ),
                  h.p.class("chat-message-body").children(msg.message)
                )
              })
            ),
            model.chatSendChannels.length === 0
              ? h.p.class("chat-readonly-notice").children(
                "Read-only access. A channel send grant is required to broadcast GeoChat."
              )
              : h.div.class("chat-compose").attr("role", "form").attr("aria-label", "Send channel GeoChat").children(
                model.chatError && h.p.class("action-error").attr("role", "alert").children(model.chatError),
                h.div.class("chat-compose-row").children(
                  h.select.class("field", "chat-channel-select").attr("aria-label", "Chat channel")
                    .disabled(model.chatSending)
                    .on("change", ({ value }) => Message.ChangedChatChannel({ channel: value }))
                    .children(
                      ...model.chatSendChannels.map((ch) =>
                        h.option.attr("value", ch).selected(ch === (model.chatChannel || model.chatSendChannels[0])).children(ch))
                    ),
                  h.input.class("field", "chat-callsign-input").attr("type", "text")
                    .attr("aria-label", "Chat callsign")
                    .attr("placeholder", "Callsign (optional)")
                    .attr("maxlength", "64")
                    .disabled(model.chatSending)
                    .value(model.chatCallsign)
                    .on("input", ({ value }) => Message.UpdatedChatCallsign({ value }))
                ),
                h.textarea.class("field", "chat-message-input")
                  .attr("aria-label", "Chat message")
                  .attr("placeholder", "Broadcast GeoChat to channel…")
                  .attr("maxlength", String(model.chatMaxLength))
                  .attr("rows", "2")
                  .disabled(model.chatSending)
                  .value(model.chatDraftText)
                  .on("input", ({ value }) => Message.UpdatedChatMessage({ value })),
                h.div.class("chat-compose-footer").children(
                  h.span.class("chat-counter", chatCharCount > model.chatMaxLength && "over-limit")
                    .children(`${chatCharCount} / ${model.chatMaxLength}`),
                  h.button.class("control", "primary", "chat-send-btn", model.chatSending && "is-pending")
                    .attr("type", "button")
                    .attr("aria-busy", `${model.chatSending}`)
                    .disabled(model.chatSending || chatCharCount === 0 || chatCharCount > model.chatMaxLength || !model.chatSendChannels.length)
                    .on("click", Message.SubmittedChat())
                    .children(...(model.chatSending ? pendingLabel(h, "Sending…") : ["Send"]))
                )
              )
          ),
          !draft && panel === "videos" && h.section.class("video-drawer").attr("aria-label", "Video feeds").children(
            !model.videoConfigured
              ? h.div.class("video-unconfigured").children(
                h.strong("Video feeds not configured"),
                h.p("Video feed catalog is not configured on this server. Start Rusty TAK with --video-store PATH and --device-store PATH.")
              )
              : model.videoFeeds.length === 0
                ? h.div.class("video-empty").children(
                  h.p.class("empty").children("No authorized active video feeds"),
                  h.p.class("video-empty-hint").children("Active feeds on channels where you hold a receive grant appear here.")
                )
                : h.div.class("video-feed-list").children(
                  ...model.videoFeeds.map((feed) => {
                    const playable = isSameOriginBrowserPlayable(feed.url, window.location.origin)
                    const previewOpen = playable && model.previewVideoUid === feed.uid
                    const updatedMs = Date.parse(feed.updatedAt)
                    const updatedSeconds = Number.isFinite(updatedMs) ? updatedMs / 1000 : null
                    return h.article.class("video-feed-card").attr("data-video-uid", feed.uid).children(
                      h.div.class("video-feed-head").children(
                        h.strong.class("video-feed-alias").children(feed.alias),
                        h.div.class("video-feed-badges").children(
                          h.span.class("video-proto-badge").children(feed.protocol.toUpperCase()),
                          h.span.class("chat-channel-badge").children(feed.channel)
                        )
                      ),
                      h.code.class("video-feed-url").children(feed.url),
                      updatedSeconds !== null && h.small.class("video-feed-updated").children(
                        "Updated ", timestamp(h, updatedSeconds)
                      ),
                      !playable && h.p.class("video-external-cue").children("Open in ATAK / VLC — Copy URL"),
                      h.div.class("video-feed-actions").children(
                        h.button.class("control", "primary", "video-copy-btn").attr("type", "button")
                          .attr("aria-label", `Copy URL for ${feed.alias}`)
                          .on("click", Message.ClickedCopyVideoUrl({ alias: feed.alias, url: feed.url }))
                          .children("Copy URL"),
                        playable && h.button.class("control", "video-preview-btn").attr("type", "button")
                          .attr("aria-expanded", `${previewOpen}`)
                          .attr("aria-label", `${previewOpen ? "Hide preview" : "Preview"} ${feed.alias}`)
                          .on("click", Message.ToggledVideoPreview({ uid: feed.uid }))
                          .children(previewOpen ? "Hide preview" : "Preview")
                      ),
                      previewOpen && h.div.class("video-preview-wrap").children(
                        h.video.class("video-preview-player")
                          .attr("controls", "")
                          .attr("muted", "")
                          .attr("playsinline", "")
                          .attr("preload", "none")
                          .attr("src", feed.url)
                          .attr("aria-label", `Video preview for ${feed.alias}`),
                        h.small.class("video-preview-caption").children("Same-origin browser preview (muted)")
                      )
                    )
                  })
                )
          )
        )
        )
      ),
      !inAdmin && h.div.class("map-tools", (placement !== null || model.rulerActive || model.ringsPlacing || model.tocAnchorPlacing || model.geofenceDraft !== null || (draft !== null && draft.kind !== "spot")) && "placing").children(
        unackedGeofenceBreaches.length > 0 && h.section
          .class("geofence-breach-banner")
          .attr("role", "alert")
          .attr("aria-live", "assertive")
          .attr("aria-label", "Geofence breach alerts")
          .children(
            h.div.class("geofence-breach-banner-head").children(
              h.span.class("geofence-breach-badge").attr("aria-hidden", "true").children("!"),
              h.strong(unackedGeofenceBreaches.length === 1
                ? "Geofence breach"
                : `${unackedGeofenceBreaches.length} geofence breaches`)
            ),
            h.div.class("geofence-breach-list").children(
              ...unackedGeofenceBreaches.slice(0, 10).map((breach) => {
                const acking = model.geofenceBusy === `ack:${breach.id}`
                const occurredDate = new Date(breach.occurredAt * 1000)
                return h.div.class("geofence-breach-row").attr("data-banner-breach-id", String(breach.id)).children(
                  h.button.class("geofence-breach-focus").attr("type", "button")
                    .attr("aria-label", `Pan to geofence breach ${breach.ruleName} by ${breach.callsign}`)
                    .on("click", Message.FocusedGeofenceBreach({ latitude: breach.latitude, longitude: breach.longitude }))
                    .children(
                      h.span.class("emergency-item-primary").children(
                        h.strong(breach.ruleName),
                        h.span.class("geofence-pill", breach.transition === "enter" ? "is-enter" : "is-exit")
                          .children(formatTransitionLabel(breach.transition)),
                        h.span(breach.callsign),
                        h.span.class("emergency-channel").children(breach.channel)
                      ),
                      h.span.class("emergency-item-meta").children(
                        h.time.attr("datetime", occurredDate.toISOString()).attr("title", utcLabel(breach.occurredAt))
                          .children(formatZuluTime(occurredDate)),
                        h.span.class("coordinates").children(latLonToMgrs(breach.latitude, breach.longitude, 5))
                      )
                    ),
                  breach.canAcknowledge && h.button
                    .class("control", "primary", "geofence-breach-ack-btn", acking && "is-pending")
                    .attr("type", "button")
                    .disabled(model.geofenceBusy !== null)
                    .attr("aria-busy", `${acking}`)
                    .attr("aria-label", `Acknowledge ${breach.ruleName} breach`)
                    .on("click", Message.ClickedAcknowledgeBreach({ id: breach.id, ruleName: breach.ruleName }))
                    .children(...(acking ? pendingLabel(h, "Ack…") : ["Acknowledge"]))
                )
              })
            )
          ),
        emergencies.length > 0 && h.section
          .class("emergency-banner")
          .attr("role", "alert")
          .attr("aria-live", "assertive")
          .attr("aria-label", "Active emergency alerts")
          .children(
            h.div.class("emergency-banner-header").children(
              h.span.class("emergency-badge").attr("aria-hidden", "true").children("!"),
              h.strong(emergencies.length === 1 ? "Active emergency" : `${emergencies.length} active emergencies`)
            ),
            h.div.class("emergency-list").children(
              ...emergencies.map((emergency) => h.button
                .class("emergency-item")
                .attr("type", "button")
                .attr("aria-label", `Focus emergency ${emergency.emergencyType} from ${emergency.callsign} on ${emergency.channel}`)
                .on("click", Message.FocusedEmergency({
                  key: emergencyKey(emergency),
                  latitude: emergency.latitude,
                  longitude: emergency.longitude
                }))
                .children(
                  h.span.class("emergency-item-primary").children(
                    h.strong(emergency.callsign),
                    h.span.class("emergency-type").children(emergency.emergencyType),
                    h.span.class("emergency-channel").children(emergency.channel)
                  ),
                  h.span.class("emergency-item-meta").children(
                    timestamp(h, emergency.activatedAt),
                    h.span.class("coordinates").children(latLonToMgrs(emergency.latitude, emergency.longitude, 5))
                  )
                ))
            )
          ),
        inBigBoard && h.section.class("big-board-strip").attr("aria-label", "Big Board COP summary").children(
          copSummaryBadges(h, copCounts),
          model.channelFilter
            ? h.span.class("big-board-channel-tag").children(`CH ${model.channelFilter}`)
            : authorizedChannels.length > 0 && h.span.class("big-board-channel-tag").children(
              `${authorizedChannels.length} ${authorizedChannels.length === 1 ? "CH" : "CHS"}`
            )
        ),
        h.div.class("map-toolbar").attr("role", "group").attr("aria-label", "Map tools").children(
          !inBigBoard && channels.length > 0 && !draft && h.div.class("toolbar-group").children(
            h.button.class("control", "primary").attr("aria-expanded", `${pickerOpen}`)
              .on("click", Message.ClickedSharePoint())
              .children(h.span.class("control-symbol").attr("aria-hidden", "true").children("+"), "Share a point"),
            pickerOpen && h.section.class("toolbar-popover").attr("aria-label", "Spot Map colors").children(
              h.h2("Spot Map"),
              h.div.class("spot-choices").children(
                ...SPOTS.map(({ color, name }) => h.button.class("control").on("click", Message.ChoseSpot({ color })).children(
                  h.span.class("spot-swatch", spotClass(color)).attr("aria-hidden", "true"), name
                ))
              )
            )
          ),
          !inBigBoard && sharing?.objects && channels.length > 0 && !draft && h.div.class("toolbar-group").children(
            h.button.class("control", "object-picker").attr("aria-expanded", `${objectPickerOpen}`)
              .attr("aria-label", "Share an object").attr("title", "Share an object")
              .on("click", Message.ClickedShareObject()).children(
                h.span.class("object-picker-label").children("Share an object"),
                h.span.class("object-picker-symbol").attr("aria-hidden", "true").children("⬠"),
                h.span.class("chevron").attr("aria-hidden", "true")
              ),
            objectPickerOpen && h.section.class("toolbar-popover").attr("aria-label", "Object types").children(
              h.div.class("spot-choices").children(
                ...OBJECT_KINDS.map((kind) => h.button.class("control").on("click", Message.ChoseObject({ kind })).children(objectName(kind)))
              )
            )
          ),
          h.button.class("control").attr("aria-label", "Fit to map items").on("click", Message.Fitted()).children(
            h.span.class("control-symbol").attr("aria-hidden", "true").children("⤢"), "Fit"
          ),
          !draft && h.button.class("control").attr("type", "button").attr("aria-pressed", `${model.rulerActive}`)
            .on("click", Message.ClickedRuler()).children("Ruler"),
          !draft && h.button.class("control").attr("type", "button").attr("aria-pressed", `${ringsOpen}`)
            .on("click", Message.ClickedRings()).children("Rings"),
          h.div.class("toolbar-group").children(
            h.button.class("control", model.trailWindow !== "off" && "has-active-trails").attr("aria-expanded", `${layersOpen}`)
              .on("click", Message.ClickedLayers()).children("Layers", h.span.class("chevron").attr("aria-hidden", "true")),
            layersOpen && h.section.class("toolbar-popover").attr("aria-label", "Map layers").children(
              h.h2("Basemap"),
              model.basemap && isVectorBasemap(model.basemap)
                ? h.div.class("layers-meta").children(
                  h.strong(model.basemap.name),
                  h.p.class("layers-note").children(
                    `Vector MBTiles (.pbf) · z${model.basemap.minzoom}–z${model.basemap.maxzoom} served at /map/tiles/{z}/{x}/{y}.pbf (raster .mbtiles renders directly).`
                  ),
                  model.basemap.attribution && h.p.class("layers-note").children(model.basemap.attribution)
                )
                : layerName
                  ? h.div.class("layers-meta").children(
                    h.label.class("layer-option").children(
                      h.input.attr("type", "checkbox").checked(model.imagery).on("change", Message.ToggledImagery()),
                      layerName
                    ),
                    model.basemap?.source === "mbtiles" && h.p.class("layers-note").children(
                      `Offline MBTiles · ${(model.basemap.format ?? "png").toUpperCase()} · z${model.basemap.minzoom}–z${model.basemap.maxzoom}`
                    ),
                    model.basemap?.source === "mbtiles" && model.basemap.attribution && h.p.class("layers-note").children(
                      model.basemap.attribution
                    )
                  )
                  : h.p.class("empty").children("No basemap configured"),
              h.div.class("layers-divider"),
              h.h2("Trails"),
              h.div.class("trail-window-group").attr("role", "group").attr("aria-label", "Breadcrumb trail window").children(
                ...TRAIL_WINDOWS.map(([win, label]) =>
                  h.button.class("control", "trail-window-btn").attr("type", "button")
                    .disabled(!model.historyConfigured || model.status !== "live")
                    .attr("aria-pressed", `${model.trailWindow === win}`)
                    .on("click", Message.SelectedTrailWindow({ window: win }))
                    .children(label))
              ),
              !model.historyConfigured
                ? h.p.class("layers-note").children("Track history not configured (--history-store).")
                : model.trailWindow !== "off" && h.p.class("layers-note").children(
                  model.trailsLoading
                    ? "Loading trails…"
                    : `${model.trailCount} active ${model.trailCount === 1 ? "trail" : "trails"}`
                )
            )
          ),
          !draft && h.button.class("control").attr("type", "button")
            .disabled(!model.historyConfigured || model.status !== "live")
            .attr("aria-pressed", `${model.playbackActive}`)
            .attr("title", model.historyConfigured ? "Exercise / AAR timeline playback" : "Requires --history-store on server")
            .on("click", Message.ToggledPlayback()).children("Playback"),
          !inBigBoard && model.historyConfigured && model.status === "live" && !draft && h.div.class("toolbar-group").children(
            h.button.class("control").attr("aria-expanded", `${exportOpen}`)
              .disabled(model.exportingHistory)
              .on("click", Message.ClickedExport()).children("Export", h.span.class("chevron").attr("aria-hidden", "true")),
            exportOpen && h.section.class("toolbar-popover").attr("aria-label", "Export track history").children(
              h.h2("Track history"),
              h.div.class("export-choices").children(
                h.button.class("control").disabled(model.exportingHistory)
                  .on("click", Message.RequestedHistoryExport({ format: "kml" })).children("Export KML"),
                h.button.class("control").disabled(model.exportingHistory)
                  .on("click", Message.RequestedHistoryExport({ format: "geojson" })).children("Export GeoJSON")
              )
            )
          ),
          !draft && h.button.class("control").attr("type", "button").attr("aria-pressed", `${inBigBoard}`)
            .on("click", Message.ToggledBigBoard()).children(inBigBoard ? "Exit Big Board" : "Big Board")
        ),
        rulerOpen && h.section.class("ruler-panel").attr("aria-label", "Distance and bearing ruler").children(
          h.div.class("ruler-header").children(
            h.strong("Distance & bearing"),
            h.span.class("panel-count").children(`${model.rulerPoints.length} ${model.rulerPoints.length === 1 ? "pt" : "pts"}`)
          ),
          model.rulerPoints.length === 0 && h.p.class("ruler-hint").children(
            "Click or tap the map to place the start point. Press Enter for map center, Esc to exit."
          ),
          model.rulerPoints.length === 1 && h.p.class("ruler-hint").children(
            `Origin: ${latLonToMgrs(model.rulerPoints[0].latitude, model.rulerPoints[0].longitude, 5)}. Click another point to measure.`
          ),
          rulerMeasurement.lastLeg && h.dl.class("ruler-metrics").children(
            h.div(
              h.dt(rulerMeasurement.legCount > 1 ? "Total distance" : "Distance"),
              h.dd(`${formatDistanceMeters(rulerMeasurement.totalMeters)} · ${rulerMeasurement.totalKilometers.toFixed(2)} km · ${rulerMeasurement.totalNauticalMiles.toFixed(2)} nm`)
            ),
            rulerMeasurement.legCount > 1 && h.div(
              h.dt("Last leg"),
              h.dd(`${formatDistanceMeters(rulerMeasurement.lastLeg.meters)} · ${rulerMeasurement.lastLeg.kilometers.toFixed(2)} km · ${rulerMeasurement.lastLeg.nauticalMiles.toFixed(2)} nm`)
            ),
            h.div(
              h.dt("True azimuth"),
              h.dd(formatAzimuth(rulerMeasurement.lastLeg.degrees, rulerMeasurement.lastLeg.natoMils))
            )
          ),
          h.div.class("ruler-actions").children(
            model.rulerPoints.length > 0 && h.button.class("control", "quiet").attr("type", "button")
              .on("click", Message.UndoRulerPoint()).children("Undo"),
            model.rulerPoints.length > 0 && h.button.class("control", "quiet").attr("type", "button")
              .on("click", Message.ClearedRuler()).children("Clear"),
            h.button.class("control").attr("type", "button")
              .on("click", Message.ExitedRuler()).children("Done")
          )
        ),
        ringsOpen && h.section.class("rings-panel").attr("aria-label", "Range rings").children(
          h.div.class("ruler-header").children(
            h.strong("Range rings"),
            h.span.class("panel-count").children(`${model.ringsRadii.length} ${model.ringsRadii.length === 1 ? "ring" : "rings"}`)
          ),
          model.ringsCenter
            ? h.p.class("rings-center-readout").children(
              h.strong(model.ringsCenterLabel || "Map point"),
              " · ",
              h.span.class("coordinates").children(latLonToMgrs(model.ringsCenter.latitude, model.ringsCenter.longitude, 5))
            )
            : h.p.class("ruler-hint").children(
              "Click or tap the map to place concentric range rings. Press Enter for map center, Esc to exit."
            ),
          h.div.class("rings-presets").attr("role", "group").attr("aria-label", "Range ring presets").children(
            ...RING_PRESETS.map((preset) =>
              h.button.class("control", "quiet", "rings-preset-btn").attr("type", "button")
                .on("click", Message.SelectedRingsPreset({ value: preset.value, radii: [...preset.radii] }))
                .children(preset.label))
          ),
          h.div.class("rings-custom-row").children(
            h.input.class("field", "rings-radii-input").attr("type", "text")
              .attr("aria-label", "Range ring radii")
              .attr("placeholder", "500m, 1km, 5km")
              .value(model.ringsInput)
              .on("input", ({ value }) => Message.UpdatedRingsInput({ value })),
            h.button.class("control").attr("type", "button")
              .on("click", Message.AppliedRingsInput()).children("Apply")
          ),
          model.ringsError && h.p.class("action-error").attr("role", "alert").children(model.ringsError),
          h.div.class("ruler-actions").children(
            model.ringsCenter && h.button.class("control", "quiet").attr("type", "button")
              .on("click", Message.ClearedRings()).children("Clear Rings"),
            model.ringsPlacing && h.button.class("control").attr("type", "button")
              .on("click", Message.DonePlacingRings()).children("Done")
          )
        ),
        !inBigBoard && model.geofenceDraft && h.div.class("map-instruction").children(
          h.span.attr("role", "status").children(
            `Click or tap the map to place geofence polygon vertices (${model.geofenceDraft.vertices.length} placed, min ${GEOFENCE_MIN_VERTICES}). Press Enter for map center, Esc to cancel.`
          ),
          h.button.class("control", "quiet").attr("type", "button")
            .on("click", Message.CancelledGeofenceDraft()).children("Cancel")
        ),
        !inBigBoard && model.tocAnchorPlacing && h.div.class("map-instruction").children(
          h.span.attr("role", "status").children(
            "Click or tap the map to place the TOC Anchor. Press Enter for map center, Esc to cancel."
          ),
          h.button.class("control", "quiet").attr("type", "button")
            .on("click", Message.CancelledTocAnchorPlacing()).children("Cancel")
        ),
        !inBigBoard && placement !== null && h.div.class("map-instruction").children(
          h.span.attr("role", "status").children(
            `Click or tap the map to drop a ${spotName(placement).toLowerCase()} pin. Press Enter on the map to place it at the center.`),
          h.button.class("control", "quiet").on("click", Message.ClickedCancelShare()).children("Cancel")
        ),
        !inBigBoard && draft && h.p.class("map-instruction").children(draft.kind === "spot"
          ? "Drag the pin or use the arrow keys to adjust"
          : draft.kind === "location"
            ? "Click or tap to set the location. Press Enter on the map to use its center."
            : `Click or tap to add ${objectDraft?.vertices}. Press Enter on the map to add one at the center.`)
      ),
      !inAdmin && model.playbackActive && h.section.class("playback-bar").attr("role", "region").attr("aria-label", "AAR timeline playback").children(
        h.div.class("playback-top").children(
          h.div.class("playback-status").children(
            h.span.class("playback-badge").children("AAR PLAYBACK"),
            h.time.class("playback-timestamp")
              .attr("datetime", playbackCursorDate.toISOString())
              .children(`${playbackDtg} · ${playbackTimeZ}`),
            h.span.class("playback-meta").children(
              model.playbackLoading
                ? "Loading history…"
                : model.playbackRecordCount === 0
                  ? "No historical tracks in window"
                  : `${visibleTracks.length} ${visibleTracks.length === 1 ? "track" : "tracks"} · ${model.playbackRecordCount} pts`
            )
          ),
          h.button.class("control", "primary", "playback-live-btn").attr("type", "button")
            .on("click", Message.ReturnedToLive()).children("Return to Live")
        ),
        model.playbackError && h.p.class("action-error").attr("role", "alert").children(model.playbackError),
        h.div.class("playback-controls").children(
          h.button.class("control", "playback-play-btn").attr("type", "button")
            .disabled(model.playbackLoading || model.playbackRecordCount === 0)
            .on("click", Message.ToggledPlaybackPlaying())
            .children(model.playbackPlaying ? "Pause" : "Play"),
          h.select.class("field", "playback-window-select").attr("aria-label", "Playback window")
            .disabled(model.playbackLoading)
            .on("change", ({ value }) => Message.ChangedPlaybackWindow({ window: value as PlaybackWindow }))
            .children(
              ...PLAYBACK_WINDOWS.map(([win, label]) =>
                h.option.attr("value", win).selected(model.playbackWindow === win).children(label))
            ),
          h.div.class("playback-speed-group").attr("role", "group").attr("aria-label", "Playback speed").children(
            ...PLAYBACK_SPEEDS.map((spd) =>
              h.button.class("control", "playback-speed-btn").attr("type", "button")
                .attr("aria-pressed", `${model.playbackSpeed === spd}`)
                .on("click", Message.ChangedPlaybackSpeed({ speed: spd }))
                .children(`${spd}x`))
          ),
          h.input.class("playback-scrubber").attr("type", "range")
            .attr("min", "0").attr("max", "1000").attr("step", "1")
            .attr("aria-label", "Playback timeline scrubber")
            .disabled(model.playbackLoading || model.playbackRecordCount === 0 || playbackSpanMs <= 0)
            .value(String(playbackSliderValue))
            .on("input", ({ value }) => Message.ScrubbedPlayback({
              cursorMs: Math.round(model.playbackStartMs + (Number(value) / 1000) * playbackSpanMs)
            }))
        )
      ),
      !inAdmin && h.div.class("map-hud").attr("aria-label", "Map coordinates HUD").children(
        h.button.class("mgrs-hud-button").attr("type", "button")
          .attr("aria-label", `Copy MGRS coordinate ${cursorMgrs}`)
          .on("click", Message.ClickedCopyMgrs({ mgrs: cursorMgrs }))
          .children(
            h.span.class("mgrs-hud-tag").children("MGRS"),
            h.span.class("mgrs-hud-value").children(cursorMgrs),
            h.span.class("mgrs-hud-latlon").children(`${model.cursor.latitude.toFixed(5)}, ${model.cursor.longitude.toFixed(5)}`),
            h.span.class("mgrs-hud-copy").attr("aria-hidden", "true").children("Copy")
          )
      ),
      h.div.class("workspace-toasts").attr("role", "status").attr("aria-atomic", "true").children(
        showPendingToast
          ? h.p.class("toast", "toast-pending").children(...pendingLabel(h, pending))
          : (model.toast
            ? h.p.class("toast").children(model.toast)
            : pending && h.span.class("visually-hidden").children(pending))
      )
    )
  }
})

function startLiveFeed(): () => void {
  let disposed = false
  let denied = false
  let es: EventSource | null = null
  let sseActive = false
  let sseAttempt = 0
  let sseRetryTimer: ReturnType<typeof setTimeout> | null = null
  let pollTimer: ReturnType<typeof setTimeout> | null = null
  let pollInFlight = false

  const emit = (message: typeof Message.Type) => {
    if (disposed) return
    window.dispatchEvent(new CustomEvent("feed-message", { detail: message }))
  }

  const closeEventSource = () => {
    if (es !== null) {
      try {
        es.close()
      } catch {
        // Ignore close errors during teardown
      }
      es = null
    }
    sseActive = false
  }

  const stopPolling = () => {
    if (pollTimer !== null) {
      clearTimeout(pollTimer)
      pollTimer = null
    }
  }

  const clearSseRetry = () => {
    if (sseRetryTimer !== null) {
      clearTimeout(sseRetryTimer)
      sseRetryTimer = null
    }
  }

  const scheduleNextPoll = () => {
    if (disposed || denied || sseActive) return
    stopPolling()
    pollTimer = setTimeout(() => {
      pollTimer = null
      void pollOnce()
    }, POLL_FALLBACK_INTERVAL_MS)
  }

  const pollOnce = async () => {
    if (disposed || denied || sseActive || pollInFlight) return
    pollInFlight = true
    try {
      const response = await fetch("/map/api/tracks", { signal: AbortSignal.timeout(2000) })
      if (disposed || sseActive) return
      if (response.status === 401 || response.status === 403) {
        denied = true
        closeEventSource()
        clearSseRetry()
        stopPolling()
        emit(Message.Received({ ...empty, status: "denied" as const, transport: "polling" as const }))
        return
      }
      if (response.ok) {
        const snapshot = readSnapshot(await response.json())
        if (!disposed && !sseActive) {
          emit(Message.Received({ ...snapshot, status: "live" as const, transport: "polling" as const }))
        }
      } else {
        emit(Message.PollFailed())
      }
    } catch {
      if (!disposed && !sseActive) emit(Message.PollFailed())
    } finally {
      pollInFlight = false
      scheduleNextPoll()
    }
  }

  const startPolling = () => {
    if (disposed || denied || sseActive) return
    if (pollTimer !== null || pollInFlight) return
    void pollOnce()
  }

  const scheduleSseRetry = () => {
    if (disposed || denied || typeof EventSource === "undefined") return
    clearSseRetry()
    const delay = sseBackoffDelayMs(sseAttempt)
    sseAttempt += 1
    sseRetryTimer = setTimeout(() => {
      sseRetryTimer = null
      connectSse()
    }, delay)
  }

  const connectSse = () => {
    if (disposed || denied) return
    if (typeof EventSource === "undefined") {
      startPolling()
      return
    }
    const wasSseActive = sseActive
    closeEventSource()
    clearSseRetry()
    let source: EventSource
    try {
      source = new EventSource("/map/api/events")
    } catch {
      if (wasSseActive) emit(Message.SseDisconnected())
      startPolling()
      scheduleSseRetry()
      return
    }
    es = source
    source.addEventListener("snapshot", (ev) => {
      if (disposed || es !== source) return
      try {
        const snapshot = readSnapshot(JSON.parse((ev as MessageEvent<string>).data))
        sseActive = true
        sseAttempt = 0
        stopPolling()
        clearSseRetry()
        emit(Message.Received({ ...snapshot, status: "live" as const, transport: "sse" as const }))
      } catch {
        // Ignore malformed frame; reconnect handles broken streams
      }
    })
    source.addEventListener("chat", (ev) => {
      if (disposed || es !== source) return
      try {
        const snapshot = readChatSnapshot(JSON.parse((ev as MessageEvent<string>).data))
        emit(Message.ChatLoaded({ snapshot }))
      } catch {
        // Ignore malformed frame
      }
    })
    source.addEventListener("geofences", (ev) => {
      if (disposed || es !== source) return
      try {
        const snapshot = readGeofencesSnapshot(JSON.parse((ev as MessageEvent<string>).data))
        emit(Message.GeofencesSynced({ snapshot }))
      } catch {
        // Ignore malformed frame
      }
    })
    source.onerror = () => {
      if (disposed || es !== source) return
      const droppedLiveSse = sseActive
      closeEventSource()
      if (droppedLiveSse) emit(Message.SseDisconnected())
      startPolling()
      scheduleSseRetry()
    }
  }

  const cleanup = () => {
    disposed = true
    closeEventSource()
    stopPolling()
    clearSseRetry()
    window.removeEventListener("beforeunload", cleanup)
    window.removeEventListener("pagehide", cleanup)
  }

  window.addEventListener("beforeunload", cleanup)
  window.addEventListener("pagehide", cleanup)
  // Defer initial connect by one tick so BrowserHost has attached the feed-message listener.
  setTimeout(() => {
    if (!disposed) connectSse()
  }, 0)

  return cleanup
}

Effect.runFork(Layer.launch(BrowserHost.mount(Interface, {}, document.getElementById("interface")!)))
startLiveFeed()
