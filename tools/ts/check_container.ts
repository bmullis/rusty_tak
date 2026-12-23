#!/usr/bin/env node
/**
 * End-to-end container smoke test for Rusty TAK's Dockerfile and runtime invariants.
 */
import assert from "node:assert/strict"
import { spawnSync } from "node:child_process"
import crypto from "node:crypto"
import fs from "node:fs"
import fsp from "node:fs/promises"
import https from "node:https"
import net from "node:net"
import os from "node:os"
import path from "node:path"
import tls from "node:tls"
import { setTimeout as delay } from "node:timers/promises"
import { fileURLToPath } from "node:url"
import { parseArgs } from "node:util"
import { Schema } from "effect"
import {
  CotConnection,
  HttpResult,
  MAP_ROUTES,
  REPO_ROOT,
  opensslCommand
} from "./lib/map_harness.ts"

export const ReadyzResponseSchema = Schema.Struct({
  ready: Schema.Literal(true)
})

export const TracksSmokeSchema = Schema.Struct({
  tracks: Schema.Array(Schema.Unknown)
})

const decodeReadyz = Schema.decodeUnknownSync(ReadyzResponseSchema)

interface CommandOutput {
  readonly status: number
  readonly stdout: string
  readonly stderr: string
}

function runCommand(
  program: string,
  args: readonly string[],
  options?: { readonly cwd?: string; readonly check?: boolean }
): CommandOutput {
  const result = spawnSync(program, [...args], {
    cwd: options?.cwd,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"]
  })
  if (result.error) {
    throw result.error
  }
  const status = result.status ?? 1
  const stdout = result.stdout ?? ""
  const stderr = result.stderr ?? ""
  if ((options?.check ?? true) && status !== 0) {
    throw new Error(
      `Command failed (exit ${status}): ${program} ${args.join(" ")}\nSTDOUT:\n${stdout}\nSTDERR:\n${stderr}`
    )
  }
  return { status, stdout, stderr }
}

async function freeLoopbackPort(): Promise<number> {
  return new Promise<number>((resolve, reject) => {
    const server = net.createServer()
    server.once("error", reject)
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address()
      server.close((closeErr) => {
        if (closeErr) {
          reject(closeErr)
          return
        }
        if (addr === null || typeof addr === "string") {
          reject(new Error("Could not allocate loopback TCP port"))
          return
        }
        resolve(addr.port)
      })
    })
  })
}

function generateFixtures(certsDir: string, openssl: string): void {
  runCommand(
    openssl,
    [
      "req",
      "-x509",
      "-newkey",
      "ec",
      "-pkeyopt",
      "ec_paramgen_curve:prime256v1",
      "-nodes",
      "-days",
      "1",
      "-subj",
      "/CN=Rusty TAK Container Smoke CA",
      "-keyout",
      "ca.key",
      "-out",
      "ca.pem",
      "-addext",
      "basicConstraints=critical,CA:TRUE",
      "-addext",
      "keyUsage=critical,keyCertSign,cRLSign"
    ],
    { cwd: certsDir }
  )

  const issue = (name: string, extensions: string) => {
    const csr = `${name}.csr`
    const extPath = path.join(certsDir, `${name}.ext`)
    fs.writeFileSync(extPath, extensions, "utf8")
    runCommand(
      openssl,
      [
        "req",
        "-new",
        "-nodes",
        "-newkey",
        "ec",
        "-pkeyopt",
        "ec_paramgen_curve:prime256v1",
        "-subj",
        `/CN=${name}`,
        "-keyout",
        `${name}.key`,
        "-out",
        csr
      ],
      { cwd: certsDir }
    )
    runCommand(
      openssl,
      [
        "x509",
        "-req",
        "-in",
        csr,
        "-CA",
        "ca.pem",
        "-CAkey",
        "ca.key",
        "-CAcreateserial",
        "-days",
        "1",
        "-extfile",
        extPath,
        "-out",
        `${name}.pem`
      ],
      { cwd: certsDir }
    )
  }

  issue("server", "extendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost,IP:127.0.0.1\n")
  issue("client", "extendedKeyUsage=clientAuth\n")
  fs.writeFileSync(path.join(certsDir, "corrupt.pem"), "not a valid pem certificate\n", "utf8")

  // Ensure container UID 10001 can read disposable fixture files on Linux & macOS.
  for (const entry of fs.readdirSync(certsDir)) {
    fs.chmodSync(path.join(certsDir, entry), 0o644)
  }
}

async function waitForHealthy(
  docker: string,
  containerName: string,
  timeoutMs: number = 45_000
): Promise<void> {
  const deadline = Date.now() + timeoutMs
  let lastStatus = "unknown"
  while (Date.now() < deadline) {
    const inspect = runCommand(docker, [
      "inspect",
      "--format",
      "{{.State.Running}} {{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}",
      containerName
    ])
    const parts = inspect.stdout.trim().split(/\s+/)
    const running = parts[0] ?? "false"
    const health = parts[1] ?? "none"
    lastStatus = `running=${running} health=${health}`
    if (running !== "true") {
      const logs = runCommand(docker, ["logs", containerName], { check: false })
      throw new Error(
        `Container ${containerName} exited before becoming healthy (${lastStatus}):\nSTDOUT:\n${logs.stdout}\nSTDERR:\n${logs.stderr}`
      )
    }
    if (health === "healthy") {
      return
    }
    await delay(1000)
  }
  const logs = runCommand(docker, ["logs", containerName], { check: false })
  throw new Error(
    `Timed out waiting for ${containerName} to become healthy (last=${lastStatus}):\nSTDOUT:\n${logs.stdout}\nSTDERR:\n${logs.stderr}`
  )
}

async function verifyMtlsCotHeartbeat(cotPort: number, certsDir: string): Promise<void> {
  const socket = await new Promise<tls.TLSSocket>((resolve, reject) => {
    const sock = tls.connect({
      host: "127.0.0.1",
      port: cotPort,
      ca: fs.readFileSync(path.join(certsDir, "ca.pem")),
      cert: fs.readFileSync(path.join(certsDir, "client.pem")),
      key: fs.readFileSync(path.join(certsDir, "client.key")),
      servername: "localhost",
      rejectUnauthorized: true
    })
    const timer = setTimeout(() => {
      sock.destroy()
      reject(new Error("Timed out connecting CoT TLS socket to container"))
    }, 5000)
    sock.once("secureConnect", () => {
      clearTimeout(timer)
      resolve(sock)
    })
    sock.once("error", (err) => {
      clearTimeout(timer)
      reject(err)
    })
  })

  await using conn = new CotConnection(socket)
  const echoed = await conn.heartbeatDrain("container-smoke-ping", 5000)
  assert.ok(
    echoed.includes('uid="container-smoke-ping"') && echoed.includes('type="t-x-c-t"'),
    `Unexpected heartbeat echo: ${echoed}`
  )
}

async function httpsGet(
  port: number,
  requestPath: string,
  certsDir: string,
  withClientCert: boolean
): Promise<HttpResult> {
  return new Promise<HttpResult>((resolve, reject) => {
    const req = https.request(
      {
        host: "127.0.0.1",
        port,
        method: "GET",
        path: requestPath,
        headers: { Host: `localhost:${port}` },
        ca: fs.readFileSync(path.join(certsDir, "ca.pem")),
        ...(withClientCert
          ? {
              cert: fs.readFileSync(path.join(certsDir, "client.pem")),
              key: fs.readFileSync(path.join(certsDir, "client.key"))
            }
          : {}),
        servername: "localhost",
        rejectUnauthorized: true,
        timeout: 5000
      },
      (res) => {
        const chunks: Buffer[] = []
        res.on("data", (chunk: Buffer) => chunks.push(chunk))
        res.on("end", () => {
          const headers: Record<string, string> = {}
          for (const [k, v] of Object.entries(res.headers)) {
            if (typeof v === "string") headers[k.toLowerCase()] = v
            else if (Array.isArray(v)) headers[k.toLowerCase()] = v.join(", ")
          }
          resolve(new HttpResult(res.statusCode ?? 0, headers, Buffer.concat(chunks)))
        })
        res.on("error", reject)
      }
    )
    req.on("timeout", () => {
      req.destroy(new Error(`HTTPS GET ${requestPath} timed out`))
    })
    req.on("error", reject)
    req.end()
  })
}

async function verifyBrowserMapMtls(mapPort: number, certsDir: string): Promise<void> {
  // Unauthenticated request must fail closed with 401.
  const unauth = await httpsGet(mapPort, MAP_ROUTES.tracks, certsDir, false)
  assert.equal(unauth.status, 401, `Expected 401 without client cert, got ${unauth.status}`)

  // Registered mTLS client must receive 200 JSON tracks payload.
  const auth = await httpsGet(mapPort, MAP_ROUTES.tracks, certsDir, true)
  assert.equal(
    auth.status,
    200,
    `Expected 200 with registered client cert, got ${auth.status}: ${auth.text()}`
  )
  const payload = auth.decode(TracksSmokeSchema)
  assert.ok(Array.isArray(payload.tracks))
}

class ContainerSmokeScope implements AsyncDisposable {
  readonly docker: string
  readonly image: string
  readonly suffix: string
  readonly builtTempImage: boolean
  readonly keepImage: boolean
  readonly tempDir: string
  readonly certsDir: string
  readonly dataDir: string
  private readonly containers: string[] = []

  private constructor(
    docker: string,
    image: string,
    suffix: string,
    builtTempImage: boolean,
    keepImage: boolean,
    tempDir: string
  ) {
    this.docker = docker
    this.image = image
    this.suffix = suffix
    this.builtTempImage = builtTempImage
    this.keepImage = keepImage
    this.tempDir = tempDir
    this.certsDir = path.join(tempDir, "certs")
    this.dataDir = path.join(tempDir, "data")
  }

  static async create(options: {
    readonly docker: string
    readonly image?: string
    readonly keepImage: boolean
  }): Promise<ContainerSmokeScope> {
    const suffix = crypto.randomBytes(5).toString("hex")
    const builtTempImage = options.image === undefined
    const image = options.image ?? `rusty-tak-smoke:${suffix}`
    const tempDir = await fsp.mkdtemp(path.join(os.tmpdir(), "rusty-tak-container-smoke-"))
    const scope = new ContainerSmokeScope(
      options.docker,
      image,
      suffix,
      builtTempImage,
      options.keepImage,
      tempDir
    )
    fs.mkdirSync(scope.certsDir, { mode: 0o755 })
    fs.mkdirSync(scope.dataDir, { mode: 0o777 })
    fs.chmodSync(scope.tempDir, 0o755)
    fs.chmodSync(scope.certsDir, 0o755)
    fs.chmodSync(scope.dataDir, 0o777)
    return scope
  }

  trackName(label: string): string {
    const name = `rusty-tak-smoke-${label}-${this.suffix}`
    this.containers.push(name)
    return name
  }

  cliRun(...cliArgs: string[]): string {
    const cname = this.trackName(`cli-${this.containers.length}`)
    const res = runCommand(this.docker, [
      "run",
      "--name",
      cname,
      "-v",
      `${this.certsDir}:/etc/rusty-tak/certs:ro`,
      "-v",
      `${this.dataDir}:/var/lib/rusty-tak`,
      this.image,
      ...cliArgs
    ])
    return res.stdout.trim()
  }

  async [Symbol.asyncDispose](): Promise<void> {
    for (let i = this.containers.length - 1; i >= 0; i -= 1) {
      const cname = this.containers[i]
      if (cname) {
        runCommand(this.docker, ["rm", "-f", cname], { check: false })
      }
    }
    if (this.builtTempImage && !this.keepImage) {
      runCommand(this.docker, ["rmi", "-f", this.image], { check: false })
    }
    await fsp.rm(this.tempDir, { recursive: true, force: true })
  }
}

export function usage(): string {
  return [
    "Usage: node tools/ts/check_container.ts [--image TAG] [--keep-image] [--docker PATH] [--openssl PATH]",
    "",
    "End-to-end container smoke test for Rusty TAK's Dockerfile and runtime invariants.",
    "",
    "Options:",
    "  --image TAG       Reuse an existing container image tag instead of building Dockerfile",
    "  --keep-image      Keep the temporary built image after the smoke test finishes",
    "  --docker PATH     Docker CLI binary (default: docker)",
    "  --openssl PATH    Path to OpenSSL 3 CLI (auto-discovered if omitted)",
    "  -h, --help        Show this help message"
  ].join("\n")
}

export async function main(argv: readonly string[] = process.argv.slice(2)): Promise<number> {
  const parsed = parseArgs({
    args: [...argv],
    allowPositionals: false,
    options: {
      image: { type: "string" },
      "keep-image": { type: "boolean", default: false },
      docker: { type: "string", default: "docker" },
      openssl: { type: "string" },
      help: { type: "boolean", short: "h", default: false }
    }
  })

  if (parsed.values.help) {
    process.stdout.write(`${usage()}\n`)
    return 0
  }

  const docker = parsed.values.docker ?? "docker"
  const openssl = opensslCommand(parsed.values.openssl)

  await using scope = await ContainerSmokeScope.create({
    docker,
    ...(parsed.values.image !== undefined ? { image: parsed.values.image } : {}),
    keepImage: Boolean(parsed.values["keep-image"])
  })

  if (scope.builtTempImage) {
    process.stdout.write(
      `Building container image ${scope.image} from ${path.join(REPO_ROOT, "Dockerfile")}...\n`
    )
    const build = spawnSync(docker, ["build", "-t", scope.image, REPO_ROOT], {
      stdio: "inherit"
    })
    if (build.error) {
      throw build.error
    }
    if ((build.status ?? 1) !== 0) {
      throw new Error(`docker build failed with exit code ${String(build.status)}`)
    }
  }

  // 1. Verify non-root user, binary version, bundled map assets, and empty certs dir.
  const uid = runCommand(docker, ["run", "--rm", "--entrypoint", "id", scope.image, "-u"]).stdout.trim()
  const gid = runCommand(docker, ["run", "--rm", "--entrypoint", "id", scope.image, "-g"]).stdout.trim()
  assert.ok(uid !== "0" && gid !== "0", `Container must not run as root (uid=${uid}, gid=${gid})`)
  assert.ok(uid === "10001" && gid === "10001", `Expected uid/gid 10001, got ${uid}:${gid}`)

  const version = runCommand(docker, ["run", "--rm", scope.image, "--version"]).stdout.trim()
  assert.ok(version.startsWith("Rusty TAK "), `Unexpected --version output: ${version}`)

  const assetCheck = runCommand(docker, [
    "run",
    "--rm",
    "--entrypoint",
    "sh",
    scope.image,
    "-c",
    'test -f /usr/share/rusty-tak/map-assets/index.html && test -z "$(ls -A /etc/rusty-tak/certs)"'
  ])
  assert.equal(assetCheck.status, 0)
  process.stdout.write(
    `PASS: non-root (${uid}:${gid}), ${version}, bundled map assets, zero embedded secrets\n`
  )

  generateFixtures(scope.certsDir, openssl)

  // 2. Initialize devices.sqlite using the container's own CLI.
  scope.cliRun("device", "init", "--store", "/var/lib/rusty-tak/devices.sqlite")
  const clientId = scope.cliRun(
    "device",
    "create",
    "--store",
    "/var/lib/rusty-tak/devices.sqlite",
    "--cert",
    "/etc/rusty-tak/certs/client.pem"
  )
  assert.equal(clientId.length, 64, `Unexpected device ID: ${clientId}`)
  scope.cliRun("channel", "create", "--store", "/var/lib/rusty-tak/devices.sqlite", "--name", "smoke")
  scope.cliRun(
    "channel",
    "set",
    "--store",
    "/var/lib/rusty-tak/devices.sqlite",
    "--name",
    "smoke",
    "--id",
    clientId,
    "--mode",
    "both"
  )
  process.stdout.write("PASS: initialized SQLite device store & directional channel via container CLI\n")

  // 3. Start container with hardened runtime flags, verify HEALTHCHECK -> healthy,
  //    verify /readyz returns 200, and verify mTLS CoT + browser map from host.
  const cotPort = await freeLoopbackPort()
  const mapPort = await freeLoopbackPort()
  const liveName = scope.trackName("live")
  runCommand(docker, [
    "run",
    "-d",
    "--name",
    liveName,
    "--read-only",
    "--tmpfs",
    "/tmp:noexec,nosuid,size=16m",
    "--security-opt",
    "no-new-privileges:true",
    "--cap-drop",
    "ALL",
    "-p",
    `127.0.0.1:${cotPort}:8089`,
    "-p",
    `127.0.0.1:${mapPort}:8444`,
    "-v",
    `${scope.certsDir}:/etc/rusty-tak/certs:ro`,
    "-v",
    `${scope.dataDir}:/var/lib/rusty-tak`,
    scope.image,
    "--bind",
    "0.0.0.0:8089",
    "--allow-non-loopback-bind",
    "--cert",
    "/etc/rusty-tak/certs/server.pem",
    "--key",
    "/etc/rusty-tak/certs/server.key",
    "--client-ca",
    "/etc/rusty-tak/certs/ca.pem",
    "--device-store",
    "/var/lib/rusty-tak/devices.sqlite",
    "--health-bind",
    "127.0.0.1:8090",
    "--map-bind",
    "0.0.0.0:8444",
    "--map-assets",
    "/usr/share/rusty-tak/map-assets"
  ])

  await waitForHealthy(docker, liveName)
  const readyz = runCommand(docker, [
    "exec",
    liveName,
    "curl",
    "--silent",
    "--show-error",
    "--write-out",
    "\n%{http_code}",
    "http://127.0.0.1:8090/readyz"
  ])
  const readyzLines = readyz.stdout.trim().split(/\r?\n/)
  const statusLine = readyzLines.at(-1)
  assert.equal(statusLine, "200", `Expected HTTP 200 from /readyz, got: ${readyz.stdout}`)
  const readyPayload = decodeReadyz(JSON.parse(readyzLines.slice(0, -1).join("\n")))
  assert.equal(readyPayload.ready, true)

  await verifyMtlsCotHeartbeat(cotPort, scope.certsDir)
  await verifyBrowserMapMtls(mapPort, scope.certsDir)

  runCommand(docker, ["stop", "--time", "10", liveName])
  const exitCode = runCommand(docker, [
    "inspect",
    "--format",
    "{{.State.ExitCode}}",
    liveName
  ]).stdout.trim()
  assert.equal(exitCode, "0", `Expected clean SIGTERM exit 0, got ${exitCode}`)
  process.stdout.write(
    "PASS: container reached healthy, /readyz=200, host mTLS CoT & map verified, clean SIGTERM exit\n"
  )

  // 4. Fail-closed startup checks.
  const failCases: ReadonlyArray<readonly [string, readonly string[], string]> = [
    ["missing-flags", [], "--bind"],
    [
      "default-loopback-enforced",
      [
        "--bind",
        "0.0.0.0:8089",
        "--cert",
        "/etc/rusty-tak/certs/server.pem",
        "--key",
        "/etc/rusty-tak/certs/server.key",
        "--client-ca",
        "/etc/rusty-tak/certs/ca.pem"
      ],
      "loopback"
    ],
    [
      "health-bind-loopback-only",
      [
        "--bind",
        "0.0.0.0:8089",
        "--allow-non-loopback-bind",
        "--health-bind",
        "0.0.0.0:8090",
        "--cert",
        "/etc/rusty-tak/certs/server.pem",
        "--key",
        "/etc/rusty-tak/certs/server.key",
        "--client-ca",
        "/etc/rusty-tak/certs/ca.pem"
      ],
      "loopback"
    ],
    [
      "missing-cert",
      [
        "--bind",
        "127.0.0.1:8089",
        "--cert",
        "/etc/rusty-tak/certs/does-not-exist.pem",
        "--key",
        "/etc/rusty-tak/certs/server.key",
        "--client-ca",
        "/etc/rusty-tak/certs/ca.pem"
      ],
      "does-not-exist.pem"
    ],
    [
      "corrupt-cert",
      [
        "--bind",
        "127.0.0.1:8089",
        "--cert",
        "/etc/rusty-tak/certs/corrupt.pem",
        "--key",
        "/etc/rusty-tak/certs/server.key",
        "--client-ca",
        "/etc/rusty-tak/certs/ca.pem"
      ],
      "no PEM certificates"
    ]
  ]

  for (const [label, containerArgs, expectedErr] of failCases) {
    const cname = scope.trackName(`fail-${label}`)
    const res = runCommand(
      docker,
      [
        "run",
        "--name",
        cname,
        "-v",
        `${scope.certsDir}:/etc/rusty-tak/certs:ro`,
        "-v",
        `${scope.dataDir}:/var/lib/rusty-tak`,
        scope.image,
        ...containerArgs
      ],
      { check: false }
    )
    assert.notEqual(res.status, 0, `Case ${label} unexpectedly succeeded`)
    assert.ok(
      res.stderr.includes(expectedErr),
      `Case ${label} stderr missing "${expectedErr}": ${res.stderr}`
    )
  }
  process.stdout.write("PASS: all fail-closed startup cases rejected cleanly\n")
  process.stdout.write("ALL CONTAINER SMOKE CHECKS PASSED\n")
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
      process.stderr.write(`FAIL: ${err instanceof Error ? err.message : String(err)}\n`)
      process.exitCode = 1
    })
}
