#!/usr/bin/env node
/**
 * Disposable RT-14 profile observation; never prints secret-bearing ZIPs.
 */
import assert from "node:assert/strict"
import path from "node:path"
import { parseArgs } from "node:util"
import {
  TempDir,
  checkPortAvailable,
  extractPreferenceEntries,
  httpsRequest,
  isMainModule,
  printHelpAndExit,
  randomHex,
  readZipEntries,
  runCommandChecked,
  waitFor
} from "./lib.ts"
import { runRound } from "./rebuild_ots.ts"

const USAGE = `Usage: node tools/ts/reference/profile_reference.ts [--help]

Disposable RT-14 device-profile observation on loopback HTTPS 31443 / CoT 31489.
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
  for (const port of [31443, 31489] as const) {
    await checkPortAvailable(port)
  }
  await using tempDir = TempDir.create("rustytak-rt14-")
  const project = `rustytak-rt14-${randomHex(4)}`
  let restarted = false

  const verify = async (dataDir: string, port: number): Promise<void> => {
    const caPath = path.join(dataDir, "ca", "ca.pem")
    const composePath = path.join(path.dirname(dataDir), "compose.json")

    const request = async (identity: string | null, reqPath: string) =>
      await httpsRequest({
        host: "127.0.0.1",
        port,
        method: "GET",
        path: reqPath,
        caPath,
        servername: "localhost",
        headers: { Accept: "application/zip" },
        timeoutMs: 10_000,
        ...(identity !== null
          ? {
              certPath: path.join(dataDir, "ca", "certs", identity, `${identity}.pem`),
              keyPath: path.join(dataDir, "ca", "certs", identity, `${identity}.nopass.key`)
            }
          : {})
      })

    await waitFor(async () => {
      try {
        return (await request(null, "/api/health")).status === 200
      } catch {
        return false
      }
    }, "profile HTTPS")

    const mutate = (sql: string, values: readonly string[]): void => {
      const code = `import sqlite3; db=sqlite3.connect("/data/ots.db"); db.execute(${JSON.stringify(sql)}, ${JSON.stringify(values)}); db.commit(); db.close()`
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

    const key = "rustytakSyntheticProfile"
    const put = (value: string) => {
      mutate(
        "INSERT OR REPLACE INTO device_profiles VALUES (?, ?, ?, 0, 1, NULL, 1, datetime('now'))",
        [key, value, "class java.lang.String"]
      )
    }

    const capture = async (
      label: string,
      identity: string | null,
      reqPath: string,
      expected: readonly string[]
    ) => {
      const resp = await request(identity, reqPath)
      assert.equal(resp.status, 200, `${label}: HTTP ${resp.status}`)
      const entries = readZipEntries(resp.body)
      const prefBuf = entries.get("5c2bfcae3d98c9f4d262172df99ebac5/preference.pref")
      assert.ok(prefBuf !== undefined, `${label}: missing preference.pref in profile ZIP`)
      const projection = extractPreferenceEntries(prefBuf.toString("utf8"), key)
      assert.deepEqual(projection, [...expected], `${label}: ${JSON.stringify(projection)}`)
      console.log(
        JSON.stringify({
          case: label,
          identity,
          method: "GET",
          path: reqPath,
          status: resp.status,
          content_type: resp.headers["content-type"] ?? null,
          synthetic_values: projection,
          archive_entries: Array.from(entries.keys())
        })
      )
    }

    const profilePath = "/Marti/api/device/profile/connection?syncSecago=0"
    if (restarted) {
      await capture("persisted-after-restart", "rustytak-sender", profilePath, ["alpha"])
    }
    put("alpha")
    await capture("assigned", "rustytak-sender", profilePath, ["alpha"])
    await capture(
      "other-identity-guessed-name",
      "rustytak-recipient",
      `${profilePath}&name=${key}`,
      ["alpha"]
    )
    await capture("no-certificate", null, profilePath, ["alpha"])
    put("beta")
    await capture("replaced", "rustytak-sender", profilePath, ["beta"])
    mutate("DELETE FROM device_profiles WHERE preference_key=?", [key])
    await capture("removed", "rustytak-sender", "/api/connection?syncSecago=0", [])
    put("alpha")
    restarted = true
  }

  await runRound(tempDir.path, project, 31489, {
    httpsPort: 31443,
    httpsVerify: verify
  })
  console.log("PASS profile observation and cleanup")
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
