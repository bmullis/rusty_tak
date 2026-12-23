#!/usr/bin/env node
/**
 * Send exactly one synthetic CoT event over verified mutual TLS (Node 24 TLS).
 */
import fs from "node:fs"
import { parseArgs } from "node:util"
import {
  buildTest001EventBytes,
  connectTlsSocket,
  isMainModule,
  printHelpAndExit
} from "./lib.ts"

export function eventBytes(): Buffer {
  return buildTest001EventBytes()
}

export interface ParsedTlsTarget {
  readonly hostname: string
  readonly port: number
}

export function parseTlsServerUrl(server: string): ParsedTlsTarget {
  let parsed: URL
  try {
    parsed = new URL(server)
  } catch {
    throw new Error("server must be tls://hostname:port (IPv6 uses brackets)")
  }
  if (
    parsed.protocol !== "tls:" ||
    !parsed.hostname ||
    !parsed.port ||
    parsed.username !== "" ||
    parsed.password !== "" ||
    (parsed.pathname !== "" && parsed.pathname !== "/") ||
    parsed.search !== "" ||
    parsed.hash !== "" ||
    server.endsWith("/")
  ) {
    throw new Error("server must be tls://hostname:port (IPv6 uses brackets)")
  }
  const port = Number.parseInt(parsed.port, 10)
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw new Error("server port must be between 1 and 65535")
  }
  const hostname = parsed.hostname.replace(/^\[(.*)\]$/, "$1")
  return { hostname, port }
}

export async function sendOneTest001(options: {
  readonly server: string
  readonly ca: string
  readonly cert: string
  readonly key: string
  readonly timeoutSeconds: number
}): Promise<number> {
  const target = parseTlsServerUrl(options.server)
  if (!Number.isFinite(options.timeoutSeconds) || options.timeoutSeconds <= 0) {
    throw new Error("timeout must be finite and positive")
  }
  for (const p of [options.ca, options.cert, options.key]) {
    if (!fs.existsSync(p) || !fs.statSync(p).isFile()) {
      throw new Error(`PEM file not found: ${p}`)
    }
  }
  const timeoutMs = Math.round(options.timeoutSeconds * 1000)
  const payload = eventBytes()
  const socket = await connectTlsSocket({
    host: target.hostname,
    port: target.port,
    servername: target.hostname,
    caPath: options.ca,
    certPath: options.cert,
    keyPath: options.key,
    timeoutMs
  })
  try {
    await new Promise<void>((resolve, reject) => {
      const timer = setTimeout(() => {
        socket.destroy()
        reject(new Error(`Write timed out after ${options.timeoutSeconds}s`))
      }, timeoutMs)
      socket.write(payload, (err) => {
        clearTimeout(timer)
        if (err) reject(err)
        else resolve()
      })
    })
  } finally {
    await new Promise<void>((resolve) => {
      socket.once("close", () => resolve())
      socket.end()
    })
  }
  return payload.byteLength
}

const USAGE = `Usage: node tools/ts/reference/send_test_001.ts <server> --ca <pem> --cert <pem> --key <pem> [--timeout <secs>]

Send exactly one synthetic CoT event over verified mutual TLS.

Arguments:
  server              Local test listener URL, e.g. tls://localhost:8089

Options:
  --ca <path>         CA PEM file (required)
  --cert <path>       Client certificate PEM file (required)
  --key <path>        Client private key PEM file (required)
  --timeout <secs>    Total timeout in seconds (default: 10)
  -h, --help          Show this help message
`

export async function main(argv: readonly string[] = process.argv.slice(2)): Promise<number> {
  const parsed = parseArgs({
    args: [...argv],
    options: {
      ca: { type: "string" },
      cert: { type: "string" },
      key: { type: "string" },
      timeout: { type: "string", default: "10" },
      help: { type: "boolean", short: "h", default: false }
    },
    allowPositionals: true
  })
  if (parsed.values.help) {
    return printHelpAndExit(USAGE)
  }
  const server = parsed.positionals[0]
  if (!server || !parsed.values.ca || !parsed.values.cert || !parsed.values.key) {
    process.stderr.write("Missing required arguments. Pass --help for usage.\n")
    return 2
  }
  try {
    const sentBytes = await sendOneTest001({
      server,
      ca: parsed.values.ca,
      cert: parsed.values.cert,
      key: parsed.values.key,
      timeoutSeconds: Number(parsed.values.timeout)
    })
    console.log(
      `Sent one TEST-001 event (${sentBytes} bytes) to ${server}; ` +
        "this is a local transport write, not a recipient-delivery acknowledgement."
    )
    return 0
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err)
    process.stderr.write(`Send failed: ${msg}\n`)
    return 1
  }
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
