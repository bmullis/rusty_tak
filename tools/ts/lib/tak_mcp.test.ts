import assert from "node:assert/strict"
import fs from "node:fs"
import fsp from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { PassThrough } from "node:stream"
import { describe, it } from "node:test"
import { Schema } from "effect"
import {
  CliUsageError,
  Workspace,
  WorkspaceStateSchema,
  acquireFileLock,
  parseCliArgs,
  validateSendInput,
  type DoctorResult,
  type SendMarkerResult,
  type WorkspaceStatus
} from "../tak_cli.ts"
import {
  MCP_PROTOCOL_VERSIONS,
  MCP_TOOLS,
  McpSession,
  serveMcp,
  type McpActions
} from "../tak_mcp.ts"

function createMockActions(overrides?: Partial<McpActions>): {
  readonly actions: McpActions
  readonly calls: Array<{ readonly tool: string; readonly args: unknown }>
} {
  const calls: Array<{ readonly tool: string; readonly args: unknown }> = []
  const stopped: WorkspaceStatus = { running: false, workspace: "/tmp/mock-ws" }
  const running: WorkspaceStatus = {
    running: true,
    workspace: "/tmp/mock-ws",
    map_url: "http://127.0.0.1:40000/open/token",
    cot_address: "localhost:40001",
    authenticated_map_url: "https://localhost:40002/map/",
    imagery: false,
    demo: true
  }
  const doc: DoctorResult = {
    ready: true,
    node_supported: true,
    pnpm_supported: true,
    tools: {
      cargo: "/usr/bin/cargo",
      node: "/usr/bin/node",
      pnpm: "/usr/bin/pnpm",
      openssl: "/usr/bin/openssl"
    }
  }

  const actions: McpActions = {
    tak_doctor: () => {
      calls.push({ tool: "tak_doctor", args: undefined })
      return doc
    },
    tak_up: (options) => {
      calls.push({ tool: "tak_up", args: options })
      return running
    },
    tak_status: () => {
      calls.push({ tool: "tak_status", args: undefined })
      return stopped
    },
    tak_send: (name, lat, lon, options): SendMarkerResult => {
      calls.push({ tool: "tak_send", args: { name, lat, lon, options } })
      return {
        sent: true,
        uid: options?.uid ?? "generated-uid",
        name,
        latitude: lat,
        longitude: lon
      }
    },
    tak_down: () => {
      calls.push({ tool: "tak_down", args: undefined })
      return stopped
    },
    ...overrides
  }
  return { actions, calls }
}

async function initSession(
  session: McpSession,
  protocolVersion: string = MCP_PROTOCOL_VERSIONS[0]
): Promise<void> {
  const initResp = await session.handleMessage({
    jsonrpc: "2.0",
    id: 1,
    method: "initialize",
    params: { protocolVersion }
  })
  assert.ok(initResp !== null && initResp.error === undefined)
  const notifResp = await session.handleMessage({
    jsonrpc: "2.0",
    method: "notifications/initialized"
  })
  assert.equal(notifResp, null)
}

describe("McpSession JSON-RPC 2.0 framing and errors", () => {
  it("returns -32700 Parse error on invalid JSON lines", async () => {
    const { actions } = createMockActions()
    const session = new McpSession(actions)
    const resp = await session.handleLine("{not valid json")
    assert.deepEqual(resp, {
      jsonrpc: "2.0",
      id: null,
      error: { code: -32700, message: "Parse error" }
    })
  })

  it("returns -32600 Invalid request on malformed envelopes", async () => {
    const { actions } = createMockActions()
    const session = new McpSession(actions)
    for (const bad of [
      null,
      [],
      "hello",
      { jsonrpc: "1.0", id: 1, method: "ping" },
      { jsonrpc: "2.0", id: 1 },
      { jsonrpc: "2.0", id: true, method: "ping" },
      { jsonrpc: "2.0", id: { nested: 1 }, method: "ping" }
    ]) {
      const resp = await session.handleMessage(bad)
      assert.deepEqual(resp, {
        jsonrpc: "2.0",
        id: null,
        error: { code: -32600, message: "Invalid request" }
      })
    }
  })

  it("returns -32602 Invalid parameters when params is not an object", async () => {
    const { actions } = createMockActions()
    const session = new McpSession(actions)
    const resp = await session.handleMessage({
      jsonrpc: "2.0",
      id: "req-1",
      method: "initialize",
      params: ["not", "an", "object"]
    })
    assert.deepEqual(resp, {
      jsonrpc: "2.0",
      id: "req-1",
      error: { code: -32602, message: "Invalid parameters" }
    })
  })

  it("enforces initialization gate, handles ping, and returns -32601 for unknown methods", async () => {
    const { actions } = createMockActions()
    const session = new McpSession(actions)

    // ping works before initialization
    assert.deepEqual(
      await session.handleMessage({ jsonrpc: "2.0", id: 1, method: "ping" }),
      { jsonrpc: "2.0", id: 1, result: {} }
    )

    // tools/list fails before notifications/initialized
    assert.deepEqual(
      await session.handleMessage({ jsonrpc: "2.0", id: 2, method: "tools/list" }),
      { jsonrpc: "2.0", id: 2, error: { code: -32002, message: "Server is not initialized" } }
    )

    // unknown notification produces no reply
    assert.equal(
      await session.handleMessage({ jsonrpc: "2.0", method: "notifications/progress" }),
      null
    )

    await initSession(session)

    // unknown method after initialization -> -32601
    assert.deepEqual(
      await session.handleMessage({ jsonrpc: "2.0", id: 3, method: "resources/list" }),
      { jsonrpc: "2.0", id: 3, error: { code: -32601, message: "Method not found" } }
    )
  })

  it("negotiates MCP protocol versions and controls structuredContent by version", async () => {
    for (const version of MCP_PROTOCOL_VERSIONS) {
      const { actions } = createMockActions()
      const session = new McpSession(actions)
      const resp = await session.handleMessage({
        jsonrpc: "2.0",
        id: 1,
        method: "initialize",
        params: { protocolVersion: version }
      })
      assert.ok(resp !== null && resp.error === undefined)
      const result = resp.result as { protocolVersion: string; serverInfo: { name: string } }
      assert.equal(result.protocolVersion, version)
      assert.equal(result.serverInfo.name, "rusty-tak")

      await session.handleMessage({ jsonrpc: "2.0", method: "notifications/initialized" })
      const callResp = await session.handleMessage({
        jsonrpc: "2.0",
        id: 2,
        method: "tools/call",
        params: { name: "tak_doctor" }
      })
      const toolResult = callResp?.result as {
        content: Array<{ text: string }>
        structuredContent?: unknown
      }
      assert.equal(JSON.parse(toolResult.content[0]?.text ?? "{}").ready, true)
      if (version >= "2025-06-18") {
        assert.ok(toolResult.structuredContent !== undefined)
      } else {
        assert.equal(toolResult.structuredContent, undefined)
      }
    }

    // Unsupported version falls back to latest supported version
    const { actions } = createMockActions()
    const fallbackSession = new McpSession(actions)
    const resp = await fallbackSession.handleMessage({
      jsonrpc: "2.0",
      id: 1,
      method: "initialize",
      params: { protocolVersion: "2099-01-01" }
    })
    assert.equal(
      (resp?.result as { protocolVersion: string }).protocolVersion,
      MCP_PROTOCOL_VERSIONS[0]
    )
  })
})

describe("McpSession tool schema validation and execution", () => {
  it("lists all five expected tools with annotations", async () => {
    const { actions } = createMockActions()
    const session = new McpSession(actions)
    await initSession(session)

    const resp = await session.handleMessage({ jsonrpc: "2.0", id: 2, method: "tools/list" })
    const result = resp?.result as { tools: typeof MCP_TOOLS }
    assert.deepEqual(
      result.tools.map((t) => t.name),
      ["tak_doctor", "tak_up", "tak_status", "tak_send", "tak_down"]
    )
    const doctorTool = result.tools.find((t) => t.name === "tak_doctor")
    assert.equal(doctorTool?.annotations.readOnlyHint, true)
    assert.equal(doctorTool?.annotations.openWorldHint, false)
  })

  it("validates tak_up, tak_send, and empty-arg tool schemas strictly", async () => {
    const { actions, calls } = createMockActions()
    const session = new McpSession(actions)
    await initSession(session)

    const call = async (name: string, args?: unknown) => {
      const params: Record<string, unknown> = { name }
      if (args !== undefined) params.arguments = args
      const resp = await session.handleMessage({
        jsonrpc: "2.0",
        id: 10,
        method: "tools/call",
        params
      })
      return resp?.result as { isError?: boolean; content: Array<{ text: string }> }
    }

    // Valid calls
    assert.equal((await call("tak_up", { demo: true, imagery: false })).isError, undefined)
    assert.equal(
      (await call("tak_send", { name: "CAMP ALPHA", lat: 35.003, lon: -109.992, uid: "camp-1", ttl: 60 }))
        .isError,
      undefined
    )
    assert.equal((await call("tak_status", {})).isError, undefined)
    assert.equal((await call("tak_down")).isError, undefined)
    assert.equal(calls.length, 4)

    // Excess properties rejected on empty-arg tools
    assert.equal((await call("tak_status", { extra: 1 })).isError, true)
    assert.equal((await call("tak_doctor", { foo: "bar" })).isError, true)
    assert.equal((await call("tak_down", { force: true })).isError, true)

    // Invalid tak_up arguments rejected
    assert.equal((await call("tak_up", { demo: "true" })).isError, true)
    assert.equal((await call("tak_up", { imagery: 1 })).isError, true)
    assert.equal((await call("tak_up", { unknown: true })).isError, true)

    // Invalid tak_send arguments rejected
    assert.equal((await call("tak_send", { name: "bad", lat: 91, lon: 0 })).isError, true)
    assert.equal((await call("tak_send", { name: "bad", lat: 0, lon: -181 })).isError, true)
    assert.equal((await call("tak_send", { name: "   ", lat: 0, lon: 0 })).isError, true)
    assert.equal((await call("tak_send", { name: "a\nb", lat: 0, lon: 0 })).isError, true)
    assert.equal((await call("tak_send", { name: "x".repeat(81), lat: 0, lon: 0 })).isError, true)
    assert.equal((await call("tak_send", { name: "ok", lat: 0, lon: 0, ttl: 0 })).isError, true)
    assert.equal((await call("tak_send", { name: "ok", lat: 0, lon: 0, ttl: 121 })).isError, true)
    assert.equal((await call("tak_send", { name: "ok", lat: 0, lon: 0, ttl: 10.5 })).isError, true)
    assert.equal((await call("tak_send", { name: "ok", lat: 0, lon: 0, uid: "bad space" })).isError, true)
    assert.equal((await call("tak_send", { name: "ok", lat: 0, lon: 0, extra: 1 })).isError, true)

    // Unknown tool & non-object arguments
    assert.equal((await call("tak_unknown", {})).isError, true)
    assert.equal((await call("tak_doctor", ["bad"])).isError, true)
  })

  it("surfaces action errors as MCP tool errors and processes stdio pipelines sequentially", async () => {
    const tmpDir = await fsp.mkdtemp(path.join(os.tmpdir(), "tak-mcp-stream-"))
    await fsp.chmod(tmpDir, 0o700)
    try {
      const ws = new Workspace(tmpDir)
      const input = new PassThrough()
      const output = new PassThrough()
      const lines: string[] = []
      output.setEncoding("utf8")
      output.on("data", (chunk: string) => lines.push(chunk))

      const done = serveMcp(ws, input, output)
      input.write(
        `${JSON.stringify({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-11-25" } })}\n`
      )
      input.write(`${JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" })}\n`)
      input.write(
        `${JSON.stringify({ jsonrpc: "2.0", id: 2, method: "tools/call", params: { name: "tak_status" } })}\n`
      )
      input.write(
        `${JSON.stringify({ jsonrpc: "2.0", id: 3, method: "tools/call", params: { name: "tak_send", arguments: { name: "ALPHA", lat: 35, lon: -109 } } })}\n`
      )
      input.end()
      await done

      const parsed = lines
        .join("")
        .trim()
        .split("\n")
        .map((l) => JSON.parse(l) as { id: number; result?: { isError?: boolean; content?: Array<{ text: string }> } })
      assert.equal(parsed.length, 3)
      assert.equal(parsed[0]?.id, 1)
      assert.equal(parsed[1]?.id, 2)
      assert.equal(JSON.parse(parsed[1]?.result?.content?.[0]?.text ?? "{}").running, false)
      assert.equal(parsed[2]?.id, 3)
      assert.equal(parsed[2]?.result?.isError, true)
      assert.match(parsed[2]?.result?.content?.[0]?.text ?? "", /Workspace is stopped/)
    } finally {
      await fsp.rm(tmpDir, { recursive: true, force: true })
    }
  })
})

describe("tak_cli parsing, validation, state schema, and advisory locking", () => {
  it("parses CLI commands including negative coordinates and environment workspace", () => {
    const sendCmd = parseCliArgs(
      ["--json", "send", "A & B", "--lat", "-35.2", "--lon", "-109.9", "--uid", "fixture", "--ttl", "45"],
      { RUSTY_TAK_WORKSPACE: "/tmp/env-ws" }
    )
    assert.deepEqual(sendCmd, {
      kind: "send",
      workspace: "/tmp/env-ws",
      json: true,
      name: "A & B",
      lat: -35.2,
      lon: -109.9,
      uid: "fixture",
      ttl: 45
    })

    const upCmd = parseCliArgs(["--workspace", "/tmp/custom", "up", "--demo", "--imagery"], {})
    assert.deepEqual(upCmd, {
      kind: "up",
      workspace: "/tmp/custom",
      json: false,
      demo: true,
      imagery: true
    })

    assert.equal(parseCliArgs(["--help"], {}).kind, "help")
    assert.equal(parseCliArgs(["send", "--help"], {}).kind, "help")
    assert.throws(() => parseCliArgs([], {}), CliUsageError)
    assert.throws(() => parseCliArgs(["unknown"], {}), CliUsageError)
    assert.throws(() => parseCliArgs(["send", "only-name"], {}), CliUsageError)
  })

  it("validates WorkspaceStateSchema and marker inputs", () => {
    const decodeState = Schema.decodeUnknownSync(WorkspaceStateSchema)
    const valid = decodeState({
      runtime: "/tmp/run-1",
      port: 12345,
      cot_port: 12346,
      map_port: 12347,
      control: "secret-control",
      view: "secret-view",
      demo: true,
      imagery: false
    })
    assert.equal(valid.port, 12345)
    assert.throws(() => decodeState({ ...valid, port: 0 }))
    assert.throws(() => decodeState({ ...valid, control: "" }))

    const validated = validateSendInput("CAMP ALPHA", 35.0, -109.9, { ttl: 60 })
    assert.equal(validated.uid.length, 24)
    assert.throws(() => validateSendInput("bad\u0007bell", 0, 0), /printable/)
  })

  it("enforces 0700 private workspace ownership and advisory lock semantics", async () => {
    const tmpDir = await fsp.mkdtemp(path.join(os.tmpdir(), "tak-lock-test-"))
    try {
      await fsp.chmod(tmpDir, 0o755)
      const ws = new Workspace(tmpDir)
      assert.throws(() => ws.checkDirectory(), /private \(0700\)/)

      await fsp.chmod(tmpDir, 0o700)
      ws.checkDirectory()

      const lockPath = path.join(tmpDir, ".test-lock")
      await using first = await acquireFileLock(lockPath, { waitMs: 0 })
      // Second non-blocking acquisition fails immediately while held
      await assert.rejects(
        () => acquireFileLock(lockPath, { waitMs: 0, busyMessage: "already held" }),
        /already held/
      )

      // Waiting acquisition succeeds once first lock releases
      const secondPromise = acquireFileLock(lockPath, { waitMs: 2000, retryMs: 15 })
      setTimeout(() => first.release(), 40)
      await using second = await secondPromise
      second.release()

      // Stale lock owned by a non-existent PID is cleanly reaped
      fs.writeFileSync(
        lockPath,
        JSON.stringify({ pid: 99999999, token: "dead-token", createdAt: Date.now() - 10_000 }),
        { encoding: "utf8", mode: 0o600 }
      )
      await using recovered = await acquireFileLock(lockPath, { waitMs: 0 })
      recovered.release()
      assert.equal(fs.existsSync(lockPath), false)
    } finally {
      await fsp.rm(tmpDir, { recursive: true, force: true })
    }
  })
})
