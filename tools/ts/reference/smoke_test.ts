#!/usr/bin/env node
/**
 * Temporary loopback mTLS smoke test; this is not an OTS parity test.
 */
import assert from "node:assert/strict"
import { spawn } from "node:child_process"
import fs from "node:fs"
import path from "node:path"
import tls from "node:tls"
import { fileURLToPath } from "node:url"
import { parseArgs } from "node:util"
import {
  TempDir,
  isMainModule,
  opensslCommand,
  parseXmlEventSummary,
  printHelpAndExit,
  runCommandChecked
} from "./lib.ts"

const THIS_DIR = path.dirname(fileURLToPath(import.meta.url))

function generateCertificates(root: string): void {
  const openssl = opensslCommand()
  const runSsl = (...args: string[]) => runCommandChecked(openssl, args, { cwd: root })

  for (const ca of ["ca", "untrusted"] as const) {
    runSsl(
      "req",
      "-x509",
      "-newkey",
      "rsa:2048",
      "-nodes",
      "-days",
      "1",
      "-subj",
      `/CN=Temporary ${ca}`,
      "-keyout",
      `${ca}.key`,
      "-out",
      `${ca}.pem`
    )
  }
  for (const [name, purpose] of [
    ["server", "serverAuth"],
    ["client", "clientAuth"]
  ] as const) {
    runSsl(
      "req",
      "-newkey",
      "rsa:2048",
      "-nodes",
      "-subj",
      `/CN=${name}`,
      "-keyout",
      `${name}.key`,
      "-out",
      `${name}.csr`
    )
    fs.writeFileSync(
      path.join(root, `${name}.ext`),
      `extendedKeyUsage=${purpose}\nsubjectAltName=DNS:localhost\n`,
      "utf8"
    )
    runSsl(
      "x509",
      "-req",
      "-in",
      `${name}.csr`,
      "-CA",
      "ca.pem",
      "-CAkey",
      "ca.key",
      "-CAcreateserial",
      "-days",
      "1",
      "-extfile",
      `${name}.ext`,
      "-out",
      `${name}.pem`
    )
  }
}

function runSenderSubprocess(
  args: readonly string[],
  timeoutMs: number = 15_000
): Promise<{ readonly code: number; readonly stdout: string; readonly stderr: string }> {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [path.join(THIS_DIR, "send_test_001.ts"), ...args], {
      stdio: ["ignore", "pipe", "pipe"]
    })
    let stdout = ""
    let stderr = ""
    child.stdout.on("data", (chunk: Buffer) => {
      stdout += chunk.toString("utf8")
    })
    child.stderr.on("data", (chunk: Buffer) => {
      stderr += chunk.toString("utf8")
    })
    const timer = setTimeout(() => {
      child.kill("SIGKILL")
      reject(new Error(`send_test_001.ts timed out after ${timeoutMs}ms`))
    }, timeoutMs)
    child.once("error", (err) => {
      clearTimeout(timer)
      reject(err)
    })
    child.once("close", (code) => {
      clearTimeout(timer)
      resolve({ code: code ?? 1, stdout, stderr })
    })
  })
}

async function runSmoke(root: string): Promise<void> {
  const received: Array<{ readonly data: Buffer; readonly peer: tls.PeerCertificate }> = []
  let markFinished: (() => void) | null = null
  const finished = new Promise<void>((resolve) => {
    markFinished = resolve
  })

  const server = tls.createServer(
    {
      cert: fs.readFileSync(path.join(root, "server.pem")),
      key: fs.readFileSync(path.join(root, "server.key")),
      ca: fs.readFileSync(path.join(root, "ca.pem")),
      requestCert: true,
      rejectUnauthorized: true
    },
    (socket) => {
      const chunks: Buffer[] = []
      const peer = socket.getPeerCertificate(false)
      socket.on("data", (chunk: Buffer) => chunks.push(chunk))
      socket.on("end", () => {
        received.push({ data: Buffer.concat(chunks), peer })
        socket.end()
        markFinished?.()
      })
      socket.on("error", () => {})
    }
  )
  server.on("tlsClientError", () => {})

  await new Promise<void>((resolve, reject) => {
    server.once("error", reject)
    server.listen(0, "127.0.0.1", () => resolve())
  })
  const addr = server.address()
  assert.ok(addr && typeof addr !== "string", "Expected bound loopback TLS port")
  const port = addr.port

  try {
    const cases: readonly (readonly [string, string, boolean])[] = [
      ["localhost", "ca", true],
      ["127.0.0.1", "ca", false],
      ["localhost", "untrusted", false]
    ]
    for (const [hostname, ca, expectedSuccess] of cases) {
      const res = await runSenderSubprocess([
        `tls://${hostname}:${port}`,
        "--ca",
        path.join(root, `${ca}.pem`),
        "--cert",
        path.join(root, "client.pem"),
        "--key",
        path.join(root, "client.key")
      ])
      assert.equal(
        res.code === 0,
        expectedSuccess,
        `Unexpected exit code for ${hostname}/${ca}: stdout=${res.stdout} stderr=${res.stderr}`
      )
      if (!expectedSuccess) {
        assert.match(
          res.stderr,
          /Send failed:.*(cert|certificate|verify|altnames|hostname|self-signed|unable to verify)/i,
          `Expected TLS verification failure message, got: ${res.stderr}`
        )
      }
      console.log(`PASS hostname=${hostname}, trust=${ca}, expected_success=${expectedSuccess}`)
    }

    await Promise.race([
      finished,
      new Promise<never>((_, reject) =>
        setTimeout(() => reject(new Error("Timed out waiting for receiver event")), 5_000)
      )
    ])
  } finally {
    await new Promise<void>((resolve) => server.close(() => resolve()))
  }

  assert.equal(received.length, 1, `Expected 1 received event, got ${received.length}`)
  const entry = received[0]!
  assert.ok(
    entry.peer && Object.keys(entry.peer).length > 0,
    "receiver must authenticate a client certificate"
  )
  const summary = parseXmlEventSummary(entry.data.toString("utf8"))
  assert.equal(summary.uid, "rustytak-test-001")
  assert.equal(summary.callsign, "TEST-001")
  assert.equal(summary.point.lat, "35.0000")
  assert.equal(summary.point.lon, "-110.0000")

  const timestampMs = Date.parse(summary.time)
  const expiryMs = Date.parse(summary.stale)
  assert.ok(Number.isFinite(timestampMs) && Number.isFinite(expiryMs))
  const ageSeconds = (Date.now() - timestampMs) / 1000
  assert.ok(ageSeconds >= -5 && ageSeconds < 30, `Unexpected timestamp age: ${ageSeconds}s`)
  assert.equal((expiryMs - timestampMs) / 1000, 300)
  console.log(
    "PASS exactly one authenticated CoT event; UID, callsign, location and fresh expiry preserved"
  )
}

const USAGE = `Usage: node tools/ts/reference/smoke_test.ts [--help]

Run a self-contained loopback mTLS smoke test against send_test_001.ts using disposable OpenSSL certificates.
`

export async function main(argv: readonly string[] = process.argv.slice(2)): Promise<number> {
  const parsed = parseArgs({
    args: [...argv],
    options: { help: { type: "boolean", short: "h", default: false } },
    allowPositionals: false
  })
  if (parsed.values.help) {
    return printHelpAndExit(USAGE)
  }
  await using tempDir = TempDir.create("rustytak-sender-smoke-")
  generateCertificates(tempDir.path)
  await runSmoke(tempDir.path)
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
