#!/usr/bin/env node
/**
 * Integration check for the `./tak` CLI and stdio MCP tools against a live server.
 */
import assert from "node:assert/strict"
import { spawn, spawnSync, type ChildProcessWithoutNullStreams } from "node:child_process"
import fs from "node:fs"
import fsp from "node:fs/promises"
import http from "node:http"
import os from "node:os"
import path from "node:path"
import readline from "node:readline"
import { Schema } from "effect"
import { Snapshot } from "../browser-map/ui_contracts.ts"
import { REPO_ROOT, buildMarkerXml } from "./lib/map_harness.ts"
import {
  DoctorResultSchema,
  SendMarkerResultSchema,
  WorkspaceStatusSchema
} from "./tak_cli.ts"

const TAK = path.join(REPO_ROOT, "tak")
const COT_Z_TIMESTAMP = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/

const decodeDoctor = Schema.decodeUnknownSync(DoctorResultSchema)
const decodeStatus = Schema.decodeUnknownSync(WorkspaceStatusSchema)
const decodeSend = Schema.decodeUnknownSync(SendMarkerResultSchema)
const decodeSnapshot = Schema.decodeUnknownSync(Snapshot)

const AdminStatusReadySchema = Schema.Struct({
  ready: Schema.Boolean
})
const decodeAdminStatusReady = Schema.decodeUnknownSync(AdminStatusReadySchema)

const JsonRpcResponseSchema = Schema.Struct({
  jsonrpc: Schema.Literal("2.0"),
  id: Schema.Union([Schema.String, Schema.Finite, Schema.Null]),
  result: Schema.optional(Schema.Unknown),
  error: Schema.optional(
    Schema.Struct({
      code: Schema.Int,
      message: Schema.String
    })
  )
})
const decodeJsonRpcResponse = Schema.decodeUnknownSync(JsonRpcResponseSchema)

const InitializeResultSchema = Schema.Struct({
  protocolVersion: Schema.String,
  serverInfo: Schema.Struct({
    name: Schema.String,
    version: Schema.String
  })
})
const decodeInitializeResult = Schema.decodeUnknownSync(InitializeResultSchema)

const ToolsListResultSchema = Schema.Struct({
  tools: Schema.Array(
    Schema.Struct({
      name: Schema.String
    })
  )
})
const decodeToolsListResult = Schema.decodeUnknownSync(ToolsListResultSchema)

const ToolCallResultSchema = Schema.Struct({
  isError: Schema.optional(Schema.Boolean),
  content: Schema.Array(
    Schema.Struct({
      type: Schema.Literal("text"),
      text: Schema.String
    })
  ),
  structuredContent: Schema.optional(Schema.Unknown)
})
const decodeToolCallResult = Schema.decodeUnknownSync(ToolCallResultSchema)

class StdioMcpClient implements AsyncDisposable {
  private readonly child: ChildProcessWithoutNullStreams
  private readonly rl: readline.Interface
  private readonly pending = new Map<
    number,
    {
      readonly resolve: (value: typeof JsonRpcResponseSchema.Type) => void
      readonly reject: (err: Error) => void
    }
  >()
  private readonly stderrChunks: string[] = []
  private nextId = 1

  constructor(command: string, args: readonly string[]) {
    this.child = spawn(command, [...args], {
      stdio: ["pipe", "pipe", "pipe"]
    })
    this.child.stderr.setEncoding("utf8")
    this.child.stderr.on("data", (chunk: string) => {
      this.stderrChunks.push(chunk)
    })
    this.rl = readline.createInterface({ input: this.child.stdout, crlfDelay: Infinity })
    this.rl.on("line", (line) => {
      try {
        const msg = decodeJsonRpcResponse(JSON.parse(line))
        if (typeof msg.id === "number") {
          const waiter = this.pending.get(msg.id)
          if (waiter) {
            this.pending.delete(msg.id)
            waiter.resolve(msg)
          }
        }
      } catch (err) {
        const error = new Error(
          `Invalid JSON-RPC line from MCP server: ${line} (${err instanceof Error ? err.message : String(err)})`
        )
        for (const waiter of this.pending.values()) {
          waiter.reject(error)
        }
        this.pending.clear()
      }
    })
    this.child.once("exit", (code, signal) => {
      const stderrText = this.stderrChunks.join("").trim()
      const err = new Error(
        `MCP server exited (code=${String(code)}, signal=${String(signal)})${stderrText ? `: ${stderrText}` : ""}`
      )
      for (const waiter of this.pending.values()) {
        waiter.reject(err)
      }
      this.pending.clear()
    })
  }

  notify(method: string, params?: Record<string, unknown>): void {
    const payload =
      params !== undefined
        ? { jsonrpc: "2.0", method, params }
        : { jsonrpc: "2.0", method }
    this.child.stdin.write(`${JSON.stringify(payload)}\n`)
  }

  request(
    method: string,
    params?: Record<string, unknown>,
    timeoutMs: number = 120_000
  ): Promise<unknown> {
    const id = this.nextId
    this.nextId += 1
    const payload =
      params !== undefined
        ? { jsonrpc: "2.0", id, method, params }
        : { jsonrpc: "2.0", id, method }

    return new Promise<unknown>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id)
        reject(new Error(`MCP request ${method} (id=${id}) timed out after ${timeoutMs}ms`))
      }, timeoutMs)

      this.pending.set(id, {
        resolve: (resp) => {
          clearTimeout(timer)
          if (resp.error !== undefined) {
            reject(
              new Error(`MCP JSON-RPC error ${resp.error.code} on ${method}: ${resp.error.message}`)
            )
            return
          }
          resolve(resp.result)
        },
        reject: (err) => {
          clearTimeout(timer)
          reject(err)
        }
      })

      this.child.stdin.write(`${JSON.stringify(payload)}\n`)
    })
  }

  async initialize(): Promise<typeof InitializeResultSchema.Type> {
    const result = decodeInitializeResult(
      await this.request("initialize", {
        protocolVersion: "2025-11-25",
        capabilities: {},
        clientInfo: { name: "rusty-tak-check-cli", version: "0.1.0" }
      })
    )
    this.notify("notifications/initialized")
    return result
  }

  async listTools(): Promise<Set<string>> {
    const result = decodeToolsListResult(await this.request("tools/list"))
    return new Set(result.tools.map((t) => t.name))
  }

  async callTool(
    name: string,
    args?: Record<string, unknown>
  ): Promise<typeof ToolCallResultSchema.Type> {
    const params: Record<string, unknown> = { name }
    if (args !== undefined) {
      params.arguments = args
    }
    return decodeToolCallResult(await this.request("tools/call", params))
  }

  async close(): Promise<void> {
    this.rl.close()
    if (!this.child.stdin.destroyed) {
      this.child.stdin.end()
    }
    if (this.child.exitCode === null && this.child.signalCode === null) {
      await new Promise<void>((resolve) => {
        const timer = setTimeout(() => {
          if (this.child.exitCode === null && this.child.signalCode === null) {
            this.child.kill("SIGTERM")
          }
          resolve()
        }, 5000)
        this.child.once("exit", () => {
          clearTimeout(timer)
          resolve()
        })
      })
    }
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.close()
  }
}

interface HttpResponse {
  readonly status: number
  readonly headers: http.IncomingHttpHeaders
  readonly body: string
}

function httpRequest(
  rawUrl: string,
  options?: { readonly method?: string; readonly cookie?: string; readonly timeoutMs?: number }
): Promise<HttpResponse> {
  const parsed = new URL(rawUrl)
  const method = options?.method ?? "GET"
  const headers: Record<string, string> = {}
  if (options?.cookie) {
    headers.Cookie = options.cookie
  }
  return new Promise<HttpResponse>((resolve, reject) => {
    const req = http.request(
      {
        host: parsed.hostname,
        port: Number.parseInt(parsed.port, 10),
        path: `${parsed.pathname}${parsed.search}`,
        method,
        headers,
        timeout: options?.timeoutMs ?? 3000
      },
      (res) => {
        const chunks: Buffer[] = []
        res.on("data", (chunk: Buffer) => chunks.push(chunk))
        res.on("end", () => {
          resolve({
            status: res.statusCode ?? 0,
            headers: res.headers,
            body: Buffer.concat(chunks).toString("utf8")
          })
        })
        res.on("error", reject)
      }
    )
    req.on("timeout", () => {
      req.destroy(new Error(`HTTP ${method} ${rawUrl} timed out`))
    })
    req.on("error", reject)
    req.end()
  })
}

function extractFirstCookiePair(setCookie: string | string[] | undefined): string {
  const first = Array.isArray(setCookie) ? setCookie[0] : setCookie
  assert.ok(typeof first === "string" && first.length > 0, "Expected Set-Cookie header on /open/ redirect")
  const pair = first.split(";", 1)[0]?.trim() ?? ""
  assert.ok(pair.includes("="), `Malformed Set-Cookie header: ${first}`)
  return pair
}

export function assertCotZTimestamps(): void {
  const xml = buildMarkerXml({
    uid: "fixture",
    callsign: "A & B",
    lat: 35.2,
    lon: -109.9,
    hae: 0,
    ce: 0,
    le: 0,
    staleSeconds: 90
  })
  assert.ok(!xml.includes("+00:00"), xml)
  assert.ok(xml.includes('callsign="A &amp; B"'), xml)

  const attrs = new Map<string, string>()
  for (const attr of ["time", "start", "stale"] as const) {
    const match = xml.match(new RegExp(`\\b${attr}="([^"]+)"`))
    assert.ok(match && match[1], `Missing ${attr} in ${xml}`)
    assert.match(match[1], COT_Z_TIMESTAMP, `Unexpected ${attr} timestamp: ${match[1]}`)
    attrs.set(attr, match[1])
  }
  const timeVal = attrs.get("time") ?? ""
  const startVal = attrs.get("start") ?? ""
  const staleVal = attrs.get("stale") ?? ""
  assert.equal(timeVal, startVal)
  assert.equal(Math.round((Date.parse(staleVal) - Date.parse(timeVal)) / 1000), 90)
}

async function verify(directory: string): Promise<void> {
  const baseArgs = ["--workspace", directory, "--json"]

  const cli = (...command: string[]): unknown => {
    const res = spawnSync(TAK, [...baseArgs, ...command], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"]
    })
    assert.equal(
      res.status,
      0,
      `./tak ${command.join(" ")} failed (status=${String(res.status)}):\nSTDOUT: ${res.stdout}\nSTDERR: ${res.stderr}`
    )
    return JSON.parse(res.stdout)
  }

  const doc = decodeDoctor(cli("doctor"))
  assert.equal(doc.ready, true, `Expected doctor ready=true, got ${JSON.stringify(doc)}`)
  assert.equal(doc.node_supported, true)
  assert.equal(doc.pnpm_supported, true)

  const initialStatus = decodeStatus(cli("status"))
  assert.equal(initialStatus.running, false)

  try {
    await using client = new StdioMcpClient(TAK, [...baseArgs, "mcp"])
    const init = await client.initialize()
    assert.equal(init.serverInfo.name, "rusty-tak")
    assert.equal(init.protocolVersion, "2025-11-25")

    const tools = await client.listTools()
    assert.deepEqual(
      tools,
      new Set(["tak_doctor", "tak_up", "tak_status", "tak_send", "tak_down"])
    )

    const rejected = await client.callTool("tak_send", {
      name: "invalid",
      lat: 1000,
      lon: 0
    })
    assert.equal(rejected.isError, true)

    const started = await client.callTool("tak_up", { demo: true })
    assert.ok(!started.isError, JSON.stringify(started))

    const status = decodeStatus(cli("status"))
    assert.equal(status.running, true)
    assert.equal(status.demo, true)

    const repeatedUp = decodeStatus(cli("up"))
    const mapRes = decodeStatus(cli("map"))
    assert.equal(repeatedUp.running, true)
    assert.equal(mapRes.running, true)
    assert.equal(repeatedUp.map_url, status.map_url)
    assert.equal(mapRes.map_url, status.map_url)

    const sent = decodeSend(
      cli("send", "A & B", "--lat", "35.2", "--lon", "-109.9", "--uid", "fixture")
    )
    assert.equal(sent.sent, true)
    assert.equal(sent.uid, "fixture")

    const updated = await client.callTool("tak_send", {
      name: "MCP & CLI",
      lat: 35.3,
      lon: -109.9,
      uid: "fixture"
    })
    assert.ok(!updated.isError, JSON.stringify(updated))

    // Exchange /open/<token> for the session cookie and query the browser map APIs
    const openResp = await httpRequest(status.map_url)
    assert.equal(openResp.status, 303, `Expected 303 from ${status.map_url}, got ${openResp.status}`)
    const cookie = extractFirstCookiePair(openResp.headers["set-cookie"])
    const origin = new URL(status.map_url).origin
    const location = openResp.headers.location
    assert.equal(location, "/map/")

    const pageResp = await httpRequest(`${origin}${location}`, { cookie })
    assert.equal(pageResp.status, 200)

    const tracksResp = await httpRequest(`${origin}/map/api/tracks`, { cookie })
    assert.equal(tracksResp.status, 200)
    const snapshot = decodeSnapshot(JSON.parse(tracksResp.body))
    assert.equal(snapshot.isAdmin, true, JSON.stringify(snapshot))
    const matches = snapshot.tracks.filter((track) => track.uid === "fixture")
    assert.equal(matches.length, 1, JSON.stringify(snapshot.tracks))
    const fixtureTrack = matches[0]
    assert.ok(fixtureTrack !== undefined)
    assert.equal(fixtureTrack.label, "MCP & CLI")
    assert.equal(fixtureTrack.latitude, 35.3)

    const adminResp = await httpRequest(`${origin}/map/api/admin/status`, { cookie })
    assert.equal(adminResp.status, 200)
    const adminStatus = decodeAdminStatusReady(JSON.parse(adminResp.body))
    assert.equal(adminStatus.ready, true, JSON.stringify(adminStatus))

    // Unauthorized shutdown attempt without the control bearer token must be rejected with 403
    const deniedResp = await httpRequest(`${origin}/__tak/down`, { method: "POST" })
    assert.equal(deniedResp.status, 403, `Expected 403 on unauthorized /__tak/down, got ${deniedResp.status}`)

    assert.equal(decodeStatus(cli("status")).running, true)

    const downRes = await client.callTool("tak_down")
    assert.ok(!downRes.isError, JSON.stringify(downRes))
    assert.equal(decodeStatus(cli("status")).running, false)

    const remainingRuns = fs
      .readdirSync(directory)
      .filter((entry) => entry.startsWith("run-"))
    assert.deepEqual(remainingRuns, [], `Expected no leftover run-* directories, found ${remainingRuns.join(", ")}`)
  } finally {
    const finalStatus = decodeStatus(cli("down"))
    assert.equal(finalStatus.running, false)
  }
}

async function main(): Promise<void> {
  assertCotZTimestamps()
  const directory = await fsp.mkdtemp(path.join(os.tmpdir(), "tak-cli-check-"))
  await fsp.chmod(directory, 0o700)
  try {
    await verify(directory)
  } finally {
    await fsp.rm(directory, { recursive: true, force: true })
  }
  process.stdout.write("CLI and MCP start, status, marker update, shutdown denial and cleanup passed.\n")
}

main().catch((err: unknown) => {
  process.stderr.write(`${err instanceof Error ? err.stack ?? err.message : String(err)}\n`)
  process.exitCode = 1
})
