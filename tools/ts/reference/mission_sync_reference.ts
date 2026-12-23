#!/usr/bin/env node
/**
 * RT-13 pinned OTS HTTPS history/reconnect capture, synthetic content only.
 */
import assert from "node:assert/strict"
import fs from "node:fs"
import path from "node:path"
import { parseArgs } from "node:util"
import {
  REPO_ROOT,
  TempDir,
  buildMultipartFormData,
  buildTest001EventBytes,
  connectTlsSocket,
  httpsRequest,
  isMainModule,
  opensslCommand,
  printHelpAndExit,
  randomHex,
  redactTokens,
  runCommandChecked,
  sha256Bytes,
  waitFor
} from "./lib.ts"
import { runRound } from "./rebuild_ots.ts"

const USAGE = `Usage: node tools/ts/reference/mission_sync_reference.ts [--help]

RT-13 pinned OTS HTTPS history and reconnect capture on loopback HTTPS 33443 / CoT 33489.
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
  await using tempDir = TempDir.create("rustytak-rt13-")
  const project = `rustytak-rt13-${randomHex(4)}`
  let restarted = false

  const verify = async (dataDir: string, port: number): Promise<void> => {
    const caPath = path.join(dataDir, "ca", "ca.pem")
    const composePath = path.join(path.dirname(dataDir), "compose.json")
    const openssl = opensslCommand()

    // RT-07 provisioner replaces OTS's signing key with the localhost key but
    // does not refresh its public half. Repair fixture credentials, not OTS code.
    const signingBase = path.join(dataDir, "ca", "certs", "opentakserver", "opentakserver")
    runCommandChecked(openssl, [
      "pkey",
      "-in",
      `${signingBase}.nopass.key`,
      "-pubout",
      "-out",
      `${signingBase}.pub`
    ])
    const tokens = new Map<string, string>()

    const request = async (
      identity: string | null,
      method: string,
      reqPath: string,
      body?: Buffer | string,
      extraHeaders?: Record<string, string>
    ) => {
      const headers: Record<string, string> = { ...(extraHeaders ?? {}) }
      if (identity && tokens.has(identity)) {
        headers.Authorization = `Bearer ${tokens.get(identity)}`
      }
      const resp = await httpsRequest({
        host: "127.0.0.1",
        port,
        method,
        path: reqPath,
        caPath,
        servername: "localhost",
        headers,
        ...(body !== undefined ? { body } : {}),
        timeoutMs: 15_000,
        ...(identity !== null
          ? {
              certPath: path.join(dataDir, "ca", "certs", identity, `${identity}.pem`),
              keyPath: path.join(dataDir, "ca", "certs", identity, `${identity}.nopass.key`)
            }
          : {})
      })
      let parsedBody: unknown
      if (resp.body.subarray(0, 2).equals(Buffer.from("PK"))) {
        parsedBody = { sha256: sha256Bytes(resp.body) }
      } else {
        const text = resp.body.toString("utf8")
        try {
          parsedBody = JSON.parse(text)
        } catch {
          parsedBody = text
        }
      }
      return { status: resp.status, body: parsedBody }
    }

    await waitFor(async () => {
      try {
        return (await request(null, "GET", "/api/health")).status === 200
      } catch {
        return false
      }
    }, "mission sync HTTPS")

    const capture = async (
      label: string,
      identity: string | null,
      method: string,
      reqPath: string,
      body?: Buffer | string,
      headers?: Record<string, string>,
      expected: number = 200
    ) => {
      const { status, body: value } = await request(identity, method, reqPath, body, headers)
      console.log(
        JSON.stringify({
          case: label,
          identity,
          method,
          path: reqPath,
          request: typeof body === "string" ? body : null,
          status,
          body: redactTokens(value)
        })
      )
      if (status !== expected) {
        const logsDir = path.join(dataDir, "logs")
        if (fs.existsSync(logsDir)) {
          for (const entry of fs.readdirSync(logsDir).filter((f) => f.endsWith(".log"))) {
            for (const line of fs.readFileSync(path.join(logsDir, entry), "utf8").split(/\r?\n/)) {
              if (line.includes("Failed to validate mission token:")) {
                console.log(line)
              }
            }
          }
        }
      }
      assert.equal(status, expected, `${label}: expected ${expected}, got ${status}`)
      return value
    }

    const sender = "rustytak-sender"
    const reader = "rustytak-recipient"
    const missionPath = "/Marti/api/missions/RT13"

    if (restarted) {
      const joined = (await capture(
        "restart-join",
        reader,
        "PUT",
        `${missionPath}/subscription?uid=rt13-reader`,
        undefined,
        undefined,
        201
      )) as { data: { token: string } }
      tokens.set(reader, joined.data.token)
      await capture("restart-state", reader, "GET", missionPath)
      await capture("restart-history", reader, "GET", `${missionPath}/changes`)
      await capture("unsubscribe", reader, "DELETE", `${missionPath}/subscription`)
      await capture("revoked-history", reader, "GET", `${missionPath}/changes`)
      return
    }

    const sql =
      "INSERT INTO euds(uid,user_id) SELECT 'rt13-owner',id FROM user WHERE username='rustytak-sender'; " +
      "INSERT INTO euds(uid,user_id) SELECT 'rt13-reader',id FROM user WHERE username='rustytak-recipient';"
    runCommandChecked("docker", [
      "compose",
      "-p",
      project,
      "-f",
      composePath,
      "exec",
      "-T",
      "web",
      "python",
      "-c",
      `import sqlite3; d=sqlite3.connect("/data/ots.db"); d.executescript(${JSON.stringify(sql)}); d.commit()`
    ])

    const created = (await capture(
      "create",
      sender,
      "PUT",
      `${missionPath}?creatorUid=rt13-owner&group=__ANON__`,
      undefined,
      undefined,
      201
    )) as { data: Array<{ token: string }> }
    tokens.set(sender, created.data[0]!.token)

    const joined = (await capture(
      "join",
      reader,
      "PUT",
      `${missionPath}/subscription?uid=rt13-reader`,
      undefined,
      undefined,
      201
    )) as { data: { token: string } }
    tokens.set(reader, joined.data.token)

    const before = (await capture(
      "before-disconnect",
      reader,
      "GET",
      `${missionPath}/changes`
    )) as { data: Array<{ serverTime: string }> }
    const since = before.data[before.data.length - 1]!.serverTime

    const fixturePayload = fs.readFileSync(path.join(REPO_ROOT, "tests", "fixtures", "rt11.zip"))
    const digest = sha256Bytes(fixturePayload)
    const boundary = "rt13-boundary"
    const upload = buildMultipartFormData(boundary, [], {
      fieldName: "assetfile",
      filename: "rt13.zip",
      contentType: "application/zip",
      content: fixturePayload
    })
    await capture(
      "upload",
      sender,
      "POST",
      "/Marti/sync/missionupload?creatorUid=rt13-owner",
      upload,
      { "Content-Type": `multipart/form-data; boundary=${boundary}` }
    )
    await capture(
      "register-mission-content",
      sender,
      "POST",
      "/Marti/sync/upload?creatorUid=rt13-owner&name=rt13.zip",
      fixturePayload,
      { "Content-Type": "application/zip" }
    )

    const cotSocket = await connectTlsSocket({
      host: "127.0.0.1",
      port: 33489,
      servername: "localhost",
      caPath,
      certPath: path.join(dataDir, "ca", "certs", sender, `${sender}.pem`),
      keyPath: path.join(dataDir, "ca", "certs", sender, `${sender}.nopass.key`),
      timeoutMs: 10_000
    })
    try {
      for (const uid of ["rt13-keep", "rt13-remove"] as const) {
        const xmlBuf = buildTest001EventBytes({
          uid,
          callsign: uid,
          trailingNewline: false
        })
        await new Promise<void>((resolve, reject) => {
          cotSocket.write(xmlBuf, (err) => {
            if (err) reject(err)
            else resolve()
          })
        })
        console.log(
          JSON.stringify({ case: "synthetic-event", uid, xml: xmlBuf.toString("utf8") })
        )
      }
    } finally {
      cotSocket.end()
    }

    // Observe parser completion before attaching references.
    await waitFor(() => {
      const code =
        'import sqlite3; d=sqlite3.connect("/data/ots.db"); print(d.execute("SELECT count(*) FROM cot WHERE uid IN (\'rt13-keep\',\'rt13-remove\')").fetchone()[0])'
      const out = runCommandChecked("docker", [
        "compose",
        "-p",
        project,
        "-f",
        composePath,
        "exec",
        "-T",
        "web",
        "python",
        "-c",
        code
      ])
      return out.trim() === "2"
    }, "synthetic CoT parsed")

    for (const label of ["add-package", "retry-package"] as const) {
      await capture(
        label,
        sender,
        "PUT",
        `${missionPath}/contents?creatorUid=rt13-owner`,
        JSON.stringify({ hashes: [digest] }),
        { "Content-Type": "application/json" }
      )
    }
    for (const uid of ["rt13-keep", "rt13-remove"] as const) {
      await capture(
        `add-${uid}`,
        sender,
        "PUT",
        `${missionPath}/contents?creatorUid=rt13-owner`,
        JSON.stringify({ uids: [uid] }),
        { "Content-Type": "application/json" }
      )
    }
    await capture(
      "remove-uid",
      sender,
      "DELETE",
      `${missionPath}/contents?creatorUid=rt13-owner&uid=rt13-remove`
    )
    await capture(
      "remove-package",
      sender,
      "DELETE",
      `${missionPath}/contents?creatorUid=rt13-owner&hash=${digest}`
    )
    await capture(
      "readd-package",
      sender,
      "PUT",
      `${missionPath}/contents?creatorUid=rt13-owner`,
      JSON.stringify({ hashes: [digest] }),
      { "Content-Type": "application/json" }
    )
    await capture(
      "reconnect-history",
      reader,
      "GET",
      `${missionPath}/changes?start=${encodeURIComponent(since)}&squashed=true`
    )
    await capture("reconnect-state", reader, "GET", missionPath)
    await capture("reconnect-cot", reader, "GET", `${missionPath}/cot`)
    await capture("reconnect-digest", reader, "GET", `/Marti/sync/content?hash=${digest}`)
    restarted = true
  }

  await runRound(tempDir.path, project, 33489, {
    httpsPort: 33443,
    httpsVerify: verify
  })
  console.log("PASS mission sync capture and cleanup")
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
