#!/usr/bin/env node
/**
 * RT-12 isolated OTS mission capture; tokens are recursively redacted.
 */
import assert from "node:assert/strict"
import path from "node:path"
import { parseArgs } from "node:util"
import {
  TempDir,
  httpsRequest,
  isMainModule,
  printHelpAndExit,
  randomHex,
  redactTokens,
  runCommandChecked,
  waitFor
} from "./lib.ts"
import { runRound } from "./rebuild_ots.ts"

const USAGE = `Usage: node tools/ts/reference/mission_reference.ts [--help]

RT-12 isolated OTS mission capture on loopback HTTPS 32443 / CoT 32489; tokens are recursively redacted.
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
  await using tempDir = TempDir.create("rustytak-rt12-")
  const project = `rustytak-rt12-${randomHex(4)}`
  let restarted = false

  const verify = async (dataDir: string, port: number): Promise<void> => {
    const caPath = path.join(dataDir, "ca", "ca.pem")
    const composePath = path.join(path.dirname(dataDir), "compose.json")

    const sql = (statement: string): void => {
      const code = `import sqlite3; d=sqlite3.connect("/data/ots.db"); d.executescript(${JSON.stringify(statement)}); d.commit()`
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

    const request = async (identity: string | null, method: string, reqPath: string) => {
      const resp = await httpsRequest({
        host: "127.0.0.1",
        port,
        method,
        path: reqPath,
        caPath,
        servername: "localhost",
        headers: { Accept: "application/json" },
        timeoutMs: 15_000,
        ...(identity !== null
          ? {
              certPath: path.join(dataDir, "ca", "certs", identity, `${identity}.pem`),
              keyPath: path.join(dataDir, "ca", "certs", identity, `${identity}.nopass.key`)
            }
          : {})
      })
      let body: unknown
      const text = resp.body.toString("utf8")
      try {
        body = JSON.parse(text)
      } catch {
        body = text
      }
      return { status: resp.status, body }
    }

    await waitFor(async () => {
      try {
        return (await request(null, "GET", "/api/health")).status === 200
      } catch {
        return false
      }
    }, "mission HTTPS")

    const capture = async (
      label: string,
      identity: string | null,
      method: string,
      reqPath: string,
      expected: number
    ) => {
      const { status, body } = await request(identity, method, reqPath)
      console.log(
        JSON.stringify({
          case: label,
          identity,
          method,
          path: reqPath,
          status,
          body: redactTokens(body)
        })
      )
      assert.equal(status, expected, `${label}: expected ${expected}, got ${status}`)
      return body
    }

    const sender = "rustytak-sender"
    const recipient = "rustytak-recipient"
    const rootPath = "/Marti/api/missions"
    const missionPath = `${rootPath}/RT12`

    if (restarted) {
      await capture("persisted-read", recipient, "GET", missionPath, 200)
      await capture(
        "persisted-subscribe",
        recipient,
        "PUT",
        `${missionPath}/subscription?uid=rt12-recipient`,
        201
      )
      return
    }

    sql(
      "INSERT INTO euds(uid,user_id) SELECT 'rt12-sender',id FROM user WHERE username='rustytak-sender'; " +
        "INSERT INTO euds(uid,user_id) SELECT 'rt12-recipient',id FROM user WHERE username='rustytak-recipient';"
    )
    const created = (await capture(
      "create",
      sender,
      "PUT",
      `${missionPath}?creatorUid=rt12-sender&description=Synthetic&group=__ANON__`,
      201
    )) as { data: Array<{ guid: string }> }
    const guid = created.data[0]!.guid
    await capture("discover", recipient, "GET", rootPath, 200)
    await capture("join", recipient, "PUT", `${missionPath}/subscription?uid=rt12-recipient`, 201)
    await capture(
      "repeat-join",
      recipient,
      "PUT",
      `${missionPath}/subscription?uid=rt12-recipient`,
      201
    )
    sql(
      "INSERT INTO groups(created,bitpos,name,type) VALUES(datetime('now'),2,'RT12-OTHER','SYSTEM'); " +
        "UPDATE groups_users SET group_id=(SELECT id FROM groups WHERE name='RT12-OTHER') " +
        "WHERE user_id=(SELECT id FROM user WHERE username='rustytak-recipient');"
    )
    await capture("outside-group-discover", recipient, "GET", rootPath, 200)
    await capture(
      "outside-group-join",
      recipient,
      "PUT",
      `${missionPath}/subscription?uid=rt12-recipient`,
      201
    )
    await capture("outside-group-read-name", recipient, "GET", missionPath, 200)
    await capture("outside-group-read-guid", recipient, "GET", `${rootPath}/guid/${guid}`, 200)
    await capture("no-cert-discover", null, "GET", rootPath, 401)
    await capture("no-cert-read", null, "GET", missionPath, 200)
    restarted = true
  }

  await runRound(tempDir.path, project, 32489, {
    httpsPort: 32443,
    httpsVerify: verify
  })
  console.log("PASS mission capture and cleanup")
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
