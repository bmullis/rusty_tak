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
const SharedPoint = Schema.Struct({
  uid: Schema.String, name: Schema.String, latitude: Schema.Number, longitude: Schema.Number,
  channel: Schema.String, createdAt: Schema.Number, expiresAt: Schema.Number,
  mine: Schema.Boolean, canWithdraw: Schema.Boolean
})
const Sharing = Schema.Struct({
  points: Schema.Array(SharedPoint), shareChannels: Schema.Array(Schema.String),
  minLifetime: Schema.Number, maxLifetime: Schema.Number
})
const Snapshot = Schema.Struct({
  tiles: Schema.NullOr(Schema.String), basemap: Schema.NullOr(Basemap), tracks: Schema.Array(Track),
  sharing: Schema.optional(Schema.NullOr(Sharing))
})
const Draft = Schema.Struct({
  name: Schema.String, latitude: Schema.String, longitude: Schema.String,
  channel: Schema.String, lifetime: Schema.Number
})
const Feed = Schema.Struct({ ...Snapshot.fields, status: Schema.Literals(["live", "denied", "offline"]) })
type Track = typeof Track.Type
type Basemap = typeof Basemap.Type
type SharedPoint = typeof SharedPoint.Type
type Draft = typeof Draft.Type
const readSnapshot = Schema.decodeUnknownSync(Snapshot)
const empty = { tiles: null, basemap: null, tracks: [], sharing: null }
// Expiry choices offered before sharing; the server accepts one minute to seven days.
const LIFETIMES = [
  [5 * 60, "5 minutes"], [15 * 60, "15 minutes"], [60 * 60, "1 hour"], [4 * 3600, "4 hours"],
  [12 * 3600, "12 hours"], [24 * 3600, "24 hours"], [7 * 86400, "7 days"]
] as const
const emptyDraft: Draft = { name: "", latitude: "", longitude: "", channel: "", lifetime: 60 * 60 }
// The expiry shown in the form is the one sent: whole seconds from the last poll's clock.
const draftExpiry = (now: number, draft: Draft) => Math.floor(now / 1000) + draft.lifetime
function parseDraft(draft: Draft) {
  const latitude = Number(draft.latitude), longitude = Number(draft.longitude)
  if (!draft.name.trim()) return "Name the point."
  if (draft.latitude.trim() === "" || !Number.isFinite(latitude) || Math.abs(latitude) > 90) return "Pick a location on the map or enter a latitude."
  if (draft.longitude.trim() === "" || !Number.isFinite(longitude) || Math.abs(longitude) > 180) return "Enter a valid longitude."
  if (!draft.channel) return "Choose one channel."
  return { latitude, longitude }
}
function until(seconds: number) {
  const remaining = Math.max(0, Math.round(seconds - Date.now() / 1000))
  if (remaining < 90) return `in ${remaining} s`
  if (remaining < 90 * 60) return `in ${Math.round(remaining / 60)} min`
  return `in ${(remaining / 3600).toFixed(1)} h`
}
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
const pointMarkers = new globalThis.Map<string, Marker>()
let draftMarker: Marker | null = null
map.on("click", (event) => window.dispatchEvent(new CustomEvent("map-picked", {
  detail: { latitude: event.lngLat.lat, longitude: event.lngLat.lng }
})))

function renderPoints(next: readonly SharedPoint[], draft: { latitude: number, longitude: number } | null) {
  points = next
  for (const [uid, marker] of pointMarkers) {
    if (!next.some((point) => point.uid === uid)) {
      marker.remove()
      pointMarkers.delete(uid)
    }
  }
  for (const point of next) {
    let marker = pointMarkers.get(point.uid)
    if (!marker) {
      const element = document.createElement("div")
      element.className = "point-marker"
      element.setAttribute("role", "img")
      const pin = document.createElement("span")
      pin.className = "point-pin"
      const label = document.createElement("span")
      label.className = "marker-label"
      element.append(pin, label)
      marker = new Marker({ element, anchor: "bottom" }).setLngLat([point.longitude, point.latitude]).addTo(map)
      pointMarkers.set(point.uid, marker)
    }
    marker.setLngLat([point.longitude, point.latitude])
    marker.getElement().setAttribute("aria-label", `Shared point ${point.name} on ${point.channel}`)
    const label = marker.getElement().querySelector(".marker-label")
    if (label) label.textContent = point.name
  }
  if (draft) {
    if (!draftMarker) {
      const element = document.createElement("div")
      element.className = "point-marker draft"
      element.setAttribute("aria-label", "New point location")
      element.append(Object.assign(document.createElement("span"), { className: "point-pin" }))
      draftMarker = new Marker({ element, anchor: "bottom" }).setLngLat([draft.longitude, draft.latitude]).addTo(map)
    }
    draftMarker.setLngLat([draft.longitude, draft.latitude])
  } else if (draftMarker) {
    draftMarker.remove()
    draftMarker = null
  }
}
let tracks: readonly Track[] = []
let points: readonly SharedPoint[] = []
let imagery = true
let loaded = false
let requestedTiles: string | null = null
let appliedTiles: string | null = null
let requestedBasemap: Basemap | null = null
let appliedBasemap: string | null = null
let fitted = false
let framedBasemap = false

function fitTracks() {
  if (!tracks.length && !points.length) return
  const bounds = new LngLatBounds()
  for (const track of tracks) bounds.extend([track.longitude, track.latitude])
  for (const point of points) bounds.extend([point.longitude, point.latitude])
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
  if (!tracks.length && !points.length) fitted = false
  setSelected(selection)
  if ((tracks.length || points.length) && !fitted) {
    fitted = true
    fitTracks()
  }
}

const Location = Schema.Struct({ latitude: Schema.Number, longitude: Schema.Number })
const Draw = Command.make("map/Draw", {
  args: {
    tiles: Snapshot.fields.tiles, basemap: Snapshot.fields.basemap, tracks: Snapshot.fields.tracks,
    points: Schema.Array(SharedPoint), draft: Schema.NullOr(Location), selected: Schema.String
  },
  mode: "switch"
}, (value) => Effect.sync(() => {
  requestedTiles = value.tiles
  requestedBasemap = value.basemap
  updateImagery()
  renderPoints(value.points, value.draft)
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
  Fitted: {}, ToggledImagery: {},
  ClickedSharePoint: {}, ClickedCancelShare: {}, PickedMapLocation: Location.fields,
  UpdatedPointName: { value: Schema.String }, UpdatedLatitude: { value: Schema.String },
  UpdatedLongitude: { value: Schema.String }, ChangedChannel: { value: Schema.String },
  ChangedLifetime: { value: Schema.String }, SubmittedPoint: {},
  SucceededCreatePoint: { name: Schema.String, channel: Schema.String },
  FailedCreatePoint: { reason: Schema.String },
  ClickedWithdraw: { uid: Schema.String, name: Schema.String },
  SucceededWithdrawPoint: { name: Schema.String }, FailedWithdrawPoint: { reason: Schema.String }
})
const CreatePoint = Command.make("map/CreatePoint", {
  args: {
    name: Schema.String, latitude: Schema.Number, longitude: Schema.Number,
    channel: Schema.String, expiresAt: Schema.Number
  }
}, (point) => Effect.promise(() => postJson("/map/api/points", point)).pipe(Effect.map((reason) =>
  reason === null
    ? Message.SucceededCreatePoint({ name: point.name, channel: point.channel })
    : Message.FailedCreatePoint({ reason }))))
const WithdrawPoint = Command.make("map/WithdrawPoint", {
  args: { uid: Schema.String, name: Schema.String }
}, ({ uid, name }) => Effect.promise(() => postJson(`/map/api/points/${encodeURIComponent(uid)}/withdraw`, {}))
  .pipe(Effect.map((reason) => reason === null
    ? Message.SucceededWithdrawPoint({ name })
    : Message.FailedWithdrawPoint({ reason }))))
const draftLocation = (draft: Draft | null) => {
  if (!draft) return null
  const latitude = Number(draft.latitude), longitude = Number(draft.longitude)
  return draft.latitude.trim() && draft.longitude.trim() && Number.isFinite(latitude) && Number.isFinite(longitude)
    && Math.abs(latitude) <= 90 && Math.abs(longitude) <= 180 ? { latitude, longitude } : null
}

const Interface = Html.component({
  name: "MapWorkspace",
  model: Schema.Struct({
    ...Feed.fields, query: Schema.String, selected: Schema.String, imagery: Schema.Boolean,
    now: Schema.Number, draft: Schema.NullOr(Draft), sending: Schema.Boolean, notice: Schema.String
  }),
  message: Message
}).make({
  init: () => ({ ...initial, query: "", selected: "", imagery: true, now: Date.now(), draft: null, sending: false, notice: "" }),
  update: {
    Received: ($, value) => {
      const selected = value.tracks.some((track) => track.id === $.model.selected) ? $.model.selected : ""
      const sharing = value.sharing ?? null
      return $.evolve({ tracks: value.tracks, tiles: value.tiles, basemap: value.basemap, sharing, status: value.status, selected, now: Date.now() }).run(
        Draw.make({
          tracks: value.tracks, tiles: value.tiles, basemap: value.basemap, selected,
          points: sharing?.points ?? [], draft: draftLocation($.model.draft)
        })
      )
    },
    ClickedSharePoint: ($) => $.evolve({ draft: emptyDraft, notice: "", now: Date.now() }),
    ClickedCancelShare: ($) => $.evolve({ draft: null }),
    PickedMapLocation: ($, { latitude, longitude }) => $.model.draft === null ? $.model : $.evolve({
      draft: { ...$.model.draft, latitude: latitude.toFixed(6), longitude: longitude.toFixed(6) }
    }),
    UpdatedPointName: ($, { value }) => $.model.draft === null ? $.model : $.evolve({ draft: { ...$.model.draft, name: value } }),
    UpdatedLatitude: ($, { value }) => $.model.draft === null ? $.model : $.evolve({ draft: { ...$.model.draft, latitude: value } }),
    UpdatedLongitude: ($, { value }) => $.model.draft === null ? $.model : $.evolve({ draft: { ...$.model.draft, longitude: value } }),
    ChangedChannel: ($, { value }) => $.model.draft === null ? $.model : $.evolve({ draft: { ...$.model.draft, channel: value } }),
    ChangedLifetime: ($, { value }) => $.model.draft === null ? $.model : $.evolve({ draft: { ...$.model.draft, lifetime: Number(value) } }),
    SubmittedPoint: ($) => {
      const draft = $.model.draft
      if (draft === null || $.model.sending) return $.model
      const parsed = parseDraft(draft)
      if (typeof parsed === "string") return $.evolve({ notice: parsed })
      return $.evolve({ sending: true, notice: "" }).run(CreatePoint.make({
        name: draft.name.trim(), channel: draft.channel, ...parsed, expiresAt: draftExpiry($.model.now, draft)
      }))
    },
    SucceededCreatePoint: ($, { name, channel }) => $.evolve({ sending: false, draft: null, notice: `Shared ${name} on ${channel}.` }),
    FailedCreatePoint: ($, { reason }) => $.evolve({ sending: false, notice: reason }),
    ClickedWithdraw: ($, { uid, name }) => $.evolve({ notice: "" }).run(WithdrawPoint.make({ uid, name })),
    SucceededWithdrawPoint: ($, { name }) => $.evolve({ notice: `Withdrew ${name}.` }),
    FailedWithdrawPoint: ($, { reason }) => $.evolve({ notice: reason }),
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
      .pipe(Stream.map(({ detail }) => Message.Selected({ id: detail })))),
    Subscription.make("map-picked", null, () => Stream.fromEventListener<CustomEvent<{ latitude: number, longitude: number }>>(window, "map-picked")
      .pipe(Stream.map(({ detail }) => Message.PickedMapLocation(detail))))
  ],
  view: (h, model) => {
    const filtered = ordered(model.tracks.filter((t) => t.label.toLowerCase().includes(model.query.trim().toLowerCase())))
    const selection = model.tracks.find((t) => t.id === model.selected)
    const lapsed = model.tracks.filter((t) => !t.current).length
    const sharing = model.sharing ?? null
    const draft = model.draft
    const expiry = draft && draftExpiry(model.now, draft)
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
        ),
        sharing && h.section.class("shared-points").attr("aria-label", "Shared points").children(
          h.div.class("panel-heading").children(h.h2("Shared points"),
            h.span.class("track-count").children(String(sharing.points.length))),
          model.notice && h.p.class("point-notice").attr("role", "status").children(model.notice),
          ...[...sharing.points].sort((a, b) => a.expiresAt - b.expiresAt).map((point) =>
            h.div.class("point-row").attr("data-uid", point.uid).children(
              h.span.class("point-icon").children("▼"),
              h.span.class("track-body").children(
                h.strong(point.name),
                h.small(`${point.latitude.toFixed(5)}, ${point.longitude.toFixed(5)} · ${point.channel}`),
                h.small(`Expires ${clock(point.expiresAt)} (${until(point.expiresAt)}) · ${utc(point.expiresAt)}`),
                point.mine && !point.canWithdraw && h.small.class("point-locked")
                  .children(`Send access to ${point.channel} is needed to withdraw`)
              ),
              point.canWithdraw && h.button.class("withdraw").attr("type", "button")
                .attr("aria-label", `Withdraw ${point.name}`)
                .on("click", Message.ClickedWithdraw({ uid: point.uid, name: point.name })).children("Withdraw")
            )),
          sharing.points.length === 0 && h.p.class("empty").children("No active shared points"),
          draft === null
            ? h.button.class("share-open").attr("type", "button").on("click", Message.ClickedSharePoint())
              .children("Share a point")
            : h.form.class("share-form").attr("aria-label", "Share a point").on("submit", Message.SubmittedPoint()).children(
              h.p.class("share-hint").children("Click the map to place the point, or enter coordinates."),
              h.label.children("Name", h.input.attr("name", "name").attr("maxlength", "64").value(draft.name)
                .on("input", ({ value }) => Message.UpdatedPointName({ value }))),
              h.div.class("share-coordinates").children(
                h.label.children("Latitude", h.input.attr("name", "latitude").attr("inputmode", "decimal").value(draft.latitude)
                  .on("input", ({ value }) => Message.UpdatedLatitude({ value }))),
                h.label.children("Longitude", h.input.attr("name", "longitude").attr("inputmode", "decimal").value(draft.longitude)
                  .on("input", ({ value }) => Message.UpdatedLongitude({ value })))
              ),
              h.label.children("Channel",
                h.select.attr("name", "channel").on("change", ({ value }) => Message.ChangedChannel({ value })).children(
                  h.option.attr("value", "").selected(draft.channel === "").children(
                    sharing.shareChannels.length ? "Choose one channel" : "No channel with send access"),
                  ...sharing.shareChannels.map((channel) =>
                    h.option.attr("value", channel).selected(draft.channel === channel).children(channel))
                )),
              h.label.children("Expires after",
                h.select.attr("name", "lifetime").on("change", ({ value }) => Message.ChangedLifetime({ value })).children(
                  ...LIFETIMES.map(([seconds, label]) =>
                    h.option.attr("value", String(seconds)).selected(draft.lifetime === seconds).children(label))
                )),
              expiry !== null && h.p.class("share-expiry").attr("aria-label", "Expiry").children(
                `Expires ${clock(expiry)} local · ${utc(expiry)}`),
              h.div.class("share-actions").children(
                h.button.attr("type", "submit").class("share-submit").disabled(model.sending || !draft.channel)
                  .children(draft.channel ? `Share to ${draft.channel}` : "Share"),
                h.button.attr("type", "button").on("click", Message.ClickedCancelShare()).children("Cancel")
              )
            )
        )
      ),
      h.div.class("map-actions").children(
        h.button.on("click", Message.Fitted()).children("Fit to map items"),
        (model.tiles || model.basemap) && h.button.attr("aria-pressed", model.imagery ? "true" : "false").on("click", Message.ToggledImagery())
          .children(model.basemap
            ? (model.imagery ? "Hide basemap" : "Show basemap")
            : (model.imagery ? "Hide imagery" : "Show imagery"))
      )
    )
  }
})

Effect.runFork(Layer.launch(BrowserHost.mount(Interface, {}, document.getElementById("interface")!)))
