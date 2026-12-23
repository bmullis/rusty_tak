#!/usr/bin/env node
/**
 * Isolated RT-11 package exchange; stdout contains synthetic data only.
 */
import assert from "node:assert/strict"
import path from "node:path"
import { parseArgs } from "node:util"
import {
  TempDir,
  buildDeterministicZip,
  buildMultipartFormData,
  encodeDosDate,
  encodeDosTime,
  httpsRequest,
  isMainModule,
  printHelpAndExit,
  randomHex,
  runCommandChecked,
  sha256Bytes,
  waitFor
} from "./lib.ts"
import { runRound } from "./rebuild_ots.ts"

export function buildRt11SyntheticPackage(): Buffer {
  return buildDeterministicZip([
    {
      name: "synthetic.txt",
      data: Buffer.from("RT-11 synthetic package\n", "utf8"),
      dosDate: encodeDosDate(2026, 1, 1),
      dosTime: encodeDosTime(0, 0, 0)
    }
  ])
}

const USAGE = `Usage: node tools/ts/reference/package_reference.ts [--help]

Isolated RT-11 package exchange observation on loopback HTTPS 32443 / CoT 32489.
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
  await using tempDir = TempDir.create("rustytak-rt11-")
  const project = `rustytak-rt11-${randomHex(4)}`
  let uploaded = false

  const verify = async (dataDir: string, port: number): Promise<void> => {
    const caPath = path.join(dataDir, "ca", "ca.pem")
    const composePath = path.join(path.dirname(dataDir), "compose.json")

    const request = async (
      identity: string | null,
      method: string,
      reqPath: string,
      body?: Buffer | string,
      headers?: Record<string, string>
    ) => {
      const resp = await httpsRequest({
        host: "127.0.0.1",
        port,
        method,
        path: reqPath,
        caPath,
        servername: "localhost",
        ...(headers ? { headers } : {}),
        ...(body !== undefined ? { body } : {}),
        timeoutMs: 15_000,
        ...(identity !== null
          ? {
              certPath: path.join(dataDir, "ca", "certs", identity, `${identity}.pem`),
              keyPath: path.join(dataDir, "ca", "certs", identity, `${identity}.nopass.key`)
            }
          : {})
      })
      const result: Record<string, unknown> = {
        identity,
        method,
        path: reqPath,
        status: resp.status,
        content_type: resp.headers["content-type"] ?? null,
        content_disposition: resp.headers["content-disposition"] ?? null
      }
      if (resp.body.subarray(0, 2).equals(Buffer.from("PK"))) {
        result.size = resp.body.byteLength
        result.sha256 = sha256Bytes(resp.body)
      } else {
        result.body = resp.body.toString("utf8")
      }
      return result
    }

    await waitFor(async () => {
      try {
        return (await request(null, "GET", "/api/health")).status === 200
      } catch {
        return false
      }
    }, "package HTTPS")

    const payload = buildRt11SyntheticPackage()
    const digest = sha256Bytes(payload)

    const capture = async (
      identity: string | null,
      method: string,
      reqPath: string,
      body?: Buffer | string,
      headers?: Record<string, string>
    ) => {
      const result = await request(identity, method, reqPath, body, headers)
      console.log(JSON.stringify(result, Object.keys(result).sort()))
      return result
    }

    if (!uploaded) {
      const boundary = "rt11-synthetic-boundary"
      const body = buildMultipartFormData(boundary, [], {
        fieldName: "assetfile",
        filename: "rt11.zip",
        contentType: "application/zip",
        content: payload
      })
      const uploadRes = await capture(
        "rustytak-sender",
        "POST",
        "/Marti/sync/missionupload",
        body,
        { "Content-Type": `multipart/form-data; boundary=${boundary}` }
      )
      assert.equal(uploadRes.status, 200)
      await capture("rustytak-sender", "POST", "/Marti/sync/missionupload", Buffer.alloc(0))
      uploaded = true
    }

    for (const identity of ["rustytak-recipient", null] as const) {
      await capture(identity, "GET", `/Marti/api/sync/search?hash=${digest}`)
      const result = await capture(identity, "GET", `/Marti/sync/content?hash=${digest}`)
      assert.equal(result.status, 200)
      assert.equal(result.sha256, digest)
      await capture(identity, "HEAD", `/Marti/sync/content?hash=${digest}`)
      await capture(identity, "GET", `/Marti/sync/content?hash=${"0".repeat(64)}`)
    }
    await capture(
      "rustytak-sender",
      "PUT",
      `/Marti/api/sync/metadata/${digest}/tool`,
      Buffer.from("missionpackage", "utf8")
    )
    await capture("rustytak-recipient", "GET", `/Marti/api/sync/metadata/${digest}/tool`)
    await capture("rustytak-recipient", "GET", `/Marti/api/sync/search?hash=${digest}`)

    const runSql = (sql: string) => {
      const code = `import sqlite3; db=sqlite3.connect('/data/ots.db'); db.execute(${JSON.stringify(sql)}); db.commit()`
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
        code
      ])
    }

    // Fixture-only permission administration, never direct package writes.
    runSql(
      "DELETE FROM groups_users WHERE user_id=(SELECT id FROM user WHERE username='rustytak-recipient')"
    )
    console.log("Recipient now has no channel memberships")
    await capture("rustytak-recipient", "GET", `/Marti/api/sync/search?hash=${digest}`)
    const outside = await capture("rustytak-recipient", "GET", `/Marti/sync/content?hash=${digest}`)
    assert.equal(outside.status, 200)
    assert.equal(outside.sha256, digest)

    runSql(
      "INSERT INTO groups_users SELECT recipient.id, gu.group_id, gu.direction, gu.enabled " +
        "FROM groups_users gu JOIN user sender ON gu.user_id=sender.id " +
        "JOIN user recipient ON recipient.username='rustytak-recipient' " +
        "WHERE sender.username='rustytak-sender'"
    )
    console.log("Recipient channel memberships restored for restart comparison")
  }

  await runRound(tempDir.path, project, 32489, {
    httpsPort: 32443,
    httpsVerify: verify
  })
  console.log("PASS package observation and cleanup")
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
