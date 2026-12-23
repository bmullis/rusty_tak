#!/usr/bin/env node
/**
 * Build and run a private, throwaway Rusty TAK browser map with moving tracks.
 */
import crypto from "node:crypto"
import http, { type IncomingMessage, type ServerResponse } from "node:http"
import https from "node:https"
import type { AddressInfo } from "node:net"
import path from "node:path"
import { fileURLToPath } from "node:url"
import { parseArgs } from "node:util"
import {
  DEFAULT_ASSETS,
  MAP_ROUTES,
  MapHarness,
  buildMarkerXml,
  buildRustyTak,
  opensslCommand,
  streamSseResponse
} from "./lib/map_harness.ts"

const ASSET_RE = /^\/map\/assets\/[a-zA-Z0-9._-]+\.(?:css|m?js)$/
const ADMIN_API_RE = /^\/map\/api\/admin(?:\/[a-zA-Z0-9._-]+)+$/
export const USGS_TILES =
  "https://basemap.nationalmap.gov/arcgis/rest/services/USGSImageryOnly/MapServer/tile/{z}/{y}/{x}"

const ALLOWED_GET_PATHS: ReadonlySet<string> = new Set([
  MAP_ROUTES.root,
  MAP_ROUTES.tracks,
  MAP_ROUTES.events,
  MAP_ROUTES.chat,
  MAP_ROUTES.videos,
  MAP_ROUTES.emergencies
])

const FORWARD_HEADERS = [
  "content-type",
  "cache-control",
  "content-security-policy",
  "referrer-policy",
  "x-content-type-options"
] as const

function safeEqualAscii(a: string, b: string): boolean {
  if (a.length !== b.length) return false
  for (let i = 0; i < a.length; i += 1) {
    if (a.charCodeAt(i) > 0x7f || b.charCodeAt(i) > 0x7f) return false
  }
  return crypto.timingSafeEqual(Buffer.from(a, "ascii"), Buffer.from(b, "ascii"))
}

function parseCookie(header: string | undefined, name: string): string {
  if (!header) return ""
  for (const part of header.split(";")) {
    const eq = part.indexOf("=")
    if (eq < 0) continue
    const k = part.slice(0, eq).trim()
    if (k === name) return part.slice(eq + 1).trim()
  }
  return ""
}

function sendStatus(res: ServerResponse, status: number, message?: string): void {
  const body = message ? `${message}\n` : ""
  res.writeHead(status, {
    "Content-Type": "text/plain; charset=utf-8",
    "Cache-Control": "no-store",
    "Content-Length": String(Buffer.byteLength(body))
  })
  res.end(body)
}

async function readBodyBounded(req: IncomingMessage, maxBytes: number): Promise<Buffer | null> {
  const rawLen = req.headers["content-length"] ?? "0"
  if (!/^\d+$/.test(rawLen)) return null
  const expected = Number.parseInt(rawLen, 10)
  if (expected > maxBytes) return null
  const chunks: Buffer[] = []
  let total = 0
  for await (const chunk of req) {
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk as Uint8Array)
    total += buf.byteLength
    if (total > maxBytes) return null
    chunks.push(buf)
  }
  return Buffer.concat(chunks)
}

export interface DemoProxyControl {
  readonly token: string
  readonly isServerAlive: () => boolean
  readonly onDown: () => void
}

export interface DemoProxy extends AsyncDisposable {
  readonly port: number
  readonly token: string
  readonly openUrl: string
  close(): Promise<void>
}

export async function startDemoProxy(
  harness: MapHarness,
  control?: DemoProxyControl
): Promise<DemoProxy> {
  const token = crypto.randomBytes(32).toString("base64url")
  const viewerTls = harness.tlsOptions("viewer")

  const server = http.createServer((req, res) => {
    handleRequest(req, res).catch(() => {
      if (!res.headersSent && !res.destroyed) {
        sendStatus(res, 400)
      } else if (!res.destroyed) {
        res.destroy()
      }
    })
  })

  function handleControl(
    req: IncomingMessage,
    res: ServerResponse,
    host: string,
    action: "status" | "down"
  ): void {
    if (!control) {
      sendStatus(res, 404)
      return
    }
    const auth = typeof req.headers.authorization === "string" ? req.headers.authorization : ""
    if (req.headers.host !== host || !safeEqualAscii(auth, `Bearer ${control.token}`)) {
      sendStatus(res, 403)
      return
    }
    const status = control.isServerAlive() ? 204 : 503
    res.writeHead(status, {
      "Cache-Control": "no-store",
      "Content-Length": "0"
    })
    if (action === "down") {
      let triggered = false
      const triggerDown = () => {
        if (triggered) return
        triggered = true
        control.onDown()
      }
      res.once("close", triggerDown)
      res.end(triggerDown)
    } else {
      res.end()
    }
  }

  async function handleRequest(req: IncomingMessage, res: ServerResponse): Promise<void> {
    const addr = server.address() as AddressInfo | null
    if (!addr) {
      sendStatus(res, 503)
      return
    }
    const host = `127.0.0.1:${addr.port}`
    const method = req.method ?? "GET"
    const rawUrl = req.url ?? "/"

    if (method === "GET" && rawUrl === "/__tak/status") {
      handleControl(req, res, host, "status")
      return
    }
    if (method === "POST" && rawUrl === "/__tak/down") {
      handleControl(req, res, host, "down")
      return
    }

    if (req.headers.host !== host) {
      sendStatus(res, 403)
      return
    }
    if (method !== "GET" && method !== "POST" && method !== "PUT") {
      sendStatus(res, 405)
      return
    }

    const queryIdx = rawUrl.indexOf("?")
    const pathname = queryIdx >= 0 ? rawUrl.slice(0, queryIdx) : rawUrl
    const cookieName = `tak_demo_${addr.port}`

    if (method === "GET" && safeEqualAscii(pathname, `/open/${token}`)) {
      res.writeHead(303, {
        Location: MAP_ROUTES.root,
        "Set-Cookie": `${cookieName}=${token}; HttpOnly; SameSite=Lax; Path=/map/`,
        "Cache-Control": "no-store",
        "Referrer-Policy": "no-referrer",
        "Content-Length": "0"
      })
      res.end()
      return
    }

    const allowed =
      method === "GET"
        ? ALLOWED_GET_PATHS.has(pathname) || ASSET_RE.test(pathname) || ADMIN_API_RE.test(pathname)
        : ADMIN_API_RE.test(pathname) || pathname === MAP_ROUTES.chat

    if (!allowed) {
      sendStatus(res, 404)
      return
    }

    const key = parseCookie(req.headers.cookie, cookieName)
    if (!safeEqualAscii(key, token)) {
      sendStatus(res, 401, "Open the demo link printed by the launcher")
      return
    }

    const upstreamHeaders: Record<string, string> = {
      Host: `localhost:${harness.mapPort}`
    }
    let payload: Buffer | undefined
    if (method !== "GET") {
      if (req.headers.origin !== `http://${host}`) {
        sendStatus(res, 403)
        return
      }
      const contentType = (req.headers["content-type"] ?? "").split(";", 1)[0]?.trim().toLowerCase()
      if (contentType !== "application/json") {
        sendStatus(res, 403)
        return
      }
      const body = await readBodyBounded(req, 64 * 1024)
      if (body === null) {
        sendStatus(res, 400)
        return
      }
      payload = body
      upstreamHeaders.Origin = harness.mapOrigin
      upstreamHeaders["Content-Type"] = "application/json"
      upstreamHeaders["Content-Length"] = String(payload.byteLength)
    }

    const isSse = method === "GET" && pathname === MAP_ROUTES.events
    await new Promise<void>((resolve) => {
      const upstreamReq = https.request(
        {
          host: "127.0.0.1",
          port: harness.mapPort,
          method,
          path: rawUrl,
          headers: upstreamHeaders,
          ca: viewerTls.ca,
          cert: viewerTls.cert,
          key: viewerTls.key,
          servername: "localhost",
          rejectUnauthorized: true,
          timeout: isSse ? 30_000 : 4_000
        },
        (upstreamRes) => {
          const ct = (upstreamRes.headers["content-type"] ?? "")
            .split(";", 1)[0]
            ?.trim()
            .toLowerCase()
          if (ct === "text/event-stream") {
            void streamSseResponse(upstreamRes, res).finally(resolve)
            return
          }
          const chunks: Buffer[] = []
          upstreamRes.on("data", (chunk: Buffer) => chunks.push(chunk))
          upstreamRes.on("end", () => {
            const body = Buffer.concat(chunks)
            const outHeaders: Record<string, string> = {
              "Content-Length": String(body.byteLength)
            }
            for (const name of FORWARD_HEADERS) {
              const val = upstreamRes.headers[name]
              if (typeof val === "string" && val.length > 0) {
                outHeaders[name] = val
              } else if (Array.isArray(val) && val.length > 0) {
                outHeaders[name] = val.join(", ")
              }
            }
            res.writeHead(upstreamRes.statusCode ?? 502, outHeaders)
            res.end(body)
            resolve()
          })
          upstreamRes.on("error", () => {
            if (!res.headersSent) sendStatus(res, 503, "Rusty TAK map listener unavailable")
            resolve()
          })
        }
      )
      upstreamReq.on("timeout", () => {
        upstreamReq.destroy(new Error("Upstream request timed out"))
      })
      upstreamReq.on("error", () => {
        if (!res.headersSent) sendStatus(res, 503, "Rusty TAK map listener unavailable")
        resolve()
      })
      if (payload !== undefined) upstreamReq.write(payload)
      upstreamReq.end()
    })
  }

  await new Promise<void>((resolve, reject) => {
    server.once("error", reject)
    server.listen(0, "127.0.0.1", () => {
      server.removeListener("error", reject)
      resolve()
    })
  })

  const { port } = server.address() as AddressInfo
  const openUrl = `http://127.0.0.1:${port}/open/${token}`
  const close = async () => {
    server.closeAllConnections?.()
    await new Promise<void>((resolve) => {
      server.close(() => resolve())
    })
  }

  return {
    port,
    token,
    openUrl,
    close,
    [Symbol.asyncDispose]: close
  }
}

export function provisionDemo(harness: MapHarness): void {
  harness.setup()
  harness.createChannels("local")
  harness.device("viewer", { admin: true })
  harness.grant("viewer", "local", "receive")
  harness.device("sender")
  harness.grant("sender", "local", "send")
}

export async function moveTracks(harness: MapHarness, signal: AbortSignal): Promise<void> {
  const names = ["ALPHA", "BRAVO", "CHARLIE"] as const
  const startedAt = Date.now()
  while (!signal.aborted) {
    const elapsedSec = (Date.now() - startedAt) / 1000
    const xml = names
      .map((name, index) => {
        const angle = (elapsedSec * Math.PI * 2) / 60 + (index * Math.PI * 2) / 3
        const lat = 35.002 + Math.sin(angle) * 0.005
        const lon = -109.994 + Math.cos(angle) * 0.007
        return buildMarkerXml({
          uid: `demo-${name.toLowerCase()}`,
          callsign: `DEMO-${name}`,
          lat,
          lon,
          hae: 0,
          ce: 0,
          le: 0,
          staleSeconds: 12
        })
      })
      .join("")
    try {
      await harness.publishCot("sender", xml, { pingUid: "demo-ping", timeoutMs: 3000 })
    } catch (err) {
      if (!signal.aborted) {
        process.stderr.write(
          `Demo publisher reconnecting: ${err instanceof Error ? err.message : String(err)}\n`
        )
      }
    }
    await new Promise<void>((resolve) => {
      if (signal.aborted) {
        resolve()
        return
      }
      const timer = setTimeout(() => {
        signal.removeEventListener("abort", onAbort)
        resolve()
      }, 2000)
      const onAbort = () => {
        clearTimeout(timer)
        resolve()
      }
      signal.addEventListener("abort", onAbort, { once: true })
    })
  }
}

function usage(): string {
  return [
    "Usage: node tools/ts/demo.ts [--imagery] [--openssl PATH]",
    "",
    "Build and run a private, throwaway Rusty TAK browser map with moving tracks.",
    "",
    "Options:",
    "  --openssl PATH  Path to OpenSSL 3 (default: auto-discover)",
    "  --imagery       Load USGS satellite tiles",
    "  -h, --help      Show this help message"
  ].join("\n")
}

export async function main(argv: readonly string[] = process.argv.slice(2)): Promise<number> {
  const parsed = parseArgs({
    args: [...argv],
    allowPositionals: false,
    options: {
      openssl: { type: "string" },
      imagery: { type: "boolean", default: false },
      help: { type: "boolean", short: "h", default: false }
    }
  })

  if (parsed.values.help) {
    process.stdout.write(`${usage()}\n`)
    return 0
  }

  const openssl = opensslCommand(parsed.values.openssl)
  const binary = buildRustyTak()

  await using harness = await MapHarness.workspace(binary, {
    openssl,
    assets: DEFAULT_ASSETS,
    prefix: "rusty-tak-demo-"
  })
  provisionDemo(harness)
  await using _running = await harness.running(
    parsed.values.imagery ? { tiles: USGS_TILES } : {}
  )
  await using proxy = await startDemoProxy(harness)

  const controller = new AbortController()
  const onSignal = () => controller.abort()
  process.once("SIGINT", onSignal)
  process.once("SIGTERM", onSignal)

  const publisher = moveTracks(harness, controller.signal)
  process.stdout.write(`Open ${proxy.openUrl}\n`)
  process.stdout.write("Press Ctrl+C to stop the demo.\n")

  try {
    await new Promise<void>((resolve) => {
      if (controller.signal.aborted) {
        resolve()
        return
      }
      controller.signal.addEventListener("abort", () => resolve(), { once: true })
    })
  } finally {
    controller.abort()
    process.removeListener("SIGINT", onSignal)
    process.removeListener("SIGTERM", onSignal)
    await publisher
  }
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
      process.stderr.write(`Demo could not start: ${err instanceof Error ? err.message : String(err)}\n`)
      process.exitCode = 1
    })
}
