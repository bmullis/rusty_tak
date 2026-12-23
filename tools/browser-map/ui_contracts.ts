import { Schema } from "effect"
import {
  formatConnectionStatus,
  type ConnectionStatus,
  type FeedTransport
} from "./sse_state.ts"

export { formatConnectionStatus }
export type { ConnectionStatus, FeedTransport }

export const LINK_STATUS_SELECTOR = ".link-status"
export const LINK_STATUS_LIVE_SELECTOR = ".link-status.live"
export const LINK_STATUS_ATTR = "data-status"
export const LINK_TRANSPORT_ATTR = "data-transport"

export const LIVE_STATUS_LABELS = [
  formatConnectionStatus("live", "sse"),
  formatConnectionStatus("live", "polling")
] as const

export const PANEL_IDS = [
  "tracks",
  "watchlist",
  "geofences",
  "points",
  "objects",
  "chat",
  "videos"
] as const

export const Panel = Schema.Literals(PANEL_IDS)
export type Panel = typeof Panel.Type

export const PANEL_LABELS: Readonly<Record<Panel, string>> = {
  tracks: "Tracks",
  watchlist: "Watchlist",
  geofences: "Geofences",
  points: "Shared points",
  objects: "Shared objects",
  chat: "Chat",
  videos: "Video"
} as const

export const MAP_ROUTES = {
  root: "/map/",
  tracks: "/map/api/tracks",
  objects: "/map/api/objects",
  points: "/map/api/points",
  events: "/map/api/events",
  chat: "/map/api/chat",
  geofences: "/map/api/geofences",
  videos: "/map/api/videos",
  history: "/map/api/history",
  emergencies: "/map/api/emergencies",
  basemap: "/map/basemap/",
  tiles: "/map/tiles/"
} as const

export const ConnectionStatusSchema = Schema.Literals(["live", "reconnecting", "offline", "denied"])
export const FeedTransportSchema = Schema.Literals(["sse", "polling"])

export const Track = Schema.Struct({
  id: Schema.String,
  uid: Schema.String,
  label: Schema.String,
  cotType: Schema.optional(Schema.String),
  channels: Schema.optional(Schema.Array(Schema.String)),
  latitude: Schema.Number,
  longitude: Schema.Number,
  updatedAt: Schema.Number,
  staleAt: Schema.Number,
  receivedAt: Schema.Number,
  current: Schema.Boolean,
  speedMps: Schema.optional(Schema.Number),
  courseDeg: Schema.optional(Schema.Number),
  batteryPct: Schema.optional(Schema.Number)
})
export type Track = typeof Track.Type

export const Emergency = Schema.Struct({
  uid: Schema.String,
  channel: Schema.String,
  callsign: Schema.String,
  emergencyType: Schema.String,
  cotType: Schema.String,
  latitude: Schema.Number,
  longitude: Schema.Number,
  activatedAt: Schema.Number,
  expiresAt: Schema.Number
})
export type Emergency = typeof Emergency.Type

export const Basemap = Schema.Struct({
  name: Schema.String,
  attribution: Schema.String,
  tiles: Schema.String,
  bounds: Schema.Array(Schema.Number),
  minzoom: Schema.Number,
  maxzoom: Schema.Number,
  format: Schema.optional(Schema.String),
  tileType: Schema.optional(Schema.String),
  source: Schema.optional(Schema.String),
  center: Schema.optional(Schema.NullOr(Schema.Array(Schema.Number))),
  description: Schema.optional(Schema.NullOr(Schema.String))
})
export type Basemap = typeof Basemap.Type

export const SPOTS = [
  { color: -65536, name: "Red" },
  { color: -16776961, name: "Blue" },
  { color: -16711936, name: "Green" },
  { color: -256, name: "Yellow" },
  { color: -1, name: "White" }
] as const

export const SpotColor = Schema.Literals(SPOTS.map((spot) => spot.color))

export const Location = Schema.Struct({
  latitude: Schema.Number,
  longitude: Schema.Number
})
export type Location = typeof Location.Type

export const OBJECT_KINDS = ["polygon", "route", "location"] as const
export const ObjectKind = Schema.Literals(OBJECT_KINDS)
export type ObjectKind = typeof ObjectKind.Type

export const Geometry = Schema.Struct({
  kind: ObjectKind,
  vertices: Schema.Array(Location)
})
export type Geometry = typeof Geometry.Type

export const SharedPoint = Schema.Struct({
  uid: Schema.String,
  name: Schema.String,
  latitude: Schema.Number,
  longitude: Schema.Number,
  channel: Schema.String,
  createdAt: Schema.Number,
  expiresAt: Schema.Number,
  color: Schema.optional(SpotColor),
  geometry: Schema.optional(Geometry),
  mine: Schema.Boolean,
  canWithdraw: Schema.Boolean
})
export type SharedPoint = typeof SharedPoint.Type

export const Sharing = Schema.Struct({
  points: Schema.Array(SharedPoint),
  objects: Schema.optional(Schema.Array(SharedPoint)),
  shareChannels: Schema.Array(Schema.String),
  minLifetime: Schema.Number,
  maxLifetime: Schema.Number
})
export type Sharing = typeof Sharing.Type

export const Snapshot = Schema.Struct({
  tiles: Schema.NullOr(Schema.String),
  basemap: Schema.NullOr(Basemap),
  tracks: Schema.Array(Track),
  channels: Schema.optional(Schema.Array(Schema.String)),
  emergencies: Schema.optional(Schema.Array(Emergency)),
  sharing: Schema.optional(Schema.NullOr(Sharing)),
  isAdmin: Schema.optional(Schema.Boolean),
  historyConfigured: Schema.optional(Schema.Boolean),
  videoConfigured: Schema.optional(Schema.Boolean),
  geofenceConfigured: Schema.optional(Schema.Boolean)
})
export type Snapshot = typeof Snapshot.Type

export const ShareObjectRequest = Schema.Struct({
  kind: ObjectKind,
  name: Schema.String,
  vertices: Schema.Array(Location),
  channel: Schema.String,
  expiresAt: Schema.Number
})
export type ShareObjectRequest = typeof ShareObjectRequest.Type

export const SharedObjectCreated = Schema.Struct({
  uid: Schema.String,
  expiresAt: Schema.Number
})
export type SharedObjectCreated = typeof SharedObjectCreated.Type

export const SharedObjectFixture = Schema.Struct({
  kind: ObjectKind,
  cotType: Schema.String,
  name: Schema.String,
  vertices: Schema.Array(Location)
})
export type SharedObjectFixture = typeof SharedObjectFixture.Type

export const readSnapshot = Schema.decodeUnknownSync(Snapshot)
export const readSharedObjectCreated = Schema.decodeUnknownSync(SharedObjectCreated)
export const readSharedObjectFixtures = Schema.decodeUnknownSync(Schema.Array(SharedObjectFixture))
