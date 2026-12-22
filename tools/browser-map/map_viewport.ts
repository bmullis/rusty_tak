import {
  LngLatBounds,
  Map as MapView,
  Marker,
  NavigationControl,
  ScaleControl,
  setWorkerUrl
} from "maplibre-gl"
import type { ExpressionSpecification, GeoJSONSource } from "maplibre-gl"
import {
  AFFILIATION_COLORS,
  classifyCotAffiliation,
  classifyCotDomain,
  describeCotSymbol,
  getCotSymbolRenderer,
  renderCotSymbol
} from "./cot_symbol.ts"
import {
  buildGeofenceGeoJson,
  polygonCentroid
} from "./geofence.ts"
import type { GeofenceRuleLike } from "./geofence.ts"
import {
  buildRangeRingPolygon,
  destinationPoint,
  formatRangeRadius
} from "./mgrs.ts"
import type { PlaybackTrailFeature } from "./playback.ts"
import {
  hasMovingHeading,
  normalizeCourseDeg,
  renderHeadingIndicator
} from "./telemetry.ts"

export type MapFeatureCollection = Extract<Parameters<GeoJSONSource["setData"]>[0], { type: "FeatureCollection" }>
export type MapFeature = MapFeatureCollection["features"][number]

export interface MapLocation {
  readonly latitude: number
  readonly longitude: number
}

export type MapObjectKind = "polygon" | "route" | "location"

export interface MapGeometry {
  readonly kind: MapObjectKind
  readonly vertices: readonly MapLocation[]
}

export interface MapTrack {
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

export interface MapEmergency {
  readonly uid: string
  readonly channel: string
  readonly callsign: string
  readonly emergencyType: string
  readonly cotType: string
  readonly latitude: number
  readonly longitude: number
  readonly activatedAt: number
  readonly expiresAt: number
}

export interface MapSharedPoint {
  readonly uid: string
  readonly name: string
  readonly latitude: number
  readonly longitude: number
  readonly channel: string
  readonly createdAt: number
  readonly expiresAt: number
  readonly color?: number | undefined
  readonly geometry?: MapGeometry | undefined
  readonly mine: boolean
  readonly canWithdraw: boolean
}

export interface MapBasemap {
  readonly name: string
  readonly attribution: string
  readonly tiles: string
  readonly bounds: readonly number[]
  readonly minzoom: number
  readonly maxzoom: number
  readonly format?: string | undefined
  readonly tileType?: string | undefined
  readonly source?: string | undefined
  readonly center?: readonly number[] | null | undefined
  readonly description?: string | null | undefined
}

export type MapDraft =
  | {
    readonly kind: "spot"
    readonly latitude: number
    readonly longitude: number
    readonly name: string
    readonly color: number
    readonly channel: string
    readonly lifetime: number
  }
  | {
    readonly kind: MapObjectKind
    readonly vertices: readonly MapLocation[]
    readonly name: string
    readonly channel: string
    readonly lifetime: number
  }

export interface MapSelection {
  readonly panel: "tracks" | "watchlist" | "geofences" | "points" | "objects" | "chat" | "videos"
  readonly id: string
}

export interface MapCursorPosition {
  readonly latitude: number
  readonly longitude: number
  readonly source: "cursor" | "center"
}

export interface MapTocAnchor {
  readonly latitude: number
  readonly longitude: number
  readonly label: string
}

export type MapGeofenceVertex = readonly [number, number]

export interface MapGeofenceRule extends GeofenceRuleLike {
  readonly id: number
  readonly name: string
  readonly channel: string
  readonly enabled: boolean
  readonly vertices: ReadonlyArray<MapGeofenceVertex>
}

export interface MapInteractionFlags {
  readonly placingPoint: boolean
  readonly hasGeometryDraft: boolean
  readonly rulerActive: boolean
  readonly ringsPlacing: boolean
  readonly tocAnchorPlacing: boolean
  readonly geofenceDraftActive: boolean
}

export interface MapViewportEvents {
  readonly onPickedLocation?: (location: MapLocation) => void
  readonly onSelected?: (selection: MapSelection) => void
  readonly onDraftMoved?: (location: MapLocation) => void
  readonly onCursorMoved?: (cursor: MapCursorPosition) => void
  readonly onEmergencyFocused?: (detail: { readonly key: string; readonly latitude: number; readonly longitude: number }) => void
}

export interface MapViewportProjection {
  readonly tiles?: string | null
  readonly basemap?: MapBasemap | null
  readonly imagery?: boolean
  readonly tracks?: readonly MapTrack[]
  readonly emergencies?: readonly MapEmergency[]
  readonly points?: readonly MapSharedPoint[]
  readonly selection?: MapSelection | null
  readonly draft?: MapDraft | null
  readonly placingPoint?: boolean
  readonly ruler?: {
    readonly points: readonly MapLocation[]
    readonly active: boolean
  }
  readonly rings?: {
    readonly center: MapLocation | null
    readonly radii: readonly number[]
    readonly placing: boolean
  }
  readonly tocAnchor?: {
    readonly anchor: MapTocAnchor | null
    readonly placing: boolean
  }
  readonly geofences?: {
    readonly rules: readonly MapGeofenceRule[]
    readonly breachedRuleIds: readonly number[]
    readonly draftVertices: readonly MapGeofenceVertex[] | null
  }
  readonly trails?: readonly PlaybackTrailFeature[]
}

export interface IdDiff {
  readonly added: readonly string[]
  readonly updated: readonly string[]
  readonly removed: readonly string[]
}

export interface RingLabelProjection {
  readonly latitude: number
  readonly longitude: number
  readonly text: string
}

export interface GeofenceLabelProjection {
  readonly id: number
  readonly latitude: number
  readonly longitude: number
  readonly text: string
  readonly enabled: boolean
  readonly breached: boolean
}

export interface BasemapPlan {
  readonly key: string | null
  readonly isVector: boolean
  readonly rasterSource?: {
    readonly tiles: readonly string[]
    readonly bounds: [number, number, number, number]
    readonly minzoom: number
    readonly maxzoom: number
    readonly attribution: string
  }
  readonly initialCamera?:
    | { readonly kind: "jump"; readonly center: [number, number]; readonly zoom: number }
    | { readonly kind: "fit"; readonly bounds: [[number, number], [number, number]] }
}

const SPOT_CLASSES: ReadonlyArray<readonly [number, string]> = [
  [-65536, "spot-red"],
  [-16776961, "spot-blue"],
  [-16711936, "spot-green"],
  [-256, "spot-yellow"],
  [-1, "spot-white"]
]

const OBJECT_LABELS: Record<MapObjectKind, string> = {
  polygon: "Polygon",
  route: "Route",
  location: "Location"
}

function spotClassForColor(color: number | undefined): string {
  const target = color ?? -65536
  for (const [code, cls] of SPOT_CLASSES) {
    if (code === target) return cls
  }
  return "spot-red"
}

function mapPosition({ longitude, latitude }: MapLocation): [number, number] {
  return [longitude, latitude]
}

export function isVectorBasemap(basemap: MapBasemap | null | undefined): boolean {
  return basemap?.tileType === "vector" || basemap?.format === "pbf"
}

export function clampMercatorLat(lat: number): number {
  return Math.max(-85.051129, Math.min(85.051129, lat))
}

export function emergencyOverlayKey(emergency: Pick<MapEmergency, "channel" | "uid">): string {
  return `${emergency.channel}:${emergency.uid}`
}

export function shouldPickObjectFeature(flags: MapInteractionFlags): boolean {
  return (
    !flags.placingPoint
    && !flags.hasGeometryDraft
    && !flags.rulerActive
    && !flags.ringsPlacing
    && !flags.tocAnchorPlacing
    && !flags.geofenceDraftActive
  )
}

export function diffKeyedIds(
  previousIds: Iterable<string>,
  nextIds: readonly string[]
): IdDiff {
  const prevSet = new Set(previousIds)
  const nextSet = new Set(nextIds)
  const removed: string[] = []
  for (const id of prevSet) {
    if (!nextSet.has(id)) removed.push(id)
  }
  const added: string[] = []
  const updated: string[] = []
  for (const id of nextIds) {
    if (prevSet.has(id)) updated.push(id)
    else added.push(id)
  }
  return { added, updated, removed }
}

export function computeTrackSymbolKey(
  track: Pick<MapTrack, "cotType" | "current">,
  selected: boolean
): string {
  return `${track.cotType ?? ""}|${!track.current}|${selected}`
}

export function computeTrackHeadingProjection(
  track: Pick<MapTrack, "cotType" | "current" | "speedMps" | "courseDeg">
): {
  readonly key: string
  readonly courseDeg: number | null
  readonly color: string
  readonly stale: boolean
} {
  const moving = hasMovingHeading(track.speedMps, track.courseDeg)
  const courseDeg = moving ? normalizeCourseDeg(track.courseDeg) : null
  const affiliation = classifyCotAffiliation(track.cotType ?? "")
  const stale = !track.current
  const key = courseDeg !== null ? `${Math.round(courseDeg * 10) / 10}|${affiliation}|${stale}` : ""
  return {
    key,
    courseDeg,
    color: AFFILIATION_COLORS[affiliation],
    stale
  }
}

export function buildObjectsFeatureCollection(
  points: readonly MapSharedPoint[],
  geometryDraft: MapGeometry | null,
  selectedObjectUid: string | null
): { readonly data: MapFeatureCollection; readonly key: string } {
  const features: MapFeature[] = []
  function add(geometry: MapGeometry, uid: string, draft: boolean) {
    const coordinates = geometry.vertices.map(mapPosition)
    const properties = { uid, draft, kind: geometry.kind, selected: uid === selectedObjectUid }
    if (geometry.kind === "polygon" && coordinates.length >= 3) {
      features.push({
        type: "Feature",
        properties,
        geometry: {
          type: "Polygon",
          coordinates: [[...coordinates, coordinates[0]]]
        }
      })
    } else if (coordinates.length >= 2) {
      features.push({
        type: "Feature",
        properties,
        geometry: { type: "LineString", coordinates }
      })
    }
    if (draft || geometry.kind === "route") {
      for (const coordinate of coordinates) {
        features.push({
          type: "Feature",
          properties,
          geometry: { type: "Point", coordinates: coordinate }
        })
      }
    }
  }
  for (const point of points) {
    if (point.geometry) add(point.geometry, point.uid, false)
  }
  if (geometryDraft) add(geometryDraft, "", true)
  const data: MapFeatureCollection = { type: "FeatureCollection", features }
  return { data, key: JSON.stringify(data) }
}

export function buildRulerFeatureCollection(
  points: readonly MapLocation[]
): { readonly data: MapFeatureCollection; readonly key: string } {
  const features: MapFeature[] = []
  const coordinates = points.map(mapPosition)
  if (coordinates.length >= 2) {
    features.push({
      type: "Feature",
      properties: { role: "line" },
      geometry: { type: "LineString", coordinates }
    })
  }
  for (let i = 0; i < coordinates.length; i += 1) {
    features.push({
      type: "Feature",
      properties: { index: i },
      geometry: { type: "Point", coordinates: coordinates[i] }
    })
  }
  const data: MapFeatureCollection = { type: "FeatureCollection", features }
  return { data, key: JSON.stringify(data) }
}

export function buildRingsProjection(
  center: MapLocation | null,
  radii: readonly number[]
): {
  readonly data: MapFeatureCollection
  readonly key: string
  readonly labels: readonly RingLabelProjection[]
  readonly count: number
} {
  const features: MapFeature[] = []
  const labels: RingLabelProjection[] = []
  if (center && radii.length > 0) {
    features.push({
      type: "Feature",
      properties: { role: "center" },
      geometry: { type: "Point", coordinates: [center.longitude, center.latitude] }
    })
    for (const radius of radii) {
      const ring = buildRangeRingPolygon(center.latitude, center.longitude, radius, 72)
      if (ring.length >= 4) {
        const text = formatRangeRadius(radius)
        features.push({
          type: "Feature",
          properties: { role: "ring", radius, label: text },
          geometry: { type: "Polygon", coordinates: [ring] }
        })
        const north = destinationPoint(center.latitude, center.longitude, radius, 0)
        labels.push({ latitude: north.latitude, longitude: north.longitude, text })
      }
    }
  }
  const data: MapFeatureCollection = { type: "FeatureCollection", features }
  return {
    data,
    key: JSON.stringify(data),
    labels,
    count: center ? radii.length : 0
  }
}

export function buildTrailsFeatureCollection(
  trails: readonly PlaybackTrailFeature[]
): { readonly data: MapFeatureCollection; readonly key: string } {
  const data: MapFeatureCollection = {
    type: "FeatureCollection",
    features: trails.map((f) => ({
      type: "Feature",
      properties: f.properties,
      geometry: f.geometry
    }))
  }
  return { data, key: JSON.stringify(data) }
}

export function buildGeofencesProjection(
  rules: readonly MapGeofenceRule[],
  breachedRuleIds: ReadonlySet<number>,
  draftVertices: readonly MapGeofenceVertex[] | null
): {
  readonly data: MapFeatureCollection
  readonly key: string
  readonly labels: readonly GeofenceLabelProjection[]
} {
  const fc = buildGeofenceGeoJson(rules, breachedRuleIds, draftVertices)
  const data: MapFeatureCollection = {
    type: "FeatureCollection",
    features: fc.features as unknown as MapFeature[]
  }
  const labels: GeofenceLabelProjection[] = []
  for (const rule of rules) {
    const center = polygonCentroid(rule.vertices)
    if (!center) continue
    labels.push({
      id: rule.id,
      latitude: center.latitude,
      longitude: center.longitude,
      text: `${rule.name} · ${rule.channel}`,
      enabled: rule.enabled,
      breached: breachedRuleIds.has(rule.id)
    })
  }
  return { data, key: JSON.stringify(data), labels }
}

export function resolveBasemapPlan(
  basemap: MapBasemap | null,
  origin: string
): BasemapPlan {
  if (!basemap) {
    return { key: null, isVector: false }
  }
  const key = JSON.stringify(basemap)
  const [rawWest = -180, rawSouth = -85, rawEast = 180, rawNorth = 85] = basemap.bounds
  const west = Math.max(-180, Math.min(180, rawWest))
  const east = Math.max(-180, Math.min(180, rawEast))
  const south = clampMercatorLat(rawSouth)
  const north = clampMercatorLat(rawNorth)
  const vector = isVectorBasemap(basemap)
  const center = basemap.center
  const initialCamera: BasemapPlan["initialCamera"] =
    center && center.length === 3 && center.every(Number.isFinite)
      ? {
        kind: "jump",
        center: [center[0], clampMercatorLat(center[1])],
        zoom: Math.min(Math.max(center[2], basemap.minzoom), basemap.maxzoom)
      }
      : {
        kind: "fit",
        bounds: [[west, south], [east, north]]
      }
  if (vector) {
    return { key, isVector: true, initialCamera }
  }
  return {
    key,
    isVector: false,
    rasterSource: {
      // Same-origin path; new URL() would percent-encode the {z}/{x}/{y} placeholders.
      tiles: [origin + basemap.tiles],
      bounds: [west, south, east, north],
      minzoom: basemap.minzoom,
      maxzoom: basemap.maxzoom,
      attribution: basemap.attribution
    },
    initialCamera
  }
}

export function computeFitBounds(
  tracks: readonly MapTrack[],
  points: readonly MapSharedPoint[],
  emergencies: readonly MapEmergency[],
  draftSpot: MapLocation | null,
  geometryDraft: MapGeometry | null
): [number, number, number, number] | null {
  let west = Number.POSITIVE_INFINITY
  let south = Number.POSITIVE_INFINITY
  let east = Number.NEGATIVE_INFINITY
  let north = Number.NEGATIVE_INFINITY
  const extend = (lon: number, lat: number) => {
    if (lon < west) west = lon
    if (lon > east) east = lon
    if (lat < south) south = lat
    if (lat > north) north = lat
  }
  if (draftSpot) extend(draftSpot.longitude, draftSpot.latitude)
  for (const track of tracks) extend(track.longitude, track.latitude)
  for (const emergency of emergencies) extend(emergency.longitude, emergency.latitude)
  for (const point of points) {
    for (const loc of point.geometry?.vertices ?? [point]) extend(loc.longitude, loc.latitude)
  }
  for (const vertex of geometryDraft?.vertices ?? []) extend(vertex.longitude, vertex.latitude)
  if (!Number.isFinite(west)) return null
  return [west, south, east, north]
}

function markerName(track: MapTrack): string {
  const describe = getCotSymbolRenderer().describe ?? describeCotSymbol
  return `Select ${track.label} on map${track.current ? "" : ", no current report"}, ${describe(track.cotType ?? "")}`
}

function makePointMarkerElement(element: HTMLElement): HTMLElement {
  element.className = "point-marker"
  const pin = document.createElement("span")
  pin.className = "point-pin"
  const label = document.createElement("span")
  label.className = "marker-label"
  element.append(pin, label)
  return element
}

function stylePointMarkerElement(
  marker: Marker,
  point: { readonly name: string; readonly color?: number | undefined },
  description: string
): void {
  const element = marker.getElement()
  element.dataset.spot = spotClassForColor(point.color)
  element.setAttribute("aria-label", description)
  const label = element.querySelector(".marker-label")
  if (label) label.textContent = point.name
}

function makeTocAnchorElement(anchor: MapTocAnchor): HTMLElement {
  const SVG_NS = "http://www.w3.org/2000/svg"
  const root = document.createElement("div")
  root.className = "toc-anchor-marker"
  root.setAttribute("role", "img")
  root.setAttribute("aria-label", `TOC Anchor ${anchor.label}`)

  const svg = document.createElementNS(SVG_NS, "svg")
  svg.setAttribute("viewBox", "0 0 32 32")
  svg.setAttribute("width", "28")
  svg.setAttribute("height", "28")
  svg.setAttribute("aria-hidden", "true")
  svg.setAttribute("class", "toc-anchor-svg")

  const diamond = document.createElementNS(SVG_NS, "polygon")
  diamond.setAttribute("points", "16,3 29,16 16,29 3,16")
  diamond.setAttribute("fill", "#101012")
  diamond.setAttribute("fill-opacity", "0.9")
  diamond.setAttribute("stroke", "#c69880")
  diamond.setAttribute("stroke-width", "2.2")
  svg.appendChild(diamond)

  const hLine = document.createElementNS(SVG_NS, "line")
  hLine.setAttribute("x1", "9")
  hLine.setAttribute("y1", "16")
  hLine.setAttribute("x2", "23")
  hLine.setAttribute("y2", "16")
  hLine.setAttribute("stroke", "#c69880")
  hLine.setAttribute("stroke-width", "1.6")
  svg.appendChild(hLine)

  const vLine = document.createElementNS(SVG_NS, "line")
  vLine.setAttribute("x1", "16")
  vLine.setAttribute("y1", "9")
  vLine.setAttribute("x2", "16")
  vLine.setAttribute("y2", "23")
  vLine.setAttribute("stroke", "#c69880")
  vLine.setAttribute("stroke-width", "1.6")
  svg.appendChild(vLine)

  const core = document.createElementNS(SVG_NS, "rect")
  core.setAttribute("x", "14")
  core.setAttribute("y", "14")
  core.setAttribute("width", "4")
  core.setAttribute("height", "4")
  core.setAttribute("fill", "#dedee4")
  svg.appendChild(core)

  const label = document.createElement("span")
  label.className = "marker-label toc-anchor-label"
  label.textContent = anchor.label === "TOC Anchor" ? "TOC" : `TOC · ${anchor.label}`

  root.append(svg, label)
  return root
}

/**
 * Declarative adapter around MapLibre GL encapsulating all map instances,
 * markers, GeoJSON sources/layers, basemap switching, and pointer/keyboard hooks.
 * Remains mounted underneath the Map | Admin tabs per ADR-0002.
 */
export class MapViewport {
  private map: MapView | null = null
  private containerId: string | null = null
  private loaded = false
  private fitted = false
  private framedBasemap = false

  private readonly trackMarkers = new Map<string, Marker>()
  private readonly pointMarkers = new Map<string, Marker>()
  private readonly emergencyMarkers = new Map<string, Marker>()
  private readonly ringLabelMarkers: Marker[] = []
  private readonly geofenceLabelMarkers: Marker[] = []
  private draftMarker: Marker | null = null
  private draftDragging = false
  private tocAnchorMarker: Marker | null = null

  private tracks: readonly MapTrack[] = []
  private points: readonly MapSharedPoint[] = []
  private emergencies: readonly MapEmergency[] = []
  private selectedTrackId: string | null = null
  private selectedObjectUid: string | null = null
  private geometryDraft: MapGeometry | null = null

  private placingPoint = false
  private rulerActive = false
  private rulerPoints: readonly MapLocation[] = []
  private ringsPlacing = false
  private ringsCenter: MapLocation | null = null
  private ringsRadii: readonly number[] = [500, 1000, 5000]
  private tocAnchorPlacing = false
  private geofenceDraftActive = false
  private geofenceRules: readonly MapGeofenceRule[] = []
  private geofenceBreachedRuleIds = new Set<number>()
  private geofenceDraftVertices: readonly MapGeofenceVertex[] | null = null
  private trails: readonly PlaybackTrailFeature[] = []

  private imagery = true
  private requestedTiles: string | null = null
  private appliedTiles: string | null = null
  private requestedBasemap: MapBasemap | null = null
  private appliedBasemapKey: string | null = null

  private geometryDataKey = ""
  private trailsDataKey = ""
  private ringsDataKey = ""
  private rulerDataKey = ""
  private geofenceDataKey = ""

  private pendingCursor: MapCursorPosition | null = null
  private cursorRaf = 0
  private readonly subscribers = new Set<MapViewportEvents>()
  private canvasKeydownHandler: ((event: KeyboardEvent) => void) | null = null

  mount(container: string | HTMLElement, workerUrl?: string): void {
    if (this.map) return
    if (workerUrl) setWorkerUrl(workerUrl)
    this.containerId = typeof container === "string" ? container : (container.id || null)

    const bgColor = getComputedStyle(document.documentElement)
      .getPropertyValue("--map-background")
      .trim()

    const map = new MapView({
      container,
      center: [0, 20],
      zoom: 1.5,
      maxZoom: 19,
      renderWorldCopies: false,
      style: {
        version: 8,
        sources: {},
        layers: [
          {
            id: "background",
            type: "background",
            paint: { "background-color": bgColor }
          }
        ]
      }
    })
    map.addControl(new NavigationControl({ showCompass: true }), "top-right")
    map.addControl(new ScaleControl({ unit: "metric" }), "bottom-left")

    map.on("mousemove", ({ lngLat }) => {
      const wrapped = lngLat.wrap()
      this.scheduleCursorEvent(wrapped.lat, wrapped.lng, "cursor")
    })
    map.on("moveend", () => {
      const center = map.getCenter().wrap()
      this.scheduleCursorEvent(center.lat, center.lng, "center")
    })
    map.on("click", ({ lngLat, point }) => {
      if (
        shouldPickObjectFeature({
          placingPoint: this.placingPoint,
          hasGeometryDraft: this.geometryDraft !== null,
          rulerActive: this.rulerActive,
          ringsPlacing: this.ringsPlacing,
          tocAnchorPlacing: this.tocAnchorPlacing,
          geofenceDraftActive: this.geofenceDraftActive
        }) &&
        map.getLayer("objects-edge")
      ) {
        const uid = map.queryRenderedFeatures(
          [[point.x - 5, point.y - 5], [point.x + 5, point.y + 5]],
          { layers: ["objects-edge", "objects-fill", "objects-vertex"] }
        )[0]?.properties.uid
        if (uid) {
          this.emitSelected({ panel: "objects", id: String(uid) })
          return
        }
      }
      this.emitPickedLocation({ latitude: lngLat.lat, longitude: lngLat.lng })
    })

    const onKeydown = (event: KeyboardEvent) => {
      if (event.key !== "Enter") return
      const { lat, lng } = map.getCenter().wrap()
      this.emitPickedLocation({ latitude: lat, longitude: lng })
    }
    this.canvasKeydownHandler = onKeydown
    map.getCanvas().addEventListener("keydown", onKeydown)

    map.on("load", () => {
      this.loaded = true
      this.updateImagery()
      this.installAllLayers()
    })

    this.map = map
  }

  subscribe(events: MapViewportEvents): () => void {
    this.subscribers.add(events)
    return () => {
      this.subscribers.delete(events)
    }
  }

  sync(projection: MapViewportProjection): void {
    let imageryDirty = false
    if (projection.tiles !== undefined) {
      this.requestedTiles = projection.tiles
      imageryDirty = true
    }
    if (projection.basemap !== undefined) {
      this.requestedBasemap = projection.basemap
      imageryDirty = true
    }
    if (projection.imagery !== undefined) {
      this.imagery = projection.imagery
      imageryDirty = true
    }
    if (imageryDirty) {
      this.updateImagery()
    }

    if (projection.points !== undefined) {
      this.renderPoints(projection.points)
    }
    if (projection.emergencies !== undefined) {
      this.renderEmergencies(projection.emergencies)
    }
    if (projection.tracks !== undefined) {
      this.renderTracks(projection.tracks)
    }
    if (projection.selection !== undefined) {
      this.applySelection(projection.selection)
    }
    if (projection.placingPoint !== undefined) {
      this.placingPoint = projection.placingPoint
    }
    if (projection.draft !== undefined) {
      this.renderDraft(projection.draft)
    }
    if (projection.ruler !== undefined) {
      this.rulerActive = projection.ruler.active
      this.rulerPoints = projection.ruler.points
      this.drawRuler()
    }
    if (projection.rings !== undefined) {
      this.ringsPlacing = projection.rings.placing
      this.ringsCenter = projection.rings.center
      this.ringsRadii = projection.rings.radii
      this.drawRings()
    }
    if (projection.tocAnchor !== undefined) {
      this.tocAnchorPlacing = projection.tocAnchor.placing
      this.renderTocAnchor(projection.tocAnchor.anchor)
    }
    if (projection.geofences !== undefined) {
      this.geofenceDraftActive = projection.geofences.draftVertices !== null
      this.geofenceRules = projection.geofences.rules
      this.geofenceBreachedRuleIds = new Set(projection.geofences.breachedRuleIds)
      this.geofenceDraftVertices = projection.geofences.draftVertices
      this.drawGeofences()
    }
    if (projection.trails !== undefined) {
      this.trails = projection.trails
      this.drawTrails()
    }
  }

  focusSelection(selection: MapSelection | null): void {
    this.applySelection(selection)
    const map = this.map
    if (!map) return
    const marker = selection?.panel === "tracks"
      ? this.trackMarkers.get(selection.id)
      : selection
        ? this.pointMarkers.get(selection.id)
        : undefined
    const vertices = selection?.panel === "objects"
      ? this.points.find(({ uid }) => uid === selection.id)?.geometry?.vertices
      : undefined
    if (vertices && vertices.length > 1) {
      const bounds = new LngLatBounds()
      for (const vertex of vertices) bounds.extend(mapPosition(vertex))
      map.fitBounds(bounds, { padding: 70, maxZoom: 15, duration: 340 })
    } else if (marker) {
      map.easeTo({
        center: marker.getLngLat(),
        duration: 340,
        ...(selection?.panel === "objects" ? { zoom: Math.max(map.getZoom(), 12) } : {})
      })
    }
    document.querySelector(".rail-content")?.scrollTo({ top: 0 })
  }

  focusLocation(latitude: number, longitude: number, minZoom = 14): void {
    const map = this.map
    if (!map) return
    map.easeTo({ center: [longitude, latitude], zoom: Math.max(map.getZoom(), minZoom), duration: 340 })
  }

  focusBounds(vertices: readonly MapGeofenceVertex[], padding = 72, maxZoom = 15): void {
    const map = this.map
    if (!map || vertices.length === 0) return
    const bounds = new LngLatBounds()
    for (const [lat, lon] of vertices) bounds.extend([lon, lat])
    map.fitBounds(bounds, { padding, maxZoom, duration: 340 })
  }

  fitAll(): void {
    const map = this.map
    if (!map) return
    const draftLngLat = this.draftMarker?.getLngLat()
    const draftSpot = draftLngLat ? { latitude: draftLngLat.lat, longitude: draftLngLat.lng } : null
    const rawBounds = computeFitBounds(this.tracks, this.points, this.emergencies, draftSpot, this.geometryDraft)
    if (!rawBounds) return
    const [west, south, east, north] = rawBounds
    map.fitBounds([[west, south], [east, north]], {
      padding: { top: 70, right: 48, bottom: 44, left: 48 },
      maxZoom: 14,
      duration: 400
    })
  }

  focusCanvas(): void {
    this.map?.getCanvas().focus()
  }

  setHidden(hidden: boolean): void {
    const container = this.containerElement()
    if (container) {
      container.setAttribute("aria-hidden", String(hidden))
      if (hidden) container.setAttribute("inert", "")
      else container.removeAttribute("inert")
    }
    if (!hidden && this.map) {
      const map = this.map
      requestAnimationFrame(() => map.resize())
    }
  }

  setBigBoard(enabled: boolean): void {
    const workspace = document.querySelector(".workspace")
    workspace?.classList.toggle("big-board", enabled)
    if (this.map) {
      const map = this.map
      requestAnimationFrame(() => map.resize())
    }
  }

  unmount(): void {
    if (this.cursorRaf) {
      cancelAnimationFrame(this.cursorRaf)
      this.cursorRaf = 0
    }
    this.pendingCursor = null
    for (const marker of this.trackMarkers.values()) marker.remove()
    this.trackMarkers.clear()
    for (const marker of this.pointMarkers.values()) marker.remove()
    this.pointMarkers.clear()
    for (const marker of this.emergencyMarkers.values()) marker.remove()
    this.emergencyMarkers.clear()
    for (const marker of this.ringLabelMarkers) marker.remove()
    this.ringLabelMarkers.length = 0
    for (const marker of this.geofenceLabelMarkers) marker.remove()
    this.geofenceLabelMarkers.length = 0
    this.draftMarker?.remove()
    this.draftMarker = null
    this.draftDragging = false
    this.tocAnchorMarker?.remove()
    this.tocAnchorMarker = null

    if (this.map && this.canvasKeydownHandler) {
      this.map.getCanvas().removeEventListener("keydown", this.canvasKeydownHandler)
      this.canvasKeydownHandler = null
    }
    this.map?.remove()
    this.map = null
    this.loaded = false
    this.fitted = false
    this.framedBasemap = false
    this.appliedTiles = null
    this.appliedBasemapKey = null
    this.geometryDataKey = ""
    this.trailsDataKey = ""
    this.ringsDataKey = ""
    this.rulerDataKey = ""
    this.geofenceDataKey = ""
    this.subscribers.clear()
  }

  private containerElement(): HTMLElement | null {
    return this.containerId ? document.getElementById(this.containerId) : null
  }

  private emitPickedLocation(location: MapLocation): void {
    for (const sub of this.subscribers) sub.onPickedLocation?.(location)
  }

  private emitSelected(selection: MapSelection): void {
    for (const sub of this.subscribers) sub.onSelected?.(selection)
  }

  private emitDraftMoved(location: MapLocation): void {
    for (const sub of this.subscribers) sub.onDraftMoved?.(location)
  }

  private emitEmergencyFocused(detail: { readonly key: string; readonly latitude: number; readonly longitude: number }): void {
    for (const sub of this.subscribers) sub.onEmergencyFocused?.(detail)
  }

  private scheduleCursorEvent(latitude: number, longitude: number, source: "cursor" | "center"): void {
    this.pendingCursor = { latitude, longitude, source }
    if (this.cursorRaf) return
    this.cursorRaf = requestAnimationFrame(() => {
      this.cursorRaf = 0
      const pending = this.pendingCursor
      if (!pending) return
      this.pendingCursor = null
      for (const sub of this.subscribers) sub.onCursorMoved?.(pending)
    })
  }

  private bindSelectButton(button: HTMLButtonElement, selection: MapSelection): void {
    button.type = "button"
    button.addEventListener("click", (event) => {
      event.stopPropagation()
      this.emitSelected(selection)
    })
  }

  private syncTrackSymbol(button: HTMLElement, track: MapTrack, selected: boolean): void {
    const cotType = track.cotType ?? ""
    const stale = !track.current
    const symbolKey = computeTrackSymbolKey(track, selected)
    if (button.dataset.symbolKey === symbolKey) return
    button.dataset.symbolKey = symbolKey
    button.dataset.affiliation = classifyCotAffiliation(cotType)
    button.dataset.domain = classifyCotDomain(cotType)
    const host = button.querySelector(".marker-symbol")
    if (host) {
      host.replaceChildren(renderCotSymbol(cotType, { size: 28, stale, selected, decorative: true }))
    }
  }

  private syncTrackHeading(button: HTMLElement, track: MapTrack): void {
    const proj = computeTrackHeadingProjection(track)
    if (button.dataset.headingKey === proj.key) return
    button.dataset.headingKey = proj.key
    button.querySelector(".marker-heading")?.remove()
    if (proj.courseDeg !== null) {
      const holder = document.createElement("span")
      holder.className = "marker-heading"
      holder.setAttribute("aria-hidden", "true")
      holder.appendChild(renderHeadingIndicator(proj.courseDeg, {
        color: proj.color,
        stale: proj.stale
      }))
      button.prepend(holder)
      button.classList.add("has-heading")
      button.dataset.courseDeg = String(Math.round(proj.courseDeg) % 360)
    } else {
      button.classList.remove("has-heading")
      delete button.dataset.courseDeg
    }
  }

  private renderPoints(next: readonly MapSharedPoint[]): void {
    this.points = next
    this.drawObjects()
    const map = this.map
    if (!map) return
    const diff = diffKeyedIds(this.pointMarkers.keys(), next.map((p) => p.uid))
    for (const uid of diff.removed) {
      this.pointMarkers.get(uid)?.remove()
      this.pointMarkers.delete(uid)
    }
    for (const point of next) {
      let marker = this.pointMarkers.get(point.uid)
      if (!marker) {
        const button = document.createElement("button")
        this.bindSelectButton(button, { panel: point.geometry ? "objects" : "points", id: point.uid })
        marker = new Marker({ element: makePointMarkerElement(button), anchor: point.geometry ? "center" : "bottom" })
          .setLngLat([point.longitude, point.latitude])
          .addTo(map)
        this.pointMarkers.set(point.uid, marker)
      }
      marker.setLngLat([point.longitude, point.latitude])
      const label = point.geometry ? OBJECT_LABELS[point.geometry.kind] : "Shared point"
      stylePointMarkerElement(marker, point, `${label} ${point.name} on ${point.channel}`)
      if (point.geometry) marker.getElement().dataset.geometry = point.geometry.kind
    }
  }

  private renderDraft(view: MapDraft | null): void {
    this.geometryDraft = view && view.kind !== "spot" ? view : null
    this.drawObjects()
    const map = this.map
    const draft = view?.kind === "spot" ? view : null
    if (!draft) {
      this.draftMarker?.remove()
      this.draftMarker = null
      this.draftDragging = false
      return
    }
    if (!map) return
    if (!this.draftMarker) {
      const element = makePointMarkerElement(document.createElement("div"))
      element.classList.add("draft")
      element.setAttribute("role", "group")
      element.tabIndex = 0
      const marker = new Marker({ element, draggable: true, anchor: "bottom" })
        .setLngLat([draft.longitude, draft.latitude])
        .addTo(map)
      this.draftMarker = marker
      if (document.activeElement === map.getCanvas()) element.focus()
      document.querySelector(".rail-content")?.scrollTo({ top: 0 })
      marker.on("dragstart", () => { this.draftDragging = true })
      marker.on("dragend", () => {
        this.draftDragging = false
        const { lat, lng } = marker.getLngLat().wrap()
        this.emitDraftMoved({ latitude: lat, longitude: lng })
      })
      element.addEventListener("keydown", (event) => {
        const offsets = { ArrowLeft: [-8, 0], ArrowRight: [8, 0], ArrowUp: [0, -8], ArrowDown: [0, 8] } as const
        if (!Object.hasOwn(offsets, event.key)) return
        event.preventDefault()
        event.stopPropagation()
        const [dx, dy] = offsets[event.key as keyof typeof offsets]
        const { x, y } = map.project(marker.getLngLat())
        const { lat, lng } = map.unproject([x + dx, y + dy]).wrap()
        this.emitDraftMoved({ latitude: lat, longitude: lng })
      })
    }
    if (!this.draftDragging) this.draftMarker.setLngLat([draft.longitude, draft.latitude])
    stylePointMarkerElement(this.draftMarker, draft, `Draft point ${draft.name}. Drag or use the arrow keys to adjust.`)
  }

  private renderTracks(next: readonly MapTrack[]): void {
    this.tracks = next
    const map = this.map
    if (!map) return
    const diff = diffKeyedIds(this.trackMarkers.keys(), next.map((t) => t.id))
    for (const id of diff.removed) {
      this.trackMarkers.get(id)?.remove()
      this.trackMarkers.delete(id)
    }
    for (const track of next) {
      let marker = this.trackMarkers.get(track.id)
      const isSelected = this.selectedTrackId === track.id
      if (!marker) {
        const button = document.createElement("button")
        button.className = "track-marker"
        button.setAttribute("aria-label", markerName(track))
        this.bindSelectButton(button, { panel: "tracks", id: track.id })
        const symbolHost = document.createElement("span")
        symbolHost.className = "marker-symbol"
        symbolHost.setAttribute("aria-hidden", "true")
        const label = document.createElement("span")
        label.className = "marker-label"
        label.textContent = track.label
        button.append(symbolHost, label)
        this.syncTrackSymbol(button, track, isSelected)
        this.syncTrackHeading(button, track)
        marker = new Marker({ element: button, anchor: "center" })
          .setLngLat([track.longitude, track.latitude])
          .addTo(map)
        this.trackMarkers.set(track.id, marker)
      } else {
        marker.setLngLat([track.longitude, track.latitude])
        const el = marker.getElement()
        el.setAttribute("aria-label", markerName(track))
        const label = el.querySelector(".marker-label")
        if (label) label.textContent = track.label
        this.syncTrackSymbol(el, track, isSelected)
        this.syncTrackHeading(el, track)
      }
      marker.getElement().classList.toggle("aged", !track.current)
    }
    if (!this.tracks.length && !this.points.length && !this.emergencies.length) {
      this.fitted = false
    }
    if ((this.tracks.length || this.points.length || this.emergencies.length) && !this.fitted) {
      this.fitted = true
      this.fitAll()
    }
  }

  private renderEmergencies(next: readonly MapEmergency[]): void {
    this.emergencies = next
    const map = this.map
    if (!map) return
    const diff = diffKeyedIds(this.emergencyMarkers.keys(), next.map(emergencyOverlayKey))
    for (const key of diff.removed) {
      this.emergencyMarkers.get(key)?.remove()
      this.emergencyMarkers.delete(key)
    }
    for (const emergency of next) {
      const key = emergencyOverlayKey(emergency)
      let marker = this.emergencyMarkers.get(key)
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
          .setLngLat([emergency.longitude, emergency.latitude])
          .addTo(map)
        button.addEventListener("click", (event) => {
          event.stopPropagation()
          const { lat, lng } = created.getLngLat()
          this.emitEmergencyFocused({ key, latitude: lat, longitude: lng })
        })
        this.emergencyMarkers.set(key, created)
      } else {
        marker.setLngLat([emergency.longitude, emergency.latitude])
        const element = marker.getElement()
        element.setAttribute("aria-label", description)
        const label = element.querySelector(".marker-label")
        if (label) label.textContent = `${emergency.callsign} · ${emergency.emergencyType}`
      }
    }
  }

  private renderTocAnchor(anchor: MapTocAnchor | null): void {
    const mapEl = this.containerElement()
    if (!anchor) {
      this.tocAnchorMarker?.remove()
      this.tocAnchorMarker = null
      mapEl?.removeAttribute("data-toc-anchor")
      return
    }
    mapEl?.setAttribute("data-toc-anchor", "true")
    const map = this.map
    if (!map) return
    if (!this.tocAnchorMarker) {
      this.tocAnchorMarker = new Marker({ element: makeTocAnchorElement(anchor), anchor: "center" })
        .setLngLat([anchor.longitude, anchor.latitude])
        .addTo(map)
    } else {
      this.tocAnchorMarker.setLngLat([anchor.longitude, anchor.latitude])
      const el = this.tocAnchorMarker.getElement()
      el.setAttribute("aria-label", `TOC Anchor ${anchor.label}`)
      const label = el.querySelector(".toc-anchor-label")
      if (label) label.textContent = anchor.label === "TOC Anchor" ? "TOC" : `TOC · ${anchor.label}`
    }
  }

  private applySelection(selection: MapSelection | null): void {
    this.selectedTrackId = selection?.panel === "tracks" ? selection.id : null
    for (const [id, marker] of this.trackMarkers) {
      const isSelected = this.selectedTrackId === id
      const el = marker.getElement()
      el.setAttribute("aria-pressed", String(isSelected))
      const track = this.tracks.find((t) => t.id === id)
      if (track) this.syncTrackSymbol(el, track, isSelected)
    }
    for (const [id, marker] of this.pointMarkers) {
      marker.getElement().setAttribute("aria-pressed", String(selection?.panel !== "tracks" && selection?.id === id))
    }
    this.selectedObjectUid = selection?.panel === "objects" ? selection.id : null
    this.drawObjects()
  }

  private drawObjects(): void {
    if (!this.loaded || !this.map) return
    const { data, key } = buildObjectsFeatureCollection(this.points, this.geometryDraft, this.selectedObjectUid)
    if (key === this.geometryDataKey) return
    this.geometryDataKey = key
    this.map.getSource<GeoJSONSource>("map-objects")?.setData(data)
  }

  private drawTrails(): void {
    this.containerElement()?.setAttribute("data-trails-count", String(this.trails.length))
    if (!this.loaded || !this.map) return
    const { data, key } = buildTrailsFeatureCollection(this.trails)
    if (key === this.trailsDataKey) return
    this.trailsDataKey = key
    this.map.getSource<GeoJSONSource>("map-trails")?.setData(data)
  }

  private drawRings(): void {
    for (const marker of this.ringLabelMarkers) marker.remove()
    this.ringLabelMarkers.length = 0
    const proj = buildRingsProjection(this.ringsCenter, this.ringsRadii)
    this.containerElement()?.setAttribute("data-rings-count", String(proj.count))
    if (!this.loaded || !this.map) return
    for (const lbl of proj.labels) {
      const el = document.createElement("span")
      el.className = "range-ring-label"
      el.setAttribute("aria-hidden", "true")
      el.textContent = lbl.text
      const labelMarker = new Marker({ element: el, anchor: "bottom" })
        .setLngLat([lbl.longitude, lbl.latitude])
        .addTo(this.map)
      this.ringLabelMarkers.push(labelMarker)
    }
    if (proj.key === this.ringsDataKey) return
    this.ringsDataKey = proj.key
    this.map.getSource<GeoJSONSource>("map-rings")?.setData(proj.data)
  }

  private drawRuler(): void {
    if (!this.loaded || !this.map) return
    const { data, key } = buildRulerFeatureCollection(this.rulerPoints)
    if (key === this.rulerDataKey) return
    this.rulerDataKey = key
    this.map.getSource<GeoJSONSource>("map-ruler")?.setData(data)
  }

  private drawGeofences(): void {
    for (const marker of this.geofenceLabelMarkers) marker.remove()
    this.geofenceLabelMarkers.length = 0
    this.containerElement()?.setAttribute("data-geofences-count", String(this.geofenceRules.length))
    if (!this.loaded || !this.map) return
    const proj = buildGeofencesProjection(this.geofenceRules, this.geofenceBreachedRuleIds, this.geofenceDraftVertices)
    if (proj.key !== this.geofenceDataKey) {
      this.geofenceDataKey = proj.key
      this.map.getSource<GeoJSONSource>("map-geofences")?.setData(proj.data)
    }
    for (const lbl of proj.labels) {
      const el = document.createElement("span")
      el.className = "geofence-label"
      if (!lbl.enabled) el.classList.add("is-disabled")
      if (lbl.breached) el.classList.add("is-breached")
      el.setAttribute("aria-hidden", "true")
      el.textContent = lbl.text
      const marker = new Marker({ element: el, anchor: "center" })
        .setLngLat([lbl.longitude, lbl.latitude])
        .addTo(this.map)
      this.geofenceLabelMarkers.push(marker)
    }
  }

  private updateBasemap(): void {
    const map = this.map
    if (!map) return
    const plan = resolveBasemapPlan(this.requestedBasemap, location.origin)
    if (this.appliedBasemapKey === plan.key) return
    if (map.getLayer("basemap")) map.removeLayer("basemap")
    if (map.getSource("basemap")) map.removeSource("basemap")
    if (plan.rasterSource) {
      map.addSource("basemap", {
        type: "raster",
        tileSize: 256,
        tiles: [...plan.rasterSource.tiles],
        bounds: plan.rasterSource.bounds,
        minzoom: plan.rasterSource.minzoom,
        maxzoom: plan.rasterSource.maxzoom,
        attribution: plan.rasterSource.attribution
      })
      map.addLayer(
        { id: "basemap", type: "raster", source: "basemap" },
        map.getLayer("trails-line") ? "trails-line" : map.getLayer("objects-fill") ? "objects-fill" : undefined
      )
    }
    if (plan.initialCamera && !this.framedBasemap && !this.tracks.length) {
      this.framedBasemap = true
      if (plan.initialCamera.kind === "jump") {
        map.jumpTo({ center: plan.initialCamera.center, zoom: plan.initialCamera.zoom })
      } else {
        map.fitBounds(plan.initialCamera.bounds, { padding: 48, duration: 0 })
      }
    }
    this.appliedBasemapKey = plan.key
  }

  private updateImagery(): void {
    if (!this.loaded || !this.map) return
    const map = this.map
    this.updateBasemap()
    if (map.getLayer("basemap")) {
      map.setLayoutProperty("basemap", "visibility", this.imagery ? "visible" : "none")
    }
    if (this.appliedTiles !== this.requestedTiles) {
      if (this.appliedTiles) {
        map.removeLayer("imagery")
        map.removeSource("imagery")
      }
      if (this.requestedTiles) {
        map.addSource("imagery", {
          type: "raster",
          tileSize: 256,
          maxzoom: 17,
          tiles: [this.requestedTiles],
          attribution: "Server-configured imagery"
        })
        map.addLayer(
          { id: "imagery", type: "raster", source: "imagery" },
          map.getLayer("trails-line") ? "trails-line" : map.getLayer("objects-fill") ? "objects-fill" : undefined
        )
      }
      this.appliedTiles = this.requestedTiles
    }
    if (this.appliedTiles) {
      map.setLayoutProperty("imagery", "visibility", this.imagery ? "visible" : "none")
    }
  }

  private installAllLayers(): void {
    const map = this.map
    if (!map) return
    const tokens = getComputedStyle(document.documentElement)
    const colorToken = (name: string, fallback = "") => tokens.getPropertyValue(name).trim() || fallback

    map.addSource("map-trails", { type: "geojson", data: { type: "FeatureCollection", features: [] } })
    map.addLayer({
      id: "trails-line",
      type: "line",
      source: "map-trails",
      layout: { "line-cap": "round", "line-join": "round" },
      paint: {
        "line-color": [
          "match",
          ["get", "affiliation"],
          "friendly", colorToken("--aff-friendly", "#4ea1ff"),
          "hostile", colorToken("--aff-hostile", "#f87171"),
          "neutral", colorToken("--aff-neutral", "#4ade80"),
          "unknown", colorToken("--aff-unknown", "#facc15"),
          colorToken("--aff-other", "#a1a1aa")
        ],
        "line-width": 2.5,
        "line-opacity": 0.78
      }
    })

    map.addSource("map-rings", { type: "geojson", data: { type: "FeatureCollection", features: [] } })
    const ringColor = colorToken("--range-ring-line", "#62dbea")
    map.addLayer({
      id: "rings-fill",
      type: "fill",
      source: "map-rings",
      filter: ["==", ["geometry-type"], "Polygon"],
      paint: { "fill-color": ringColor, "fill-opacity": 0.05 }
    })
    map.addLayer({
      id: "rings-line",
      type: "line",
      source: "map-rings",
      filter: ["==", ["geometry-type"], "Polygon"],
      paint: {
        "line-color": ringColor,
        "line-width": 1.75,
        "line-dasharray": [5, 3],
        "line-opacity": 0.9
      }
    })
    map.addLayer({
      id: "rings-center",
      type: "circle",
      source: "map-rings",
      filter: ["==", ["geometry-type"], "Point"],
      paint: {
        "circle-color": ringColor,
        "circle-radius": 4.5,
        "circle-stroke-color": colorToken("--surface-base", "#101012"),
        "circle-stroke-width": 2
      }
    })

    map.addSource("map-objects", { type: "geojson", data: { type: "FeatureCollection", features: [] } })
    const objectColor: ExpressionSpecification = [
      "case",
      ["boolean", ["get", "draft"], false], colorToken("--geometry-draft"),
      ["==", ["get", "kind"], "route"], colorToken("--geometry-route"),
      colorToken("--geometry-polygon")
    ]
    map.addLayer({
      id: "objects-fill",
      type: "fill",
      source: "map-objects",
      filter: ["==", ["geometry-type"], "Polygon"],
      paint: { "fill-color": [...objectColor], "fill-opacity": 0.22 }
    })
    map.addLayer({
      id: "objects-edge",
      type: "line",
      source: "map-objects",
      paint: { "line-color": [...objectColor], "line-width": ["case", ["boolean", ["get", "selected"], false], 5, 3] }
    })
    map.addLayer({
      id: "objects-vertex",
      type: "circle",
      source: "map-objects",
      filter: ["==", ["geometry-type"], "Point"],
      paint: {
        "circle-color": [...objectColor],
        "circle-radius": 5,
        "circle-stroke-color": colorToken("--geometry-vertex-outline"),
        "circle-stroke-width": 2
      }
    })

    const geofenceLine = colorToken("--geofence-line", "#e4c18b")
    const geofenceDisabled = colorToken("--geofence-disabled", "#686873")
    const geofenceBreach = colorToken("--geofence-breach", "#f87171")
    const geofenceDraft = colorToken("--geofence-draft", "#ffd285")
    const vertexOutline = colorToken("--surface-base", "#101012")
    map.addSource("map-geofences", { type: "geojson", data: { type: "FeatureCollection", features: [] } })
    const geofenceStroke: ExpressionSpecification = [
      "case",
      ["boolean", ["get", "draft"], false], geofenceDraft,
      ["boolean", ["get", "breached"], false], geofenceBreach,
      ["!", ["boolean", ["get", "enabled"], true]], geofenceDisabled,
      geofenceLine
    ]
    map.addLayer({
      id: "geofences-fill",
      type: "fill",
      source: "map-geofences",
      filter: ["==", ["geometry-type"], "Polygon"],
      paint: {
        "fill-color": geofenceStroke,
        "fill-opacity": [
          "case",
          ["boolean", ["get", "draft"], false], 0.16,
          ["boolean", ["get", "breached"], false], 0.2,
          ["!", ["boolean", ["get", "enabled"], true]], 0.05,
          0.12
        ]
      }
    })
    map.addLayer({
      id: "geofences-line",
      type: "line",
      source: "map-geofences",
      filter: ["any", ["==", ["geometry-type"], "Polygon"], ["==", ["geometry-type"], "LineString"]],
      paint: {
        "line-color": geofenceStroke,
        "line-width": ["case", ["boolean", ["get", "breached"], false], 2.5, 2],
        "line-dasharray": [4, 2]
      }
    })
    map.addLayer({
      id: "geofences-vertex",
      type: "circle",
      source: "map-geofences",
      filter: ["==", ["geometry-type"], "Point"],
      paint: {
        "circle-color": geofenceDraft,
        "circle-radius": 5,
        "circle-stroke-color": vertexOutline,
        "circle-stroke-width": 2
      }
    })

    map.addSource("map-ruler", { type: "geojson", data: { type: "FeatureCollection", features: [] } })
    map.addLayer({
      id: "ruler-line",
      type: "line",
      source: "map-ruler",
      filter: ["==", ["geometry-type"], "LineString"],
      paint: {
        "line-color": colorToken("--ruler-line", "#ffd285"),
        "line-width": 2.5,
        "line-dasharray": [3, 2]
      }
    })
    map.addLayer({
      id: "ruler-vertex",
      type: "circle",
      source: "map-ruler",
      filter: ["==", ["geometry-type"], "Point"],
      paint: {
        "circle-color": colorToken("--ruler-line", "#ffd285"),
        "circle-radius": 5,
        "circle-stroke-color": vertexOutline,
        "circle-stroke-width": 2
      }
    })

    this.drawObjects()
    this.drawTrails()
    this.drawRings()
    this.drawGeofences()
    this.drawRuler()
  }
}
