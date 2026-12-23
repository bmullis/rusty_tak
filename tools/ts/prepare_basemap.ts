#!/usr/bin/env node
/**
 * Download a small raster basemap once so Rusty TAK can serve it without internet access.
 *
 * Run this on a machine with internet access, then copy the output directory to the
 * server and start it with --map-basemap DIR. The default source is the public-domain
 * USGS National Map topographic service, which labels roads and named features.
 */
import fs from "node:fs"
import fsp from "node:fs/promises"
import path from "node:path"
import { fileURLToPath } from "node:url"
import { parseArgs } from "node:util"
import sharp from "sharp"

export const USGS_TOPO =
  "https://basemap.nationalmap.gov/arcgis/rest/services/USGSTopo/MapServer/tile/{z}/{y}/{x}"
export const USGS_ATTRIBUTION =
  "USGS The National Map: National Boundaries Dataset, 3DEP Elevation Program, " +
  "Geographic Names Information System, National Hydrography Dataset, National Land Cover " +
  "Database, National Structures Dataset, and National Transportation Dataset"
export const MAX_TILES = 2000
export const MAX_TILE_BYTES = 1024 * 1024

export type TileFormat = "png" | "jpg"

const PNG_MAGIC = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])
const JPEG_MAGIC = Buffer.from([0xff, 0xd8, 0xff])

export interface TileRange {
  readonly minX: number
  readonly maxX: number
  readonly minY: number
  readonly maxY: number
}

export function tileRange(
  west: number,
  south: number,
  east: number,
  north: number,
  zoom: number
): TileRange {
  const n = 2 ** zoom
  const column = (lon: number): number => Math.min(n - 1, Math.floor(((lon + 180) / 360) * n))
  const row = (lat: number): number => {
    const rad = (lat * Math.PI) / 180
    return Math.min(
      n - 1,
      Math.floor(((1 - Math.asinh(Math.tan(rad)) / Math.PI) / 2) * n)
    )
  }
  return {
    minX: column(west),
    maxX: column(east),
    minY: row(north),
    maxY: row(south)
  }
}

export function imageFormat(data: Uint8Array): TileFormat | null {
  const buf = Buffer.isBuffer(data) ? data : Buffer.from(data.buffer, data.byteOffset, data.byteLength)
  if (buf.byteLength >= PNG_MAGIC.byteLength && buf.subarray(0, PNG_MAGIC.byteLength).equals(PNG_MAGIC)) {
    return "png"
  }
  if (buf.byteLength >= JPEG_MAGIC.byteLength && buf.subarray(0, JPEG_MAGIC.byteLength).equals(JPEG_MAGIC)) {
    return "jpg"
  }
  return null
}

// Precompute Pillow ImageOps.colorize("#dedee3", "#111114", mid="#77777e") lookup table.
const BLACK_RGB = [0xde, 0xde, 0xe3] as const
const MID_RGB = [0x77, 0x77, 0x7e] as const
const WHITE_RGB = [0x11, 0x11, 0x14] as const
const SOURCE_BLEND = 0.09
const DARK_BLEND = 1 - SOURCE_BLEND

const COLORIZE_LUT = new Uint8Array(256 * 3)
for (let luma = 0; luma < 256; luma += 1) {
  let r: number
  let g: number
  let b: number
  if (luma <= 127) {
    const t = luma / 127
    r = BLACK_RGB[0] + (MID_RGB[0] - BLACK_RGB[0]) * t
    g = BLACK_RGB[1] + (MID_RGB[1] - BLACK_RGB[1]) * t
    b = BLACK_RGB[2] + (MID_RGB[2] - BLACK_RGB[2]) * t
  } else {
    const t = (luma - 127) / 128
    r = MID_RGB[0] + (WHITE_RGB[0] - MID_RGB[0]) * t
    g = MID_RGB[1] + (WHITE_RGB[1] - MID_RGB[1]) * t
    b = MID_RGB[2] + (WHITE_RGB[2] - MID_RGB[2]) * t
  }
  COLORIZE_LUT[luma * 3] = Math.round(r)
  COLORIZE_LUT[luma * 3 + 1] = Math.round(g)
  COLORIZE_LUT[luma * 3 + 2] = Math.round(b)
}

/**
 * Reverse paper and ink luminance (`#dedee3` -> `#77777e` -> `#111114`)
 * and blend in 9% of the source color while preserving alpha when present.
 */
export async function darkenTopo(data: Uint8Array, kind: TileFormat): Promise<Buffer> {
  const input = Buffer.isBuffer(data) ? data : Buffer.from(data)
  const meta = await sharp(input).metadata()
  const preserveAlpha = kind === "png" && Boolean(meta.hasAlpha)

  if (preserveAlpha) {
    const { data: pixels, info } = await sharp(input)
      .ensureAlpha()
      .raw()
      .toBuffer({ resolveWithObject: true })
    const out = Buffer.from(pixels)
    for (let i = 0; i < out.length; i += 4) {
      const r = out[i] ?? 0
      const g = out[i + 1] ?? 0
      const b = out[i + 2] ?? 0
      const luma = Math.min(255, Math.max(0, Math.round(0.299 * r + 0.587 * g + 0.114 * b)))
      const lutIdx = luma * 3
      const dr = COLORIZE_LUT[lutIdx] ?? 0
      const dg = COLORIZE_LUT[lutIdx + 1] ?? 0
      const db = COLORIZE_LUT[lutIdx + 2] ?? 0
      out[i] = Math.round(dr * DARK_BLEND + r * SOURCE_BLEND)
      out[i + 1] = Math.round(dg * DARK_BLEND + g * SOURCE_BLEND)
      out[i + 2] = Math.round(db * DARK_BLEND + b * SOURCE_BLEND)
      // out[i + 3] alpha preserved verbatim
    }
    return sharp(out, {
      raw: { width: info.width, height: info.height, channels: 4 }
    })
      .png()
      .toBuffer()
  }

  const { data: pixels, info } = await sharp(input)
    .removeAlpha()
    .raw()
    .toBuffer({ resolveWithObject: true })
  const out = Buffer.from(pixels)
  for (let i = 0; i < out.length; i += 3) {
    const r = out[i] ?? 0
    const g = out[i + 1] ?? 0
    const b = out[i + 2] ?? 0
    const luma = Math.min(255, Math.max(0, Math.round(0.299 * r + 0.587 * g + 0.114 * b)))
    const lutIdx = luma * 3
    const dr = COLORIZE_LUT[lutIdx] ?? 0
    const dg = COLORIZE_LUT[lutIdx + 1] ?? 0
    const db = COLORIZE_LUT[lutIdx + 2] ?? 0
    out[i] = Math.round(dr * DARK_BLEND + r * SOURCE_BLEND)
    out[i + 1] = Math.round(dg * DARK_BLEND + g * SOURCE_BLEND)
    out[i + 2] = Math.round(db * DARK_BLEND + b * SOURCE_BLEND)
  }
  const pipeline = sharp(out, {
    raw: { width: info.width, height: info.height, channels: 3 }
  })
  return kind === "jpg" ? pipeline.jpeg({ quality: 90 }).toBuffer() : pipeline.png().toBuffer()
}

function usage(): string {
  return [
    "Usage: node tools/ts/prepare_basemap.ts --bounds WEST,SOUTH,EAST,NORTH --name NAME --out DIR [options]",
    "",
    "Options:",
    "  --bounds WEST,SOUTH,EAST,NORTH  Decimal degrees, e.g. -110.02,34.975,-109.95,35.03",
    "  --min-zoom N                    Minimum zoom level (default: 11)",
    "  --max-zoom N                    Maximum zoom level (default: 16)",
    "  --name NAME                     Name shown to map operators (required)",
    `  --source URL                    Tile URL with {z}, {x} and {y} (default: USGS Topo)`,
    "  --attribution TEXT              Required with a non-default --source",
    "  --out DIR                       New directory to create (required)",
    "  --delay SECONDS                 Seconds between requests (default: 0.1)",
    "  --dark                          Render light topographic tiles for low light",
    "  -h, --help                      Show this help message"
  ].join("\n")
}

function parseIntArg(name: string, raw: string): number {
  if (!/^-?\d+$/.test(raw.trim())) {
    throw new Error(`${name} must be an integer, got "${raw}"`)
  }
  return Number.parseInt(raw, 10)
}

function parseFloatArg(name: string, raw: string): number {
  const val = Number(raw)
  if (!Number.isFinite(val)) {
    throw new Error(`${name} must be a finite number, got "${raw}"`)
  }
  return val
}

async function fetchTileBounded(url: string): Promise<Buffer> {
  const response = await fetch(url, {
    headers: { "User-Agent": "rusty-tak-basemap-prep" },
    signal: AbortSignal.timeout(30_000)
  })
  if (!response.ok || !response.body) {
    throw new Error(`HTTP ${response.status} fetching ${url}`)
  }
  const reader = response.body.getReader()
  const chunks: Uint8Array[] = []
  let total = 0
  while (true) {
    const { done, value } = await reader.read()
    if (done) break
    if (!value) continue
    total += value.byteLength
    if (total > MAX_TILE_BYTES) {
      await reader.cancel()
      throw new Error(`Tile exceeds ${MAX_TILE_BYTES} byte limit at ${url}; nothing was published`)
    }
    chunks.push(value)
  }
  return Buffer.concat(chunks)
}

function sleep(ms: number): Promise<void> {
  if (ms <= 0) return Promise.resolve()
  return new Promise((resolve) => setTimeout(resolve, ms))
}

export async function main(argv: readonly string[] = process.argv.slice(2)): Promise<number> {
  const parsed = parseArgs({
    args: [...argv],
    allowPositionals: false,
    options: {
      bounds: { type: "string" },
      "min-zoom": { type: "string", default: "11" },
      "max-zoom": { type: "string", default: "16" },
      name: { type: "string" },
      source: { type: "string", default: USGS_TOPO },
      attribution: { type: "string" },
      out: { type: "string" },
      delay: { type: "string", default: "0.1" },
      dark: { type: "boolean", default: false },
      help: { type: "boolean", short: "h", default: false }
    }
  })

  if (parsed.values.help) {
    process.stdout.write(`${usage()}\n`)
    return 0
  }

  const boundsRaw = parsed.values.bounds
  const name = parsed.values.name
  const outRaw = parsed.values.out
  if (!boundsRaw || !name || !outRaw) {
    process.stderr.write(`Error: --bounds, --name, and --out are required.\n\n${usage()}\n`)
    return 2
  }

  const parts = boundsRaw.split(",")
  if (parts.length !== 4) {
    process.stderr.write("Error: --bounds needs four comma-separated numbers\n")
    return 2
  }
  const nums = parts.map((v) => Number(v))
  const [west, south, east, north] = nums
  if (
    west === undefined ||
    south === undefined ||
    east === undefined ||
    north === undefined ||
    nums.some((v) => !Number.isFinite(v))
  ) {
    process.stderr.write("Error: --bounds needs four comma-separated numbers\n")
    return 2
  }
  if (!(-180 <= west && west < east && east <= 180 && -85 <= south && south < north && north <= 85)) {
    process.stderr.write("Error: --bounds must be WEST,SOUTH,EAST,NORTH within Web Mercator limits\n")
    return 2
  }

  const minZoom = parseIntArg("--min-zoom", parsed.values["min-zoom"])
  const maxZoom = parseIntArg("--max-zoom", parsed.values["max-zoom"])
  if (!(0 <= minZoom && minZoom <= maxZoom && maxZoom <= 20)) {
    process.stderr.write("Error: zoom levels must satisfy 0 <= min <= max <= 20\n")
    return 2
  }

  const delaySec = parseFloatArg("--delay", parsed.values.delay)
  if (delaySec < 0) {
    process.stderr.write("Error: --delay must be non-negative\n")
    return 2
  }

  const source = parsed.values.source
  if (
    !source.startsWith("https://") ||
    !source.includes("{z}") ||
    !source.includes("{x}") ||
    !source.includes("{y}")
  ) {
    process.stderr.write("Error: --source must be an HTTPS URL containing {z}, {x} and {y}\n")
    return 2
  }

  const attribution = parsed.values.attribution || (source === USGS_TOPO ? USGS_ATTRIBUTION : null)
  if (!attribution) {
    process.stderr.write("Error: --attribution is required with a custom --source\n")
    return 2
  }

  const outDir = path.resolve(outRaw)
  if (fs.existsSync(outDir)) {
    process.stderr.write(`Error: ${outDir} already exists; choose a new directory\n`)
    return 2
  }

  const plan: Array<readonly [zoom: number, x: number, y: number]> = []
  for (let zoom = minZoom; zoom <= maxZoom; zoom += 1) {
    const range = tileRange(west, south, east, north, zoom)
    for (let x = range.minX; x <= range.maxX; x += 1) {
      for (let y = range.minY; y <= range.maxY; y += 1) {
        plan.push([zoom, x, y])
      }
    }
  }
  if (plan.length > MAX_TILES) {
    process.stderr.write(
      `Error: ${plan.length} tiles requested; reduce the area or zoom range (limit ${MAX_TILES})\n`
    )
    return 2
  }

  const staging = path.join(path.dirname(outDir), `${path.basename(outDir)}.partial`)
  await fsp.mkdir(path.dirname(outDir), { recursive: true })
  try {
    await fsp.mkdir(staging)
  } catch (err) {
    if ((err as NodeJS.ErrnoException | null)?.code === "EEXIST") {
      process.stderr.write(
        `Error: staging directory ${staging} already exists from an interrupted run; inspect or remove it before retrying\n`
      )
      return 2
    }
    throw err
  }
  const dark = Boolean(parsed.values.dark)
  let kind: TileFormat | null = null

  for (let idx = 0; idx < plan.length; idx += 1) {
    const entry = plan[idx]
    if (!entry) continue
    const [zoom, x, y] = entry
    const url = source
      .replaceAll("{z}", String(zoom))
      .replaceAll("{x}", String(x))
      .replaceAll("{y}", String(y))
    let data = await fetchTileBounded(url)
    const found = imageFormat(data)
    if (data.byteLength > MAX_TILE_BYTES || found === null || (kind !== null && found !== kind)) {
      throw new Error(`Unexpected tile content from ${url}; nothing was published`)
    }
    kind = found
    if (dark) {
      data = await darkenTopo(data, kind)
      if (data.byteLength > MAX_TILE_BYTES) {
        throw new Error(`Dark tile exceeds the size limit at ${url}; nothing was published`)
      }
    }
    const tileDir = path.join(staging, String(zoom), String(x))
    await fsp.mkdir(tileDir, { recursive: true })
    await fsp.writeFile(path.join(tileDir, `${y}.${kind}`), data)
    const count = idx + 1
    if (count % 50 === 0 || count === plan.length) {
      process.stderr.write(`${count}/${plan.length} tiles\n`)
    }
    await sleep(delaySec * 1000)
  }

  const preparedIso = `${new Date().toISOString().slice(0, 19)}+00:00`
  const metadata = {
    name,
    attribution,
    bounds: [west, south, east, north],
    minzoom: minZoom,
    maxzoom: maxZoom,
    format: kind,
    source,
    tone: dark ? "dark" : "source",
    prepared: preparedIso,
    tiles: plan.length
  }
  await fsp.writeFile(
    path.join(staging, "metadata.json"),
    `${JSON.stringify(metadata, null, 2)}\n`,
    "utf8"
  )
  await fsp.rename(staging, outDir)
  process.stdout.write(`Prepared ${plan.length} ${kind ?? "unknown"} tiles in ${outDir}\n`)
  return 0
}

const isEntrypoint =
  process.argv[1] !== undefined && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)

if (isEntrypoint) {
  main()
    .then((code) => {
      process.exitCode = code
    })
    .catch((err: unknown) => {
      process.stderr.write(`${err instanceof Error ? err.message : String(err)}\n`)
      process.exitCode = 1
    })
}
