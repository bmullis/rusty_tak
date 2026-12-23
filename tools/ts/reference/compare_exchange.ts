#!/usr/bin/env node
/**
 * RT-05: disposable OTS/Rusty TAK exchange; requires Node 24, Cargo, and Docker.
 */
import { spawn } from "node:child_process"
import fs from "node:fs"
import net from "node:net"
import path from "node:path"
import { fileURLToPath } from "node:url"
import { parseArgs } from "node:util"
import {
  FramedTlsClient,
  REPO_ROOT,
  TempDir,
  buildTest001EventBytes,
  checkPortAvailable,
  connectTlsSocket,
  gitHead,
  isMainModule,
  parseXmlEventSummary,
  printHelpAndExit,
  randomHex,
  runCommandChecked,
  sha256File,
  sleep
} from "./lib.ts"
import { OTS, RABBIT, runRound } from "./rebuild_ots.ts"

const THIS_DIR = path.dirname(fileURLToPath(import.meta.url))

export function fixture(sequence: number): Buffer {
  return buildTest001EventBytes({ remarks: `RT05 sequence ${sequence}` })
}

function withAnnouncement(
  baseXml: string,
  uid: string,
  callsign: string,
  takvAttrs?: Record<string, string>
): string {
  let xml = baseXml
    .trim()
    .replace(/\buid="[^"]*"/, `uid="${uid}"`)
    .replace(/\bcallsign="[^"]*"/, `callsign="${callsign}"`)
  if (takvAttrs) {
    const attrText = Object.entries(takvAttrs)
      .map(([k, v]) => `${k}="${v}"`)
      .join(" ")
    xml = xml.replace("</detail>", `<takv ${attrText} /></detail>`)
  }
  return xml
}

async function connectClient(caDir: string, port: number, name: string): Promise<FramedTlsClient> {
  const sock = await connectTlsSocket({
    host: "127.0.0.1",
    port,
    servername: "localhost",
    caPath: path.join(caDir, "ca.pem"),
    certPath: path.join(caDir, "certs", name, `${name}.pem`),
    keyPath: path.join(caDir, "certs", name, `${name}.nopass.key`),
    timeoutMs: 10_000
  })
  return new FramedTlsClient(sock)
}

interface ExchangeResult {
  readonly tls: string | null
  readonly recipient_tls: string | null
  unannounced_probe?: string
  unannounced_sender_received?: string[]
  unannounced_recipient_received?: string[]
  sender_announcement?: string
  recipient_announcement?: string
  before_send?: string[]
  ordered?: string[]
  sender_after_send?: string[]
  reconnect_before_ready?: string[]
  reconnect_after_ready?: string[]
  fresh_after_reconnect?: string[]
}

async function exchange(
  caDir: string,
  port: number,
  fixtures: readonly Buffer[]
): Promise<ExchangeResult> {
  const sender = await connectClient(caDir, port, "rustytak-sender")
  let recipient = await connectClient(caDir, port, "rustytak-recipient")
  const result: ExchangeResult = {
    tls: sender.protocol(),
    recipient_tls: recipient.protocol()
  }

  const baseXml = fixtures[0]!.toString("utf8")
  const barrier = async (): Promise<void> => {
    // Recipient-to-sender receipt proves routing membership, not just TLS.
    const probe = withAnnouncement(baseXml, "rt05-recipient-ready", "RT05-READY", {
      device: "script",
      platform: "RT05",
      os: "Node",
      version: "1"
    })
    result.recipient_announcement = probe
    for (let attempt = 0; attempt < 10; attempt += 1) {
      await recipient.write(`${probe}\n`)
      const observed = await sender.collectXmlEvents(500)
      if (observed.some((frame) => parseXmlEventSummary(frame).uid === "rt05-recipient-ready")) {
        return
      }
    }
    throw new Error("Recipient routing readiness was not observed")
  }

  try {
    // Record the unannounced baseline before satisfying OTS EUD registration.
    const probe = baseXml.trim().replace(/\buid="[^"]*"/, 'uid="rt05-recipient-ready"')
    result.unannounced_probe = probe
    await recipient.write(`${probe}\n`)
    result.unannounced_sender_received = await sender.collectXmlEvents(1000)

    await sender.write(fixtures[0]!)
    result.unannounced_recipient_received = await recipient.collectXmlEvents(1000)

    const announcement = withAnnouncement(baseXml, "rt05-sender", "RT05-SENDER", {
      device: "script",
      platform: "Node-TLS",
      os: "Node",
      version: process.version
    })
    result.sender_announcement = announcement
    await sender.write(`${announcement}\n`)

    await barrier()
    result.before_send = await recipient.collectXmlEvents(300)

    // Same concatenated bytes for each server; sequence lives in remarks.
    await sender.write(Buffer.concat([fixtures[0]!, fixtures[1]!]))
    result.ordered = await recipient.collectXmlEvents(2000)
    result.sender_after_send = await sender.collectXmlEvents(300)

    await recipient.close()
    await sleep(500)
    await sender.write(fixtures[2]!)
    await sleep(500)

    recipient = await connectClient(caDir, port, "rustytak-recipient")
    result.reconnect_before_ready = await recipient.collectXmlEvents(1000)
    await barrier()
    result.reconnect_after_ready = await recipient.collectXmlEvents(300)

    await sender.write(fixtures[3]!)
    result.fresh_after_reconnect = await recipient.collectXmlEvents(2000)
    return result
  } finally {
    await recipient.close()
    await sender.close()
  }
}

export interface ExchangeSummary {
  readonly ordered_values_match: boolean
  readonly fresh_values_match: boolean
  readonly replayed_marker_events: readonly Record<string, unknown>[]
  readonly ordered: readonly Record<string, unknown>[]
  readonly ordered_bytes_match: boolean
}

export function summarizeExchange(
  result: Pick<
    ExchangeResult,
    "ordered" | "fresh_after_reconnect" | "reconnect_before_ready" | "reconnect_after_ready"
  >,
  fixtures: readonly Buffer[]
): ExchangeSummary {
  const extractPoints = (frames: readonly string[]) =>
    frames
      .map((frame) => parseXmlEventSummary(frame))
      .filter((ev) => ev.uid === "rustytak-test-001")
      .map((ev) => ({
        uid: ev.uid,
        point: ev.point,
        callsign: ev.callsign,
        remarks: ev.remarks
      }))

  const expected = extractPoints(fixtures.map((f) => f.toString("utf8")))
  const ordered = extractPoints(result.ordered ?? [])
  const fresh = extractPoints(result.fresh_after_reconnect ?? [])
  const replay = extractPoints([
    ...(result.reconnect_before_ready ?? []),
    ...(result.reconnect_after_ready ?? [])
  ])
  const observedRaw = (result.ordered ?? [])
    .map((f) => f.trim())
    .filter((f) => parseXmlEventSummary(f).uid === "rustytak-test-001")
  const expectedRaw = fixtures.slice(0, 2).map((f) => f.toString("utf8").trim())

  return {
    ordered_values_match: JSON.stringify(ordered) === JSON.stringify(expected.slice(0, 2)),
    fresh_values_match: JSON.stringify(fresh) === JSON.stringify(expected.slice(3)),
    replayed_marker_events: replay,
    ordered,
    ordered_bytes_match: JSON.stringify(observedRaw) === JSON.stringify(expectedRaw)
  }
}

async function boundedExchange(
  caDir: string,
  port: number,
  fixtures: readonly Buffer[]
): Promise<ExchangeResult> {
  return await Promise.race([
    exchange(caDir, port, fixtures),
    new Promise<never>((_, reject) =>
      setTimeout(() => reject(new Error("Exchange timed out after 40s")), 40_000)
    )
  ])
}

async function waitForTcpPort(port: number, processCheck: () => boolean): Promise<void> {
  const deadline = Date.now() + 10_000
  while (true) {
    if (!processCheck()) {
      throw new Error("Rusty TAK exited at startup")
    }
    const connected = await new Promise<boolean>((resolve) => {
      const sock = net.createConnection({ host: "127.0.0.1", port })
      const timer = setTimeout(() => {
        sock.destroy()
        resolve(false)
      }, 200)
      sock.once("connect", () => {
        clearTimeout(timer)
        sock.destroy()
        resolve(true)
      })
      sock.once("error", () => {
        clearTimeout(timer)
        sock.destroy()
        resolve(false)
      })
    })
    if (connected) return
    if (Date.now() >= deadline) {
      throw new Error(`Timed out waiting for TCP port 127.0.0.1:${port}`)
    }
    await sleep(100)
  }
}

const USAGE = `Usage: node tools/ts/reference/compare_exchange.ts --output <path> [options]

RT-05: disposable OTS/Rusty TAK exchange comparison over verified mutual TLS.

Options:
  --output <path>       Non-secret JSON evidence path (required)
  --ots-port <port>     Loopback OTS CoT port (default: 25089)
  --rust-port <port>    Loopback Rusty TAK CoT port (default: 25090)
  -h, --help            Show this help message
`

export async function main(argv: readonly string[] = process.argv.slice(2)): Promise<number> {
  const parsed = parseArgs({
    args: [...argv],
    options: {
      output: { type: "string" },
      "ots-port": { type: "string", default: "25089" },
      "rust-port": { type: "string", default: "25090" },
      help: { type: "boolean", short: "h", default: false }
    },
    allowPositionals: false
  })
  if (parsed.values.help) {
    return printHelpAndExit(USAGE)
  }
  if (!parsed.values.output) {
    process.stderr.write("Missing required --output <path>\n")
    return 2
  }
  const outputPath = path.resolve(parsed.values.output)
  const otsPort = Number.parseInt(parsed.values["ots-port"], 10)
  const rustPort = Number.parseInt(parsed.values["rust-port"], 10)
  if (
    otsPort === rustPort ||
    [otsPort, rustPort].some(
      (p) => !Number.isInteger(p) || p < 1024 || p > 65535 || p === 18089
    )
  ) {
    process.stderr.write("Use distinct nonprivileged ports other than QA 18089\n")
    return 2
  }
  await checkPortAvailable(otsPort)
  await checkPortAvailable(rustPort)

  runCommandChecked("cargo", ["build", "--locked"], { cwd: REPO_ROOT })
  const binary = path.join(REPO_ROOT, "target", "debug", "rusty-tak")
  const sourceFiles = [
    "compare_exchange.ts",
    "rebuild_ots.ts",
    "provision_ots.ts",
    "send_test_001.ts"
  ]
  const sourceSha256: Record<string, string> = {}
  for (const name of sourceFiles) {
    sourceSha256[name] = sha256File(path.join(THIS_DIR, name))
  }

  const report: Record<string, unknown> = {
    started_utc: new Date().toISOString(),
    git_head: gitHead(REPO_ROOT),
    rust_binary_sha256: sha256File(binary),
    ots_image: OTS,
    rabbitmq_image: RABBIT,
    node: process.version,
    ports: { ots: otsPort, rust: rustPort },
    source_sha256: sourceSha256,
    fixtures: [] as string[]
  }

  process.umask(0o077)
  let failed: unknown = null
  try {
    await using tempDir = TempDir.create("rustytak-rt05-")
    const exercise = async (dataDir: string, port: number): Promise<void> => {
      const caDir = path.join(dataDir, "ca")
      const fixtures = [1, 2, 3, 4].map((n) => fixture(n))
      report.fixtures = fixtures.map((f) => f.toString("utf8"))

      const otsResult = await boundedExchange(caDir, port, fixtures)
      report.ots = otsResult
      const otsSummary = summarizeExchange(otsResult, fixtures)
      report.ots_summary = otsSummary
      console.log("OTS", JSON.stringify(otsSummary))

      const logFd = fs.openSync(tempDir.join("rust.log"), "w")
      const proc = spawn(
        binary,
        [
          "--bind",
          `127.0.0.1:${rustPort}`,
          "--cert",
          path.join(caDir, "certs", "localhost", "localhost.pem"),
          "--key",
          path.join(caDir, "certs", "localhost", "localhost.nopass.key"),
          "--client-ca",
          path.join(caDir, "ca.pem")
        ],
        { stdio: ["ignore", logFd, logFd] }
      )
      fs.closeSync(logFd)
      try {
        await waitForTcpPort(rustPort, () => proc.exitCode === null)
        const rustResult = await boundedExchange(caDir, rustPort, fixtures)
        report.rust = rustResult
        const rustSummary = summarizeExchange(rustResult, fixtures)
        report.rust_summary = rustSummary
        console.log("Rusty TAK", JSON.stringify(rustSummary))
      } finally {
        proc.kill("SIGTERM")
        await new Promise<void>((resolve) => {
          const timer = setTimeout(() => {
            proc.kill("SIGKILL")
            resolve()
          }, 5_000)
          proc.once("close", () => {
            clearTimeout(timer)
            resolve()
          })
        })
      }
    }

    report.certificate_sha256 = await runRound(
      tempDir.path,
      `rustytak-rt05-${randomHex(4)}`,
      otsPort,
      { exercise }
    )
  } catch (error) {
    report.error = error instanceof Error ? error.message : String(error)
    failed = error
  } finally {
    fs.mkdirSync(path.dirname(outputPath), { recursive: true })
    fs.writeFileSync(outputPath, `${JSON.stringify(report, null, 2)}\n`, "utf8")
  }
  if (failed !== null) {
    throw failed
  }
  console.log(`Evidence: ${outputPath}; disposable services and credentials removed`)
  const otsSummary = report.ots_summary as ExchangeSummary
  const rustSummary = report.rust_summary as ExchangeSummary
  if (
    !otsSummary.ordered_values_match ||
    !otsSummary.fresh_values_match ||
    !rustSummary.ordered_values_match ||
    !rustSummary.fresh_values_match
  ) {
    process.stderr.write("Delivery comparison failed; inspect retained evidence\n")
    return 1
  }
  return 0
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
