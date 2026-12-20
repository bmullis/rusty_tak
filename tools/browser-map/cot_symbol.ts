/**
 * Pluggable tactical symbology seam (ADR-0003 / RT-36).
 *
 * All map markers, list rows, and inspector previews render CoT tracks through
 * `renderCotSymbol(cotType, options)`. By default, `@mil-std-icons/core@0.1.0`
 * renders MIL-STD-2525D/E & APP-6D/E SVG symbols in the `low-light` theme via
 * safe DOM construction (zero `innerHTML`), falling back cleanly to the
 * built-in zero-dependency renderer for unmapped or non-standard CoT types.
 */

import {
  ALLOWED_SVG_TAGS,
  createSymbolRegistry,
  describeSidc,
  renderSymbol
} from "@mil-std-icons/core"
import type {
  IconRegistry,
  SvgChildNode,
  SvgDocument,
  SvgTagName,
  ThemeName,
  ViewBox
} from "@mil-std-icons/core"
import {
  cotToSidc,
  getCotTacticalMarker,
  parseCotType,
  renderCotSymbol as renderMilStdCotSymbol
} from "@mil-std-icons/core/cot"
import { airSymbolSet } from "@mil-std-icons/core/sets/air"
import { airMissileSymbolSet } from "@mil-std-icons/core/sets/air-missile"
import { landEquipmentSymbolSet } from "@mil-std-icons/core/sets/land-equipment"
import { landInstallationsSymbolSet } from "@mil-std-icons/core/sets/land-installations"
import { landUnitSymbolSet } from "@mil-std-icons/core/sets/land-unit"
import { seaSubsurfaceSymbolSet } from "@mil-std-icons/core/sets/sea-subsurface"
import { seaSurfaceSymbolSet } from "@mil-std-icons/core/sets/sea-surface"

export type CotAffiliation = "friendly" | "hostile" | "neutral" | "unknown" | "other"
export type CotDomain = "air" | "ground" | "sea" | "subsurface" | "unit" | "other"

export interface CotSymbolOptions {
  readonly size?: number | undefined
  readonly stale?: boolean | undefined
  readonly selected?: boolean | undefined
  readonly label?: string | undefined
  readonly decorative?: boolean | undefined
  readonly document?: Document | undefined
}

export interface CotSymbolRenderer {
  render(cotType: string, options?: CotSymbolOptions): SVGSVGElement
  describe?(cotType: string, options?: CotSymbolOptions): string
}

export interface MilStdCotRendererOptions {
  readonly theme?: ThemeName | undefined
  readonly registry?: IconRegistry | undefined
}

const SVG_NS = "http://www.w3.org/2000/svg"
const ALLOWED_SVG_TAG_SET: ReadonlySet<string> = new Set<SvgTagName>(ALLOWED_SVG_TAGS)

const TAK_SYMBOL_SETS = [
  airSymbolSet,
  airMissileSymbolSet,
  landUnitSymbolSet,
  landEquipmentSymbolSet,
  landInstallationsSymbolSet,
  seaSurfaceSymbolSet,
  seaSubsurfaceSymbolSet
] as const

const TAK_SYMBOL_REGISTRY: IconRegistry = createSymbolRegistry(TAK_SYMBOL_SETS)

export const MIL_STD_THEME: ThemeName = "low-light"

export const AFFILIATION_COLORS: Record<CotAffiliation, string> = {
  friendly: "#4ea1ff",
  hostile: "#f87171",
  neutral: "#4ade80",
  unknown: "#facc15",
  other: "#a1a1aa"
}

export const AFFILIATION_LABELS: Record<CotAffiliation, string> = {
  friendly: "Friendly",
  hostile: "Hostile",
  neutral: "Neutral",
  unknown: "Unknown",
  other: "Other"
}

export const DOMAIN_LABELS: Record<CotDomain, string> = {
  air: "Air",
  ground: "Ground",
  sea: "Sea",
  subsurface: "Subsurface",
  unit: "Unit",
  other: "Other"
}

export function classifyCotAffiliation(cotType: string): CotAffiliation {
  const parts = cotType.trim().toLowerCase().split("-")
  if (parts[0] !== "a" || parts.length < 2) return "other"
  switch (parts[1]) {
    case "f": return "friendly"
    case "h": return "hostile"
    case "n": return "neutral"
    case "u": return "unknown"
    default: return "other"
  }
}

export function classifyCotDomain(cotType: string): CotDomain {
  const parts = cotType.trim().toLowerCase().split("-")
  if (parts[0] !== "a" || parts.length < 3) return "other"
  switch (parts[2]) {
    case "a": return "air"
    case "g": return parts[3] === "u" ? "unit" : "ground"
    case "s": return "sea"
    case "u": return "subsurface"
    default: return "other"
  }
}

export function describeCotSymbol(cotType: string, options?: CotSymbolOptions): string {
  const affiliation = classifyCotAffiliation(cotType)
  const domain = classifyCotDomain(cotType)
  const parts = [AFFILIATION_LABELS[affiliation]]
  if (domain !== "other") parts.push(DOMAIN_LABELS[domain])
  parts.push("track")
  if (options?.label?.trim()) parts.push(`(${options.label.trim()})`)
  if (options?.stale) parts.push("stale")
  return parts.join(" ")
}

function setAttrs(el: Element, attrs: Record<string, string>) {
  for (const [key, value] of Object.entries(attrs)) {
    el.setAttribute(key, value)
  }
}

function createFrameElement(
  doc: Document,
  affiliation: CotAffiliation,
  stroke: string,
  stale: boolean,
  selected: boolean
): SVGElement {
  const fill = stale ? "rgba(16, 16, 18, 0.72)" : "rgba(16, 16, 18, 0.90)"
  const strokeWidth = selected ? "2.6" : "2.1"
  const common: Record<string, string> = {
    fill,
    stroke,
    "stroke-width": strokeWidth,
    "stroke-linejoin": "miter"
  }
  if (stale) {
    common["stroke-dasharray"] = "3.5 2.5"
  }

  switch (affiliation) {
    case "friendly": {
      const rect = doc.createElementNS(SVG_NS, "rect")
      setAttrs(rect, { ...common, x: "4", y: "7", width: "24", height: "18" })
      return rect
    }
    case "hostile": {
      const diamond = doc.createElementNS(SVG_NS, "polygon")
      setAttrs(diamond, { ...common, points: "16,3 29,16 16,29 3,16" })
      return diamond
    }
    case "neutral": {
      const square = doc.createElementNS(SVG_NS, "rect")
      setAttrs(square, { ...common, x: "6", y: "6", width: "20", height: "20" })
      return square
    }
    case "unknown": {
      const quatrefoil = doc.createElementNS(SVG_NS, "path")
      setAttrs(quatrefoil, {
        ...common,
        "stroke-linejoin": "round",
        d: "M 11 11 A 5.5 5.5 0 0 1 21 11 A 5.5 5.5 0 0 1 21 21 A 5.5 5.5 0 0 1 11 21 A 5.5 5.5 0 0 1 11 11 Z"
      })
      return quatrefoil
    }
    default: {
      const other = doc.createElementNS(SVG_NS, "polygon")
      setAttrs(other, { ...common, points: "16,4 28,16 16,28 4,16" })
      return other
    }
  }
}

function createDomainElements(doc: Document, domain: CotDomain, color: string, stale: boolean): SVGElement[] {
  const strokeOpacity = stale ? "0.75" : "1"
  const strokeAttrs: Record<string, string> = {
    fill: "none",
    stroke: color,
    "stroke-width": "1.9",
    "stroke-linecap": "square",
    "stroke-linejoin": "miter",
    "stroke-opacity": strokeOpacity
  }

  switch (domain) {
    case "air": {
      const arc = doc.createElementNS(SVG_NS, "path")
      setAttrs(arc, { ...strokeAttrs, "stroke-linecap": "round", d: "M 11.5 18.5 Q 16 10.5 20.5 18.5" })
      return [arc]
    }
    case "ground": {
      const bar = doc.createElementNS(SVG_NS, "line")
      setAttrs(bar, { ...strokeAttrs, x1: "11.5", y1: "16", x2: "20.5", y2: "16" })
      return [bar]
    }
    case "unit": {
      const bar = doc.createElementNS(SVG_NS, "line")
      setAttrs(bar, { ...strokeAttrs, x1: "11", y1: "17.5", x2: "21", y2: "17.5" })
      const pip = doc.createElementNS(SVG_NS, "rect")
      setAttrs(pip, {
        x: "14.2",
        y: "12.5",
        width: "3.6",
        height: "3.2",
        fill: color,
        "fill-opacity": strokeOpacity
      })
      return [bar, pip]
    }
    case "sea": {
      const wave = doc.createElementNS(SVG_NS, "path")
      setAttrs(wave, { ...strokeAttrs, "stroke-linecap": "round", d: "M 10.5 16.5 Q 13.25 13.5 16 16.5 T 21.5 16.5" })
      return [wave]
    }
    case "subsurface": {
      const sub = doc.createElementNS(SVG_NS, "path")
      setAttrs(sub, { ...strokeAttrs, "stroke-linecap": "round", d: "M 11.5 13.5 Q 16 21.5 20.5 13.5" })
      return [sub]
    }
    default: {
      const dot = doc.createElementNS(SVG_NS, "circle")
      setAttrs(dot, { cx: "16", cy: "16", r: "2", fill: color, "fill-opacity": strokeOpacity })
      return [dot]
    }
  }
}

function buildSymbolClassName(
  affiliation: CotAffiliation,
  domain: CotDomain,
  stale: boolean,
  selected: boolean
): string {
  return `cot-symbol cot-symbol-svg cot-aff-${affiliation} cot-dom-${domain}${stale ? " cot-stale is-stale" : ""}${selected ? " cot-selected is-selected" : ""}`
}

export const defaultCotSymbolRenderer: CotSymbolRenderer = {
  describe: describeCotSymbol,
  render(cotType: string, options?: CotSymbolOptions): SVGSVGElement {
    const doc = options?.document ?? globalThis.document
    if (!doc) {
      throw new Error("renderCotSymbol requires a DOM Document")
    }
    const size = options?.size ?? 24
    const stale = Boolean(options?.stale)
    const selected = Boolean(options?.selected)
    const decorative = Boolean(options?.decorative)
    const affiliation = classifyCotAffiliation(cotType)
    const domain = classifyCotDomain(cotType)
    const color = AFFILIATION_COLORS[affiliation]
    const description = describeCotSymbol(cotType, options)

    const svg = doc.createElementNS(SVG_NS, "svg")
    setAttrs(svg, {
      viewBox: "0 0 32 32",
      width: String(size),
      height: String(size),
      preserveAspectRatio: "xMidYMid meet",
      class: buildSymbolClassName(affiliation, domain, stale, selected),
      "data-affiliation": affiliation,
      "data-domain": domain,
      "data-cot-affiliation": affiliation,
      "data-cot-domain": domain,
      "data-stale": stale ? "true" : "false",
      "data-renderer": "fallback"
    })
    if (decorative) {
      svg.setAttribute("aria-hidden", "true")
    } else {
      svg.setAttribute("role", "img")
      svg.setAttribute("aria-label", description)
    }

    if (selected) {
      const halo = doc.createElementNS(SVG_NS, "rect")
      setAttrs(halo, {
        x: "1.5",
        y: "1.5",
        width: "29",
        height: "29",
        fill: "none",
        stroke: "#dedee4",
        "stroke-width": "1.2",
        "stroke-opacity": "0.85"
      })
      svg.appendChild(halo)
    }

    svg.appendChild(createFrameElement(doc, affiliation, color, stale, selected))
    for (const glyph of createDomainElements(doc, domain, color, stale)) {
      svg.appendChild(glyph)
    }

    if (stale) {
      const marker = doc.createElementNS(SVG_NS, "rect")
      setAttrs(marker, {
        x: "25",
        y: "2",
        width: "5",
        height: "5",
        fill: "#e4c18b",
        stroke: "#101012",
        "stroke-width": "1"
      })
      svg.appendChild(marker)
    }

    return svg
  }
}

function formatMilStdLabel(base: string, options?: CotSymbolOptions): string {
  const parts = [base.trim()]
  if (options?.label?.trim()) parts.push(`(${options.label.trim()})`)
  if (options?.stale) parts.push("stale")
  return parts.join(" ")
}

function appendAstChild(
  doc: Document,
  parent: Element,
  node: SvgChildNode,
  stale: boolean,
  decorative: boolean
): void {
  if (node.kind === "text") {
    if (typeof doc.createTextNode === "function") {
      parent.appendChild(doc.createTextNode(node.text))
    } else {
      parent.textContent = (parent.textContent ?? "") + node.text
    }
    return
  }

  if (decorative && node.tag === "title") {
    return
  }

  if (!ALLOWED_SVG_TAG_SET.has(node.tag)) {
    return
  }

  const el = doc.createElementNS(SVG_NS, node.tag)
  let layer: string | undefined
  if (node.attrs) {
    for (const [key, value] of Object.entries(node.attrs)) {
      if (value === undefined || value === false) continue
      if (key.toLowerCase().startsWith("on")) continue
      const strValue = value === true ? "" : String(value)
      if (key === "data-layer") layer = strValue
      el.setAttribute(key, strValue)
    }
  }

  if (stale) {
    if (layer === "frame" || layer === "frame-stroke") {
      el.setAttribute("stroke-dasharray", "12 8")
    }
    if (layer === "frame" || layer === "frame-fill") {
      el.setAttribute("fill-opacity", "0.72")
    }
  }

  if (node.children) {
    for (const child of node.children) {
      appendAstChild(doc, el, child, stale, decorative)
    }
  }

  parent.appendChild(el)
}

function buildSvgFromMilStdAst(
  doc: Document,
  ast: SvgDocument,
  viewBox: ViewBox,
  meta: {
    readonly size: number
    readonly affiliation: CotAffiliation
    readonly domain: CotDomain
    readonly stale: boolean
    readonly selected: boolean
    readonly decorative: boolean
    readonly description: string
    readonly theme: ThemeName
    readonly sidc?: string | undefined
    readonly markerCode?: string | undefined
  }
): SVGSVGElement {
  const svg = doc.createElementNS(SVG_NS, "svg")
  const viewBoxStr = typeof ast.attrs?.viewBox === "string"
    ? ast.attrs.viewBox
    : `${viewBox.minX} ${viewBox.minY} ${viewBox.width} ${viewBox.height}`

  const rootAttrs: Record<string, string> = {
    viewBox: viewBoxStr,
    width: String(meta.size),
    height: String(meta.size),
    preserveAspectRatio: "xMidYMid meet",
    class: buildSymbolClassName(meta.affiliation, meta.domain, meta.stale, meta.selected),
    "data-affiliation": meta.affiliation,
    "data-domain": meta.domain,
    "data-cot-affiliation": meta.affiliation,
    "data-cot-domain": meta.domain,
    "data-stale": meta.stale ? "true" : "false",
    "data-renderer": "mil-std-icons",
    "data-theme": meta.theme
  }
  if (meta.sidc) {
    rootAttrs["data-sidc"] = meta.sidc
  }
  if (meta.markerCode) {
    rootAttrs["data-marker-code"] = meta.markerCode
  }
  setAttrs(svg, rootAttrs)

  if (meta.decorative) {
    svg.setAttribute("aria-hidden", "true")
  } else {
    svg.setAttribute("role", "img")
    svg.setAttribute("aria-label", meta.description)
  }

  if (meta.selected) {
    const inset = 3
    const ring = doc.createElementNS(SVG_NS, "rect")
    setAttrs(ring, {
      x: String(viewBox.minX + inset),
      y: String(viewBox.minY + inset),
      width: String(Math.max(1, viewBox.width - inset * 2)),
      height: String(Math.max(1, viewBox.height - inset * 2)),
      fill: "none",
      stroke: "#dedee4",
      "stroke-width": "5",
      "stroke-opacity": "0.9",
      "data-layer": "selection-ring"
    })
    svg.appendChild(ring)
  }

  if (ast.children) {
    for (const child of ast.children) {
      if (!meta.decorative && child.kind === "element" && child.tag === "title") {
        const title = doc.createElementNS(SVG_NS, "title")
        appendAstChild(doc, title, { kind: "text", text: meta.description }, false, false)
        svg.appendChild(title)
        continue
      }
      appendAstChild(doc, svg, child, meta.stale, meta.decorative)
    }
  }

  if (meta.stale) {
    const badgeSize = Math.max(20, Math.round(Math.min(viewBox.width, viewBox.height) * 0.17))
    const badge = doc.createElementNS(SVG_NS, "rect")
    setAttrs(badge, {
      x: String(viewBox.minX + viewBox.width - badgeSize - 3),
      y: String(viewBox.minY + 3),
      width: String(badgeSize),
      height: String(badgeSize),
      fill: "#e4c18b",
      stroke: "#101012",
      "stroke-width": "4",
      "data-layer": "stale-badge"
    })
    svg.appendChild(badge)
  }

  return svg
}

export function createMilStdCotRenderer(
  fallback: CotSymbolRenderer = defaultCotSymbolRenderer,
  config?: MilStdCotRendererOptions
): CotSymbolRenderer {
  const theme = config?.theme ?? MIL_STD_THEME
  const registry = config?.registry ?? TAK_SYMBOL_REGISTRY

  function describe(cotType: string, options?: CotSymbolOptions): string {
    try {
      const bridge = cotToSidc(cotType)
      if (bridge.ok) {
        const base = describeSidc(bridge.parsed, {
          entityNameResolver: (symbolSet, entityCode) => registry.getEntityName(symbolSet, entityCode)
        })
        return formatMilStdLabel(base, options)
      }
      const parsed = parseCotType(cotType)
      if (parsed.ok && parsed.value.kind === "non-atom") {
        const marker = getCotTacticalMarker(parsed.value.normalized)
        if (marker) {
          return formatMilStdLabel(marker.name, options)
        }
      }
    } catch {
      // Fall through to built-in fallback description.
    }
    return fallback.describe ? fallback.describe(cotType, options) : describeCotSymbol(cotType, options)
  }

  function render(cotType: string, options?: CotSymbolOptions): SVGSVGElement {
    const doc = options?.document ?? globalThis.document
    if (!doc) {
      throw new Error("renderCotSymbol requires a DOM Document")
    }
    const size = options?.size ?? 24
    const stale = Boolean(options?.stale)
    const selected = Boolean(options?.selected)
    const decorative = Boolean(options?.decorative)
    const affiliation = classifyCotAffiliation(cotType)
    const domain = classifyCotDomain(cotType)

    try {
      const bridge = cotToSidc(cotType)
      if (bridge.ok) {
        const rendered = renderSymbol(bridge.parsed, {
          size,
          theme,
          detail: "auto",
          registry
        })
        const description = formatMilStdLabel(rendered.ariaLabel, options)
        return buildSvgFromMilStdAst(doc, rendered.ast, rendered.viewBox, {
          size,
          affiliation,
          domain,
          stale,
          selected,
          decorative,
          description,
          theme,
          sidc: bridge.sidc
        })
      }

      const parsed = parseCotType(cotType)
      if (parsed.ok && parsed.value.kind === "non-atom") {
        const marker = getCotTacticalMarker(parsed.value.normalized)
        if (marker) {
          const rendered = renderMilStdCotSymbol(parsed.value.normalized, {
            size,
            theme,
            detail: "auto",
            registry
          })
          const description = formatMilStdLabel(rendered.ariaLabel, options)
          return buildSvgFromMilStdAst(doc, rendered.ast, rendered.viewBox, {
            size,
            affiliation,
            domain,
            stale,
            selected,
            decorative,
            description,
            theme,
            markerCode: marker.code
          })
        }
      }
    } catch {
      // Fall back safely to the built-in renderer on any unexpected error.
    }

    return fallback.render(cotType, options)
  }

  return { describe, render }
}

export const milStdCotSymbolRenderer: CotSymbolRenderer = createMilStdCotRenderer(defaultCotSymbolRenderer)

let activeRenderer: CotSymbolRenderer = defaultCotSymbolRenderer

export function setCotSymbolRenderer(renderer: CotSymbolRenderer): void {
  activeRenderer = renderer
}

export function getCotSymbolRenderer(): CotSymbolRenderer {
  return activeRenderer
}

export function renderCotSymbol(cotType: string, options?: CotSymbolOptions): SVGSVGElement {
  return activeRenderer.render(cotType, options)
}

setCotSymbolRenderer(milStdCotSymbolRenderer)
