import { Command, Component, Subscription, UiSchema } from "@effect/ui"
import { BrowserHost, Html } from "@effect/ui/html"
import { Effect, Layer, Schema, Stream } from "effect"
import { LngLatBounds, Map as MapView, Marker, NavigationControl, ScaleControl, setWorkerUrl } from "maplibre-gl"
import "maplibre-gl/dist/maplibre-gl.css"
import workerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?worker&url"
import "./tokens.css"
import "./style.css"
import {
  AdminAuditPayload, AdminDraft, AdminSection, AdminSnapshot, AdminState, AuditFilter, ChannelMode,
  CreatedEnrollmentSecret, GrantMode, defaultAuditFilter, deleteVideoFeed, downloadHistoryExport,
  fetchAdminSnapshot, fetchAuditLog, initialAdminState, postCreateChannel, postCreateEnrollment,
  postDeviceStatus, postDisableEnrollment, postPruneHistory, postRegisterDevice, postVideoActive,
  postVideoFeed, putChannelGrant, putMissionChannel, renderAdminWorkspace
} from "./admin"
import type { ExpressionSpecification, GeoJSONSource } from "maplibre-gl"

type FeatureCollection = Extract<Parameters<GeoJSONSource["setData"]>[0], { type: "FeatureCollection" }>
type Feature = FeatureCollection["features"][number]

const Track = Schema.Struct({
  id: Schema.String, uid: Schema.String, label: Schema.String,
  latitude: Schema.Number, longitude: Schema.Number,
  updatedAt: Schema.Number, staleAt: Schema.Number, receivedAt: Schema.Number,
  current: Schema.Boolean
})
const Emergency = Schema.Struct({
  uid: Schema.String, channel: Schema.String, callsign: Schema.String,
  emergencyType: Schema.String, cotType: Schema.String,
  latitude: Schema.Number, longitude: Schema.Number,
  activatedAt: Schema.Number, expiresAt: Schema.Number
})
const Basemap = Schema.Struct({
  name: Schema.String, attribution: Schema.String, tiles: Schema.String,
  bounds: Schema.Array(Schema.Number), minzoom: Schema.Number, maxzoom: Schema.Number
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
const Panel = Schema.Literals(["tracks", "points", "objects"])
const Selection = Schema.Struct({ panel: Panel, id: Schema.String })
type Selection = typeof Selection.Type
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
  emergencies: Schema.optional(Schema.Array(Emergency)),
  sharing: Schema.optional(Schema.NullOr(Sharing)),
  isAdmin: Schema.optional(Schema.Boolean),
  historyConfigured: Schema.optional(Schema.Boolean)
})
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
const Feed = Schema.Struct({ ...Snapshot.fields, status: Schema.Literals(["live", "denied", "offline"]) })
type Track = typeof Track.Type
type Emergency = typeof Emergency.Type
type Basemap = typeof Basemap.Type
type SharedPoint = typeof SharedPoint.Type
type Draft = typeof Draft.Type
type Location = typeof Location.Type
const mapPosition = ({ longitude, latitude }: Location): [number, number] => [longitude, latitude]
const pointsPanel = (point: SharedPoint) => point.geometry ? "objects" : "points"
const sharedItems = (sharing: typeof Sharing.Type | null | undefined) =>
  [...sharing?.points ?? [], ...sharing?.objects ?? []]
const readSnapshot = Schema.decodeUnknownSync(Snapshot)
const empty = {
  tiles: null, basemap: null, tracks: [], emergencies: [] as readonly Emergency[],
  sharing: null, isAdmin: false, historyConfigured: false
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
const markerName = (track: Track) =>
  `Select ${track.label} on map${track.current ? "" : ", no current report"}`
const initial = { ...empty, status: "offline" as const }
// Keep the last live snapshot through brief poll hiccups before switching to Reconnecting.
const OFFLINE_AFTER_FAILURES = 3

setWorkerUrl(workerUrl)
const map = new MapView({
  container: "map", center: [0, 20], zoom: 1.5, maxZoom: 19,
  renderWorldCopies: false,
  style: {
    version: 8,
    sources: {},
    layers: [
      { id: "background", type: "background", paint: { "background-color": getComputedStyle(document.documentElement).getPropertyValue("--map-background").trim() } }
    ]
  }
})
map.addControl(new NavigationControl({ showCompass: true }), "top-right")
map.addControl(new ScaleControl({ unit: "metric" }), "bottom-left")
const markers = new globalThis.Map<string, Marker>()
const pointMarkers = new globalThis.Map<string, Marker>()
const emergencyMarkers = new globalThis.Map<string, Marker>()
let draftMarker: Marker | null = null
let draftDragging = false
function pickLocation(latitude: number, longitude: number) {
  window.dispatchEvent(new CustomEvent("map-picked", { detail: { latitude, longitude } }))
}
let geometryDraft: typeof Geometry.Type | null = null
let placingPoint = false
map.on("click", ({ lngLat, point }) => {
  if (!placingPoint && !geometryDraft && map.getLayer("objects-edge")) {
    const uid = map.queryRenderedFeatures(
      [[point.x - 5, point.y - 5], [point.x + 5, point.y + 5]],
      { layers: ["objects-edge", "objects-fill", "objects-vertex"] }
    )[0]?.properties.uid
    if (uid) {
      window.dispatchEvent(new CustomEvent("map-selected", { detail: { panel: "objects", id: uid } }))
      return
    }
  }
  pickLocation(lngLat.lat, lngLat.lng)
})
map.getCanvas().addEventListener("keydown", (event) => {
  if (event.key !== "Enter") return
  const { lat, lng } = map.getCenter().wrap()
  pickLocation(lat, lng)
})

function selectOnMap(button: HTMLButtonElement, selection: Selection) {
  button.type = "button"
  button.addEventListener("click", (event) => {
    event.stopPropagation()
    window.dispatchEvent(new CustomEvent("map-selected", { detail: selection }))
  })
}

function makePointMarker(element: HTMLElement) {
  element.className = "point-marker"
  const pin = document.createElement("span")
  pin.className = "point-pin"
  const label = document.createElement("span")
  label.className = "marker-label"
  element.append(pin, label)
  return element
}

function stylePointMarker(marker: Marker, point: { name: string; color?: number | undefined }, description: string) {
  const element = marker.getElement()
  element.dataset.spot = spotClass(point.color ?? SPOTS[0].color)
  element.setAttribute("aria-label", description)
  element.querySelector(".marker-label")!.textContent = point.name
}

function renderPoints(next: readonly SharedPoint[]) {
  points = next
  drawObjects()
  for (const [uid, marker] of pointMarkers) {
    if (!next.some((point) => point.uid === uid)) {
      marker.remove()
      pointMarkers.delete(uid)
    }
  }
  for (const point of next) {
    let marker = pointMarkers.get(point.uid)
    if (!marker) {
      const button = document.createElement("button")
      selectOnMap(button, { panel: pointsPanel(point), id: point.uid })
      marker = new Marker({ element: makePointMarker(button), anchor: point.geometry ? "center" : "bottom" })
        .setLngLat([point.longitude, point.latitude]).addTo(map)
      pointMarkers.set(point.uid, marker)
    }
    marker.setLngLat([point.longitude, point.latitude])
    const label = point.geometry ? objectName(point.geometry.kind) : "Shared point"
    stylePointMarker(marker, point, `${label} ${point.name} on ${point.channel}`)
    if (point.geometry) marker.getElement().dataset.geometry = point.geometry.kind
  }
}

function renderDraft(view: Draft | null) {
  geometryDraft = view && view.kind !== "spot" ? view : null
  drawObjects()
  const draft = view?.kind === "spot" ? view : null
  if (!draft) {
    draftMarker?.remove()
    draftMarker = null
    draftDragging = false
    return
  }
  if (!draftMarker) {
    const element = makePointMarker(document.createElement("div"))
    element.classList.add("draft")
    element.setAttribute("role", "group")
    element.tabIndex = 0
    draftMarker = new Marker({ element, draggable: true, anchor: "bottom" })
      .setLngLat([draft.longitude, draft.latitude]).addTo(map)
    if (document.activeElement === map.getCanvas()) element.focus()
    document.querySelector(".rail-content")?.scrollTo({ top: 0 })
    const marker = draftMarker
    function moveDraft(latitude: number, longitude: number) {
      window.dispatchEvent(new CustomEvent("draft-moved", { detail: { latitude, longitude } }))
    }
    marker.on("dragstart", () => { draftDragging = true })
    marker.on("dragend", () => {
      draftDragging = false
      const { lat, lng } = marker.getLngLat().wrap()
      moveDraft(lat, lng)
    })
    element.addEventListener("keydown", (event) => {
      const offsets = { ArrowLeft: [-8, 0], ArrowRight: [8, 0], ArrowUp: [0, -8], ArrowDown: [0, 8] } as const
      if (!Object.hasOwn(offsets, event.key)) return
      event.preventDefault()
      event.stopPropagation()
      const [dx, dy] = offsets[event.key as keyof typeof offsets]
      const { x, y } = map.project(marker.getLngLat())
      const { lat, lng } = map.unproject([x + dx, y + dy]).wrap()
      moveDraft(lat, lng)
    })
  }
  if (!draftDragging) draftMarker.setLngLat([draft.longitude, draft.latitude])
  stylePointMarker(draftMarker, draft, `Draft point ${draft.name}. Drag or use the arrow keys to adjust.`)
}
let tracks: readonly Track[] = []
let points: readonly SharedPoint[] = []
let activeEmergencies: readonly Emergency[] = []
let imagery = true
let loaded = false
let requestedTiles: string | null = null
let appliedTiles: string | null = null
let requestedBasemap: Basemap | null = null
let appliedBasemap: string | null = null
let fitted = false
let selectedObject: string | null = null
let geometryData = ""

function drawObjects() {
  if (!loaded) return
  const features: Feature[] = []
  function add(geometry: typeof Geometry.Type, uid: string, draft: boolean) {
    const coordinates = geometry.vertices.map(mapPosition)
    const properties = { uid, draft, kind: geometry.kind, selected: uid === selectedObject }
    if (geometry.kind === "polygon" && coordinates.length >= 3) {
      features.push({ type: "Feature", properties, geometry: {
        type: "Polygon", coordinates: [[...coordinates, coordinates[0]]]
      } })
    } else if (coordinates.length >= 2) {
      features.push({ type: "Feature", properties, geometry: { type: "LineString", coordinates } })
    }
    if (draft || geometry.kind === "route") {
      for (const coordinate of coordinates) {
        features.push({ type: "Feature", properties, geometry: { type: "Point", coordinates: coordinate } })
      }
    }
  }
  for (const point of points) {
    if (point.geometry) add(point.geometry, point.uid, false)
  }
  if (geometryDraft) add(geometryDraft, "", true)
  const data: FeatureCollection = { type: "FeatureCollection", features }
  const key = JSON.stringify(data)
  if (key === geometryData) return
  geometryData = key
  map.getSource<GeoJSONSource>("map-objects")?.setData(data)
}

function installObjectLayers() {
  const tokens = getComputedStyle(document.documentElement)
  const colorToken = (name: string) => tokens.getPropertyValue(name).trim()
  map.addSource("map-objects", { type: "geojson", data: { type: "FeatureCollection", features: [] } })
  const color: ExpressionSpecification = ["case",
    ["boolean", ["get", "draft"], false], colorToken("--geometry-draft"),
    ["==", ["get", "kind"], "route"], colorToken("--geometry-route"),
    colorToken("--geometry-polygon")]
  map.addLayer({ id: "objects-fill", type: "fill", source: "map-objects",
    filter: ["==", ["geometry-type"], "Polygon"],
    paint: { "fill-color": [...color], "fill-opacity": 0.22 } })
  map.addLayer({ id: "objects-edge", type: "line", source: "map-objects",
    paint: { "line-color": [...color], "line-width": ["case", ["boolean", ["get", "selected"], false], 5, 3] } })
  map.addLayer({ id: "objects-vertex", type: "circle", source: "map-objects",
    filter: ["==", ["geometry-type"], "Point"],
    paint: { "circle-color": [...color], "circle-radius": 5, "circle-stroke-color": colorToken("--geometry-vertex-outline"), "circle-stroke-width": 2 } })
  drawObjects()
}
let framedBasemap = false

function fitTracks() {
  const draft = draftMarker?.getLngLat()
  if (!tracks.length && !points.length && !activeEmergencies.length && !draft && !geometryDraft?.vertices.length) return
  const bounds = new LngLatBounds()
  if (draft) bounds.extend(draft)
  for (const track of tracks) bounds.extend([track.longitude, track.latitude])
  for (const emergency of activeEmergencies) bounds.extend([emergency.longitude, emergency.latitude])
  for (const point of points) {
    for (const location of point.geometry?.vertices ?? [point]) bounds.extend(mapPosition(location))
  }
  for (const vertex of geometryDraft?.vertices ?? []) bounds.extend(mapPosition(vertex))
  map.fitBounds(bounds, { padding: { top: 70, right: 48, bottom: 44, left: 48 }, maxZoom: 14, duration: 400 })
}

function setSelected(selection: Selection | null) {
  for (const [id, marker] of markers) {
    marker.getElement().setAttribute("aria-pressed", String(selection?.panel === "tracks" && selection.id === id))
  }
  for (const [id, marker] of pointMarkers) {
    marker.getElement().setAttribute("aria-pressed", String(selection?.panel !== "tracks" && selection?.id === id))
  }
  selectedObject = selection?.panel === "objects" ? selection.id : null
  drawObjects()
}

function renderTracks(next: readonly Track[]) {
  tracks = next
  for (const [id, marker] of markers) {
    if (!next.some((track) => track.id === id)) {
      marker.remove()
      markers.delete(id)
    }
  }
  for (const track of next) {
    let marker = markers.get(track.id)
    if (!marker) {
      const button = document.createElement("button")
      button.className = "track-marker"
      button.setAttribute("aria-label", markerName(track))
      selectOnMap(button, { panel: "tracks", id: track.id })
      const dot = document.createElement("span")
      dot.className = "marker-dot"
      const label = document.createElement("span")
      label.className = "marker-label"
      label.textContent = track.label
      button.append(dot, label)
      marker = new Marker({ element: button, anchor: "center" }).setLngLat([track.longitude, track.latitude]).addTo(map)
      markers.set(track.id, marker)
    } else {
      marker.setLngLat([track.longitude, track.latitude])
      marker.getElement().setAttribute("aria-label", markerName(track))
      const label = marker.getElement().querySelector(".marker-label")
      if (label) label.textContent = track.label
    }
    marker.getElement().classList.toggle("aged", !track.current)
  }
  if (!tracks.length && !points.length && !activeEmergencies.length) fitted = false
  if ((tracks.length || points.length || activeEmergencies.length) && !fitted) {
    fitted = true
    fitTracks()
  }
}

function emergencyKey(emergency: Emergency) {
  return `${emergency.channel}:${emergency.uid}`
}

function renderEmergencies(next: readonly Emergency[]) {
  activeEmergencies = next
  const keys = new Set(next.map(emergencyKey))
  for (const [key, marker] of emergencyMarkers) {
    if (!keys.has(key)) {
      marker.remove()
      emergencyMarkers.delete(key)
    }
  }
  for (const emergency of next) {
    const key = emergencyKey(emergency)
    let marker = emergencyMarkers.get(key)
    const description = `Focus emergency ${emergency.emergencyType} from ${emergency.callsign} on ${emergency.channel}`
    if (!marker) {
      const button = document.createElement("button")
      button.type = "button"
      button.className = "emergency-marker"
      button.setAttribute("aria-label", description)
      const dot = document.createElement("span")
      dot.className = "emergency-dot"
      dot.setAttribute("aria-hidden", "true")
      dot.textContent = "!"
      const label = document.createElement("span")
      label.className = "marker-label"
      label.textContent = `${emergency.callsign} · ${emergency.emergencyType}`
      button.append(dot, label)
      const created = new Marker({ element: button, anchor: "center" })
        .setLngLat([emergency.longitude, emergency.latitude]).addTo(map)
      button.addEventListener("click", (event) => {
        event.stopPropagation()
        const { lat, lng } = created.getLngLat()
        window.dispatchEvent(new CustomEvent("emergency-focused", {
          detail: { latitude: lat, longitude: lng }
        }))
      })
      emergencyMarkers.set(key, created)
    } else {
      marker.setLngLat([emergency.longitude, emergency.latitude])
      const element = marker.getElement()
      element.setAttribute("aria-label", description)
      const label = element.querySelector(".marker-label")
      if (label) label.textContent = `${emergency.callsign} · ${emergency.emergencyType}`
    }
  }
}

const Draw = Command.make("map/Draw", {
  args: {
    tiles: Snapshot.fields.tiles, basemap: Snapshot.fields.basemap, tracks: Snapshot.fields.tracks,
    emergencies: Schema.Array(Emergency),
    points: Schema.Array(SharedPoint), selection: Schema.NullOr(Selection)
  },
  mode: "switch"
}, (value) => Effect.sync(() => {
  requestedTiles = value.tiles
  requestedBasemap = value.basemap
  updateImagery()
  renderPoints(value.points)
  renderEmergencies(value.emergencies)
  renderTracks(value.tracks)
  setSelected(value.selection)
  return Component.noop
}))
const FocusEmergency = Command.make("map/FocusEmergency", { args: Location.fields },
  ({ latitude, longitude }) => Effect.sync(() => {
    map.easeTo({ center: [longitude, latitude], zoom: Math.max(map.getZoom(), 14), duration: 340 })
    return Component.noop
  }))
const PreviewPoint = Command.make("map/PreviewPoint", { args: { draft: Schema.NullOr(Draft), placing: Schema.optional(Schema.Boolean) } },
  ({ draft, placing }) => Effect.sync(() => {
    placingPoint = placing ?? false
    renderDraft(draft)
    return Component.noop
  }))
const FocusCanvas = Command.make("map/FocusCanvas", { args: {} },
  () => Effect.sync(() => { map.getCanvas().focus(); return Component.noop }))
const Focus = Command.make("map/Focus", { args: { selection: Schema.NullOr(Selection) } },
  ({ selection }) => Effect.sync(() => {
    setSelected(selection)
    const marker = selection?.panel === "tracks" ? markers.get(selection.id) : selection && pointMarkers.get(selection.id)
    const vertices = selection?.panel === "objects"
      ? points.find(({ uid }) => uid === selection.id)?.geometry?.vertices : undefined
    if (vertices && vertices.length > 1) {
      const bounds = new LngLatBounds()
      for (const vertex of vertices) bounds.extend(mapPosition(vertex))
      map.fitBounds(bounds, { padding: 70, maxZoom: 15, duration: 340 })
    } else if (marker) {
      map.easeTo({ center: marker.getLngLat(), duration: 340,
        ...(selection?.panel === "objects" ? { zoom: Math.max(map.getZoom(), 12) } : {}) })
    }
    document.querySelector(".rail-content")?.scrollTo({ top: 0 })
    return Component.noop
  }))
const Fit = Command.make("map/Fit", { args: {} },
  () => Effect.sync(() => { fitTracks(); return Component.noop }))
function updateBasemap() {
  const key = requestedBasemap && JSON.stringify(requestedBasemap)
  if (appliedBasemap === key) return
  if (appliedBasemap) {
    map.removeLayer("basemap")
    map.removeSource("basemap")
  }
  if (requestedBasemap) {
    const [west, south, east, north] = requestedBasemap.bounds
    map.addSource("basemap", {
      type: "raster", tileSize: 256,
      // Same-origin path; new URL() would percent-encode the {z}/{x}/{y} placeholders.
      tiles: [location.origin + requestedBasemap.tiles],
      bounds: [west, south, east, north],
      minzoom: requestedBasemap.minzoom, maxzoom: requestedBasemap.maxzoom,
      attribution: requestedBasemap.attribution
    })
    map.addLayer({ id: "basemap", type: "raster", source: "basemap" }, map.getLayer("objects-fill") ? "objects-fill" : undefined)
    if (!framedBasemap && !tracks.length) {
      framedBasemap = true
      map.fitBounds([[west, south], [east, north]], { padding: 48, duration: 0 })
    }
  }
  appliedBasemap = key
}
function updateImagery() {
  if (!loaded) return
  updateBasemap()
  if (appliedBasemap) map.setLayoutProperty("basemap", "visibility", imagery ? "visible" : "none")
  if (appliedTiles !== requestedTiles) {
    if (appliedTiles) {
      map.removeLayer("imagery")
      map.removeSource("imagery")
    }
    if (requestedTiles) {
      map.addSource("imagery", {
        type: "raster", tileSize: 256, maxzoom: 17,
        tiles: [requestedTiles], attribution: "Server-configured imagery"
      })
      map.addLayer({ id: "imagery", type: "raster", source: "imagery" }, map.getLayer("objects-fill") ? "objects-fill" : undefined)
    }
    appliedTiles = requestedTiles
  }
  if (appliedTiles) map.setLayoutProperty("imagery", "visibility", imagery ? "visible" : "none")
}
map.on("load", () => { loaded = true; updateImagery(); installObjectLayers() })
const LayerStyle = Command.make("map/Imagery", { args: { enabled: Schema.Boolean } },
  ({ enabled }) => Effect.sync(() => {
    imagery = enabled
    updateImagery()
    return Component.noop
  }))
const SetMapVisibility = Command.make("workspace/SetMapVisibility", { args: { hidden: Schema.Boolean } },
  ({ hidden }) => Effect.sync(() => {
    const container = document.getElementById("map")
    if (container) {
      container.setAttribute("aria-hidden", String(hidden))
      if (hidden) container.setAttribute("inert", "")
      else container.removeAttribute("inert")
    }
    if (!hidden) {
      requestAnimationFrame(() => map.resize())
    }
    return Component.noop
  }))

const Workspace = Schema.Literals(["map", "admin"])

const Message = UiSchema.TaggedEnum({
  Received: Feed.fields, PollFailed: {}, Searched: { query: Schema.String }, Selected: Selection.fields,
  OpenedPanel: { panel: Panel }, ClosedInspector: {}, RequestedWithdraw: {}, CancelledWithdraw: {},
  FocusedEmergency: Location.fields,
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
  AdminTick: {},
  AdminSelectedSection: { section: AdminSection },
  AdminRefreshRequested: {},
  AdminLoaded: { snapshot: AdminSnapshot },
  AdminAuditLoaded: { audit: AdminAuditPayload },
  AdminLoadFailed: { reason: Schema.String, forbidden: Schema.Boolean },
  AdminSearched: { query: Schema.String },
  AdminSelectedItem: { id: Schema.NullOr(Schema.String) },
  AdminOpenedDraft: { draft: AdminDraft },
  AdminCancelledDraft: {},
  AdminUpdatedRegisterName: { value: Schema.String },
  AdminUpdatedRegisterCert: { value: Schema.String },
  AdminSubmittedRegisterDevice: {},
  AdminSucceededRegisterDevice: { id: Schema.String, name: Schema.String },
  AdminRequestedDisableDevice: { id: Schema.String, label: Schema.String },
  AdminEnabledDevice: { id: Schema.String, label: Schema.String },
  AdminUpdatedChannelName: { value: Schema.String },
  AdminSubmittedCreateChannel: {},
  AdminSucceededCreateChannel: { name: Schema.String },
  AdminChangedGrant: { channel: Schema.String, deviceId: Schema.String, deviceLabel: Schema.String, mode: GrantMode },
  AdminChangedAddMemberDevice: { id: Schema.String },
  AdminChangedAddMemberMode: { mode: ChannelMode },
  AdminSubmittedAddMember: { channel: Schema.String },
  AdminUpdatedEnrollmentName: { value: Schema.String },
  AdminUpdatedEnrollmentUid: { value: Schema.String },
  AdminUpdatedEnrollmentTtl: { seconds: Schema.Number },
  AdminSubmittedCreateEnrollment: {},
  AdminSucceededCreateEnrollment: { created: CreatedEnrollmentSecret },
  AdminCopiedSecret: { secret: Schema.String },
  AdminCopySecretDone: { ok: Schema.Boolean },
  AdminDismissedSecret: {},
  AdminRequestedDisableEnrollment: { name: Schema.String },
  AdminChangedMissionChannel: { channel: Schema.String },
  AdminSubmittedMissionChannel: { name: Schema.String, channel: Schema.String },
  AdminCopiedHash: { hash: Schema.String, label: Schema.String },
  AdminCopyHashDone: { hash: Schema.String, label: Schema.String, ok: Schema.Boolean },
  AdminUpdatedVideoDraft: { field: Schema.Literals(["uid", "alias", "url", "channel"]), value: Schema.String },
  AdminToggledVideoDraftActive: { active: Schema.Boolean },
  AdminSubmittedAddVideo: {},
  AdminSucceededAddVideo: { uid: Schema.String, alias: Schema.String },
  AdminToggledVideoActive: { uid: Schema.String, alias: Schema.String, active: Schema.Boolean },
  AdminRequestedDeleteVideo: { uid: Schema.String, alias: Schema.String },
  AdminExportedHistory: { format: Schema.Literals(["kml", "geojson"]) },
  AdminExportHistoryDone: { format: Schema.Literals(["kml", "geojson"]), ok: Schema.Boolean, error: Schema.optional(Schema.String) },
  AdminRequestedPruneHistory: {},
  AdminChangedAuditFilter: { field: Schema.Literals(["event", "outcome", "actor"]), value: Schema.String },
  AdminClearedAuditFilters: {},
  AdminConfirmedAction: {},
  AdminCancelledConfirm: {},
  AdminMutationSucceeded: { toast: Schema.String },
  AdminMutationFailed: { reason: Schema.String }
})
const DismissToast = Command.make("workspace/DismissToast", { args: {}, mode: "switch" },
  () => Effect.sleep("5 seconds").pipe(Effect.as(Message.DismissedToast())))

const LoadAdminData = Command.make("admin/Load", { args: { auditFilter: AuditFilter }, mode: "switch" }, ({ auditFilter }) =>
  Effect.promise(() => fetchAdminSnapshot(auditFilter)).pipe(Effect.map((result) =>
    result.ok
      ? Message.AdminLoaded({ snapshot: result.data })
      : Message.AdminLoadFailed({ reason: result.error, forbidden: result.status === 401 || result.status === 403 }))))

const LoadAdminAudit = Command.make("admin/LoadAudit", { args: { auditFilter: AuditFilter }, mode: "switch" }, ({ auditFilter }) =>
  Effect.promise(() => fetchAuditLog(auditFilter)).pipe(Effect.map((result) =>
    result.ok
      ? Message.AdminAuditLoaded({ audit: result.data })
      : Message.AdminLoadFailed({ reason: result.error, forbidden: result.status === 401 || result.status === 403 }))))

const UpdateMissionChannel = Command.make("admin/SetMissionChannel", {
  args: { name: Schema.String, channel: Schema.String }
}, ({ name, channel }) =>
  Effect.promise(() => putMissionChannel(name, channel)).pipe(Effect.map((result) =>
    result.ok
      ? Message.AdminMutationSucceeded({ toast: `Bound mission ${name} to ${channel}.` })
      : Message.AdminMutationFailed({ reason: result.error }))))

const CopyAdminHash = Command.make("admin/CopyHash", {
  args: { hash: Schema.String, label: Schema.String }
}, ({ hash, label }) =>
  Effect.promise(async () => {
    try {
      await navigator.clipboard.writeText(hash)
      return Message.AdminCopyHashDone({ hash, label, ok: true })
    } catch {
      return Message.AdminCopyHashDone({ hash, label, ok: false })
    }
  }))

const RegisterAdminDevice = Command.make("admin/RegisterDevice", {
  args: { name: Schema.String, certificate: Schema.String }
}, ({ name, certificate }) =>
  Effect.promise(() => postRegisterDevice(name, certificate)).pipe(Effect.map((result) =>
    result.ok
      ? Message.AdminSucceededRegisterDevice({ id: result.data.id, name: result.data.name })
      : Message.AdminMutationFailed({ reason: result.error }))))

const UpdateDeviceStatus = Command.make("admin/DeviceStatus", {
  args: { id: Schema.String, enabled: Schema.Boolean, label: Schema.String }
}, ({ id, enabled, label }) =>
  Effect.promise(() => postDeviceStatus(id, enabled)).pipe(Effect.map((result) =>
    result.ok
      ? Message.AdminMutationSucceeded({ toast: enabled ? `Enabled ${label}.` : `Disabled ${label}.` })
      : Message.AdminMutationFailed({ reason: result.error }))))

const CreateAdminChannel = Command.make("admin/CreateChannel", {
  args: { name: Schema.String }
}, ({ name }) =>
  Effect.promise(() => postCreateChannel(name)).pipe(Effect.map((result) =>
    result.ok
      ? Message.AdminSucceededCreateChannel({ name })
      : Message.AdminMutationFailed({ reason: result.error }))))

const UpdateChannelGrant = Command.make("admin/SetGrant", {
  args: { channel: Schema.String, deviceId: Schema.String, deviceLabel: Schema.String, mode: GrantMode }
}, ({ channel, deviceId, deviceLabel, mode }) =>
  Effect.promise(() => putChannelGrant(channel, deviceId, mode)).pipe(Effect.map((result) =>
    result.ok
      ? Message.AdminMutationSucceeded({
        toast: mode === "none"
          ? `Removed ${deviceLabel} from ${channel}.`
          : `Updated ${deviceLabel} on ${channel} (${mode}).`
      })
      : Message.AdminMutationFailed({ reason: result.error }))))

const CreateAdminEnrollment = Command.make("admin/CreateEnrollment", {
  args: { name: Schema.String, uid: Schema.String, ttlSeconds: Schema.Number }
}, ({ name, uid, ttlSeconds }) =>
  Effect.promise(() => postCreateEnrollment(name, uid, ttlSeconds)).pipe(Effect.map((result) =>
    result.ok
      ? Message.AdminSucceededCreateEnrollment({ created: result.data })
      : Message.AdminMutationFailed({ reason: result.error }))))

const DisableAdminEnrollment = Command.make("admin/DisableEnrollment", {
  args: { name: Schema.String }
}, ({ name }) =>
  Effect.promise(() => postDisableEnrollment(name)).pipe(Effect.map((result) =>
    result.ok
      ? Message.AdminMutationSucceeded({ toast: `Disabled enrollment grant ${name}.` })
      : Message.AdminMutationFailed({ reason: result.error }))))

const PruneAdminHistory = Command.make("admin/PruneHistory", { args: {} }, () =>
  Effect.promise(() => postPruneHistory()).pipe(Effect.map((result) =>
    result.ok
      ? Message.AdminMutationSucceeded({
        toast: `Pruned ${result.data.prunedCount} expired ${result.data.prunedCount === 1 ? "record" : "records"} (${result.data.remainingCount} remaining).`
      })
      : Message.AdminMutationFailed({ reason: result.error }))))

const SaveAdminVideo = Command.make("admin/SaveVideo", {
  args: {
    uid: Schema.String,
    alias: Schema.String,
    url: Schema.String,
    channel: Schema.String,
    active: Schema.Boolean
  }
}, ({ uid, alias, url, channel, active }) =>
  Effect.promise(() => postVideoFeed(uid, alias, url, channel, active)).pipe(Effect.map((result) =>
    result.ok
      ? Message.AdminSucceededAddVideo({ uid: result.data.uid, alias: result.data.alias })
      : Message.AdminMutationFailed({ reason: result.error }))))

const ToggleAdminVideoActive = Command.make("admin/ToggleVideoActive", {
  args: { uid: Schema.String, alias: Schema.String, active: Schema.Boolean }
}, ({ uid, alias, active }) =>
  Effect.promise(() => postVideoActive(uid, active)).pipe(Effect.map((result) =>
    result.ok
      ? Message.AdminMutationSucceeded({ toast: active ? `Activated ${alias}.` : `Deactivated ${alias}.` })
      : Message.AdminMutationFailed({ reason: result.error }))))

const DeleteAdminVideo = Command.make("admin/DeleteVideo", {
  args: { uid: Schema.String, alias: Schema.String }
}, ({ uid, alias }) =>
  Effect.promise(() => deleteVideoFeed(uid)).pipe(Effect.map((result) =>
    result.ok
      ? Message.AdminMutationSucceeded({ toast: `Deleted video feed ${alias}.` })
      : Message.AdminMutationFailed({ reason: result.error }))))

const ExportAdminHistory = Command.make("admin/ExportHistory", {
  args: { format: Schema.Literals(["kml", "geojson"]) }
}, ({ format }) =>
  Effect.promise(() => downloadHistoryExport(format)).pipe(Effect.map((result) =>
    result.ok
      ? Message.AdminExportHistoryDone({ format, ok: true })
      : Message.AdminExportHistoryDone({ format, ok: false, error: result.error }))))

const ExportMapHistory = Command.make("map/ExportHistory", {
  args: { format: Schema.Literals(["kml", "geojson"]), uid: Schema.optional(Schema.String) }
}, ({ format, uid }) =>
  Effect.promise(() => downloadHistoryExport(format, uid)).pipe(Effect.map((result) =>
    result.ok
      ? Message.SucceededHistoryExport({ format })
      : Message.FailedHistoryExport({ reason: result.error }))))

const CopyAdminSecret = Command.make("admin/CopySecret", {
  args: { secret: Schema.String }
}, ({ secret }) =>
  Effect.promise(async () => {
    try {
      await navigator.clipboard.writeText(secret)
      return Message.AdminCopySecretDone({ ok: true })
    } catch {
      return Message.AdminCopySecretDone({ ok: false })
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

function inspectorHeading(h: WorkspaceHtml, title: string) {
  return h.div.class("inspector-heading").children(
    h.h2(title),
    h.button.class("control", "quiet").on("click", Message.ClosedInspector()).children("Close")
  )
}

function trackDetails(h: WorkspaceHtml, track: Track, now: number) {
  return h.section.class("inspector").attr("aria-label", "Selected track").children(
    inspectorHeading(h, track.label),
    h.dl.class("inspector-facts").children(
      h.div(h.dt("Status"), h.dd(track.current ? "Current" : "No current report")),
      h.div(h.dt("Position"), h.dd.class("coordinates").children(`${track.latitude.toFixed(6)}, ${track.longitude.toFixed(6)}`)),
      h.div.class("time-fact").children(h.dt("Last report"),
        h.dd(timestamp(h, track.updatedAt), h.small(timestamp(h, track.updatedAt, "utc")), h.small(relativeLabel(track.updatedAt, now)))
      ),
      h.div.class("time-fact").children(h.dt("CoT stale"),
        h.dd(timestamp(h, track.staleAt), h.small(timestamp(h, track.staleAt, "utc"))))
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
      geometry && geometry.kind !== "location"
        ? h.div.class("geometry-fact").children(h.dt(geometry.kind === "route" ? "Waypoints" : "Vertices"), h.dd(coordinateList(h, geometry.vertices)))
        : h.div(h.dt("Position"), h.dd.class("coordinates").children(coordinates(point))),
      h.div.class("time-fact").children(h.dt("Expires"), h.dd(timestamp(h, point.expiresAt), h.small(timestamp(h, point.expiresAt, "utc"))))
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
    ...Feed.fields, missedPolls: Schema.Number, query: Schema.String, panel: Panel, selection: Schema.NullOr(Selection), imagery: Schema.Boolean,
    menu: Schema.NullOr(Schema.Literals(["spot", "objects", "layers", "export"])), placement: Schema.NullOr(SpotColor), renaming: Schema.Boolean,
    now: Schema.Number, draft: Schema.NullOr(Draft), sending: Schema.Boolean, exportingHistory: Schema.Boolean,
    confirmWithdraw: Schema.Boolean, withdrawing: Schema.NullOr(Schema.String),
    awaitingWithdrawalSnapshot: Schema.Array(Schema.String), actionError: Schema.String, toast: Schema.String,
    workspace: Workspace, admin: AdminState
  }),
  message: Message
}).make({
  init: () => ({
    ...initial, missedPolls: 0, query: "", panel: "tracks", selection: null, imagery: true, now: Date.now(),
    menu: null, placement: null, draft: null, renaming: false, sending: false, exportingHistory: false,
    confirmWithdraw: false, withdrawing: null, awaitingWithdrawalSnapshot: [], actionError: "", toast: "",
    workspace: "map", admin: initialAdminState
  }),
  update: {
    Received: ($, value) => {
      const snapshot = value.sharing ?? null
      const isAdmin = value.status === "live" && Boolean(value.isAdmin)
      const lostAdmin = $.model.workspace === "admin" && !isAdmin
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
      const previous = $.model.selection
      const point = previous && sharedItems(sharing).find(({ uid }) => uid === previous.id)
      const selectionVisible = previous?.panel === "tracks"
        ? value.tracks.some(({ id }) => id === previous.id)
        : Boolean(point)
      const selection = value.status === "offline" || selectionVisible ? previous : null
      // A draft is private. Losing a channel grant gates submission without
      // clearing the selected channel or discarding work.
      const keepDraft = value.status !== "denied"
      const canPlace = value.status === "offline" || Boolean(sharing?.shareChannels.length)
      const emergencies = value.emergencies ?? []
      let update = $.evolve({
        tracks: value.tracks, emergencies, tiles: value.tiles, basemap: value.basemap, sharing, selection, awaitingWithdrawalSnapshot,
        isAdmin,
        historyConfigured: value.status === "live" && Boolean(value.historyConfigured),
        workspace: lostAdmin ? "map" : $.model.workspace,
        admin: lostAdmin ? initialAdminState : $.model.admin,
        panel: value.status === "live" && !sharing ? "tracks" : $.model.panel,
        status: value.status, missedPolls: 0, now: Date.now(),
        draft: keepDraft ? $.model.draft : null, placement: canPlace ? $.model.placement : null,
        menu: (!canPlace && $.model.menu !== "layers" && $.model.menu !== "export")
          || (!value.historyConfigured && $.model.menu === "export")
          ? null
          : $.model.menu,
        renaming: keepDraft && $.model.renaming,
        confirmWithdraw: Boolean(point?.canWithdraw && $.model.confirmWithdraw)
      }).run(Draw.make({
        tracks: value.tracks, emergencies, tiles: value.tiles, basemap: value.basemap,
        selection, points: sharedItems(sharing)
      }))
      if (lostAdmin) update = update.run(SetMapVisibility.make({ hidden: false }))
      return (!keepDraft && $.model.draft) || (!canPlace && $.model.placement !== null)
        ? update.run(PreviewPoint.make({ draft: null })) : update
    },
    PollFailed: ($) => {
      const missedPolls = $.model.missedPolls + 1
      if ($.model.status !== "offline" && missedPolls < OFFLINE_AFTER_FAILURES) {
        return $.evolve({ missedPolls, now: Date.now() })
      }
      // Once genuinely offline, show Reconnecting and clear live server items
      // while keeping the basemap loaded and any private draft intact.
      const { tiles, basemap, selection } = $.model
      return $.evolve({
        tracks: [], emergencies: [], sharing: null, status: "offline", missedPolls, now: Date.now(),
        confirmWithdraw: false
      }).run(Draw.make({ tracks: [], emergencies: [], tiles, basemap, selection, points: [] }))
    },
    ClickedSharePoint: ($) => $.evolve({ menu: $.model.menu === "spot" ? null : "spot", placement: null, actionError: "" })
      .run(PreviewPoint.make({ draft: null })),
    ClickedShareObject: ($) => $.evolve({ menu: $.model.menu === "objects" ? null : "objects", placement: null, actionError: "" })
      .run(PreviewPoint.make({ draft: null })),
    ChoseObject: ($, { kind }) => {
      const channels = $.model.sharing?.shareChannels
      if (!channels?.length || $.model.draft) return $.model
      const now = Date.now()
      const draft = { kind, vertices: [], name: `${objectName(kind)} · ${localTime.format(now)}`,
        channel: channels.length === 1 ? channels[0] : "", lifetime: 3600 }
      return $.evolve({ menu: null, placement: null, draft, now })
        .run(PreviewPoint.make({ draft })).run(FocusCanvas.make({}))
    },
    UndoVertex: ($) => {
      const { draft, sending } = $.model
      if (!draft || draft.kind === "spot" || sending) return $.model
      const next = { ...draft, vertices: draft.vertices.slice(0, -1) }
      return $.evolve({ draft: next, actionError: "" }).run(PreviewPoint.make({ draft: next }))
    },
    ChoseSpot: ($, { color }) => $.evolve({ menu: null, placement: color })
      .run(PreviewPoint.make({ draft: null, placing: true })).run(FocusCanvas.make({})),
    ClickedCancelShare: ($) => $.evolve({ draft: null, menu: null, placement: null, renaming: false, actionError: "" })
      .run(PreviewPoint.make({ draft: null })),
    PickedMapLocation: ($, { latitude, longitude }) => {
      const location = { latitude, longitude }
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
      return $.evolve({
        sharing: remaining, selection: selected, withdrawing: null, confirmWithdraw: false,
        awaitingWithdrawalSnapshot: [...awaitingWithdrawalSnapshot, uid], toast: `Withdrew ${name}.`
      }).run(Draw.make({
        tracks, emergencies: emergencies ?? [], tiles, basemap, selection: selected, points: sharedItems(remaining)
      }))
        .run(DismissToast.make({}))
    },
    FailedWithdrawPoint: ($, { reason }) => $.evolve({ withdrawing: null, confirmWithdraw: false, actionError: reason }),
    DismissedToast: ($) => $.evolve({ toast: "" }),
    Searched: ($, { query }) => $.evolve({ query, selection: null }).run(Focus.make({ selection: null })),
    OpenedPanel: ($, { panel }) => $.evolve({ panel, selection: null, confirmWithdraw: false, actionError: "" })
      .run(Focus.make({ selection: null })),
    ClosedInspector: ($) => $.evolve({ selection: null, confirmWithdraw: false, actionError: "" }).run(Focus.make({ selection: null })),
    Selected: ($, selection) => $.model.draft ? $.model : $.evolve({
      panel: selection.panel, selection, menu: null, confirmWithdraw: false, actionError: ""
    }).run(Focus.make({ selection })),
    FocusedEmergency: ($, location) => $.evolve({ menu: null }).run(FocusEmergency.make(location)),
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
    DismissedMenu: ($) => $.evolve({ menu: null, placement: null })
      .run(PreviewPoint.make({ draft: $.model.draft })),
    ToggledImagery: ($) => {
      const enabled = !$.model.imagery
      return $.evolve({ imagery: enabled }).run(LayerStyle.make({ enabled }))
    },
    SwitchedWorkspace: ($, { workspace }) => {
      if (workspace === "admin" && !$.model.isAdmin) return $.model
      if (workspace === $.model.workspace) return $.model
      if (workspace === "admin") {
        return $.evolve({
          workspace: "admin",
          menu: null,
          placement: null,
          admin: { ...$.model.admin, loading: true, error: "", errorSticky: false }
        }).run(SetMapVisibility.make({ hidden: true })).run(LoadAdminData.make({ auditFilter: $.model.admin.auditFilter }))
      }
      return $.evolve({
        workspace: "map",
        admin: { ...$.model.admin, createdSecret: null, copiedSecret: false, copiedHash: null, confirm: null }
      }).run(SetMapVisibility.make({ hidden: false }))
    },
    AdminTick: ($) => {
      if ($.model.workspace !== "admin" || !$.model.isAdmin || $.model.admin.busy !== null) return $.model
      if ($.model.admin.section === "audit") {
        return $.evolve({ admin: { ...$.model.admin, loading: true } })
          .run(LoadAdminAudit.make({ auditFilter: $.model.admin.auditFilter }))
      }
      return $.evolve({ admin: { ...$.model.admin, loading: true } })
        .run(LoadAdminData.make({ auditFilter: $.model.admin.auditFilter }))
    },
    AdminSelectedSection: ($, { section }) => {
      const admin = {
        ...$.model.admin,
        section,
        query: "",
        selectedId: null,
        draft: null,
        confirm: null,
        error: "",
        errorSticky: false,
        addMemberDeviceId: "",
        addMemberMode: "both" as const,
        missionChannelDraft: "",
        createdSecret: null,
        copiedSecret: false,
        copiedHash: null,
        loading: true
      }
      if (section === "audit" && $.model.admin.loadedAt !== null) {
        return $.evolve({ admin }).run(LoadAdminAudit.make({ auditFilter: admin.auditFilter }))
      }
      return $.evolve({ admin }).run(LoadAdminData.make({ auditFilter: admin.auditFilter }))
    },
    AdminRefreshRequested: ($) => {
      const next = $.evolve({
        admin: { ...$.model.admin, loading: true, busy: "refreshing", error: "", errorSticky: false }
      })
      if ($.model.admin.section === "audit") {
        return next.run(LoadAdminAudit.make({ auditFilter: $.model.admin.auditFilter }))
      }
      return next.run(LoadAdminData.make({ auditFilter: $.model.admin.auditFilter }))
    },
    AdminLoaded: ($, { snapshot }) => {
      const prev = $.model.admin
      const selectedStillExists = prev.selectedId !== null && (
        (prev.section === "devices" && snapshot.devices.some((d) => d.id === prev.selectedId)) ||
        (prev.section === "channels" && snapshot.channels.some((c) => c.name === prev.selectedId)) ||
        (prev.section === "enrollments" && snapshot.enrollments.some((e) => e.name === prev.selectedId)) ||
        (prev.section === "missions" && snapshot.missions.some((m) => m.name === prev.selectedId)) ||
        (prev.section === "packages" && snapshot.packages.some((p) => p.hash === prev.selectedId)) ||
        (prev.section === "profiles" && snapshot.profiles.some((p) => p.identity === prev.selectedId)) ||
        (prev.section === "plugins" && snapshot.plugins.some((p) => p.filename === prev.selectedId)) ||
        (prev.section === "videos" && snapshot.videos.some((v) => v.uid === prev.selectedId)) ||
        (prev.section === "audit" && snapshot.audit.entries.some((e) => String(e.seq) === prev.selectedId))
      )
      return $.evolve({
        admin: {
          ...prev,
          loading: false,
          loadedAt: Date.now(),
          busy: prev.busy === "refreshing" ? null : prev.busy,
          error: prev.errorSticky ? prev.error : "",
          status: snapshot.status,
          actor: snapshot.actor,
          devices: snapshot.devices,
          channels: snapshot.channels,
          enrollments: snapshot.enrollments,
          missionsConfigured: snapshot.missionsConfigured,
          missions: snapshot.missions,
          packagesConfigured: snapshot.packagesConfigured,
          packages: snapshot.packages,
          profilesConfigured: snapshot.profilesConfigured,
          profiles: snapshot.profiles,
          pluginsConfigured: snapshot.pluginsConfigured,
          plugins: snapshot.plugins,
          videosConfigured: snapshot.videosConfigured,
          videos: snapshot.videos,
          history: snapshot.history,
          auditEntries: snapshot.audit.entries,
          auditTotalBuffered: snapshot.audit.totalBuffered,
          auditCapacity: snapshot.audit.capacity,
          selectedId: selectedStillExists ? prev.selectedId : null
        }
      })
    },
    AdminAuditLoaded: ($, { audit }) => {
      const prev = $.model.admin
      const selectedStillExists = prev.selectedId !== null
        && prev.section === "audit"
        && audit.entries.some((e) => String(e.seq) === prev.selectedId)
      return $.evolve({
        admin: {
          ...prev,
          loading: false,
          busy: prev.busy === "refreshing" ? null : prev.busy,
          error: prev.errorSticky ? prev.error : "",
          auditEntries: audit.entries,
          auditTotalBuffered: audit.totalBuffered,
          auditCapacity: audit.capacity,
          selectedId: prev.section === "audit" ? (selectedStillExists ? prev.selectedId : null) : prev.selectedId
        }
      })
    },
    AdminLoadFailed: ($, { reason, forbidden }) => {
      if (forbidden) {
        return $.evolve({
          workspace: "map",
          isAdmin: false,
          admin: initialAdminState
        }).run(SetMapVisibility.make({ hidden: false }))
      }
      return $.evolve({
        admin: {
          ...$.model.admin,
          loading: false,
          busy: $.model.admin.busy === "refreshing" ? null : $.model.admin.busy,
          error: reason,
          errorSticky: false
        }
      })
    },
    AdminSearched: ($, { query }) => $.evolve({
      admin: { ...$.model.admin, query }
    }),
    AdminSelectedItem: ($, { id }) => $.evolve({
      admin: {
        ...$.model.admin,
        selectedId: id,
        draft: null,
        confirm: null,
        error: "",
        errorSticky: false,
        addMemberDeviceId: "",
        addMemberMode: "both",
        missionChannelDraft: "",
        createdSecret: null,
        copiedSecret: false,
        copiedHash: null
      }
    }),
    AdminOpenedDraft: ($, { draft }) => $.evolve({
      admin: {
        ...$.model.admin,
        draft,
        confirm: null,
        error: "",
        errorSticky: false,
        createdSecret: null,
        copiedSecret: false
      }
    }),
    AdminCancelledDraft: ($) => $.evolve({
      admin: { ...$.model.admin, draft: null, error: "", errorSticky: false }
    }),
    AdminUpdatedRegisterName: ($, { value }) => {
      if ($.model.admin.draft?.kind !== "register-device") return $.model
      return $.evolve({ admin: { ...$.model.admin, draft: { ...$.model.admin.draft, name: value } } })
    },
    AdminUpdatedRegisterCert: ($, { value }) => {
      if ($.model.admin.draft?.kind !== "register-device") return $.model
      return $.evolve({ admin: { ...$.model.admin, draft: { ...$.model.admin.draft, certificate: value } } })
    },
    AdminSubmittedRegisterDevice: ($) => {
      const draft = $.model.admin.draft
      if (draft?.kind !== "register-device" || $.model.admin.busy !== null) return $.model
      const name = draft.name.trim()
      if (!name || !draft.certificate.trim()) return $.model
      return $.evolve({
        toast: "",
        admin: { ...$.model.admin, busy: "register-device", error: "", errorSticky: false }
      }).run(RegisterAdminDevice.make({ name, certificate: draft.certificate }))
    },
    AdminSucceededRegisterDevice: ($, { id, name }) => $.evolve({
      toast: `Registered local user ${name}.`,
      admin: { ...$.model.admin, busy: null, draft: null, selectedId: id, error: "", errorSticky: false }
    }).run(DismissToast.make({})).run(LoadAdminData.make({ auditFilter: $.model.admin.auditFilter })),
    AdminRequestedDisableDevice: ($, { id, label }) => $.evolve({
      admin: { ...$.model.admin, confirm: { kind: "disable-device", id, label }, error: "", errorSticky: false }
    }),
    AdminEnabledDevice: ($, { id, label }) => {
      if ($.model.admin.busy !== null) return $.model
      return $.evolve({
        toast: "",
        admin: { ...$.model.admin, busy: `device-status:${id}`, confirm: null, error: "", errorSticky: false }
      }).run(UpdateDeviceStatus.make({ id, enabled: true, label }))
    },
    AdminUpdatedChannelName: ($, { value }) => {
      if ($.model.admin.draft?.kind !== "create-channel") return $.model
      return $.evolve({ admin: { ...$.model.admin, draft: { ...$.model.admin.draft, name: value } } })
    },
    AdminSubmittedCreateChannel: ($) => {
      const draft = $.model.admin.draft
      if (draft?.kind !== "create-channel" || $.model.admin.busy !== null) return $.model
      const name = draft.name.trim()
      if (!name) return $.model
      return $.evolve({
        toast: "",
        admin: { ...$.model.admin, busy: "create-channel", error: "", errorSticky: false }
      }).run(CreateAdminChannel.make({ name }))
    },
    AdminSucceededCreateChannel: ($, { name }) => $.evolve({
      toast: `Created channel ${name}.`,
      admin: { ...$.model.admin, busy: null, draft: null, selectedId: name, error: "", errorSticky: false }
    }).run(DismissToast.make({})).run(LoadAdminData.make({ auditFilter: $.model.admin.auditFilter })),
    AdminChangedGrant: ($, { channel, deviceId, deviceLabel, mode }) => {
      if ($.model.admin.busy !== null) return $.model
      if (mode === "none") {
        return $.evolve({
          admin: {
            ...$.model.admin,
            confirm: { kind: "remove-grant", channel, deviceId, deviceLabel },
            error: "",
            errorSticky: false
          }
        })
      }
      return $.evolve({
        toast: "",
        admin: { ...$.model.admin, busy: `grant:${channel}:${deviceId}`, confirm: null, error: "", errorSticky: false }
      }).run(UpdateChannelGrant.make({ channel, deviceId, deviceLabel, mode }))
    },
    AdminChangedAddMemberDevice: ($, { id }) => $.evolve({
      admin: { ...$.model.admin, addMemberDeviceId: id }
    }),
    AdminChangedAddMemberMode: ($, { mode }) => $.evolve({
      admin: { ...$.model.admin, addMemberMode: mode }
    }),
    AdminSubmittedAddMember: ($, { channel }) => {
      const { addMemberDeviceId, addMemberMode, busy, devices } = $.model.admin
      if (busy !== null || !addMemberDeviceId) return $.model
      const device = devices.find((d) => d.id === addMemberDeviceId)
      const deviceLabel = device?.name ?? addMemberDeviceId.slice(0, 8)
      return $.evolve({
        toast: "",
        admin: { ...$.model.admin, busy: `grant:${channel}:${addMemberDeviceId}`, error: "", errorSticky: false }
      }).run(UpdateChannelGrant.make({ channel, deviceId: addMemberDeviceId, deviceLabel, mode: addMemberMode }))
    },
    AdminUpdatedEnrollmentName: ($, { value }) => {
      if ($.model.admin.draft?.kind !== "create-enrollment") return $.model
      return $.evolve({ admin: { ...$.model.admin, draft: { ...$.model.admin.draft, name: value } } })
    },
    AdminUpdatedEnrollmentUid: ($, { value }) => {
      if ($.model.admin.draft?.kind !== "create-enrollment") return $.model
      return $.evolve({ admin: { ...$.model.admin, draft: { ...$.model.admin.draft, uid: value } } })
    },
    AdminUpdatedEnrollmentTtl: ($, { seconds }) => {
      if ($.model.admin.draft?.kind !== "create-enrollment") return $.model
      return $.evolve({ admin: { ...$.model.admin, draft: { ...$.model.admin.draft, ttlSeconds: seconds } } })
    },
    AdminSubmittedCreateEnrollment: ($) => {
      const draft = $.model.admin.draft
      if (draft?.kind !== "create-enrollment" || $.model.admin.busy !== null) return $.model
      const name = draft.name.trim()
      if (!name) return $.model
      return $.evolve({
        toast: "",
        admin: { ...$.model.admin, busy: "create-enrollment", error: "", errorSticky: false }
      }).run(CreateAdminEnrollment.make({ name, uid: draft.uid.trim(), ttlSeconds: draft.ttlSeconds }))
    },
    AdminSucceededCreateEnrollment: ($, { created }) => $.evolve({
      toast: `Created enrollment grant ${created.name}.`,
      admin: {
        ...$.model.admin,
        busy: null,
        draft: null,
        selectedId: created.name,
        createdSecret: created,
        copiedSecret: false,
        error: "",
        errorSticky: false
      }
    }).run(DismissToast.make({})).run(LoadAdminData.make({ auditFilter: $.model.admin.auditFilter })),
    AdminCopiedSecret: ($, { secret }) => $.evolve({
      admin: { ...$.model.admin }
    }).run(CopyAdminSecret.make({ secret })),
    AdminCopySecretDone: ($, { ok }) => $.evolve({
      toast: ok ? "Copied enrollment secret to clipboard." : "Clipboard unavailable. Copy the secret manually.",
      admin: { ...$.model.admin, copiedSecret: ok }
    }).run(DismissToast.make({})),
    AdminDismissedSecret: ($) => $.evolve({
      admin: { ...$.model.admin, createdSecret: null, copiedSecret: false }
    }),
    AdminRequestedDisableEnrollment: ($, { name }) => $.evolve({
      admin: { ...$.model.admin, confirm: { kind: "disable-enrollment", name }, error: "", errorSticky: false }
    }),
    AdminChangedMissionChannel: ($, { channel }) => $.evolve({
      admin: { ...$.model.admin, missionChannelDraft: channel, error: "", errorSticky: false }
    }),
    AdminSubmittedMissionChannel: ($, { name, channel }) => {
      if ($.model.admin.busy !== null || !channel) return $.model
      return $.evolve({
        toast: "",
        admin: { ...$.model.admin, busy: `mission-channel:${name}`, error: "", errorSticky: false }
      }).run(UpdateMissionChannel.make({ name, channel }))
    },
    AdminCopiedHash: ($, { hash, label }) => $.evolve({
      admin: { ...$.model.admin }
    }).run(CopyAdminHash.make({ hash, label })),
    AdminCopyHashDone: ($, { hash, label, ok }) => $.evolve({
      toast: ok ? `Copied ${label} to clipboard.` : `Clipboard unavailable. Copy the ${label} manually.`,
      admin: { ...$.model.admin, copiedHash: ok ? hash : null }
    }).run(DismissToast.make({})),
    AdminUpdatedVideoDraft: ($, { field, value }) => {
      if ($.model.admin.draft?.kind !== "add-video") return $.model
      return $.evolve({ admin: { ...$.model.admin, draft: { ...$.model.admin.draft, [field]: value } } })
    },
    AdminToggledVideoDraftActive: ($, { active }) => {
      if ($.model.admin.draft?.kind !== "add-video") return $.model
      return $.evolve({ admin: { ...$.model.admin, draft: { ...$.model.admin.draft, active } } })
    },
    AdminSubmittedAddVideo: ($) => {
      const draft = $.model.admin.draft
      if (draft?.kind !== "add-video" || $.model.admin.busy !== null) return $.model
      const uid = draft.uid.trim()
      const alias = draft.alias.trim()
      const url = draft.url.trim()
      const channel = draft.channel.trim()
      if (!uid || !alias || !url || !channel) return $.model
      return $.evolve({
        toast: "",
        admin: { ...$.model.admin, busy: "add-video", error: "", errorSticky: false }
      }).run(SaveAdminVideo.make({ uid, alias, url, channel, active: draft.active }))
    },
    AdminSucceededAddVideo: ($, { uid, alias }) => $.evolve({
      toast: `Saved video feed ${alias}.`,
      admin: { ...$.model.admin, busy: null, draft: null, selectedId: uid, error: "", errorSticky: false }
    }).run(DismissToast.make({})).run(LoadAdminData.make({ auditFilter: $.model.admin.auditFilter })),
    AdminToggledVideoActive: ($, { uid, alias, active }) => {
      if ($.model.admin.busy !== null) return $.model
      return $.evolve({
        toast: "",
        admin: { ...$.model.admin, busy: `video-active:${uid}`, confirm: null, error: "", errorSticky: false }
      }).run(ToggleAdminVideoActive.make({ uid, alias, active }))
    },
    AdminRequestedDeleteVideo: ($, { uid, alias }) => $.evolve({
      admin: { ...$.model.admin, confirm: { kind: "delete-video", uid, alias }, error: "", errorSticky: false }
    }),
    AdminExportedHistory: ($, { format }) => {
      if ($.model.admin.busy !== null) return $.model
      return $.evolve({
        toast: "",
        admin: { ...$.model.admin, busy: `export-${format}`, error: "", errorSticky: false }
      }).run(ExportAdminHistory.make({ format }))
    },
    AdminExportHistoryDone: ($, { format, ok, error }) => {
      if (ok) {
        return $.evolve({
          toast: `Exported track history (${format === "kml" ? "KML" : "GeoJSON"}).`,
          admin: { ...$.model.admin, busy: null, error: "", errorSticky: false }
        }).run(DismissToast.make({}))
      }
      return $.evolve({
        admin: { ...$.model.admin, busy: null, error: error ?? "Track history export failed.", errorSticky: true }
      })
    },
    AdminRequestedPruneHistory: ($) => $.evolve({
      admin: { ...$.model.admin, confirm: { kind: "prune-history" }, error: "", errorSticky: false }
    }),
    AdminChangedAuditFilter: ($, { field, value }) => {
      const auditFilter = { ...$.model.admin.auditFilter, [field]: value }
      return $.evolve({
        admin: { ...$.model.admin, auditFilter, selectedId: null, loading: true, error: "", errorSticky: false }
      }).run(LoadAdminAudit.make({ auditFilter }))
    },
    AdminClearedAuditFilters: ($) => {
      const auditFilter = defaultAuditFilter
      return $.evolve({
        admin: { ...$.model.admin, auditFilter, query: "", selectedId: null, loading: true, error: "", errorSticky: false }
      }).run(LoadAdminAudit.make({ auditFilter }))
    },
    AdminConfirmedAction: ($) => {
      const confirm = $.model.admin.confirm
      if (!confirm || $.model.admin.busy !== null) return $.model
      if (confirm.kind === "disable-device") {
        return $.evolve({
          toast: "",
          admin: { ...$.model.admin, busy: `device-status:${confirm.id}`, error: "", errorSticky: false }
        }).run(UpdateDeviceStatus.make({ id: confirm.id, enabled: false, label: confirm.label }))
      }
      if (confirm.kind === "remove-grant") {
        return $.evolve({
          toast: "",
          admin: { ...$.model.admin, busy: `grant:${confirm.channel}:${confirm.deviceId}`, error: "", errorSticky: false }
        }).run(UpdateChannelGrant.make({
          channel: confirm.channel,
          deviceId: confirm.deviceId,
          deviceLabel: confirm.deviceLabel,
          mode: "none"
        }))
      }
      if (confirm.kind === "prune-history") {
        return $.evolve({
          toast: "",
          admin: { ...$.model.admin, busy: "prune-history", error: "", errorSticky: false }
        }).run(PruneAdminHistory.make({}))
      }
      if (confirm.kind === "delete-video") {
        return $.evolve({
          toast: "",
          admin: { ...$.model.admin, busy: `video-delete:${confirm.uid}`, error: "", errorSticky: false }
        }).run(DeleteAdminVideo.make({ uid: confirm.uid, alias: confirm.alias }))
      }
      return $.evolve({
        toast: "",
        admin: { ...$.model.admin, busy: `disable-enrollment:${confirm.name}`, error: "", errorSticky: false }
      }).run(DisableAdminEnrollment.make({ name: confirm.name }))
    },
    AdminCancelledConfirm: ($) => $.evolve({
      admin: { ...$.model.admin, confirm: null }
    }),
    AdminMutationSucceeded: ($, { toast }) => $.evolve({
      toast,
      admin: {
        ...$.model.admin,
        busy: null,
        confirm: null,
        addMemberDeviceId: "",
        missionChannelDraft: "",
        error: "",
        errorSticky: false
      }
    }).run(DismissToast.make({})).run(LoadAdminData.make({ auditFilter: $.model.admin.auditFilter })),
    AdminMutationFailed: ($, { reason }) => $.evolve({
      admin: { ...$.model.admin, busy: null, confirm: null, error: reason, errorSticky: true }
    })
  },
  subscriptions: () => [
    Subscription.make("snapshot", null, () => Stream.tick("1 second").pipe(
      Stream.mapEffect(() => Effect.promise(async () => {
        try {
          const response = await fetch("/map/api/tracks", { signal: AbortSignal.timeout(2000) })
          if (response.status === 401 || response.status === 403) {
            return Message.Received({ ...empty, status: "denied" as const })
          }
          return response.ok
            ? Message.Received({ ...readSnapshot(await response.json()), status: "live" as const })
            : Message.PollFailed()
        } catch {
          return Message.PollFailed()
        }
      }))
    )),
    Subscription.make("admin-refresh", null, () => Stream.tick("5 seconds").pipe(
      Stream.map(() => Message.AdminTick())
    )),
    Subscription.make("map-selected", null, () => Stream.fromEventListener<CustomEvent<Selection>>(window, "map-selected")
      .pipe(Stream.map(({ detail }) => Message.Selected(detail)))),
    Subscription.make("dismiss-menu", null, () => Stream.fromEventListener<KeyboardEvent>(window, "keydown")
      .pipe(Stream.filter(({ key }) => key === "Escape"), Stream.map(() => Message.DismissedMenu()))),
    Subscription.make("map-picked", null, () => Stream.fromEventListener<CustomEvent<{ latitude: number, longitude: number }>>(window, "map-picked")
      .pipe(Stream.map(({ detail }) => Message.PickedMapLocation(detail)))),
    Subscription.make("draft-moved", null, () => Stream.fromEventListener<CustomEvent<typeof Location.Type>>(window, "draft-moved")
      .pipe(Stream.map(({ detail }) => Message.MovedDraft(detail)))),
    Subscription.make("emergency-focused", null, () => Stream.fromEventListener<CustomEvent<typeof Location.Type>>(window, "emergency-focused")
      .pipe(Stream.map(({ detail }) => Message.FocusedEmergency(detail))))
  ],
  view: (h, model) => {
    const { sharing, selection, draft, panel } = model
    const emergencies = model.emergencies ?? []
    const visibleTracks = ordered(model.tracks.filter((t) => t.label.toLowerCase().includes(model.query.trim().toLowerCase())))
    const sharedPoints = [...(sharing?.points ?? [])].sort((a, b) => a.expiresAt - b.expiresAt)
    const track = selection?.panel === "tracks" && model.tracks.find(({ id }) => id === selection.id)
    const objects = [...sharing?.objects ?? []].sort((a, b) => a.expiresAt - b.expiresAt)
    const listed = panel === "objects" ? objects : sharedPoints
    const point = panel !== "tracks" && selection?.panel === panel && listed.find(({ uid }) => uid === selection.id)
    const sharedLabel = panel === "objects" ? "Shared objects" : "Shared points"
    const lapsed = model.tracks.filter((t) => !t.current).length
    const channels = sharing?.shareChannels ?? []
    const objectDraft = draft && draft.kind !== "spot" ? OBJECT_TYPES[draft.kind] : null
    const expiry = draft && draftExpiry(model.now, draft)
    const canShare = draft !== null && channels.includes(draft.channel)
    const placement = channels.length > 0 ? model.placement : null
    const pickerOpen = channels.length > 0 && model.menu === "spot"
    const objectPickerOpen = channels.length > 0 && model.menu === "objects"
    const layersOpen = model.menu === "layers"
    const exportOpen = Boolean(model.historyConfigured) && model.status === "live" && model.menu === "export"
    const layerName = model.basemap?.name ?? (model.tiles ? "Server imagery" : null)
    const withdrawing = model.withdrawing !== null
    const pending = model.sending ? "Sharing…" : withdrawing ? "Withdrawing…" : null
    const showPendingToast = pending && (model.sending ? !draft : !point || point.uid !== model.withdrawing)

    const inAdmin = model.workspace === "admin" && Boolean(model.isAdmin)

    return h.div.class("interface-frame", inAdmin && "admin-active").children(
      h.header.class("top-bar").children(
        h.div.class("brand").children(h.span.class("brand-mark").attr("aria-hidden", "true").children(h.span()), h.span("Rusty TAK")),
        model.isAdmin
          ? h.nav.class("workspace-nav").attr("aria-label", "Workspace").children(
            h.button.attr("aria-current", !inAdmin ? "page" : "false")
              .on("click", Message.SwitchedWorkspace({ workspace: "map" })).children("Map"),
            h.button.attr("aria-current", inAdmin ? "page" : "false")
              .on("click", Message.SwitchedWorkspace({ workspace: "admin" })).children("Admin")
          )
          : h.h1("Live map"),
        h.div.class("link-status", model.status).attr("role", "status").children(
          h.span.class("status-light"),
          model.status === "live" ? "Connected" : model.status === "denied" ? "Access denied" : "Reconnecting"
        )
      ),
      inAdmin && renderAdminWorkspace(
        h,
        model.admin,
        { timestamp, pendingLabel },
        {
          selectSection: (section) => Message.AdminSelectedSection({ section }),
          refresh: () => Message.AdminRefreshRequested(),
          search: (query) => Message.AdminSearched({ query }),
          selectItem: (id) => Message.AdminSelectedItem({ id }),
          openDraft: (draft) => Message.AdminOpenedDraft({ draft }),
          cancelDraft: () => Message.AdminCancelledDraft(),
          updateRegisterName: (value) => Message.AdminUpdatedRegisterName({ value }),
          updateRegisterCert: (value) => Message.AdminUpdatedRegisterCert({ value }),
          submitRegisterDevice: () => Message.AdminSubmittedRegisterDevice(),
          requestDisableDevice: (id, label) => Message.AdminRequestedDisableDevice({ id, label }),
          confirmAction: () => Message.AdminConfirmedAction(),
          cancelConfirm: () => Message.AdminCancelledConfirm(),
          enableDevice: (id, label) => Message.AdminEnabledDevice({ id, label }),
          updateChannelName: (value) => Message.AdminUpdatedChannelName({ value }),
          submitCreateChannel: () => Message.AdminSubmittedCreateChannel(),
          changeGrant: (channel, deviceId, deviceLabel, mode) =>
            Message.AdminChangedGrant({ channel, deviceId, deviceLabel, mode }),
          changeAddMemberDevice: (id) => Message.AdminChangedAddMemberDevice({ id }),
          changeAddMemberMode: (mode) => Message.AdminChangedAddMemberMode({ mode }),
          submitAddMember: (channel) => Message.AdminSubmittedAddMember({ channel }),
          updateEnrollmentName: (value) => Message.AdminUpdatedEnrollmentName({ value }),
          updateEnrollmentUid: (value) => Message.AdminUpdatedEnrollmentUid({ value }),
          updateEnrollmentTtl: (seconds) => Message.AdminUpdatedEnrollmentTtl({ seconds }),
          submitCreateEnrollment: () => Message.AdminSubmittedCreateEnrollment(),
          copySecret: (secret) => Message.AdminCopiedSecret({ secret }),
          dismissSecret: () => Message.AdminDismissedSecret(),
          requestDisableEnrollment: (name) => Message.AdminRequestedDisableEnrollment({ name }),
          changeMissionChannel: (channel) => Message.AdminChangedMissionChannel({ channel }),
          submitMissionChannel: (name, channel) => Message.AdminSubmittedMissionChannel({ name, channel }),
          copyHash: (hash, label) => Message.AdminCopiedHash({ hash, label }),
          updateVideoDraft: (field, value) => Message.AdminUpdatedVideoDraft({ field, value }),
          toggleVideoDraftActive: (active) => Message.AdminToggledVideoDraftActive({ active }),
          submitAddVideo: () => Message.AdminSubmittedAddVideo(),
          toggleVideoActive: (uid, alias, active) => Message.AdminToggledVideoActive({ uid, alias, active }),
          requestDeleteVideo: (uid, alias) => Message.AdminRequestedDeleteVideo({ uid, alias }),
          exportHistory: (format) => Message.AdminExportedHistory({ format }),
          requestPruneHistory: () => Message.AdminRequestedPruneHistory(),
          changeAuditFilter: (field, value) => Message.AdminChangedAuditFilter({ field, value }),
          clearAuditFilters: () => Message.AdminClearedAuditFilters()
        }
      ),
      !inAdmin && h.aside.class("workspace-rail", draft !== null && "draft-active").attr("aria-label", "Map items").children(
        !draft && h.nav.class("workspace-panels").attr("aria-label", "Browse map items").children(
          h.button.attr("aria-pressed", `${panel === "tracks"}`).on("click", Message.OpenedPanel({ panel: "tracks" }))
            .children("Tracks", h.span.class("panel-count").attr("aria-hidden", "true").children(String(model.tracks.length))),
          (sharing || panel === "points") && h.button.attr("aria-pressed", `${panel === "points"}`)
            .on("click", Message.OpenedPanel({ panel: "points" }))
            .children("Shared points", h.span.class("panel-count").attr("aria-hidden", "true").children(String(sharedPoints.length))),
          (sharing?.objects || panel === "objects") && h.button.attr("aria-pressed", `${panel === "objects"}`)
            .on("click", Message.OpenedPanel({ panel: "objects" }))
            .children("Shared objects", h.span.class("panel-count").attr("aria-hidden", "true").children(String(objects.length)))
        ),
        !draft && panel === "tracks" && h.div.class("rail-search").children(
          h.input.attr("type", "search").class("field").attr("placeholder", "Search tracks").attr("aria-label", "Search tracks")
            .value(model.query).on("input", ({ value }) => Message.Searched({ query: value }))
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
            track && trackDetails(h, track, model.now),
            lapsed > 0 && h.p.class("lapsed-summary").children(`${lapsed} without a current report`),
            h.div.class("item-list").children(
              visibleTracks.length === 0 && h.p.class("empty").children(model.tracks.length ? "No matching tracks" : "No visible tracks"),
              ...visibleTracks.map((track) => h.button
                .class("item-row", "track-row", !track.current && "aged")
                .attr("aria-pressed", `${selection?.panel === "tracks" && selection.id === track.id}`)
                .on("click", Message.Selected({ panel: "tracks", id: track.id }))
                .children(
                  h.span.class("item-symbol", "track-icon").attr("aria-hidden", "true").children(track.current ? "◆" : "◇"),
                  h.span.class("item-body").children(
                    h.strong(track.label),
                    track.current
                      ? h.small.class("coordinates").children(`${track.latitude.toFixed(4)}, ${track.longitude.toFixed(4)}`)
                      : h.small.class("last-report").children(h.span("No current report"), timestamp(h, track.updatedAt))
                  )
                ))
            )
          ),
          !draft && panel !== "tracks" && h.section.attr("aria-label", sharedLabel).children(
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
          )
        )
      ),
      !inAdmin && h.div.class("map-tools", (placement !== null || (draft !== null && draft.kind !== "spot")) && "placing").children(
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
                    h.span.class("coordinates").children(`${emergency.latitude.toFixed(4)}, ${emergency.longitude.toFixed(4)}`)
                  )
                ))
            )
          ),
        h.div.class("map-toolbar").attr("role", "group").attr("aria-label", "Map tools").children(
          channels.length > 0 && !draft && h.div.class("toolbar-group").children(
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
          sharing?.objects && channels.length > 0 && !draft && h.div.class("toolbar-group").children(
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
          h.div.class("toolbar-group").children(
            h.button.class("control").attr("aria-expanded", `${layersOpen}`)
              .on("click", Message.ClickedLayers()).children("Layers", h.span.class("chevron").attr("aria-hidden", "true")),
            layersOpen && h.section.class("toolbar-popover").attr("aria-label", "Map layers").children(
              h.h2("Basemap"),
              layerName
                ? h.label.class("layer-option").children(
                  h.input.attr("type", "checkbox").checked(model.imagery).on("change", Message.ToggledImagery()),
                  layerName
                )
                : h.p.class("empty").children("No basemap configured")
            )
          ),
          model.historyConfigured && model.status === "live" && !draft && h.div.class("toolbar-group").children(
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
          )
        ),
        placement !== null && h.div.class("map-instruction").children(
          h.span.attr("role", "status").children(
            `Click or tap the map to drop a ${spotName(placement).toLowerCase()} pin. Press Enter on the map to place it at the center.`),
          h.button.class("control", "quiet").on("click", Message.ClickedCancelShare()).children("Cancel")
        ),
        draft && h.p.class("map-instruction").children(draft.kind === "spot"
          ? "Drag the pin or use the arrow keys to adjust"
          : draft.kind === "location"
            ? "Click or tap to set the location. Press Enter on the map to use its center."
            : `Click or tap to add ${objectDraft?.vertices}. Press Enter on the map to add one at the center.`)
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

Effect.runFork(Layer.launch(BrowserHost.mount(Interface, {}, document.getElementById("interface")!)))
