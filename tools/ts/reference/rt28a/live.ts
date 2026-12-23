#!/usr/bin/env node
/**
 * Synthetic TLS XML/protobuf negotiation probe; no native-client claims.
 *
 * Run with PASS in the environment for encrypted test keys. All socket targets
 * are loopback; server certificate chain and hostname verification stay enabled.
 */
import assert from "node:assert/strict"
import fs from "node:fs"
import path from "node:path"
import { parseArgs } from "node:util"
import {
  FramedTlsClient,
  connectTlsSocket,
  decodeTakV1Frame,
  encodeTakV1Frame,
  extractTagAttributes,
  formatUtcIso,
  isMainModule,
  parseXmlEventSummary,
  printHelpAndExit,
  sleep
} from "../lib.ts"

export interface ObservedFrame {
  readonly encoding: "xml" | "protobuf"
  readonly raw?: string
  readonly hex: string
  readonly uid: string
  readonly type: string
  readonly point: Record<string, string | number>
  readonly detail: string
}

export function buildRt28aEvent(
  uid: string,
  kind: string = "a-f-G-U-C",
  detail?: string
): string {
  const now = new Date()
  const stale = new Date(now.getTime() + 600_000)
  const detailInner =
    detail ??
    '<contact callsign="RT28A"/><unfamiliar version="42"><nested value="a&amp;b"/></unfamiliar>'
  return (
    `<event version="2.0" uid="${uid}" type="${kind}" how="m-g" time="${formatUtcIso(now, "seconds")}" ` +
    `start="${formatUtcIso(now, "seconds")}" stale="${formatUtcIso(stale, "seconds")}">` +
    `<point lat="35" lon="-110" hae="12" ce="3" le="4"/><detail>${detailInner}</detail></event>`
  )
}

export interface LiveProbeTarget {
  readonly root: string
  readonly port: number
  readonly hostname: string
}

export class Rt28aClient implements AsyncDisposable {
  readonly transport: FramedTlsClient
  binary = false
  readonly announcement: ObservedFrame
  readonly connectedAtMs: number

  private constructor(transport: FramedTlsClient, announcement: ObservedFrame) {
    this.transport = transport
    this.announcement = announcement
    this.connectedAtMs = Date.now()
  }

  static async connect(target: LiveProbeTarget, identity: string): Promise<Rt28aClient> {
    const passphrase = process.env.PASS
    const sock = await connectTlsSocket({
      host: "127.0.0.1",
      port: target.port,
      servername: target.hostname,
      caPath: path.join(target.root, "ca.pem"),
      certPath: path.join(target.root, `${identity}.pem`),
      keyPath: path.join(target.root, `${identity}.key`),
      ...(passphrase !== undefined ? { passphrase } : {}),
      timeoutMs: 8_000
    })
    const transport = new FramedTlsClient(sock)
    const tempClient = new Rt28aClient(transport, {
      encoding: "xml",
      hex: "",
      uid: "",
      type: "",
      point: {},
      detail: ""
    })
    const announcement = await tempClient.until((f) => f.type === "t-x-takp-v", 12_000)
    return new Rt28aClient(transport, announcement)
  }

  async read(timeoutMs: number): Promise<ObservedFrame> {
    const raw = await this.transport.readXmlOrTakV1Frame(this.binary, timeoutMs)
    if (!this.binary) {
      const text = raw.toString("utf8")
      const summary = parseXmlEventSummary(text.trim())
      return {
        encoding: "xml",
        raw: text,
        hex: raw.toString("hex"),
        uid: summary.uid,
        type: summary.type,
        point: summary.point,
        detail: summary.detailXml
      }
    }
    const decoded = decodeTakV1Frame(raw)
    return {
      encoding: "protobuf",
      hex: decoded.hex,
      uid: decoded.uid,
      type: decoded.type,
      point: decoded.point,
      detail: decoded.detail
    }
  }

  async until(
    predicate: (frame: ObservedFrame) => boolean,
    timeoutMs: number = 8_000
  ): Promise<ObservedFrame> {
    const deadline = Date.now() + timeoutMs
    while (Date.now() < deadline) {
      const frame = await this.read(Math.max(1, deadline - Date.now()))
      if (predicate(frame)) return frame
    }
    throw new Error("TimeoutError: matching event not observed")
  }

  async negotiate(version: string): Promise<{
    readonly request: string
    readonly response: ObservedFrame
    readonly supported: boolean
  }> {
    const xml = buildRt28aEvent(
      "rt28a-request",
      "t-x-takp-q",
      `<TakControl><TakRequest version="${version}"/></TakControl>`
    )
    await this.transport.write(xml)
    const reply = await this.until((f) => f.type === "t-x-takp-r")
    const takResponse = extractTagAttributes(reply.raw ?? "", "TakResponse")
    const supported = takResponse.status === "true"
    this.binary = supported
    return { request: xml, response: reply, supported }
  }

  async close(): Promise<void> {
    await this.transport.close()
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.close()
  }
}

async function runProbe(
  target: LiveProbeTarget,
  expirySeconds: number,
  result: {
    announcements: ObservedFrame[]
    cases: Record<string, unknown>
    passed?: boolean
  }
): Promise<void> {
  const clients: Rt28aClient[] = []
  const connect = async (identity: string): Promise<Rt28aClient> => {
    const client = await Rt28aClient.connect(target, identity)
    clients.push(client)
    result.announcements.push(client.announcement)
    return client
  }

  const check = async (
    name: string,
    sender: Rt28aClient,
    receiver: Rt28aClient,
    options?: { readonly binary?: boolean; readonly count?: number; readonly split?: boolean }
  ): Promise<void> => {
    const count = options?.count ?? 1
    const binary = options?.binary ?? false
    const split = options?.split ?? false
    const fixtures = Array.from({ length: count }, (_, i) => buildRt28aEvent(`rt28a-${name}-${i}`))
    const raw = Buffer.concat(
      fixtures.map((xml) => (binary ? encodeTakV1Frame(xml) : Buffer.from(xml, "utf8")))
    )
    const chunkSize = split ? 7 : raw.byteLength
    for (let i = 0; i < raw.byteLength; i += chunkSize) {
      await sender.transport.write(raw.subarray(i, i + chunkSize))
    }
    const received: ObservedFrame[] = []
    for (const xml of fixtures) {
      const expectedUid = extractTagAttributes(xml, "event").uid
      received.push(await receiver.until((f) => f.uid === expectedUid))
    }
    const passed = received.every(
      (f) =>
        Number(f.point.lat) === 35 &&
        Number(f.point.lon) === -110 &&
        f.detail.includes("unfamiliar") &&
        f.detail.includes("42")
    )
    result.cases[name] = {
      sent_xml: fixtures,
      sent_hex: raw.toString("hex"),
      received,
      passed
    }
    assert.ok(passed, name)
  }

  try {
    let receiver = await connect("rt26-receiver")
    const sender = await connect("rt26-sender")

    await check("xml-only", sender, receiver)
    const unsupported = await receiver.negotiate("99")
    result.cases.unsupported = unsupported
    assert.ok(!unsupported.supported)
    await check("unsupported-fallback", sender, receiver)

    // Keep successful negotiation independent of the rejected-request case.
    await receiver.close()
    receiver = await connect("rt26-receiver")
    result.cases["version-1"] = await receiver.negotiate("1")
    assert.ok(receiver.binary)

    await check("xml-to-protobuf", sender, receiver)
    await check("protobuf-to-xml-split", receiver, sender, { binary: true, split: true })
    await check("protobuf-to-xml-concatenated", receiver, sender, { binary: true, count: 2 })

    const late = await connect("rt26-receiver")
    const elapsedSec = (Date.now() - late.connectedAtMs) / 1000
    const waitSec = Math.max(0, expirySeconds - elapsedSec)
    console.log(`Waiting ${waitSec.toFixed(1)}s for negotiation expiry`)
    await sleep(Math.round(waitSec * 1000))
    result.cases.expiry_wait_seconds = (Date.now() - late.connectedAtMs) / 1000

    await check("no-request-after-expiry", sender, late)
    const lateRequest = buildRt28aEvent(
      "rt28a-late-request",
      "t-x-takp-q",
      '<TakControl><TakRequest version="1"/></TakControl>'
    )
    await late.transport.write(lateRequest)
    try {
      const response = await late.until((f) => f.type === "t-x-takp-r", 3_000)
      late.binary = extractTagAttributes(response.raw ?? "", "TakResponse").status === "true"
      result.cases["late-request"] = {
        request: lateRequest,
        response,
        source_expiry_expectation_matched: false,
        selected_encoding: late.binary ? "protobuf" : "xml"
      }
    } catch {
      result.cases["late-request"] = {
        request: lateRequest,
        response: null,
        window_seconds: 3,
        source_expiry_expectation_matched: true,
        selected_encoding: "xml"
      }
    }
    await check("late-request-followup", sender, late)

    const malformedCases: readonly (readonly [string, Buffer])[] = [
      ["bad-magic", Buffer.from([0x00])],
      ["malformed-protobuf", Buffer.from([0xbf, 0x01, 0xff])],
      ["truncated-length", Buffer.from([0xbf, 0x80])],
      ["oversized-declaration", Buffer.from([0xbf, 0x81, 0x80, 0x40])]
    ]
    for (const [name, malformed] of malformedCases) {
      const bad = await connect("rt26-receiver")
      await bad.negotiate("1")
      await bad.transport.write(malformed)
      let observation: string
      try {
        const chunk = await bad.transport.readRawChunk(3_000)
        observation = chunk === null ? "closed" : `data:${chunk.toString("hex")}`
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err)
        observation = msg.startsWith("TimeoutError") ? "open-no-data-in-3s" : msg
      }
      result.cases[name] = { sent_hex: malformed.toString("hex"), observation }
      await bad.close()
      await check(`${name}-healthy-control`, sender, late)
    }

    const disconnected = await connect("rt26-receiver")
    await disconnected.transport.write('<event type="t-x-takp-q"><detail>')
    await disconnected.close()
    await check("disconnect-negotiation-healthy-control", sender, late)

    result.passed = Object.values(result.cases).every((c) => {
      if (c && typeof c === "object" && "passed" in c) {
        return Boolean((c as { passed?: boolean }).passed)
      }
      return true
    })
  } finally {
    for (const c of clients) {
      await c.close()
    }
  }
}

const USAGE = `Usage: node tools/ts/reference/rt28a/live.ts --root <certs-dir> --label <name> --output <json> [options]

Synthetic TLS XML/protobuf negotiation probe against loopback port.

Options:
  --root <dir>             Directory containing ca.pem and identity PEM/key files (required)
  --port <port>            Loopback target port (default: 28089)
  --hostname <host>        Expected TLS server hostname (default: rt26-a)
  --label <name>           Run label recorded in JSON output (required)
  --output <path>          Output JSON report path (required)
  --expiry-seconds <secs>  Wait time for negotiation window expiry (default: 65)
  -h, --help               Show this help message
`

export async function main(argv: readonly string[] = process.argv.slice(2)): Promise<number> {
  const parsed = parseArgs({
    args: [...argv],
    options: {
      root: { type: "string" },
      port: { type: "string", default: "28089" },
      hostname: { type: "string", default: "rt26-a" },
      label: { type: "string" },
      output: { type: "string" },
      "expiry-seconds": { type: "string", default: "65" },
      help: { type: "boolean", short: "h", default: false }
    },
    allowPositionals: false
  })
  if (parsed.values.help) {
    return printHelpAndExit(USAGE)
  }
  if (!parsed.values.root || !parsed.values.label || !parsed.values.output) {
    process.stderr.write("Missing required --root, --label, or --output. Pass --help for usage.\n")
    return 2
  }
  const port = Number.parseInt(parsed.values.port, 10)
  const expirySeconds = Number(parsed.values["expiry-seconds"])
  const outputPath = path.resolve(parsed.values.output)
  const result: {
    label: string
    target: string
    hostname: string
    announcements: ObservedFrame[]
    cases: Record<string, unknown>
    passed?: boolean
    error?: string
  } = {
    label: parsed.values.label,
    target: `127.0.0.1:${port}`,
    hostname: parsed.values.hostname,
    announcements: [],
    cases: {}
  }

  try {
    await runProbe(
      { root: path.resolve(parsed.values.root), port, hostname: parsed.values.hostname },
      expirySeconds,
      result
    )
  } catch (err) {
    result.passed = false
    result.error = err instanceof Error ? `${err.name}: ${err.message}` : String(err)
  }
  fs.writeFileSync(outputPath, `${JSON.stringify(result, null, 2)}\n`, "utf8")
  console.log(
    JSON.stringify({
      passed: result.passed,
      error: result.error,
      cases: Object.keys(result.cases)
    })
  )
  return result.passed ? 0 : 2
}

if (isMainModule(import.meta.url)) {
  main().then(
    (code) => {
      process.exitCode = code
    },
    (err: unknown) => {
      process.stderr.write(`${err instanceof Error ? err.stack ?? err.message : String(err)}\n`)
      process.exitCode = 1
    }
  )
}
