/**
 * Zero-dependency pluggable tactical symbology seam (ADR-0003 / RT-36).
 *
 * All map markers, list rows, and inspector previews render CoT tracks through
 * `renderCotSymbol(cotType, options)` so a future MIL-STD-2525D/E TypeScript/SVG
 * library can be plugged in behind `CotSymbolRenderer` without refactoring map
 * state or marker lifecycle.
 */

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

const SVG_NS = "http://www.w3.org/2000/svg"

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
      class: `cot-symbol cot-aff-${affiliation} cot-dom-${domain}${stale ? " cot-stale" : ""}${selected ? " cot-selected" : ""}`,
      "data-affiliation": affiliation,
      "data-domain": domain,
      "data-stale": stale ? "true" : "false"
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
