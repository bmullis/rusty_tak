import { Command, Component, Subscription, UiSchema } from "@effect/ui"
import { BrowserHost, Html } from "@effect/ui/html"
import { Effect, Layer, Schema, Stream } from "effect"
import { LngLatBounds, Map as MapView, Marker, NavigationControl, ScaleControl, setWorkerUrl } from "maplibre-gl"
import "maplibre-gl/dist/maplibre-gl.css"
import workerUrl from "maplibre-gl/dist/maplibre-gl-worker.mjs?worker&url"
import "./style.css"

const Track = Schema.Struct({
  id: Schema.String, uid: Schema.String, label: Schema.String,
  latitude: Schema.Number, longitude: Schema.Number,
  updatedAt: Schema.Number, staleAt: Schema.Number, receivedAt: Schema.Number,
  current: Schema.Boolean
})
const Basemap = Schema.Struct({
  name: Schema.String, attribution: Schema.String, tiles: Schema.String,
  bounds: Schema.Array(Schema.Number), minzoom: Schema.Number, maxzoom: Schema.Number
})
const Snapshot = Schema.Struct({
  tiles: Schema.NullOr(Schema.String), basemap: Schema.NullOr(Basemap), tracks: Schema.Array(Track)
})
const Feed = Schema.Struct({ ...Snapshot.fields, status: Schema.Literals(["live", "denied", "offline"]) })
type Track = typeof Track.Type
type Basemap = typeof Basemap.Type
const readSnapshot = Schema.decodeUnknownSync(Snapshot)
const empty = { tiles: null, basemap: null, tracks: [] }

// Last reports sort first so a teammate who stopped reporting is visible without searching.
const ordered = (list: readonly Track[]) => [...list].sort((a, b) =>
  Number(a.current) - Number(b.current) || a.label.localeCompare(b.label) || a.id.localeCompare(b.id))
const clock = (seconds: number) => new Date(seconds * 1000).toLocaleTimeString([], { hour12: false })
const utc = (seconds: number) => new Date(seconds * 1000).toISOString().replace(".000Z", "Z")
function ago(seconds: number) {
  const elapsed = Math.max(0, Math.round(Date.now() / 1000 - seconds))
  if (elapsed < 90) return `${elapsed} s ago`
  if (elapsed < 90 * 60) return `${Math.round(elapsed / 60)} min ago`
  return `${(elapsed / 3600).toFixed(1)} h ago`
}
const markerName = (track: Track) =>
  `Select ${track.label} on map${track.current ? "" : ", no current report"}`
const initial = { ...empty, status: "offline" as const }

setWorkerUrl(workerUrl)
const map = new MapView({
  container: "map", center: [0, 20], zoom: 1.5, maxZoom: 19,
  renderWorldCopies: false,
  style: {
    version: 8,
    sources: {},
    layers: [
      { id: "background", type: "background", paint: { "background-color": "#24333a" } }
    ]
  }
})
map.addControl(new NavigationControl({ showCompass: true }), "top-right")
map.addControl(new ScaleControl({ unit: "metric" }), "bottom-left")
const markers = new globalThis.Map<string, Marker>()
let tracks: readonly Track[] = []
let imagery = true
let loaded = false
let requestedTiles: string | null = null
let appliedTiles: string | null = null
let requestedBasemap: Basemap | null = null
let appliedBasemap: string | null = null
let fitted = false
let framedBasemap = false

function fitTracks() {
  if (!tracks.length) return
  const bounds = new LngLatBounds()
  for (const track of tracks) bounds.extend([track.longitude, track.latitude])
  map.fitBounds(bounds, { padding: 96, maxZoom: 14, duration: 400 })
}

function setSelected(selectedId: string) {
  for (const [id, marker] of markers) marker.getElement().classList.toggle("selected", id === selectedId)
}

function renderTracks(next: readonly Track[], selection: string) {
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
      button.type = "button"
      const dot = document.createElement("span")
      dot.className = "marker-dot"
      const label = document.createElement("span")
      label.className = "marker-label"
      label.textContent = track.label
      button.append(dot, label)
      button.addEventListener("click", () => window.dispatchEvent(
        new CustomEvent("track-selected", { detail: track.id })
      ))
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
  if (!tracks.length) fitted = false
  setSelected(selection)
  if (tracks.length && !fitted) {
    fitted = true
    fitTracks()
  }
}

const Draw = Command.make("map/Draw", {
  args: { ...Snapshot.fields, selected: Schema.String }, mode: "switch"
}, (value) => Effect.sync(() => {
  requestedTiles = value.tiles
  requestedBasemap = value.basemap
  updateImagery()
  renderTracks(value.tracks, value.selected)
  return Component.noop
}))
const Focus = Command.make("map/Focus", { args: { id: Schema.String } },
  ({ id }) => Effect.sync(() => {
    setSelected(id)
    const track = tracks.find((t) => t.id === id)
    if (track) map.easeTo({ center: [track.longitude, track.latitude], duration: 340 })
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
    map.addLayer({ id: "basemap", type: "raster", source: "basemap" })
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
      map.addLayer({
        id: "imagery", type: "raster", source: "imagery",
        paint: { "raster-brightness-max": 0.76, "raster-saturation": -0.29 }
      })
    }
    appliedTiles = requestedTiles
  }
  if (appliedTiles) map.setLayoutProperty("imagery", "visibility", imagery ? "visible" : "none")
}
map.on("load", () => { loaded = true; updateImagery() })
const LayerStyle = Command.make("map/Imagery", { args: { enabled: Schema.Boolean } },
  ({ enabled }) => Effect.sync(() => {
    imagery = enabled
    updateImagery()
    return Component.noop
  }))

const Message = UiSchema.TaggedEnum({
  Received: Feed.fields, Searched: { query: Schema.String }, Selected: { id: Schema.String },
  Fitted: {}, ToggledImagery: {}
})

const Interface = Html.component({
  name: "MapWorkspace",
  model: Schema.Struct({ ...Feed.fields, query: Schema.String, selected: Schema.String, imagery: Schema.Boolean }),
  message: Message
}).make({
  init: () => ({ ...initial, query: "", selected: "", imagery: true }),
  update: {
    Received: ($, value) => {
      const selected = value.tracks.some((track) => track.id === $.model.selected) ? $.model.selected : ""
      return $.evolve({ tracks: value.tracks, tiles: value.tiles, basemap: value.basemap, status: value.status, selected }).run(
        Draw.make({ tracks: value.tracks, tiles: value.tiles, basemap: value.basemap, selected })
      )
    },
    Searched: ($, { query }) => $.evolve({ query }),
    Selected: ($, { id }) => $.evolve({ selected: id }).run(Focus.make({ id })),
    Fitted: ($) => $.run(Fit.make({})),
    ToggledImagery: ($) => {
      const enabled = !$.model.imagery
      return $.evolve({ imagery: enabled }).run(LayerStyle.make({ enabled }))
    }
  },
  subscriptions: () => [
    Subscription.make("snapshot", null, () => Stream.tick("1 second").pipe(
      Stream.mapEffect(() => Effect.promise(async () => {
        try {
          const response = await fetch("/map/api/tracks", { signal: AbortSignal.timeout(2000) })
          if (response.status === 401 || response.status === 403) {
            return { ...empty, status: "denied" as const }
          }
          return response.ok ? { ...readSnapshot(await response.json()), status: "live" as const } : initial
        } catch {
          return initial
        }
      })),
      Stream.map(Message.Received)
    )),
    Subscription.make("map-click", null, () => Stream.fromEventListener<CustomEvent<string>>(window, "track-selected")
      .pipe(Stream.map(({ detail }) => Message.Selected({ id: detail }))))
  ],
  view: (h, model) => {
    const filtered = ordered(model.tracks.filter((t) => t.label.toLowerCase().includes(model.query.trim().toLowerCase())))
    const selection = model.tracks.find((t) => t.id === model.selected)
    const lapsed = model.tracks.filter((t) => !t.current).length
    return h.div.class("interface-frame").children(
      h.header.class("top-bar").children(
        h.div.class("brand").children(h.span.class("brand-icon").children("⌖"), h.span("Rusty TAK")),
        h.h1("Live map"),
        h.div.class("link-status", model.status === "live" && "live").attr("role", "status").children(
          h.span.class("status-light"),
          model.status === "live" ? "Connected" : model.status === "denied" ? "Access denied" : "Reconnecting"
        )
      ),
      h.aside.class("track-panel").children(
        h.div.class("panel-heading").children(h.h2("Tracks"), h.span.class("track-count").children(String(model.tracks.length))),
        lapsed > 0 && h.p.class("lapsed-summary").children(
          `${lapsed} without a current report`),
        h.input.attr("type", "search").class("search").attr("placeholder", "Search tracks").attr("aria-label", "Search tracks")
          .value(model.query).on("input", ({ value }) => Message.Searched({ query: value })),
        h.div.class("track-list").children(
          filtered.length === 0 && h.p.class("empty").children(model.tracks.length ? "No matching tracks" : "No visible tracks"),
          ...filtered.map((track) => h.button
            .class("track-row", track.id === model.selected && "active", !track.current && "aged")
            .attr("aria-pressed", track.id === model.selected ? "true" : "false")
            .on("click", Message.Selected({ id: track.id }))
            .children(
              h.span.class("track-icon").children(track.current ? "◆" : "◇"),
              h.span.class("track-body").children(h.strong(track.label),
                h.small(track.current
                  ? `${track.latitude.toFixed(4)}, ${track.longitude.toFixed(4)}`
                  : `No current report · last ${clock(track.updatedAt)} (${ago(track.updatedAt)})`))
            ))
        ),
        selection && h.section.class("track-details").attr("aria-label", "Selected track").children(
          h.h3(selection.label),
          h.dl(
            h.div(h.dt("Status"), h.dd(selection.current ? "Current" : "No current report")),
            h.div(h.dt("Last report"), h.dd(`${clock(selection.updatedAt)} local (${ago(selection.updatedAt)})`)),
            h.div(h.dt("Reported (UTC)"), h.dd(utc(selection.updatedAt))),
            h.div(h.dt("CoT stale (UTC)"), h.dd(utc(selection.staleAt))),
            h.div(h.dt("Latitude"), h.dd(selection.latitude.toFixed(6))),
            h.div(h.dt("Longitude"), h.dd(selection.longitude.toFixed(6)))
          )
        )
      ),
      h.div.class("map-actions").children(
        h.button.on("click", Message.Fitted()).children("Fit tracks"),
        (model.tiles || model.basemap) && h.button.attr("aria-pressed", model.imagery ? "true" : "false").on("click", Message.ToggledImagery())
          .children(model.basemap
            ? (model.imagery ? "Hide basemap" : "Show basemap")
            : (model.imagery ? "Hide imagery" : "Show imagery"))
      )
    )
  }
})

Effect.runFork(Layer.launch(BrowserHost.mount(Interface, {}, document.getElementById("interface")!)))
