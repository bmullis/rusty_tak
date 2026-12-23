#!/usr/bin/env node
/**
 * Rebuild the disposable RT-04 reference twice; needs Node 24 and Docker Compose.
 */
import assert from "node:assert/strict"
import crypto from "node:crypto"
import fs from "node:fs"
import path from "node:path"
import { parseArgs } from "node:util"
import { configureHttps, verifyHttps } from "./https_reference.ts"
import {
  TempDir,
  certPemSha256,
  checkPortAvailable,
  connectTlsSocket,
  isMainModule,
  printHelpAndExit,
  randomHex,
  runCommand,
  waitFor
} from "./lib.ts"
import { writeProvisionScript } from "./provision_ots.ts"

export const OTS =
  "ghcr.io/brian7704/opentakserver@sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341"
export const RABBIT =
  "rabbitmq@sha256:d74949457982b2e9d353f8c983f6b490b3b19b83c75209761c338df4c886fc52"

export { waitFor }

export interface RunRoundOptions {
  readonly httpsPort?: number
  readonly exercise?: (dataDir: string, port: number) => Promise<void> | void
  readonly httpsVerify?: (dataDir: string, httpsPort: number) => Promise<void> | void
}

export async function runRound(
  root: string,
  project: string,
  port: number,
  options: RunRoundOptions = {}
): Promise<{ readonly ca: string; readonly sender: string }> {
  const { httpsPort, exercise, httpsVerify } = options
  const dataDir = path.join(root, "data")
  fs.mkdirSync(dataDir, { mode: 0o700 })

  const config: Record<string, unknown> = {
    OTS_DATA_FOLDER: "/data",
    OTS_CA_FOLDER: "/data/ca",
    SQLALCHEMY_DATABASE_URI: "sqlite:////data/ots.db",
    OTS_RABBITMQ_SERVER_ADDRESS: "rabbitmq",
    OTS_CA_PASSWORD: crypto.randomBytes(32).toString("hex"),
    OTS_SSL_STREAMING_PORT: port,
    OTS_SSL_VERIFICATION_MODE: 2,
    OTS_ENABLE_TCP_STREAMING_PORT: false,
    OTS_MEDIAMTX_ENABLE: false,
    OTS_ENABLE_PLUGINS: false,
    OTS_LISTENER_ADDRESS: "0.0.0.0"
  }
  if (httpsPort !== undefined) {
    // OTS defaults generate these per process. Provisioning and web login
    // must share the password salt; session signing must survive restart.
    config.SECURITY_PASSWORD_SALT = crypto.randomBytes(32).toString("hex")
    config.SECRET_KEY = crypto.randomBytes(32).toString("hex")
  }
  fs.writeFileSync(path.join(dataDir, "config.yml"), JSON.stringify(config), "utf8")
  fs.writeFileSync(
    path.join(root, "rabbitmq.conf"),
    "deprecated_features.permit.transient_nonexcl_queues = true\n",
    "utf8"
  )

  const common = {
    image: OTS,
    platform: "linux/amd64",
    user: "0:0",
    environment: { OTS_DATA_FOLDER: "/data" },
    volumes: ["./data:/data"],
    healthcheck: { disable: true },
    depends_on: { rabbitmq: { condition: "service_healthy" } }
  }
  const services: Record<string, unknown> = {
    rabbitmq: {
      image: RABBIT,
      volumes: ["./rabbitmq.conf:/etc/rabbitmq/conf.d/20-reference.conf:ro"],
      healthcheck: {
        test: ["CMD", "rabbitmq-diagnostics", "-q", "ping"],
        interval: "5s",
        timeout: "5s",
        retries: 30
      }
    },
    web: { ...common },
    tls: {
      ...common,
      entrypoint: ["eud_handler", "--ssl"],
      ports: [`127.0.0.1:${port}:${port}`]
    },
    parser: {
      ...common,
      entrypoint: ["cot_parser"]
    }
  }
  if (httpsPort !== undefined) {
    configureHttps(root, services, httpsPort)
  }
  fs.writeFileSync(path.join(root, "compose.json"), JSON.stringify({ services }), "utf8")
  const provisionPath = path.join(root, "provision.py")
  writeProvisionScript(provisionPath)

  const baseArgs = ["compose", "-p", project, "-f", path.join(root, "compose.json")]
  const compose = (args: readonly string[], check: boolean = true) => {
    const result = runCommand("docker", [...baseArgs, ...args], { timeoutMs: 240_000 })
    // Logs may contain generated credentials. Never print them into evidence.
    fs.appendFileSync(path.join(root, "commands.log"), result.stdout + result.stderr, "utf8")
    if (check && result.status !== 0) {
      throw new Error(`Compose ${args[0] ?? ""} failed; private log: ${root}/commands.log`)
    }
    return result
  }

  try {
    compose(["up", "-d", "rabbitmq", "web"])
    await waitFor(
      () =>
        compose(
          ["exec", "-T", "web", "curl", "-fsS", "http://127.0.0.1:8081/api/health"],
          false
        ).status === 0,
      "web health"
    )
    const version = compose([
      "exec",
      "-T",
      "web",
      "python",
      "-c",
      "import importlib.metadata; print(importlib.metadata.version('opentakserver'))"
    ]).stdout.trim()
    assert.equal(version, "1.7.0", version)

    compose(["cp", provisionPath, "web:/tmp/provision.py"])
    compose([
      "exec",
      "-T",
      "web",
      "python",
      "/tmp/provision.py",
      ...(httpsPort !== undefined ? ["--https"] : [])
    ])
    compose(["up", "-d", "tls", "parser"])

    const parserReady = (): boolean => {
      const result = compose(
        ["exec", "-T", "rabbitmq", "rabbitmqctl", "list_queues", "name", "consumers"],
        false
      )
      return (
        result.status === 0 &&
        result.stdout
          .split(/\r?\n/)
          .some((line) => {
            const cols = line.trim().split(/\s+/)
            return cols.length === 2 && cols[0] === "cot_parser" && cols[1] === "1"
          })
      )
    }

    await waitFor(parserReady, "one cot_parser consumer")
    console.log("PASS OTS 1.7.0; cot_parser consumers=1")

    const caDir = path.join(dataDir, "ca")
    const connect = async (name: string | null): Promise<void> => {
      const sock = await connectTlsSocket({
        host: "127.0.0.1",
        port,
        servername: "localhost",
        caPath: path.join(caDir, "ca.pem"),
        maxVersion: "TLSv1.2",
        timeoutMs: 5_000,
        ...(name !== null
          ? {
              certPath: path.join(caDir, "certs", name, `${name}.pem`),
              keyPath: path.join(caDir, "certs", name, `${name}.nopass.key`)
            }
          : {})
      })
      try {
        const peer = sock.getPeerCertificate(false)
        assert.ok(peer && Object.keys(peer).length > 0, "Expected verified peer certificate")
      } finally {
        sock.destroy()
      }
    }

    await waitFor(async () => {
      try {
        await connect("rustytak-sender")
        return true
      } catch {
        return false
      }
    }, "verified mutual TLS")

    for (const name of ["rustytak-sender", "rustytak-recipient"] as const) {
      await connect(name)
      console.log(`PASS ${name}: TLS 1.2 with CA and localhost verification`)
    }

    let unauthDenied = false
    try {
      await connect(null)
    } catch (error) {
      unauthDenied = true
      const msg = error instanceof Error ? error.message : String(error)
      console.log(`PASS missing client certificate denied: ${msg}`)
    }
    assert.ok(unauthDenied, "Unauthenticated client accepted")

    await waitFor(() => {
      const logsDir = path.join(dataDir, "logs")
      if (!fs.existsSync(logsDir)) return false
      return fs
        .readdirSync(logsDir)
        .filter((f) => f.endsWith(".log"))
        .some((f) =>
          fs
            .readFileSync(path.join(logsDir, f), "utf8")
            .includes("PEER_DID_NOT_RETURN_A_CERTIFICATE")
        )
    }, "server log confirmation of certificate denial")
    console.log("PASS server log: PEER_DID_NOT_RETURN_A_CERTIFICATE")

    const fingerprints = {
      ca: certPemSha256(path.join(caDir, "ca.pem")),
      sender: certPemSha256(
        path.join(caDir, "certs", "rustytak-sender", "rustytak-sender.pem")
      )
    }
    console.log(JSON.stringify({ certificate_sha256: fingerprints }))

    if (httpsPort !== undefined) {
      const verifyFn = httpsVerify ?? verifyHttps
      compose(["up", "-d", "https"])
      await verifyFn(dataDir, httpsPort)
      compose(["down", "--volumes", "--remove-orphans"])
      compose(["up", "-d"])
      await waitFor(parserReady, "one cot_parser consumer after restart")
      await verifyFn(dataDir, httpsPort)
      console.log("PASS HTTPS replay after clean stack/network restart")
    }
    if (exercise !== undefined) {
      await exercise(dataDir, port)
    }
    return fingerprints
  } finally {
    compose(["down", "--volumes", "--remove-orphans"], false)
    console.log("PASS stack stopped and project volumes removed")
  }
}

const USAGE = `Usage: node tools/ts/reference/rebuild_ots.ts [options]

Rebuild the disposable RT-04 reference twice; needs Node 24 and Docker Compose.

Options:
  --port <port>   Loopback CoT TLS port (default: 24089; excludes QA port 18089)
  -h, --help      Show this help message
`

export async function main(argv: readonly string[] = process.argv.slice(2)): Promise<number> {
  const parsed = parseArgs({
    args: [...argv],
    options: {
      port: { type: "string", default: "24089" },
      help: { type: "boolean", short: "h", default: false }
    },
    allowPositionals: false
  })
  if (parsed.values.help) {
    return printHelpAndExit(USAGE)
  }
  const port = Number.parseInt(parsed.values.port, 10)
  if (!Number.isInteger(port) || port < 1024 || port > 65535 || port === 18089) {
    process.stderr.write("Use a nonprivileged test port other than QA port 18089\n")
    return 2
  }
  process.umask(0o077)
  // Fail before starting anything if the host port is already in use.
  await checkPortAvailable(port)
  await using tempDir = TempDir.create("rustytak-rt04-")
  const project = `rustytak-rt04-${randomHex(4)}`
  const fingerprints: Array<{ readonly ca: string; readonly sender: string }> = []
  for (const num of [1, 2] as const) {
    const current = tempDir.join(`round-${num}`)
    fs.mkdirSync(current, { mode: 0o700 })
    console.log(`Round ${num}: fresh disposable data, project ${project}`)
    fingerprints.push(await runRound(current, project, port))
  }
  const first = fingerprints[0]!
  const second = fingerprints[1]!
  assert.notEqual(first.ca, second.ca)
  assert.notEqual(first.sender, second.sender)
  console.log("PASS recreated stack with different CA and sender certificates")
  console.log("PASS disposable credentials and logs removed")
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
