/**
 * Local MCP stdio adapter for the Rusty TAK workspace commands.
 */
import readline from "node:readline"
import { Schema } from "effect"
import {
  UID_RE,
  doctor,
  validateSendInput,
  type DoctorResult,
  type SendMarkerResult,
  type SendOptions,
  type UpOptions,
  type Workspace,
  type WorkspaceStatus
} from "./tak_cli.ts"

export const MCP_PROTOCOL_VERSIONS = [
  "2025-11-25",
  "2025-06-18",
  "2025-03-26",
  "2024-11-05"
] as const

export type McpProtocolVersion = (typeof MCP_PROTOCOL_VERSIONS)[number]

const EMPTY_INPUT_SCHEMA = {
  type: "object",
  properties: {},
  additionalProperties: false
} as const

export interface McpToolDescription {
  readonly name: string
  readonly description: string
  readonly inputSchema: Readonly<Record<string, unknown>>
  readonly annotations: {
    readonly readOnlyHint: boolean
    readonly openWorldHint: false
  }
}

function describeTool(
  name: string,
  description: string,
  inputSchema: Readonly<Record<string, unknown>> = EMPTY_INPUT_SCHEMA,
  readOnlyHint: boolean = false
): McpToolDescription {
  return {
    name,
    description,
    inputSchema,
    annotations: { readOnlyHint, openWorldHint: false }
  }
}

export const MCP_TOOLS: readonly McpToolDescription[] = [
  describeTool("tak_doctor", "Check prerequisites for a local Rusty TAK workspace.", EMPTY_INPUT_SCHEMA, true),
  describeTool("tak_up", "Build and start the local Rusty TAK server and browser map.", {
    type: "object",
    additionalProperties: false,
    properties: {
      demo: { type: "boolean" },
      imagery: { type: "boolean" }
    }
  }),
  describeTool("tak_status", "Get running status and the private browser map URL.", EMPTY_INPUT_SCHEMA, true),
  describeTool("tak_send", "Send or move a test marker in this local workspace.", {
    type: "object",
    additionalProperties: false,
    required: ["name", "lat", "lon"],
    properties: {
      name: { type: "string", minLength: 1, maxLength: 80 },
      lat: { type: "number", minimum: -90, maximum: 90 },
      lon: { type: "number", minimum: -180, maximum: 180 },
      uid: { type: "string", pattern: "^[A-Za-z0-9_.:-]{1,96}$" },
      ttl: { type: "integer", minimum: 1, maximum: 120 }
    }
  }),
  describeTool("tak_down", "Stop the local server and remove its ephemeral credentials.")
]

export const JsonRpcIdSchema = Schema.Union([Schema.String, Schema.Finite, Schema.Null])
export type JsonRpcId = typeof JsonRpcIdSchema.Type

export const JsonRpcEnvelopeSchema = Schema.Struct({
  jsonrpc: Schema.Literal("2.0"),
  method: Schema.String,
  id: Schema.optional(JsonRpcIdSchema),
  params: Schema.optional(Schema.Unknown)
})

export const EmptyToolArgsSchema = Schema.Record(Schema.String, Schema.Never)

export const TakUpArgsSchema = Schema.Struct({
  demo: Schema.optional(Schema.Boolean),
  imagery: Schema.optional(Schema.Boolean)
})

export const TakSendArgsSchema = Schema.Struct({
  name: Schema.String.check(Schema.isMinLength(1), Schema.isMaxLength(80)),
  lat: Schema.Finite.check(Schema.isBetween({ minimum: -90, maximum: 90 })),
  lon: Schema.Finite.check(Schema.isBetween({ minimum: -180, maximum: 180 })),
  uid: Schema.optional(Schema.String.check(Schema.isPattern(UID_RE))),
  ttl: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: 120 })))
})

const decodeJsonRpcEnvelope = Schema.decodeUnknownSync(JsonRpcEnvelopeSchema)
const decodeEmptyArgs = Schema.decodeUnknownSync(EmptyToolArgsSchema)
const decodeTakUpArgs = Schema.decodeUnknownSync(TakUpArgsSchema)
const decodeTakSendArgs = Schema.decodeUnknownSync(TakSendArgsSchema)

export interface JsonRpcErrorObject {
  readonly code: number
  readonly message: string
}

export interface JsonRpcResponse {
  readonly jsonrpc: "2.0"
  readonly id: JsonRpcId
  readonly result?: unknown
  readonly error?: JsonRpcErrorObject
}

export interface McpToolCallResult {
  readonly isError?: true
  readonly content: readonly [{ readonly type: "text"; readonly text: string }]
  readonly structuredContent?: unknown
}

export interface McpActions {
  readonly tak_doctor: () => DoctorResult | Promise<DoctorResult>
  readonly tak_up: (options?: UpOptions) => WorkspaceStatus | Promise<WorkspaceStatus>
  readonly tak_status: () => WorkspaceStatus | Promise<WorkspaceStatus>
  readonly tak_send: (
    name: string,
    lat: number,
    lon: number,
    options?: SendOptions
  ) => SendMarkerResult | Promise<SendMarkerResult>
  readonly tak_down: () => WorkspaceStatus | Promise<WorkspaceStatus>
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
}

function isSupportedVersion(value: unknown): value is McpProtocolVersion {
  return (
    typeof value === "string" &&
    (MCP_PROTOCOL_VERSIONS as readonly string[]).includes(value)
  )
}

export class McpSession {
  private readonly actions: McpActions
  private version: McpProtocolVersion = MCP_PROTOCOL_VERSIONS[0]
  private ready: boolean = false

  constructor(actions: McpActions) {
    this.actions = actions
  }

  async handleLine(line: string): Promise<JsonRpcResponse | null> {
    let parsed: unknown
    try {
      parsed = JSON.parse(line)
    } catch {
      return {
        jsonrpc: "2.0",
        id: null,
        error: { code: -32700, message: "Parse error" }
      }
    }
    return this.handleMessage(parsed)
  }

  async handleMessage(message: unknown): Promise<JsonRpcResponse | null> {
    if (!isPlainObject(message)) {
      return {
        jsonrpc: "2.0",
        id: null,
        error: { code: -32600, message: "Invalid request" }
      }
    }

    const hasId = Object.prototype.hasOwnProperty.call(message, "id")
    let envelope: typeof JsonRpcEnvelopeSchema.Type
    try {
      envelope = decodeJsonRpcEnvelope(message)
    } catch {
      return {
        jsonrpc: "2.0",
        id: null,
        error: { code: -32600, message: "Invalid request" }
      }
    }

    if (!hasId) {
      if (envelope.method === "notifications/initialized") {
        this.ready = true
      }
      return null
    }

    const id: JsonRpcId = envelope.id ?? null
    const rawParams = envelope.params === undefined ? {} : envelope.params
    if (!isPlainObject(rawParams)) {
      return {
        jsonrpc: "2.0",
        id,
        error: { code: -32602, message: "Invalid parameters" }
      }
    }

    if (envelope.method === "initialize") {
      const requested = rawParams.protocolVersion
      this.version = isSupportedVersion(requested) ? requested : MCP_PROTOCOL_VERSIONS[0]
      return {
        jsonrpc: "2.0",
        id,
        result: {
          protocolVersion: this.version,
          capabilities: { tools: {} },
          serverInfo: { name: "rusty-tak", version: "0.1.0" }
        }
      }
    }

    if (envelope.method === "ping") {
      return { jsonrpc: "2.0", id, result: {} }
    }

    if (!this.ready) {
      return {
        jsonrpc: "2.0",
        id,
        error: { code: -32002, message: "Server is not initialized" }
      }
    }

    if (envelope.method === "tools/list") {
      return {
        jsonrpc: "2.0",
        id,
        result: { tools: MCP_TOOLS }
      }
    }

    if (envelope.method === "tools/call") {
      const result = await this.callTool(rawParams)
      return {
        jsonrpc: "2.0",
        id,
        result
      }
    }

    return {
      jsonrpc: "2.0",
      id,
      error: { code: -32601, message: "Method not found" }
    }
  }

  private async callTool(params: Record<string, unknown>): Promise<McpToolCallResult> {
    const name = params.name
    const args = params.arguments === undefined ? {} : params.arguments
    try {
      if (typeof name !== "string" || !isPlainObject(args)) {
        throw new Error("Unknown tool or invalid arguments")
      }
      let data: unknown
      switch (name) {
        case "tak_doctor": {
          decodeEmptyArgs(args, { onExcessProperty: "error" })
          data = await this.actions.tak_doctor()
          break
        }
        case "tak_status": {
          decodeEmptyArgs(args, { onExcessProperty: "error" })
          data = await this.actions.tak_status()
          break
        }
        case "tak_down": {
          decodeEmptyArgs(args, { onExcessProperty: "error" })
          data = await this.actions.tak_down()
          break
        }
        case "tak_up": {
          let decoded: typeof TakUpArgsSchema.Type
          try {
            decoded = decodeTakUpArgs(args, { onExcessProperty: "error" })
          } catch {
            throw new Error("demo and imagery must be booleans")
          }
          data = await this.actions.tak_up({
            ...(decoded.demo !== undefined ? { demo: decoded.demo } : {}),
            ...(decoded.imagery !== undefined ? { imagery: decoded.imagery } : {})
          })
          break
        }
        case "tak_send": {
          const validated = validateSendInput(args.name, args.lat, args.lon, {
            ...(args.uid !== undefined ? { uid: args.uid } : {}),
            ...(args.ttl !== undefined ? { ttl: args.ttl } : {})
          })
          const decoded = decodeTakSendArgs(args, { onExcessProperty: "error" })
          data = await this.actions.tak_send(validated.name, validated.lat, validated.lon, {
            ...(decoded.uid !== undefined ? { uid: decoded.uid } : {}),
            ...(decoded.ttl !== undefined ? { ttl: decoded.ttl } : {})
          })
          break
        }
        default:
          throw new Error("Unknown tool or invalid arguments")
      }

      return {
        content: [{ type: "text", text: JSON.stringify(data) }],
        ...(this.version >= "2025-06-18" ? { structuredContent: data } : {})
      }
    } catch (err) {
      return {
        isError: true,
        content: [{ type: "text", text: err instanceof Error ? err.message : String(err) }]
      }
    }
  }
}

export function workspaceActions(workspace: Workspace): McpActions {
  return {
    tak_doctor: () => doctor(),
    tak_up: (options) => workspace.up(options),
    tak_status: () => workspace.status(),
    tak_send: (name, lat, lon, options) => workspace.send(name, lat, lon, options),
    tak_down: () => workspace.down()
  }
}

export async function serveMcp(
  workspace: Workspace,
  input: NodeJS.ReadableStream = process.stdin,
  output: NodeJS.WritableStream = process.stdout
): Promise<void> {
  const session = new McpSession(workspaceActions(workspace))
  const rl = readline.createInterface({ input, crlfDelay: Infinity })
  try {
    for await (const line of rl) {
      const reply = await session.handleLine(line)
      if (reply !== null) {
        output.write(`${JSON.stringify(reply)}\n`)
      }
    }
  } finally {
    rl.close()
  }
}
