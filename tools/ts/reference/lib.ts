/**
 * Shared Node 24 TypeScript helpers for reference interoperability scripts:
 * mTLS sockets, verified HTTPS requests, CoT XML + TAK Protocol v1 wire codec,
 * deterministic ZIP construction, OpenSSL/Docker execution, and disposable temp dirs.
 */
import assert from "node:assert/strict"
import { execFileSync, spawnSync } from "node:child_process"
import crypto from "node:crypto"
import fs from "node:fs"
import https from "node:https"
import net from "node:net"
import os from "node:os"
import path from "node:path"
import tls from "node:tls"
import { fileURLToPath } from "node:url"
import zlib from "node:zlib"
import { Schema } from "effect"
import {
  REPO_ROOT,
  buildZipBuffer,
  freePort,
  makeSolidPng,
  opensslCommand,
  readZipEntries,
  sleep,
  xmlEscape,
  xmlUnescape
} from "../lib/map_harness.ts"

export {
  REPO_ROOT,
  buildZipBuffer,
  freePort,
  makeSolidPng,
  opensslCommand,
  readZipEntries,
  sleep,
  xmlEscape,
  xmlUnescape
}

export const REFERENCE_DIR = path.join(REPO_ROOT, "tools", "reference")

export const HttpsRequestCaseSchema = Schema.Struct({
  name: Schema.String,
  method: Schema.String,
  path: Schema.String,
  authenticated: Schema.Boolean,
  status: Schema.Number,
  response_fields: Schema.optional(Schema.Array(Schema.String)),
  response: Schema.optional(Schema.Record(Schema.String, Schema.Unknown))
})
export type HttpsRequestCase = Schema.Schema.Type<typeof HttpsRequestCaseSchema>
export const HttpsRequestCaseListSchema = Schema.Array(HttpsRequestCaseSchema)

export function isMainModule(metaUrl: string): boolean {
  const argv1 = process.argv[1]
  if (!argv1) return false
  try {
    return fs.realpathSync(fileURLToPath(metaUrl)) === fs.realpathSync(argv1)
  } catch {
    return path.resolve(fileURLToPath(metaUrl)) === path.resolve(argv1)
  }
}

export function isInsideOrEqual(candidate: string, ancestor: string): boolean {
  const rel = path.relative(path.resolve(ancestor), path.resolve(candidate))
  return rel === "" || (!rel.startsWith("..") && !path.isAbsolute(rel))
}

export class TempDir implements AsyncDisposable {
  readonly path: string
  private removed = false

  private constructor(dirPath: string) {
    this.path = dirPath
  }

  static create(prefix: string): TempDir {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix))
    fs.chmodSync(dir, 0o700)
    return new TempDir(dir)
  }

  join(...segments: string[]): string {
    return path.join(this.path, ...segments)
  }

  cleanup(): void {
    if (this.removed) return
    this.removed = true
    fs.rmSync(this.path, { recursive: true, force: true })
  }

  async [Symbol.asyncDispose](): Promise<void> {
    this.cleanup()
  }
}

export function sha256Bytes(data: Buffer | string): string {
  return crypto.createHash("sha256").update(data).digest("hex")
}

export function sha256File(filePath: string): string {
  return sha256Bytes(fs.readFileSync(filePath))
}

export function pemLeafToDer(pem: string): Buffer {
  const marker = "-----END CERTIFICATE-----"
  const endIdx = pem.indexOf(marker)
  const leafPem = endIdx >= 0 ? pem.slice(0, endIdx + marker.length) : pem
  const beginIdx = leafPem.indexOf("-----BEGIN CERTIFICATE-----")
  if (beginIdx < 0) {
    throw new Error("Invalid PEM certificate: missing BEGIN CERTIFICATE header")
  }
  const base64Body = leafPem
    .slice(beginIdx)
    .replace(/-----BEGIN CERTIFICATE-----/g, "")
    .replace(/-----END CERTIFICATE-----/g, "")
    .replace(/\s+/g, "")
  return Buffer.from(base64Body, "base64")
}

export function certPemSha256(pemPath: string): string {
  return sha256Bytes(pemLeafToDer(fs.readFileSync(pemPath, "utf8")))
}

export function randomHex(bytes: number): string {
  return crypto.randomBytes(bytes).toString("hex")
}

export function randomTokenUrlSafe(bytes: number): string {
  return crypto.randomBytes(bytes).toString("base64url")
}

export function checkPortAvailable(port: number, host: string = "127.0.0.1"): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    const server = net.createServer()
    server.unref()
    server.once("error", reject)
    server.listen({ host, port, exclusive: true }, () => {
      server.close((err) => {
        if (err) reject(err)
        else resolve()
      })
    })
  })
}

export async function allocateFreePorts(count: number, host: string = "127.0.0.1"): Promise<number[]> {
  const servers: net.Server[] = []
  const ports: number[] = []
  try {
    for (let i = 0; i < count; i += 1) {
      const server = net.createServer()
      await new Promise<void>((resolve, reject) => {
        server.once("error", reject)
        server.listen(0, host, () => resolve())
      })
      const addr = server.address()
      if (!addr || typeof addr === "string") {
        throw new Error("Failed to determine ephemeral port")
      }
      servers.push(server)
      ports.push(addr.port)
    }
    return ports
  } finally {
    await Promise.all(
      servers.map(
        (s) =>
          new Promise<void>((resolve) => {
            s.close(() => resolve())
          })
      )
    )
  }
}

export async function withTimeout<T>(
  promise: Promise<T>,
  timeoutMs: number,
  message: string,
  onTimeout?: () => void
): Promise<T> {
  let timer: NodeJS.Timeout | undefined
  const timeoutPromise = new Promise<never>((_, reject) => {
    timer = setTimeout(() => {
      onTimeout?.()
      reject(new Error(message))
    }, timeoutMs)
  })
  try {
    return await Promise.race([promise, timeoutPromise])
  } finally {
    if (timer !== undefined) clearTimeout(timer)
  }
}

export async function waitFor(
  check: () => boolean | Promise<boolean>,
  description: string,
  timeoutMs: number = 180_000,
  intervalMs: number = 2_000
): Promise<void> {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    if (await check()) return
    await sleep(intervalMs)
  }
  throw new Error(`Timed out waiting for ${description}`)
}

export interface CommandResult {
  readonly status: number
  readonly stdout: string
  readonly stderr: string
}

export function runCommand(
  cmd: string,
  args: readonly string[],
  options?: {
    readonly cwd?: string
    readonly env?: NodeJS.ProcessEnv
    readonly input?: string | Buffer
    readonly timeoutMs?: number
  }
): CommandResult {
  const result = spawnSync(cmd, [...args], {
    cwd: options?.cwd,
    env: options?.env,
    input: options?.input,
    timeout: options?.timeoutMs ?? 240_000,
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024
  })
  if (result.error) {
    throw result.error
  }
  return {
    status: result.status ?? 1,
    stdout: result.stdout ?? "",
    stderr: result.stderr ?? ""
  }
}

export function runCommandChecked(
  cmd: string,
  args: readonly string[],
  options?: {
    readonly cwd?: string
    readonly env?: NodeJS.ProcessEnv
    readonly input?: string | Buffer
    readonly timeoutMs?: number
  }
): string {
  const res = runCommand(cmd, args, options)
  if (res.status !== 0) {
    throw new Error(
      `Command failed (exit ${res.status}): ${cmd} ${args.join(" ")}\n${res.stdout}${res.stderr}`
    )
  }
  return res.stdout
}

export function gitHead(cwd: string = REPO_ROOT): string {
  return execFileSync("git", ["rev-parse", "HEAD"], { cwd, encoding: "utf8" }).trim()
}

export function formatUtcIso(date: Date, precision: "milliseconds" | "seconds" = "milliseconds"): string {
  const iso = date.toISOString()
  return precision === "seconds" ? iso.replace(/\.\d{3}Z$/, "Z") : iso
}

export interface Test001Options {
  readonly uid?: string
  readonly type?: string
  readonly how?: string
  readonly callsign?: string
  readonly remarks?: string
  readonly lat?: string
  readonly lon?: string
  readonly hae?: string
  readonly ce?: string
  readonly le?: string
  readonly staleSeconds?: number
  readonly detailExtra?: string
  readonly trailingNewline?: boolean
  readonly now?: Date
}

export function buildTest001EventBytes(options: Test001Options = {}): Buffer {
  const now = options.now ?? new Date()
  const stale = new Date(now.getTime() + (options.staleSeconds ?? 300) * 1000)
  const uid = xmlEscape(options.uid ?? "rustytak-test-001")
  const type = xmlEscape(options.type ?? "a-f-G-U-C")
  const how = xmlEscape(options.how ?? "m-g")
  const callsign = xmlEscape(options.callsign ?? "TEST-001")
  const remarks = xmlEscape(options.remarks ?? "Synthetic local interoperability test")
  const lat = xmlEscape(options.lat ?? "35.0000")
  const lon = xmlEscape(options.lon ?? "-110.0000")
  const hae = xmlEscape(options.hae ?? "0")
  const ce = xmlEscape(options.ce ?? "9999999")
  const le = xmlEscape(options.le ?? "9999999")
  const extra = options.detailExtra ?? ""
  const xml =
    `<event version="2.0" uid="${uid}" type="${type}" how="${how}" ` +
    `time="${formatUtcIso(now)}" start="${formatUtcIso(now)}" stale="${formatUtcIso(stale)}">` +
    `<point lat="${lat}" lon="${lon}" hae="${hae}" ce="${ce}" le="${le}" />` +
    `<detail><contact callsign="${callsign}" /><remarks>${remarks}</remarks>${extra}</detail></event>` +
    (options.trailingNewline === false ? "" : "\n")
  return Buffer.from(xml, "utf8")
}

export function parseXmlAttributes(attrText: string): Record<string, string> {
  const attrs: Record<string, string> = {}
  const re = /([A-Za-z_][\w:.-]*)\s*=\s*(?:"([^"]*)"|'([^']*)')/g
  let match: RegExpExecArray | null
  while ((match = re.exec(attrText)) !== null) {
    const key = match[1]
    const rawVal = match[2] ?? match[3] ?? ""
    if (key) attrs[key] = xmlUnescape(rawVal)
  }
  return attrs
}

export function extractTagAttributes(xml: string, tag: string): Record<string, string> {
  const re = new RegExp(`<${tag}\\b([^>]*?)\\/?>`)
  const match = xml.match(re)
  return match?.[1] ? parseXmlAttributes(match[1]) : {}
}

export function extractTagText(xml: string, tag: string): string | null {
  const re = new RegExp(`<${tag}\\b[^>]*>([\\s\\S]*?)<\\/${tag}>`)
  const match = xml.match(re)
  if (match?.[1] === undefined) return null
  return xmlUnescape(match[1])
}

export function extractDetailInnerXml(xml: string): string {
  const startMarker = "<detail>"
  const endMarker = "</detail>"
  const start = xml.indexOf(startMarker)
  if (start < 0) return ""
  const end = xml.indexOf(endMarker, start + startMarker.length)
  if (end < 0) return ""
  return xml.slice(start + startMarker.length, end)
}

export function extractDetailXml(xml: string): string {
  const match = xml.match(/<detail\b[^>]*>[\s\S]*?<\/detail>|<detail\b[^>]*\/>/)
  return match?.[0] ?? ""
}

export interface XmlEventSummary {
  readonly uid: string
  readonly type: string
  readonly how: string
  readonly time: string
  readonly start: string
  readonly stale: string
  readonly point: Record<string, string>
  readonly callsign: string | null
  readonly remarks: string | null
  readonly detailXml: string
}

export function parseXmlEventSummary(xml: string): XmlEventSummary {
  const eventAttrs = extractTagAttributes(xml, "event")
  const pointAttrs = extractTagAttributes(xml, "point")
  const contactAttrs = extractTagAttributes(xml, "contact")
  const remarks = extractTagText(xml, "remarks")
  return {
    uid: eventAttrs.uid ?? "",
    type: eventAttrs.type ?? "",
    how: eventAttrs.how ?? "",
    time: eventAttrs.time ?? "",
    start: eventAttrs.start ?? "",
    stale: eventAttrs.stale ?? "",
    point: pointAttrs,
    callsign: contactAttrs.callsign ?? null,
    remarks,
    detailXml: extractDetailXml(xml)
  }
}

export function extractPreferenceEntries(prefXml: string, key: string): string[] {
  const values: string[] = []
  const re = /<entry\b([^>]*)>([\s\S]*?)<\/entry>/g
  let match: RegExpExecArray | null
  while ((match = re.exec(prefXml)) !== null) {
    const attrs = parseXmlAttributes(match[1] ?? "")
    if (attrs.key === key) {
      values.push(xmlUnescape(match[2] ?? ""))
    }
  }
  return values
}

export function redactTokens(value: unknown): unknown {
  if (Array.isArray(value)) {
    return value.map((item) => redactTokens(item))
  }
  if (value !== null && typeof value === "object") {
    const out: Record<string, unknown> = {}
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
      out[k] = k === "token" ? "<redacted>" : redactTokens(v)
    }
    return out
  }
  return value
}

export function parseCsvRows(text: string): string[][] {
  const rows: string[][] = []
  let row: string[] = []
  let field = ""
  let inQuotes = false
  let i = 0
  while (i < text.length) {
    const ch = text[i]
    if (inQuotes) {
      if (ch === '"') {
        if (text[i + 1] === '"') {
          field += '"'
          i += 2
          continue
        }
        inQuotes = false
        i += 1
        continue
      }
      field += ch
      i += 1
      continue
    }
    if (ch === '"') {
      inQuotes = true
      i += 1
      continue
    }
    if (ch === ",") {
      row.push(field)
      field = ""
      i += 1
      continue
    }
    if (ch === "\r" || ch === "\n") {
      if (ch === "\r" && text[i + 1] === "\n") i += 2
      else i += 1
      row.push(field)
      field = ""
      if (row.length > 1 || (row.length === 1 && row[0] !== "")) {
        rows.push(row)
      }
      row = []
      continue
    }
    field += ch
    i += 1
  }
  if (field.length > 0 || row.length > 0) {
    row.push(field)
    rows.push(row)
  }
  return rows
}

/**
 * Pure TypeScript TAK Protocol v1 protobuf/varint encoder & decoder.
 */
export function encodeVarint(value: number | bigint): Buffer {
  let n = typeof value === "bigint" ? value : BigInt(value)
  if (n < 0n) {
    throw new RangeError(`Varint cannot encode negative value: ${n}`)
  }
  const bytes: number[] = []
  while (n >= 0x80n) {
    bytes.push(Number((n & 0x7fn) | 0x80n))
    n >>= 7n
  }
  bytes.push(Number(n))
  return Buffer.from(bytes)
}

export function decodeVarint(
  data: Buffer,
  startOffset: number = 0
): { readonly value: bigint; readonly nextOffset: number } {
  let result = 0n
  let offset = startOffset
  for (let shift = 0n; shift < 70n; shift += 7n) {
    if (offset >= data.byteLength) {
      throw new RangeError("Truncated varint")
    }
    const byte = data[offset]!
    offset += 1
    result |= BigInt(byte & 0x7f) << shift
    if (byte < 0x80) {
      return { value: result, nextOffset: offset }
    }
  }
  throw new Error("Varint overflow")
}

export function encodeLengthDelimitedField(fieldNumber: number, value: Buffer | string): Buffer {
  const bytes = typeof value === "string" ? Buffer.from(value, "utf8") : value
  return Buffer.concat([encodeVarint(fieldNumber * 8 + 2), encodeVarint(bytes.byteLength), bytes])
}

export function encodeFloat64Field(fieldNumber: number, value: number): Buffer {
  const buf = Buffer.alloc(8)
  buf.writeDoubleLE(value, 0)
  return Buffer.concat([encodeVarint(fieldNumber * 8 + 1), buf])
}

export function encodeTakV1Frame(xml: string): Buffer {
  const eventAttrs = extractTagAttributes(xml, "event")
  const pointAttrs = extractTagAttributes(xml, "point")
  const requireAttr = (attrs: Record<string, string>, key: string, ctx: string): string => {
    const val = attrs[key]
    if (val === undefined) throw new Error(`Missing required ${ctx} attribute "${key}"`)
    return val
  }

  const parts: Buffer[] = [
    encodeLengthDelimitedField(1, requireAttr(eventAttrs, "type", "event")),
    encodeLengthDelimitedField(5, requireAttr(eventAttrs, "uid", "event"))
  ]

  for (const [fieldNo, key] of [
    [6, "time"],
    [7, "start"],
    [8, "stale"]
  ] as const) {
    const ms = Date.parse(requireAttr(eventAttrs, key, "event"))
    if (!Number.isFinite(ms)) {
      throw new Error(`Invalid ISO timestamp for ${key}`)
    }
    parts.push(encodeVarint(fieldNo * 8), encodeVarint(BigInt(Math.trunc(ms))))
  }

  parts.push(encodeLengthDelimitedField(9, requireAttr(eventAttrs, "how", "event")))

  for (const [fieldNo, key] of [
    [10, "lat"],
    [11, "lon"],
    [12, "hae"],
    [13, "ce"],
    [14, "le"]
  ] as const) {
    const num = Number(requireAttr(pointAttrs, key, "point"))
    if (!Number.isFinite(num)) {
      throw new Error(`Invalid float for point.${key}`)
    }
    parts.push(encodeFloat64Field(fieldNo, num))
  }

  const detailInner = extractDetailInnerXml(xml)
  parts.push(encodeLengthDelimitedField(15, encodeLengthDelimitedField(1, detailInner)))

  const body = Buffer.concat(parts)
  const message = encodeLengthDelimitedField(2, body)
  return Buffer.concat([Buffer.from([0xbf]), encodeVarint(message.byteLength), message])
}

export type ProtobufFieldValue = bigint | number | Buffer | string

export function decodeProtobufFields(data: Buffer): Map<number, ProtobufFieldValue> {
  const out = new Map<number, ProtobufFieldValue>()
  let offset = 0
  while (offset < data.byteLength) {
    const keyDecoded = decodeVarint(data, offset)
    offset = keyDecoded.nextOffset
    const key = Number(keyDecoded.value)
    const wire = key & 7
    const tag = key >> 3
    if (wire === 0) {
      const val = decodeVarint(data, offset)
      offset = val.nextOffset
      out.set(tag, val.value)
    } else if (wire === 1) {
      if (offset + 8 > data.byteLength) throw new RangeError("Truncated 64-bit protobuf field")
      out.set(tag, data.readDoubleLE(offset))
      offset += 8
    } else if (wire === 2) {
      const len = decodeVarint(data, offset)
      offset = len.nextOffset
      const byteLen = Number(len.value)
      if (offset + byteLen > data.byteLength) throw new RangeError("Truncated length-delimited field")
      out.set(tag, Buffer.from(data.subarray(offset, offset + byteLen)))
      offset += byteLen
    } else if (wire === 5) {
      if (offset + 4 > data.byteLength) throw new RangeError("Truncated 32-bit protobuf field")
      out.set(tag, data.subarray(offset, offset + 4).toString("hex"))
      offset += 4
    } else {
      throw new Error(`Unexpected protobuf wire type: ${wire}`)
    }
  }
  return out
}

export interface DecodedTakV1Frame {
  readonly encoding: "protobuf"
  readonly hex: string
  readonly uid: string
  readonly type: string
  readonly how: string
  readonly time: number
  readonly start: number
  readonly stale: number
  readonly point: {
    readonly lat: number
    readonly lon: number
    readonly hae: number
    readonly ce: number
    readonly le: number
  }
  readonly detail: string
}

export function decodeTakV1Frame(frame: Buffer): DecodedTakV1Frame {
  if (frame.byteLength < 2 || frame[0] !== 0xbf) {
    throw new Error(`Expected TAK v1 magic 0xbf; got ${frame.subarray(0, 16).toString("hex")}`)
  }
  const lenDecoded = decodeVarint(frame, 1)
  const payloadLen = Number(lenDecoded.value)
  const payload = frame.subarray(lenDecoded.nextOffset, lenDecoded.nextOffset + payloadLen)
  const takMsg = decodeProtobufFields(payload)
  const cotBytes = takMsg.get(2)
  assert.ok(Buffer.isBuffer(cotBytes), "TAK message missing cotEvent field 2")
  const cot = decodeProtobufFields(cotBytes)
  const detailBytes = cot.get(15)
  const detailFields = Buffer.isBuffer(detailBytes)
    ? decodeProtobufFields(detailBytes)
    : new Map<number, ProtobufFieldValue>()

  const getStr = (map: Map<number, ProtobufFieldValue>, tag: number): string => {
    const v = map.get(tag)
    return Buffer.isBuffer(v) ? v.toString("utf8") : ""
  }
  const getNum = (map: Map<number, ProtobufFieldValue>, tag: number): number => {
    const v = map.get(tag)
    if (typeof v === "number") return v
    if (typeof v === "bigint") return Number(v)
    return 0
  }

  return {
    encoding: "protobuf",
    hex: frame.toString("hex"),
    uid: getStr(cot, 5),
    type: getStr(cot, 1),
    how: getStr(cot, 9),
    time: getNum(cot, 6),
    start: getNum(cot, 7),
    stale: getNum(cot, 8),
    point: {
      lat: getNum(cot, 10),
      lon: getNum(cot, 11),
      hae: getNum(cot, 12),
      ce: getNum(cot, 13),
      le: getNum(cot, 14)
    },
    detail: getStr(detailFields, 1)
  }
}

export function encodeDosDate(year: number, month: number, day: number): number {
  return (((year - 1980) & 0x7f) << 9) | ((month & 0x0f) << 5) | (day & 0x1f)
}

export function encodeDosTime(hour: number, minute: number, second: number): number {
  return ((hour & 0x1f) << 11) | ((minute & 0x3f) << 5) | ((Math.floor(second / 2)) & 0x1f)
}

export interface DeterministicZipEntry {
  readonly name: string
  readonly data: Buffer | string
  readonly dosDate?: number
  readonly dosTime?: number
  readonly externalAttr?: number
}

/**
 * Build a deterministic uncompressed (ZIP_STORED) archive with explicit DOS
 * timestamps and external file attributes (matching Python `zipfile.ZipInfo`).
 */
export function buildDeterministicZip(entries: readonly DeterministicZipEntry[]): Buffer {
  const localParts: Buffer[] = []
  const centralParts: Buffer[] = []
  let offset = 0

  for (const entry of entries) {
    const nameBuf = Buffer.from(entry.name, "utf8")
    const dataBuf = typeof entry.data === "string" ? Buffer.from(entry.data, "utf8") : entry.data
    const crc = zlib.crc32(dataBuf) >>> 0
    const dosTime = entry.dosTime ?? encodeDosTime(0, 0, 0)
    const dosDate = entry.dosDate ?? encodeDosDate(2026, 1, 1)
    const extAttr = entry.externalAttr ?? 0

    const local = Buffer.alloc(30)
    local.writeUInt32LE(0x04034b50, 0)
    local.writeUInt16LE(20, 4)
    local.writeUInt16LE(0, 6)
    local.writeUInt16LE(0, 8)
    local.writeUInt16LE(dosTime, 10)
    local.writeUInt16LE(dosDate, 12)
    local.writeUInt32LE(crc, 14)
    local.writeUInt32LE(dataBuf.byteLength, 18)
    local.writeUInt32LE(dataBuf.byteLength, 22)
    local.writeUInt16LE(nameBuf.byteLength, 26)
    local.writeUInt16LE(0, 28)

    localParts.push(local, nameBuf, dataBuf)

    const central = Buffer.alloc(46)
    central.writeUInt32LE(0x02014b50, 0)
    central.writeUInt16LE(extAttr !== 0 ? (3 << 8) | 20 : 20, 4)
    central.writeUInt16LE(20, 6)
    central.writeUInt16LE(0, 8)
    central.writeUInt16LE(0, 10)
    central.writeUInt16LE(dosTime, 12)
    central.writeUInt16LE(dosDate, 14)
    central.writeUInt32LE(crc, 16)
    central.writeUInt32LE(dataBuf.byteLength, 20)
    central.writeUInt32LE(dataBuf.byteLength, 24)
    central.writeUInt16LE(nameBuf.byteLength, 28)
    central.writeUInt16LE(0, 30)
    central.writeUInt16LE(0, 32)
    central.writeUInt16LE(0, 34)
    central.writeUInt16LE(0, 36)
    central.writeUInt32LE(extAttr >>> 0, 38)
    central.writeUInt32LE(offset, 42)

    centralParts.push(central, nameBuf)
    offset += local.byteLength + nameBuf.byteLength + dataBuf.byteLength
  }

  const centralDir = Buffer.concat(centralParts)
  const eocd = Buffer.alloc(22)
  eocd.writeUInt32LE(0x06054b50, 0)
  eocd.writeUInt16LE(0, 4)
  eocd.writeUInt16LE(0, 6)
  eocd.writeUInt16LE(entries.length, 8)
  eocd.writeUInt16LE(entries.length, 10)
  eocd.writeUInt32LE(centralDir.byteLength, 12)
  eocd.writeUInt32LE(offset, 16)
  eocd.writeUInt16LE(0, 20)

  return Buffer.concat([...localParts, centralDir, eocd])
}

export class CookieJar {
  private readonly cookies = new Map<string, string>()

  ingest(setCookieHeader: string | readonly string[] | undefined): void {
    if (!setCookieHeader) return
    const items = Array.isArray(setCookieHeader) ? setCookieHeader : [setCookieHeader]
    for (const raw of items) {
      const pair = raw.split(";", 1)[0]?.trim()
      if (!pair) continue
      const eq = pair.indexOf("=")
      if (eq <= 0) continue
      const name = pair.slice(0, eq).trim()
      const value = pair.slice(eq + 1).trim()
      this.cookies.set(name, value)
    }
  }

  toHeader(): string | undefined {
    if (this.cookies.size === 0) return undefined
    return Array.from(this.cookies.entries())
      .map(([k, v]) => `${k}=${v}`)
      .join("; ")
  }
}

export interface HttpsRequestOptions {
  readonly host?: string
  readonly port: number
  readonly method: string
  readonly path: string
  readonly caPath: string
  readonly certPath?: string
  readonly keyPath?: string
  readonly passphrase?: string
  readonly servername?: string
  readonly headers?: Record<string, string>
  readonly body?: Buffer | string
  readonly timeoutMs?: number
  readonly expectedPeerSha256?: string
  readonly cookies?: CookieJar
}

export interface HttpsResponse {
  readonly status: number
  readonly headers: Record<string, string>
  readonly body: Buffer
  readonly peerCertSha256: string | null
}

export function httpsRequest(options: HttpsRequestOptions): Promise<HttpsResponse> {
  return new Promise<HttpsResponse>((resolve, reject) => {
    const host = options.host ?? "127.0.0.1"
    const servername = options.servername ?? "localhost"
    const headers: Record<string, string> = {
      Host: `${servername}:${options.port}`,
      ...(options.headers ?? {})
    }
    const cookieHeader = options.cookies?.toHeader()
    if (cookieHeader && !headers.Cookie) {
      headers.Cookie = cookieHeader
    }
    const bodyBuf =
      options.body === undefined
        ? undefined
        : typeof options.body === "string"
          ? Buffer.from(options.body, "utf8")
          : options.body
    if (bodyBuf !== undefined && headers["Content-Length"] === undefined) {
      headers["Content-Length"] = String(bodyBuf.byteLength)
    }

    const reqOptions: https.RequestOptions = {
      host,
      port: options.port,
      method: options.method,
      path: options.path,
      servername,
      ca: fs.readFileSync(options.caPath),
      rejectUnauthorized: true,
      agent: false,
      headers,
      timeout: options.timeoutMs ?? 15_000,
      ...(options.certPath ? { cert: fs.readFileSync(options.certPath) } : {}),
      ...(options.keyPath ? { key: fs.readFileSync(options.keyPath) } : {}),
      ...(options.passphrase !== undefined ? { passphrase: options.passphrase } : {})
    }

    let peerSha256: string | null = null
    const req = https.request(reqOptions, (res) => {
      if (options.cookies) {
        options.cookies.ingest(res.headers["set-cookie"])
      }
      const chunks: Buffer[] = []
      res.on("data", (chunk: Buffer) => chunks.push(chunk))
      res.on("end", () => {
        const respHeaders: Record<string, string> = {}
        for (const [k, v] of Object.entries(res.headers)) {
          if (typeof v === "string") respHeaders[k.toLowerCase()] = v
          else if (Array.isArray(v)) respHeaders[k.toLowerCase()] = v.join(", ")
        }
        resolve({
          status: res.statusCode ?? 0,
          headers: respHeaders,
          body: Buffer.concat(chunks),
          peerCertSha256: peerSha256
        })
      })
      res.on("error", reject)
    })

    req.on("socket", (sock) => {
      const tlsSock = sock as tls.TLSSocket
      tlsSock.once("secureConnect", () => {
        const peer = tlsSock.getPeerCertificate(false)
        if (peer && Buffer.isBuffer(peer.raw)) {
          peerSha256 = sha256Bytes(peer.raw)
          if (options.expectedPeerSha256 && peerSha256 !== options.expectedPeerSha256) {
            req.destroy(
              new Error(
                `Unexpected server certificate: got ${peerSha256}, expected ${options.expectedPeerSha256}`
              )
            )
          }
        } else if (options.expectedPeerSha256) {
          req.destroy(
            new Error("Missing peer certificate DER bytes for expectedPeerSha256 verification")
          )
        }
      })
    })
    req.on("timeout", () => {
      req.destroy(new Error(`HTTPS ${options.method} ${options.path} timed out`))
    })
    req.on("error", reject)
    if (bodyBuf !== undefined) {
      req.write(bodyBuf)
    }
    req.end()
  })
}

export interface ConnectTlsOptions {
  readonly host: string
  readonly port: number
  readonly servername: string
  readonly caPath: string
  readonly certPath?: string
  readonly keyPath?: string
  readonly passphrase?: string
  readonly maxVersion?: "TLSv1.2" | "TLSv1.3"
  readonly timeoutMs?: number
}

export function connectTlsSocket(options: ConnectTlsOptions): Promise<tls.TLSSocket> {
  return new Promise<tls.TLSSocket>((resolve, reject) => {
    const connectOpts: tls.ConnectionOptions = {
      host: options.host,
      port: options.port,
      servername: options.servername,
      ca: fs.readFileSync(options.caPath),
      rejectUnauthorized: true,
      ...(options.certPath ? { cert: fs.readFileSync(options.certPath) } : {}),
      ...(options.keyPath ? { key: fs.readFileSync(options.keyPath) } : {}),
      ...(options.passphrase !== undefined ? { passphrase: options.passphrase } : {}),
      ...(options.maxVersion ? { maxVersion: options.maxVersion } : {})
    }
    const sock = tls.connect(connectOpts)
    let settled = false

    const finish = (err?: Error) => {
      if (settled) return
      settled = true
      clearTimeout(timer)
      sock.off("secureConnect", onSecureConnect)
      sock.off("error", onError)
      if (err) {
        sock.destroy()
        reject(err)
      } else {
        resolve(sock)
      }
    }

    const onSecureConnect = () => {
      if (!sock.authorized) {
        finish(new Error(`TLS verification failed: ${String(sock.authorizationError)}`))
        return
      }
      finish()
    }

    const onError = (err: Error) => {
      finish(err)
    }

    const timer = setTimeout(() => {
      finish(new Error(`TLS connect to ${options.host}:${options.port} timed out`))
    }, options.timeoutMs ?? 8_000)

    sock.once("secureConnect", onSecureConnect)
    sock.once("error", onError)
  })
}

const EVENT_END = Buffer.from("</event>", "utf8")

export class FramedTlsClient implements AsyncDisposable {
  readonly socket: tls.TLSSocket
  private buffer: Buffer = Buffer.alloc(0)
  private ended = false
  private error: Error | null = null
  private waiters: Array<() => void> = []
  private closed = false

  constructor(socket: tls.TLSSocket) {
    this.socket = socket
    socket.on("data", (chunk: Buffer) => {
      this.buffer = Buffer.concat([this.buffer, chunk])
      this.notify()
    })
    socket.on("end", () => {
      this.ended = true
      this.notify()
    })
    socket.on("close", () => {
      this.ended = true
      this.notify()
    })
    socket.on("error", (err: Error) => {
      this.error = err
      this.ended = true
      this.notify()
    })
  }

  private notify(): void {
    const pending = this.waiters
    this.waiters = []
    for (const wake of pending) wake()
  }

  private waitForActivity(deadlineMs: number): Promise<boolean> {
    const remaining = deadlineMs - Date.now()
    if (remaining <= 0) return Promise.resolve(false)
    return new Promise<boolean>((resolve) => {
      let done = false
      const onWake = () => {
        if (done) return
        done = true
        clearTimeout(timer)
        resolve(true)
      }
      const timer = setTimeout(() => {
        if (done) return
        done = true
        this.waiters = this.waiters.filter((w) => w !== onWake)
        resolve(false)
      }, remaining)
      this.waiters.push(onWake)
    })
  }

  protocol(): string | null {
    return this.socket.getProtocol()
  }

  async write(data: Buffer | string): Promise<void> {
    const buf = typeof data === "string" ? Buffer.from(data, "utf8") : data
    await new Promise<void>((resolve, reject) => {
      this.socket.write(buf, (err) => {
        if (err) reject(err)
        else resolve()
      })
    })
  }

  async collectXmlEvents(
    durationMs: number,
    options?: { readonly maxBufferBytes?: number; readonly allowEof?: boolean }
  ): Promise<string[]> {
    const maxBytes = options?.maxBufferBytes ?? 1024 * 1024
    const allowEof = options?.allowEof ?? false
    const events: string[] = []
    const deadline = Date.now() + durationMs
    while (true) {
      while (true) {
        const pos = this.buffer.indexOf(EVENT_END)
        if (pos < 0) break
        const end = pos + EVENT_END.byteLength
        const frame = this.buffer.subarray(0, end).toString("utf8").trim()
        this.buffer = this.buffer.subarray(end)
        events.push(frame)
      }
      if (this.buffer.byteLength > maxBytes) {
        throw new Error(`Recipient frame exceeds ${maxBytes} bytes`)
      }
      if (this.error) {
        if (allowEof) return events
        throw this.error
      }
      if (this.ended) {
        if (allowEof) return events
        throw new Error("Peer closed during observation")
      }
      if (Date.now() >= deadline) return events
      const woke = await this.waitForActivity(deadline)
      if (!woke) return events
    }
  }

  async readRawChunk(timeoutMs: number): Promise<Buffer | null> {
    const deadline = Date.now() + timeoutMs
    while (true) {
      if (this.buffer.byteLength > 0) {
        const chunk = this.buffer
        this.buffer = Buffer.alloc(0)
        return chunk
      }
      if (this.error) throw this.error
      if (this.ended) return null
      if (Date.now() >= deadline) {
        throw new Error("TimeoutError: observation window expired")
      }
      const woke = await this.waitForActivity(deadline)
      if (!woke) {
        throw new Error("TimeoutError: observation window expired")
      }
    }
  }

  async readXmlOrTakV1Frame(
    binary: boolean,
    timeoutMs: number,
    maxBufferBytes: number = 2 ** 21
  ): Promise<Buffer> {
    const deadline = Date.now() + timeoutMs
    while (true) {
      if (!binary) {
        const pos = this.buffer.indexOf(EVENT_END)
        if (pos >= 0) {
          const end = pos + EVENT_END.byteLength
          const raw = Buffer.from(this.buffer.subarray(0, end))
          this.buffer = this.buffer.subarray(end)
          return raw
        }
      } else if (this.buffer.byteLength > 0) {
        if (this.buffer[0] !== 0xbf) {
          throw new Error(
            `expected protobuf magic; got ${this.buffer.subarray(0, 32).toString("hex")}`
          )
        }
        let length = 0
        for (let i = 0; i < Math.min(5, this.buffer.byteLength - 1); i += 1) {
          const b = this.buffer[1 + i]!
          length |= (b & 0x7f) << (7 * i)
          if (b < 0x80) {
            const start = i + 2
            if (this.buffer.byteLength >= start + length) {
              const raw = Buffer.from(this.buffer.subarray(0, start + length))
              this.buffer = this.buffer.subarray(start + length)
              return raw
            }
            break
          }
        }
      }
      if (this.buffer.byteLength > maxBufferBytes) {
        throw new Error("probe receive bound exceeded")
      }
      if (this.error) throw this.error
      if (this.ended) throw new Error("EOFError: peer closed")
      if (Date.now() >= deadline) {
        throw new Error("TimeoutError: observation window expired")
      }
      const woke = await this.waitForActivity(deadline)
      if (!woke) {
        throw new Error("TimeoutError: observation window expired")
      }
    }
  }

  async close(): Promise<void> {
    if (this.closed) return
    this.closed = true
    if (this.socket.destroyed) return
    await new Promise<void>((resolve) => {
      let settled = false
      let timer: NodeJS.Timeout | undefined
      const done = () => {
        if (settled) return
        settled = true
        if (timer) clearTimeout(timer)
        resolve()
      }
      this.socket.once("close", done)
      this.socket.end()
      if (!settled) {
        timer = setTimeout(() => {
          if (!this.socket.destroyed) this.socket.destroy()
          done()
        }, 500)
        timer.unref()
      }
    })
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.close()
  }
}

export function buildMultipartFormData(
  boundary: string,
  fields: readonly { readonly name: string; readonly value: string }[],
  file?: {
    readonly fieldName: string
    readonly filename: string
    readonly contentType: string
    readonly content: Buffer
  }
): Buffer {
  const parts: Buffer[] = []
  for (const field of fields) {
    parts.push(
      Buffer.from(
        `--${boundary}\r\nContent-Disposition: form-data; name="${field.name}"\r\n\r\n${field.value}\r\n`,
        "utf8"
      )
    )
  }
  if (file) {
    parts.push(
      Buffer.from(
        `--${boundary}\r\nContent-Disposition: form-data; name="${file.fieldName}"; filename="${file.filename}"\r\nContent-Type: ${file.contentType}\r\n\r\n`,
        "utf8"
      ),
      file.content,
      Buffer.from("\r\n", "utf8")
    )
  }
  parts.push(Buffer.from(`--${boundary}--\r\n`, "utf8"))
  return Buffer.concat(parts)
}

export function printHelpAndExit(usage: string): number {
  process.stdout.write(`${usage.trim()}\n`)
  return 0
}
