#!/usr/bin/env node
/**
 * Install-free TypeScript CLI for a managed local Rusty TAK workspace.
 */
import { execFileSync, spawn, spawnSync } from "node:child_process"
import crypto from "node:crypto"
import fs from "node:fs"
import fsp from "node:fs/promises"
import http from "node:http"
import os from "node:os"
import path from "node:path"
import tls from "node:tls"
import { setTimeout as delay } from "node:timers/promises"
import { fileURLToPath } from "node:url"
import { Schema } from "effect"

const CLI_FILE = fileURLToPath(import.meta.url)
const TOOLS_TS_DIR = path.dirname(CLI_FILE)
export const REPO_ROOT = path.resolve(TOOLS_TS_DIR, "..", "..")
const BROWSER_MAP_DIR = path.join(REPO_ROOT, "tools", "browser-map")

export const DEFAULT_WORKSPACE = path.join(
  os.homedir(),
  ".local",
  "share",
  "rusty-tak",
  "workspaces",
  "default"
)

export const UID_RE = /^[A-Za-z0-9_.:-]{1,96}$/
const NON_PRINTABLE_RE = /[\p{C}\u2028\u2029]/u

const PortSchema = Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: 65535 }))

export const WorkspaceStateSchema = Schema.Struct({
  runtime: Schema.String.check(Schema.isNonEmpty()),
  port: PortSchema,
  cot_port: PortSchema,
  map_port: PortSchema,
  control: Schema.String.check(Schema.isNonEmpty()),
  view: Schema.String.check(Schema.isNonEmpty()),
  demo: Schema.Boolean,
  imagery: Schema.Boolean
})
export type WorkspaceState = typeof WorkspaceStateSchema.Type

export const WorkspaceStoppedStatusSchema = Schema.Struct({
  running: Schema.Literal(false),
  workspace: Schema.String
})

export const WorkspaceRunningStatusSchema = Schema.Struct({
  running: Schema.Literal(true),
  workspace: Schema.String,
  map_url: Schema.String,
  cot_address: Schema.String,
  authenticated_map_url: Schema.String,
  imagery: Schema.Boolean,
  demo: Schema.Boolean
})

export const WorkspaceStatusSchema = Schema.Union([
  WorkspaceStoppedStatusSchema,
  WorkspaceRunningStatusSchema
])
export type WorkspaceStatus = typeof WorkspaceStatusSchema.Type

export const DoctorResultSchema = Schema.Struct({
  ready: Schema.Boolean,
  node_supported: Schema.Boolean,
  pnpm_supported: Schema.Boolean,
  tools: Schema.Struct({
    cargo: Schema.NullOr(Schema.String),
    node: Schema.NullOr(Schema.String),
    pnpm: Schema.NullOr(Schema.String),
    openssl: Schema.NullOr(Schema.String)
  })
})
export type DoctorResult = typeof DoctorResultSchema.Type

export const SendMarkerResultSchema = Schema.Struct({
  sent: Schema.Literal(true),
  uid: Schema.String,
  name: Schema.String,
  latitude: Schema.Number,
  longitude: Schema.Number
})
export type SendMarkerResult = typeof SendMarkerResultSchema.Type

const LockFilePayloadSchema = Schema.Struct({
  pid: Schema.Int.check(Schema.isGreaterThan(0)),
  token: Schema.String.check(Schema.isNonEmpty()),
  createdAt: Schema.Finite
})

const decodeWorkspaceState = Schema.decodeUnknownSync(WorkspaceStateSchema)
const decodeLockFilePayload = Schema.decodeUnknownSync(LockFilePayloadSchema)

export interface UpOptions {
  readonly demo?: boolean
  readonly imagery?: boolean
}

export interface SendOptions {
  readonly uid?: string
  readonly ttl?: number
}

export interface FileLock extends AsyncDisposable {
  release(): void
}

export class CliUsageError extends Error {
  constructor(message: string) {
    super(message)
    this.name = "CliUsageError"
  }
}

export function expandHome(rawPath: string): string {
  if (rawPath === "~") return os.homedir()
  if (rawPath.startsWith("~/")) {
    return path.join(os.homedir(), rawPath.slice(2))
  }
  return rawPath
}

export function resolveExecutable(candidate: string): string | null {
  if (candidate.includes(path.sep)) {
    try {
      fs.accessSync(candidate, fs.constants.X_OK)
      return candidate
    } catch {
      return null
    }
  }
  const pathEnv = process.env.PATH ?? ""
  for (const dir of pathEnv.split(path.delimiter)) {
    if (!dir) continue
    const full = path.join(dir, candidate)
    try {
      fs.accessSync(full, fs.constants.X_OK)
      return full
    } catch {
      // keep searching
    }
  }
  return null
}

export function discoverOpenSsl(explicit?: string): string {
  const candidates = explicit
    ? [explicit]
    : [
        "openssl",
        "/opt/homebrew/opt/openssl@3/bin/openssl",
        "/usr/local/opt/openssl@3/bin/openssl"
      ]
  for (const candidate of candidates) {
    const resolved = resolveExecutable(candidate)
    if (!resolved) continue
    try {
      const stdout = execFileSync(resolved, ["version"], { encoding: "utf8" })
      const match = stdout.match(/^OpenSSL\s+(\d+)\./)
      if (match && Number.parseInt(match[1] ?? "0", 10) >= 3) {
        return resolved
      }
    } catch {
      // keep searching
    }
  }
  throw new Error("Install OpenSSL 3 or pass --openssl /path/to/openssl.")
}

function parseMajorVersion(program: string, args: readonly string[], prefix: string = ""): number | null {
  try {
    const stdout = execFileSync(program, [...args], { encoding: "utf8" }).trim()
    const trimmed = prefix && stdout.startsWith(prefix) ? stdout.slice(prefix.length) : stdout
    const match = trimmed.match(/^(\d+)\./)
    if (!match) return null
    return Number.parseInt(match[1] ?? "0", 10)
  } catch {
    return null
  }
}

export function doctor(): DoctorResult {
  const cargo = resolveExecutable("cargo")
  const node = resolveExecutable("node")
  const pnpm = resolveExecutable("pnpm")
  let openssl: string | null = null
  try {
    openssl = discoverOpenSsl()
  } catch {
    openssl = null
  }

  const nodeMajor = node ? parseMajorVersion(node, ["--version"], "v") : null
  const pnpmMajor = pnpm ? parseMajorVersion(pnpm, ["--version"]) : null
  const nodeSupported = nodeMajor !== null && nodeMajor >= 24
  const pnpmSupported = pnpmMajor !== null && pnpmMajor >= 12

  return {
    ready:
      nodeSupported &&
      pnpmSupported &&
      cargo !== null &&
      node !== null &&
      pnpm !== null &&
      openssl !== null,
    node_supported: nodeSupported,
    pnpm_supported: pnpmSupported,
    tools: {
      cargo,
      node,
      pnpm,
      openssl
    }
  }
}

function buildWorkspaceArtifacts(): string {
  for (const tool of ["node", "pnpm", "cargo"]) {
    if (!resolveExecutable(tool)) {
      throw new Error(`Install ${tool} before starting Rusty TAK. See tools/browser-map/README.md.`)
    }
  }
  execFileSync("pnpm", ["install", "--frozen-lockfile", "--ignore-scripts"], {
    cwd: BROWSER_MAP_DIR,
    stdio: ["ignore", process.stderr, process.stderr]
  })
  execFileSync("pnpm", ["build"], {
    cwd: BROWSER_MAP_DIR,
    stdio: ["ignore", process.stderr, process.stderr]
  })
  execFileSync("cargo", ["build", "--locked", "--bin", "rusty-tak"], {
    cwd: REPO_ROOT,
    stdio: ["ignore", process.stderr, process.stderr]
  })
  const metadataRaw = execFileSync("cargo", ["metadata", "--no-deps", "--format-version", "1"], {
    cwd: REPO_ROOT,
    encoding: "utf8"
  })
  const metadata = JSON.parse(metadataRaw) as { target_directory?: string }
  if (!metadata.target_directory) {
    throw new Error("cargo metadata did not report target_directory")
  }
  return path.join(metadata.target_directory, "debug", "rusty-tak")
}

function isPidAlive(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0) return false
  try {
    process.kill(pid, 0)
    return true
  } catch (err) {
    return (err as NodeJS.ErrnoException).code === "EPERM"
  }
}

function readLockInfo(lockPath: string): { readonly pid: number; readonly token: string; readonly createdAt: number } | null {
  try {
    const raw = fs.readFileSync(lockPath, "utf8")
    return decodeLockFilePayload(JSON.parse(raw))
  } catch {
    return null
  }
}

function tryReapStaleLock(lockPath: string): boolean {
  const info = readLockInfo(lockPath)
  if (info !== null && isPidAlive(info.pid)) {
    return false
  }
  if (info === null) {
    try {
      const stat = fs.statSync(lockPath)
      if (Date.now() - stat.mtimeMs < 200) {
        return false
      }
    } catch {
      return true
    }
  }

  const reapPath = `${lockPath}.reap`
  let reapFd: number | null = null
  try {
    reapFd = fs.openSync(
      reapPath,
      fs.constants.O_CREAT | fs.constants.O_EXCL | fs.constants.O_WRONLY,
      0o600
    )
    fs.closeSync(reapFd)
    reapFd = null
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code === "EEXIST") {
      try {
        const reapStat = fs.statSync(reapPath)
        if (Date.now() - reapStat.mtimeMs > 5000) {
          fs.rmSync(reapPath, { force: true })
        }
      } catch {
        // ignore race
      }
    }
    return false
  }

  try {
    const recheck = readLockInfo(lockPath)
    if (recheck !== null && isPidAlive(recheck.pid)) {
      return false
    }
    fs.rmSync(lockPath, { force: true })
    return true
  } finally {
    fs.rmSync(reapPath, { force: true })
  }
}

export async function acquireFileLock(
  lockPath: string,
  options?: { readonly waitMs?: number; readonly retryMs?: number; readonly busyMessage?: string }
): Promise<FileLock> {
  const waitMs = options?.waitMs ?? 30_000
  const retryMs = options?.retryMs ?? 25
  const deadline = Date.now() + waitMs
  const token = crypto.randomBytes(16).toString("hex")
  const payload = JSON.stringify({ pid: process.pid, token, createdAt: Date.now() })

  while (true) {
    const tmpPath = `${lockPath}.${process.pid}.${crypto.randomBytes(6).toString("hex")}.tmp`
    try {
      const fd = fs.openSync(
        tmpPath,
        fs.constants.O_CREAT | fs.constants.O_EXCL | fs.constants.O_WRONLY,
        0o600
      )
      try {
        fs.writeFileSync(fd, payload, "utf8")
      } finally {
        fs.closeSync(fd)
      }
      fs.linkSync(tmpPath, lockPath)
      fs.rmSync(tmpPath, { force: true })

      let released = false
      const release = () => {
        if (released) return
        released = true
        const current = readLockInfo(lockPath)
        if (current?.token === token) {
          fs.rmSync(lockPath, { force: true })
        }
      }
      return {
        release,
        async [Symbol.asyncDispose]() {
          release()
        }
      }
    } catch (err) {
      fs.rmSync(tmpPath, { force: true })
      if ((err as NodeJS.ErrnoException).code !== "EEXIST") {
        throw err
      }
    }

    if (tryReapStaleLock(lockPath)) {
      continue
    }

    if (waitMs <= 0 || Date.now() >= deadline) {
      throw new Error(options?.busyMessage ?? `Workspace lock is busy: ${lockPath}`)
    }
    await delay(retryMs)
  }
}

export function validateSendInput(
  name: unknown,
  lat: unknown,
  lon: unknown,
  options?: { readonly uid?: unknown; readonly ttl?: unknown }
): {
  readonly name: string
  readonly lat: number
  readonly lon: number
  readonly uid: string
  readonly ttl: number
} {
  if (
    typeof name !== "string" ||
    name.trim().length === 0 ||
    name.length > 80 ||
    NON_PRINTABLE_RE.test(name)
  ) {
    throw new RangeError("Marker name must be 1–80 printable characters.")
  }
  if (
    typeof lat !== "number" ||
    typeof lon !== "number" ||
    !Number.isFinite(lat) ||
    !Number.isFinite(lon) ||
    lat < -90 ||
    lat > 90 ||
    lon < -180 ||
    lon > 180
  ) {
    throw new RangeError("Latitude must be between -90 and 90 and longitude between -180 and 180.")
  }
  const ttl = options?.ttl === undefined ? 90 : options.ttl
  if (typeof ttl !== "number" || !Number.isInteger(ttl) || ttl < 1 || ttl > 120) {
    throw new RangeError("Marker lifetime must be an integer from 1 to 120 seconds.")
  }
  const uid =
    options?.uid === undefined ? crypto.randomBytes(12).toString("hex") : options.uid
  if (typeof uid !== "string" || !UID_RE.test(uid)) {
    throw new RangeError(
      "Use a UID with 1–96 ASCII letters, digits, dots, underscores, colons or hyphens."
    )
  }
  return { name, lat, lon, uid, ttl }
}

function openBrowser(url: string): boolean {
  if (!url.startsWith("http://127.0.0.1:")) {
    return false
  }
  const cmd =
    process.platform === "darwin"
      ? { bin: "open", args: [url] }
      : process.platform === "win32"
        ? { bin: "cmd", args: ["/c", "start", "", url] }
        : { bin: "xdg-open", args: [url] }
  const res = spawnSync(cmd.bin, cmd.args, { stdio: "ignore" })
  return res.error === undefined && res.status === 0
}

export class Workspace {
  readonly path: string
  readonly stateFile: string
  readonly log: string

  constructor(workspacePath: string) {
    this.path = path.resolve(expandHome(workspacePath))
    this.stateFile = path.join(this.path, "state.json")
    this.log = path.join(this.path, "launcher.log")
  }

  checkDirectory(): void {
    const metadata = fs.statSync(this.path)
    const wrongOwner = process.getuid !== undefined && metadata.uid !== process.getuid()
    if (!metadata.isDirectory() || wrongOwner || (metadata.mode & 0o077) !== 0) {
      throw new Error(`Workspace must be owned by you and private (0700): ${this.path}`)
    }
  }

  async lock(): Promise<FileLock> {
    fs.mkdirSync(this.path, { recursive: true, mode: 0o700 })
    this.checkDirectory()
    return acquireFileLock(path.join(this.path, ".lock"), {
      waitMs: 30_000,
      busyMessage: `Timed out waiting for workspace lock: ${this.path}`
    })
  }

  state(): WorkspaceState | null {
    try {
      this.checkDirectory()
      const raw = fs.readFileSync(this.stateFile, "utf8")
      return decodeWorkspaceState(JSON.parse(raw))
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code === "ENOENT") {
        return null
      }
      throw err
    }
  }

  async contact(state: WorkspaceState | null, options?: { readonly stop?: boolean }): Promise<boolean> {
    if (state === null) return false
    const stop = options?.stop ?? false
    const reqPath = stop ? "/__tak/down" : "/__tak/status"
    const method = stop ? "POST" : "GET"

    return new Promise<boolean>((resolve) => {
      const req = http.request(
        {
          host: "127.0.0.1",
          port: state.port,
          method,
          path: reqPath,
          headers: {
            Host: `127.0.0.1:${state.port}`,
            Authorization: `Bearer ${state.control}`
          },
          timeout: 1000
        },
        (res) => {
          res.resume()
          res.once("end", () => {
            resolve(res.statusCode === 204)
          })
          res.once("error", () => resolve(false))
        }
      )
      req.on("timeout", () => {
        req.destroy()
        resolve(false)
      })
      req.on("error", () => resolve(false))
      req.end()
    })
  }

  async status(): Promise<WorkspaceStatus> {
    const state = this.state()
    if (state === null || !(await this.contact(state))) {
      return { running: false, workspace: this.path }
    }
    return {
      running: true,
      workspace: this.path,
      map_url: `http://127.0.0.1:${state.port}/open/${state.view}`,
      cot_address: `localhost:${state.cot_port}`,
      authenticated_map_url: `https://localhost:${state.map_port}/map/`,
      imagery: state.imagery,
      demo: state.demo
    }
  }

  async up(options?: UpOptions): Promise<WorkspaceStatus> {
    const demo = options?.demo ?? false
    const imagery = options?.imagery ?? false

    await using _lock = await this.lock()
    const current = await this.status()
    if (current.running) {
      if ((demo && !current.demo) || (imagery && !current.imagery)) {
        throw new Error("Workspace is already running. Run tak down before changing options.")
      }
      return current
    }

    const openssl = discoverOpenSsl()
    const binary = buildWorkspaceArtifacts()
    const commandArgs = [CLI_FILE, "_serve", this.path, binary, openssl]
    if (demo) commandArgs.push("--demo")
    if (imagery) commandArgs.push("--imagery")

    const logFd = fs.openSync(this.log, "w", 0o600)
    const child = spawn(process.execPath, commandArgs, {
      stdio: ["ignore", logFd, logFd],
      detached: true
    })
    fs.closeSync(logFd)

    let childExited = false
    child.once("exit", () => {
      childExited = true
    })
    child.once("error", () => {
      childExited = true
    })

    const deadline = Date.now() + 15_000
    while (Date.now() < deadline && !childExited) {
      const currentStatus = await this.status()
      if (currentStatus.running) {
        child.unref()
        return currentStatus
      }
      await delay(100)
    }

    if (!childExited) {
      child.kill("SIGTERM")
      await new Promise<void>((resolve) => {
        const timer = setTimeout(() => {
          if (!childExited) child.kill("SIGKILL")
          resolve()
        }, 10_000)
        child.once("exit", () => {
          clearTimeout(timer)
          resolve()
        })
      })
    }
    throw new Error(`Workspace failed to start. See ${this.log}.`)
  }

  async down(): Promise<WorkspaceStatus> {
    await using _lock = await this.lock()
    const state = this.state()
    if (!(await this.contact(state, { stop: true }))) {
      return this.status()
    }
    const deadline = Date.now() + 12_000
    while (fs.existsSync(this.stateFile) && Date.now() < deadline) {
      await delay(100)
    }
    if (fs.existsSync(this.stateFile)) {
      throw new Error(`Workspace did not finish shutting down. See ${this.log}.`)
    }
    return this.status()
  }

  async send(
    name: string,
    lat: number,
    lon: number,
    options?: SendOptions
  ): Promise<SendMarkerResult> {
    const validated = validateSendInput(name, lat, lon, options)
    await using _lock = await this.lock()
    const state = this.state()
    if (state === null || !(await this.contact(state))) {
      throw new Error("Workspace is stopped. Run tak up first.")
    }

    const { CotConnection, buildMarkerXml } = await import("./lib/map_harness.ts")
    const xml = buildMarkerXml({
      uid: validated.uid,
      callsign: validated.name,
      lat: validated.lat,
      lon: validated.lon,
      hae: 0,
      ce: 0,
      le: 0,
      staleSeconds: validated.ttl
    })

    const ca = fs.readFileSync(path.join(state.runtime, "ca.pem"))
    const cert = fs.readFileSync(path.join(state.runtime, "sender.pem"))
    const key = fs.readFileSync(path.join(state.runtime, "sender.key"))

    const socket = await new Promise<tls.TLSSocket>((resolve, reject) => {
      const sock = tls.connect({
        host: "127.0.0.1",
        port: state.cot_port,
        ca,
        cert,
        key,
        servername: "localhost",
        rejectUnauthorized: true
      })
      const timer = setTimeout(() => {
        sock.destroy()
        reject(new Error("Timed out connecting to local CoT listener"))
      }, 3000)
      const cleanup = () => {
        clearTimeout(timer)
        sock.removeListener("secureConnect", onConnect)
        sock.removeListener("error", onError)
      }
      const onConnect = () => {
        cleanup()
        resolve(sock)
      }
      const onError = (err: Error) => {
        cleanup()
        reject(err)
      }
      sock.once("secureConnect", onConnect)
      sock.once("error", onError)
    })

    await using conn = new CotConnection(socket)
    await conn.write(xml)
    await conn.heartbeatDrain(`tak-send-${validated.uid}`, 3000)

    return {
      sent: true,
      uid: validated.uid,
      name: validated.name,
      latitude: validated.lat,
      longitude: validated.lon
    }
  }

  async serve(
    binary: string,
    openssl: string,
    options: { readonly demo: boolean; readonly imagery: boolean }
  ): Promise<void> {
    this.checkDirectory()
    await using _owner = await acquireFileLock(path.join(this.path, ".owner"), {
      waitMs: 0,
      busyMessage: "A server already owns this workspace."
    })
    fs.rmSync(this.stateFile, { force: true })
    await this.runServer(binary, openssl, options)
  }

  private async runServer(
    binary: string,
    openssl: string,
    options: { readonly demo: boolean; readonly imagery: boolean }
  ): Promise<void> {
    const { DEFAULT_ASSETS, MapHarness } = await import("./lib/map_harness.ts")
    const { USGS_TILES, moveTracks, provisionDemo, startDemoProxy } = await import("./demo.ts")

    const controller = new AbortController()
    const onSignal = () => controller.abort()
    process.once("SIGTERM", onSignal)
    process.once("SIGINT", onSignal)

    const runtimeDir = await fsp.mkdtemp(path.join(this.path, "run-"))
    await fsp.chmod(runtimeDir, 0o700)

    try {
      const harness = new MapHarness(runtimeDir, binary, openssl, DEFAULT_ASSETS, false)
      provisionDemo(harness)
      await using _running = await harness.running(
        options.imagery ? { tiles: USGS_TILES } : {}
      )
      const controlToken = crypto.randomBytes(32).toString("base64url")
      await using proxy = await startDemoProxy(harness, {
        token: controlToken,
        isServerAlive: () => harness.isRunning,
        onDown: () => controller.abort()
      })

      const state: WorkspaceState = {
        runtime: runtimeDir,
        port: proxy.port,
        cot_port: harness.cotPort,
        map_port: harness.mapPort,
        control: controlToken,
        view: proxy.token,
        demo: options.demo,
        imagery: options.imagery
      }
      const staged = path.join(this.path, "state.tmp")
      fs.writeFileSync(staged, JSON.stringify(state), { encoding: "utf8", mode: 0o600 })
      fs.renameSync(staged, this.stateFile)

      let publisher: Promise<void> | null = null
      if (options.demo) {
        publisher = moveTracks(harness, controller.signal)
      }

      const abortPromise = new Promise<void>((resolve) => {
        if (controller.signal.aborted) {
          resolve()
          return
        }
        controller.signal.addEventListener("abort", () => resolve(), { once: true })
      })

      try {
        await Promise.race([abortPromise, harness.waitForExit()])
      } finally {
        controller.abort()
        if (publisher !== null) {
          await publisher
        }
      }
    } finally {
      process.removeListener("SIGTERM", onSignal)
      process.removeListener("SIGINT", onSignal)
      await fsp.rm(runtimeDir, { recursive: true, force: true })
      await fsp.rm(this.stateFile, { force: true })
    }
  }
}

export type ParsedCliCommand =
  | { readonly kind: "help"; readonly text: string }
  | {
      readonly kind: "_serve"
      readonly workspace: string
      readonly binary: string
      readonly openssl: string
      readonly demo: boolean
      readonly imagery: boolean
    }
  | {
      readonly kind: "doctor" | "status" | "down" | "mcp"
      readonly workspace: string
      readonly json: boolean
    }
  | {
      readonly kind: "map"
      readonly workspace: string
      readonly json: boolean
      readonly open: boolean
    }
  | {
      readonly kind: "up"
      readonly workspace: string
      readonly json: boolean
      readonly demo: boolean
      readonly imagery: boolean
    }
  | {
      readonly kind: "send"
      readonly workspace: string
      readonly json: boolean
      readonly name: string
      readonly lat: number
      readonly lon: number
      readonly uid?: string
      readonly ttl: number
    }

function mainHelp(defaultWorkspace: string): string {
  return [
    "usage: tak [-h] [--workspace WORKSPACE] [--json] {doctor,status,down,mcp,map,send,up} ...",
    "",
    "Install-free CLI for a managed local Rusty TAK workspace.",
    "",
    "options:",
    "  -h, --help            show this help message and exit",
    `  --workspace WORKSPACE Private workspace directory (default: ${defaultWorkspace})`,
    "  --json                Print machine-readable results",
    "",
    "commands:",
    "  doctor                Check local prerequisites",
    "  status                Show whether the local server is running",
    "  down                  Stop this workspace",
    "  mcp                   Serve this workspace's tools over MCP stdio",
    "  map                   Get the live browser map URL",
    "  send                  Send a local test marker",
    "  up                    Build, provision and start the local server"
  ].join("\n")
}

function subcommandHelp(command: string): string {
  switch (command) {
    case "doctor":
      return "usage: tak doctor [-h]\n\nCheck local prerequisites."
    case "status":
      return "usage: tak status [-h]\n\nShow whether the local server is running."
    case "down":
      return "usage: tak down [-h]\n\nStop this workspace."
    case "mcp":
      return "usage: tak mcp [-h]\n\nServe this workspace's tools over MCP stdio."
    case "map":
      return "usage: tak map [-h] [--open]\n\nGet the live browser map URL.\n\noptions:\n  --open  Open the URL in the default browser"
    case "up":
      return "usage: tak up [-h] [--demo] [--imagery]\n\nBuild, provision and start the local server.\n\noptions:\n  --demo     Publish three moving synthetic tracks\n  --imagery  Enable satellite imagery"
    case "send":
      return [
        "usage: tak send [-h] --lat LAT --lon LON [--uid UID] [--ttl TTL] name",
        "",
        "Send a local test marker.",
        "",
        "options:",
        "  --lat LAT   Latitude (-90 to 90)",
        "  --lon LON   Longitude (-180 to 180)",
        "  --uid UID   Repeat the UID to move an existing marker",
        "  --ttl TTL   Marker lifetime in seconds (default: 90)"
      ].join("\n")
    default:
      return mainHelp(DEFAULT_WORKSPACE)
  }
}

function takeFlagValue(argv: readonly string[], index: number, flag: string): readonly [string, number] {
  const token = argv[index] ?? ""
  const eq = token.indexOf("=")
  if (eq >= 0) {
    return [token.slice(eq + 1), index]
  }
  const next = argv[index + 1]
  if (next === undefined) {
    throw new CliUsageError(`argument ${flag}: expected one argument`)
  }
  return [next, index + 1]
}

export function parseCliArgs(
  argv: readonly string[],
  env: Readonly<Record<string, string | undefined>> = process.env
): ParsedCliCommand {
  const defaultWorkspace = env.RUSTY_TAK_WORKSPACE || DEFAULT_WORKSPACE

  if (argv[0] === "_serve") {
    const positionals: string[] = []
    let demo = false
    let imagery = false
    for (let i = 1; i < argv.length; i += 1) {
      const arg = argv[i]
      if (arg === undefined) continue
      if (arg === "--demo") demo = true
      else if (arg === "--imagery") imagery = true
      else if (arg.startsWith("-")) throw new CliUsageError(`unrecognized argument: ${arg}`)
      else positionals.push(arg)
    }
    const [workspace, binary, openssl] = positionals
    if (positionals.length !== 3 || !workspace || !binary || !openssl) {
      throw new CliUsageError("usage: tak _serve WORKSPACE BINARY OPENSSL [--demo] [--imagery]")
    }
    return { kind: "_serve", workspace, binary, openssl, demo, imagery }
  }

  let workspace = defaultWorkspace
  let json = false
  let i = 0
  while (i < argv.length) {
    const arg = argv[i]
    if (arg === undefined) break
    if (arg === "-h" || arg === "--help") {
      return { kind: "help", text: mainHelp(defaultWorkspace) }
    }
    if (arg === "--json") {
      json = true
      i += 1
      continue
    }
    if (arg === "--workspace" || arg.startsWith("--workspace=")) {
      const [val, nextIdx] = takeFlagValue(argv, i, "--workspace")
      workspace = val
      i = nextIdx + 1
      continue
    }
    if (arg.startsWith("-")) {
      throw new CliUsageError(`unrecognized argument: ${arg}`)
    }
    break
  }

  const command = argv[i]
  if (command === undefined) {
    throw new CliUsageError("the following arguments are required: command")
  }
  const rest = argv.slice(i + 1)

  if (rest.includes("-h") || rest.includes("--help")) {
    if (["doctor", "status", "down", "mcp", "map", "send", "up"].includes(command)) {
      return { kind: "help", text: subcommandHelp(command) }
    }
  }

  if (command === "doctor" || command === "status" || command === "down" || command === "mcp") {
    if (rest.length > 0) {
      throw new CliUsageError(`unrecognized arguments: ${rest.join(" ")}`)
    }
    return { kind: command, workspace, json }
  }

  if (command === "map") {
    let open = false
    for (const arg of rest) {
      if (arg === "--open") open = true
      else throw new CliUsageError(`unrecognized argument: ${arg}`)
    }
    return { kind: "map", workspace, json, open }
  }

  if (command === "up") {
    let demo = false
    let imagery = false
    for (const arg of rest) {
      if (arg === "--demo") demo = true
      else if (arg === "--imagery") imagery = true
      else throw new CliUsageError(`unrecognized argument: ${arg}`)
    }
    return { kind: "up", workspace, json, demo, imagery }
  }

  if (command === "send") {
    let latRaw: string | undefined
    let lonRaw: string | undefined
    let uid: string | undefined
    let ttlRaw: string | undefined
    const positionals: string[] = []
    let endOfFlags = false

    for (let j = 0; j < rest.length; j += 1) {
      const arg = rest[j]
      if (arg === undefined) continue
      if (!endOfFlags && arg === "--") {
        endOfFlags = true
        continue
      }
      if (!endOfFlags && (arg === "--lat" || arg.startsWith("--lat="))) {
        const [val, nextIdx] = takeFlagValue(rest, j, "--lat")
        latRaw = val
        j = nextIdx
      } else if (!endOfFlags && (arg === "--lon" || arg.startsWith("--lon="))) {
        const [val, nextIdx] = takeFlagValue(rest, j, "--lon")
        lonRaw = val
        j = nextIdx
      } else if (!endOfFlags && (arg === "--uid" || arg.startsWith("--uid="))) {
        const [val, nextIdx] = takeFlagValue(rest, j, "--uid")
        uid = val
        j = nextIdx
      } else if (!endOfFlags && (arg === "--ttl" || arg.startsWith("--ttl="))) {
        const [val, nextIdx] = takeFlagValue(rest, j, "--ttl")
        ttlRaw = val
        j = nextIdx
      } else if (!endOfFlags && arg.startsWith("-")) {
        throw new CliUsageError(`unrecognized argument: ${arg}`)
      } else {
        positionals.push(arg)
      }
    }

    if (positionals.length !== 1 || positionals[0] === undefined) {
      throw new CliUsageError("the following arguments are required: name")
    }
    if (latRaw === undefined) {
      throw new CliUsageError("the following arguments are required: --lat")
    }
    if (lonRaw === undefined) {
      throw new CliUsageError("the following arguments are required: --lon")
    }
    const lat = Number(latRaw)
    if (latRaw.trim() === "" || Number.isNaN(lat)) {
      throw new CliUsageError(`argument --lat: invalid float value: ${JSON.stringify(latRaw)}`)
    }
    const lon = Number(lonRaw)
    if (lonRaw.trim() === "" || Number.isNaN(lon)) {
      throw new CliUsageError(`argument --lon: invalid float value: ${JSON.stringify(lonRaw)}`)
    }
    let ttl = 90
    if (ttlRaw !== undefined) {
      if (!/^[+-]?\d+$/.test(ttlRaw.trim())) {
        throw new CliUsageError(`argument --ttl: invalid int value: ${JSON.stringify(ttlRaw)}`)
      }
      ttl = Number.parseInt(ttlRaw.trim(), 10)
    }
    return {
      kind: "send",
      workspace,
      json,
      name: positionals[0],
      lat,
      lon,
      ...(uid !== undefined ? { uid } : {}),
      ttl
    }
  }

  throw new CliUsageError(`invalid choice: ${JSON.stringify(command)} (choose from 'doctor', 'status', 'down', 'mcp', 'map', 'send', 'up')`)
}

export async function main(argv: readonly string[] = process.argv.slice(2)): Promise<number> {
  process.umask(0o077)
  let parsed: ParsedCliCommand
  try {
    parsed = parseCliArgs(argv)
  } catch (err) {
    if (err instanceof CliUsageError) {
      process.stderr.write(`tak: error: ${err.message}\n`)
      return 2
    }
    throw err
  }

  if (parsed.kind === "help") {
    process.stdout.write(`${parsed.text}\n`)
    return 0
  }

  if (parsed.kind === "_serve") {
    await new Workspace(parsed.workspace).serve(parsed.binary, parsed.openssl, {
      demo: parsed.demo,
      imagery: parsed.imagery
    })
    return 0
  }

  const workspace = new Workspace(parsed.workspace)
  try {
    if (parsed.kind === "mcp") {
      const { serveMcp } = await import("./tak_mcp.ts")
      await serveMcp(workspace)
      return 0
    }

    if (parsed.kind === "doctor") {
      const result = doctor()
      if (parsed.json) {
        process.stdout.write(`${JSON.stringify(result)}\n`)
      } else {
        for (const [tool, location] of Object.entries(result.tools)) {
          process.stdout.write(`${tool.padEnd(8)} ${location ?? "missing"}\n`)
        }
        if (!result.node_supported) {
          process.stdout.write("Node.js 24 or newer is required.\n")
        }
        if (!result.pnpm_supported) {
          process.stdout.write("pnpm 12 or newer is required.\n")
        }
        if (result.ready) {
          process.stdout.write("Ready. Run ./tak up --demo\n")
        }
      }
      return result.ready ? 0 : 1
    }

    if (parsed.kind === "send") {
      const result = await workspace.send(parsed.name, parsed.lat, parsed.lon, {
        ...(parsed.uid !== undefined ? { uid: parsed.uid } : {}),
        ttl: parsed.ttl
      })
      if (parsed.json) {
        process.stdout.write(`${JSON.stringify(result)}\n`)
      } else {
        process.stdout.write(`Sent ${result.name} (${result.uid})\n`)
      }
      return 0
    }

    let result: WorkspaceStatus
    if (parsed.kind === "up") {
      result = await workspace.up({ demo: parsed.demo, imagery: parsed.imagery })
    } else if (parsed.kind === "down") {
      result = await workspace.down()
    } else {
      result = await workspace.status()
      if (parsed.kind === "map") {
        if (!result.running) {
          throw new Error("Workspace is stopped. Run tak up first.")
        }
        if (parsed.open && !openBrowser(result.map_url)) {
          throw new Error(`Could not open a browser. Use ${result.map_url}.`)
        }
        if (!parsed.json) {
          process.stdout.write(`${result.map_url}\n`)
          return 0
        }
      }
    }

    if (parsed.json) {
      process.stdout.write(`${JSON.stringify(result)}\n`)
    } else if (result.running) {
      process.stdout.write(
        `Rusty TAK is running at ${result.cot_address}\nMap: ${result.map_url}\n`
      )
    } else {
      process.stdout.write(`Rusty TAK is stopped (${workspace.path})\n`)
    }
    return 0
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err)
    if (parsed.json) {
      process.stdout.write(`${JSON.stringify({ error: message })}\n`)
    } else {
      process.stderr.write(`tak: ${message}\n`)
    }
    return 1
  }
}

const isEntrypoint =
  process.argv[1] !== undefined && path.resolve(process.argv[1]) === CLI_FILE

if (isEntrypoint) {
  main()
    .then((code) => {
      process.exitCode = code
    })
    .catch((err: unknown) => {
      process.stderr.write(`tak: ${err instanceof Error ? err.message : String(err)}\n`)
      process.exitCode = 1
    })
}
