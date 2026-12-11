import { Command, Component, Subscription, UiSchema } from "@effect/ui"
import { BrowserHost, Html } from "@effect/ui/html"
import { Effect, Layer, Schema, Stream } from "effect"
import { LngLatBounds, Map as MapView, Marker, NavigationControl, ScaleControl } from "maplibre-gl"
import "maplibre-gl/dist/maplibre-gl.css"
import "./style.css"

const Track = Schema.Struct({
  uid: Schema.String, label: Schema.String,
  latitude: Schema.Number, longitude: Schema.Number,
  updatedAt: Schema.Number, expiresAt: Schema.Number
})
const Snapshot = Schema.Struct({ connected: Schema.Boolean, tracks: Schema.Array(Track) })
type Track = typeof Track.Type
const readSnapshot = Schema.decodeUnknownSync(Snapshot)
const empty = { connected: false, tracks: [] }

const map = new MapView({
  container: "map", center: [-109.994, 35.002], zoom: 13, maxZoom: 17,
  renderWorldCopies: false,
  style: {
    version: 8,
    sources: {
      imagery: {
        type: "raster", tileSize: 256, maxzoom: 16,
        tiles: ["https://basemap.nationalmap.gov/arcgis/rest/services/USGSImageryOnly/MapServer/tile/{z}/{y}/{x}"],
        attribution: "Imagery © USGS The National Map"
      }
    },
    layers: [
      { id: "background", type: "background", paint: { "background-color": "#24333a" } },
      { id: "imagery", type: "raster", source: "imagery", paint: {
        "raster-brightness-max": 0.76, "raster-saturation": -0.29, "raster-contrast": 0.1
      } }
    ]
  }
})
map.addControl(new NavigationControl({ showCompass: true }), "top-right")
map.addControl(new ScaleControl({ unit: "metric" }), "bottom-left")
const markers = new globalThis.Map<string, Marker>()
let tracks: readonly Track[] = []
let imagery = true
let fitted = false

function fitTracks() {
  if (!tracks.length) return
  const bounds = new LngLatBounds()
  for (const track of tracks) bounds.extend([track.longitude, track.latitude])
  map.fitBounds(bounds, { padding: 96, maxZoom: 14, duration: 400 })
}

function setSelected(uid: string) {
  for (const [id, marker] of markers) marker.getElement().classList.toggle("selected", id === uid)
}

function renderTracks(next: readonly Track[], selection: string) {
  tracks = next
  for (const [uid, marker] of markers) {
    if (!next.some((track) => track.uid === uid)) {
      marker.remove()
      markers.delete(uid)
    }
  }
  for (const track of next) {
    let marker = markers.get(track.uid)
    if (!marker) {
      const button = document.createElement("button")
      button.className = "track-marker"
      button.setAttribute("aria-label", `Select ${track.label} on map`)
      button.type = "button"
      const dot = document.createElement("span")
      dot.className = "marker-dot"
      const label = document.createElement("span")
      label.className = "marker-label"
      label.textContent = track.label
      button.append(dot, label)
      button.addEventListener("click", () => window.dispatchEvent(
        new CustomEvent("track-selected", { detail: track.uid })
      ))
      marker = new Marker({ element: button, anchor: "center" }).setLngLat([track.longitude, track.latitude]).addTo(map)
      markers.set(track.uid, marker)
    } else {
      marker.setLngLat([track.longitude, track.latitude])
    }
  }
  setSelected(selection)
  if (tracks.length && !fitted) {
    fitted = true
    fitTracks()
  }
}

const Draw = Command.make("map/Draw", { args: { tracks: Schema.Array(Track), selected: Schema.String }, mode: "switch" },
  (value) => Effect.sync(() => { renderTracks(value.tracks, value.selected); return Component.noop }))
const Focus = Command.make("map/Focus", { args: { uid: Schema.String } },
  ({ uid }) => Effect.sync(() => {
    setSelected(uid)
    const track = tracks.find((t) => t.uid === uid)
    if (track) map.easeTo({ center: [track.longitude, track.latitude], duration: 340 })
    return Component.noop
  }))
const Fit = Command.make("map/Fit", { args: {} },
  () => Effect.sync(() => { fitTracks(); return Component.noop }))
function updateImagery() {
  if (map.getLayer("imagery")) map.setLayoutProperty("imagery", "visibility", imagery ? "visible" : "none")
}
map.on("load", updateImagery)
const LayerStyle = Command.make("map/Imagery", { args: { enabled: Schema.Boolean } },
  ({ enabled }) => Effect.sync(() => {
    imagery = enabled
    updateImagery()
    return Component.noop
  }))

const Message = UiSchema.TaggedEnum({
  Received: Snapshot.fields, Searched: { query: Schema.String }, Selected: { uid: Schema.String },
  Fitted: {}, ToggledImagery: {}
})

const Interface = Html.component({
  name: "MapWorkspace",
  model: Schema.Struct({ ...Snapshot.fields, query: Schema.String, selected: Schema.String, imagery: Schema.Boolean }),
  message: Message
}).make({
  init: () => ({ ...empty, query: "", selected: "", imagery: true }),
  update: {
    Received: ($, value) => {
      const selected = value.tracks.some((track) => track.uid === $.model.selected) ? $.model.selected : ""
      return $.evolve({ connected: value.connected, tracks: value.tracks, selected }).run(
        Draw.make({ tracks: value.tracks, selected })
      )
    },
    Searched: ($, { query }) => $.evolve({ query }),
    Selected: ($, { uid }) => $.evolve({ selected: uid }).run(Focus.make({ uid })),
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
          const response = await fetch("/api/tracks", { signal: AbortSignal.timeout(2000) })
          return response.ok ? readSnapshot(await response.json()) : empty
        } catch {
          return empty
        }
      })),
      Stream.map(Message.Received)
    )),
    Subscription.make("map-click", null, () => Stream.fromEventListener<CustomEvent<string>>(window, "track-selected")
      .pipe(Stream.map(({ detail }) => Message.Selected({ uid: detail }))))
  ],
  view: (h, model) => {
    const filtered = model.tracks.filter((t) => t.label.toLowerCase().includes(model.query.trim().toLowerCase()))
    const selection = model.tracks.find((t) => t.uid === model.selected)
    return h.div.class("interface-frame").children(
      h.header.class("top-bar").children(
        h.div.class("brand").children(h.span.class("brand-icon").children("⌖"), h.span("Rusty TAK")),
        h.h1("Live map"),
        h.div.class("link-status", model.connected && "live").children(
          h.span.class("status-light"), model.connected ? "Sandbox connected" : "Reconnecting"
        )
      ),
      h.aside.class("track-panel").children(
        h.div.class("panel-heading").children(h.h2("Tracks"), h.span.class("track-count").children(String(model.tracks.length))),
        h.input.attr("type", "search").class("search").attr("placeholder", "Search tracks").attr("aria-label", "Search tracks")
          .value(model.query).on("input", ({ value }) => Message.Searched({ query: value })),
        h.div.class("track-list").children(
          filtered.length === 0 && h.p.class("empty").children(model.tracks.length ? "No matching tracks" : "Waiting for sandbox events"),
          ...filtered.map((track) => h.button
            .class("track-row", track.uid === model.selected && "active")
            .attr("aria-pressed", track.uid === model.selected ? "true" : "false")
            .on("click", Message.Selected({ uid: track.uid }))
            .children(
              h.span.class("track-icon").children("◆"),
              h.span.class("track-body").children(h.strong(track.label),
                h.small(`${track.latitude.toFixed(4)}, ${track.longitude.toFixed(4)}`))
            ))
        ),
        selection && h.section.class("track-details").children(
          h.h3(selection.label),
          h.dl(
            h.div(h.dt("Latitude"), h.dd(selection.latitude.toFixed(6))),
            h.div(h.dt("Longitude"), h.dd(selection.longitude.toFixed(6))),
            h.div(h.dt("Last update"), h.dd(new Date(selection.updatedAt * 1000)
              .toLocaleTimeString([], { hour12: false }) + " local"))
          )
        )
      ),
      h.div.class("map-actions").children(
        h.button.on("click", Message.Fitted()).children("Fit tracks"),
        h.button.attr("aria-pressed", model.imagery ? "true" : "false").on("click", Message.ToggledImagery())
          .children(model.imagery ? "Hide imagery" : "Show imagery")
      )
    )
  }
})

Effect.runFork(Layer.launch(BrowserHost.mount(Interface, {}, document.getElementById("interface")!)))
