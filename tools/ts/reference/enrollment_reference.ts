#!/usr/bin/env node
/**
 * Capture RT-09 on disposable pinned OTS; secrets never leave the temp directory.
 */
import assert from "node:assert/strict"
import fs from "node:fs"
import path from "node:path"
import { DatabaseSync } from "node:sqlite"
import { parseArgs } from "node:util"
import {
  TempDir,
  checkPortAvailable,
  connectTlsSocket,
  extractTagText,
  httpsRequest,
  isMainModule,
  opensslCommand,
  printHelpAndExit,
  randomHex,
  randomTokenUrlSafe,
  runCommandChecked,
  waitFor
} from "./lib.ts"
import { runRound } from "./rebuild_ots.ts"

async function verifyEnrollment(dataDir: string, port: number): Promise<void> {
  const caPath = path.join(dataDir, "ca", "ca.pem")
  const credentials = JSON.parse(
    fs.readFileSync(path.join(dataDir, "credentials.json"), "utf8")
  ) as Record<string, string>
  const password = credentials.rustytak_https!
  const openssl = opensslCommand()

  const request = async (
    method: string,
    reqPath: string,
    body?: string | Buffer,
    passwordValue?: string | null,
    accept: string = "application/json"
  ) => {
    const headers: Record<string, string> = {
      Accept: accept,
      "Content-Type": "application/octet-stream"
    }
    if (passwordValue !== undefined && passwordValue !== null) {
      headers.Authorization = `Basic ${Buffer.from(`rustytak_https:${passwordValue}`, "utf8").toString("base64")}`
    }
    return await httpsRequest({
      host: "127.0.0.1",
      port,
      method,
      path: reqPath,
      caPath,
      servername: "localhost",
      headers,
      ...(body !== undefined ? { body } : {}),
      timeoutMs: 10_000
    })
  }

  await waitFor(async () => {
    try {
      return (await request("GET", "/api/health")).status === 200
    } catch {
      return false
    }
  }, "enrollment HTTPS")

  const configResp = await request("GET", "/Marti/api/tls/config")
  assert.equal(configResp.status, 200)
  console.log(
    "CONFIG",
    configResp.status,
    configResp.headers["content-type"],
    configResp.body.toString("utf8")
  )

  const keyPath = path.join(dataDir, "enroll.key")
  const csrPath = path.join(dataDir, "enroll.csr")
  runCommandChecked(openssl, [
    "req",
    "-new",
    "-newkey",
    "rsa:2048",
    "-nodes",
    "-subj",
    "/CN=rustytak_https",
    "-keyout",
    keyPath,
    "-out",
    csrPath
  ])
  const csr = fs.readFileSync(csrPath, "utf8")
  const raw = csr
    .split(/\r?\n/)
    .filter((line) => !line.startsWith("---"))
    .join("")
  const signPath = "/Marti/api/tls/signClient/v2?clientUid=rt09-synthetic"

  for (const [label, pw] of [
    ["missing", null],
    ["wrong", randomTokenUrlSafe(24)]
  ] as const) {
    const resp = await request("POST", signPath, raw, pw)
    assert.equal(resp.status, 401)
    assert.equal(resp.body.byteLength, 0)
    console.log("DENY", label, resp.status, "empty body")
  }

  const accepts = ["application/json", "application/xml", "text/plain", "*/*"] as const
  for (let index = 0; index < accepts.length; index += 1) {
    const accept = accepts[index]!
    const target = index === 1 ? signPath.replace("clientUid", "clientUID") : signPath
    const resp = await request("POST", target, index === 1 ? csr : raw, password, accept)
    assert.equal(resp.status, 200, `sign failed with status ${resp.status}`)
    let signed: string
    let shape: string[]
    if (accept === "application/xml") {
      const xmlBody = resp.body.toString("utf8")
      const extracted = extractTagText(xmlBody, "signedCert")
      assert.ok(extracted !== null, "Missing <signedCert> in XML response")
      signed = extracted
      shape = Array.from(xmlBody.matchAll(/<([A-Za-z0-9_:-]+)>/g))
        .map((m) => m[1]!)
        .slice(1)
    } else {
      const parsed = JSON.parse(resp.body.toString("utf8")) as Record<string, string>
      assert.ok(parsed.signedCert, "Missing signedCert in JSON response")
      signed = parsed.signedCert
      assert.equal(parsed.ca0, parsed.ca1)
      shape = Object.keys(parsed).sort()
    }
    const certPath = path.join(dataDir, "enrolled.pem")
    fs.writeFileSync(
      certPath,
      `-----BEGIN CERTIFICATE-----\n${signed}\n-----END CERTIFICATE-----\n`,
      "utf8"
    )
    const dates = runCommandChecked(openssl, [
      "x509",
      "-in",
      certPath,
      "-noout",
      "-dates",
      "-serial"
    ]).trim()
    console.log(
      "ISSUE/RENEW",
      index,
      accept,
      resp.status,
      resp.headers["content-type"],
      shape,
      dates
    )
    const tlsSock = await connectTlsSocket({
      host: "127.0.0.1",
      port: 29089,
      servername: "localhost",
      caPath,
      certPath,
      keyPath,
      maxVersion: "TLSv1.2",
      timeoutMs: 5_000
    })
    try {
      await new Promise<void>((resolve, reject) => {
        tlsSock.write('<event uid="rt09-synthetic"/>', (err) => {
          if (err) reject(err)
          else resolve()
        })
      })
    } finally {
      tlsSock.destroy()
    }
    console.log("PASS enrolled certificate CoT TLS reconnect")
  }

  const invalidResp = await request("POST", signPath, "invalid", password)
  assert.equal(invalidResp.status, 500)
  const invalidJson = JSON.parse(invalidResp.body.toString("utf8")) as Record<string, unknown>
  console.log("INVALID CSR", invalidResp.status, Object.keys(invalidJson).sort())

  const dbPath = path.join(dataDir, "ots.db")
  const db = new DatabaseSync(dbPath)
  try {
    db.prepare("UPDATE user SET active=0 WHERE username=?").run("rustytak_https")
  } finally {
    db.close()
  }
  const disabledResp = await request("POST", signPath, raw, password)
  console.log("DISABLED USER RENEWAL", disabledResp.status)
  assert.equal(disabledResp.status, 200) // reference gap, intentionally not reproduced by Rust

  const dbRestore = new DatabaseSync(dbPath)
  try {
    dbRestore.prepare("UPDATE user SET active=1 WHERE username=?").run("rustytak_https")
  } finally {
    dbRestore.close()
  }
}

const USAGE = `Usage: node tools/ts/reference/enrollment_reference.ts [--help]

Capture RT-09 certificate enrollment behavior on disposable pinned OTS (loopback 29443 / 29089).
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
  process.umask(0o077)
  for (const port of [29443, 29089] as const) {
    await checkPortAvailable(port)
  }
  await using tempDir = TempDir.create("rustytak-rt09-")
  await runRound(tempDir.path, `rustytak-rt09-${randomHex(4)}`, 29089, {
    httpsPort: 29443,
    httpsVerify: verifyEnrollment
  })
  console.log("PASS disposable enrollment credentials and logs removed")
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
