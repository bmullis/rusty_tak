#!/usr/bin/env node
/**
 * RT-28d: inert catalog fixture and ordinary HTTPS reads; no APK installation.
 */
import assert from "node:assert/strict"
import fs from "node:fs"
import path from "node:path"
import { parseArgs } from "node:util"
import {
  TempDir,
  allocateFreePorts,
  httpsRequest,
  isMainModule,
  printHelpAndExit,
  randomHex,
  readZipEntries,
  runCommand,
  sha256Bytes,
  waitFor
} from "./lib.ts"
import { runRound } from "./rebuild_ots.ts"

const SEED = `
import hashlib
from datetime import datetime, timezone
from pathlib import Path
from opentakserver.app import create_app
from opentakserver.extensions import db
app = create_app(cli=True)
from opentakserver.models.Packages import Packages
from opentakserver.blueprints.ots_api.package_api import create_product_infz
with app.app_context():
    folder = Path('/data/packages')
    folder.mkdir(exist_ok=True)
    for suffix, version, prerequisite in [('compatible-label', '5.5.1', 'com.atakmap.app@5.5.1.CIV'), ('incompatible-label', '0.0.0', 'com.atakmap.app@0.0.0.CIV')]:
        name = 'rt28d-' + suffix
        payload = ('RT-28d inert bytes: ' + suffix + '; NOT AN APK\\n').encode()
        (folder / (name + '.apk')).write_bytes(payload)
        if not Packages.query.filter_by(package_name='org.example.' + name).first():
            db.session.add(Packages(platform='Android', plugin_type='plugin',
                package_name='org.example.' + name, name=name, file_name=name + '.apk',
                version='1.0', revision_code=1, description='Synthetic metadata only',
                apk_hash=hashlib.sha256(payload).hexdigest(), os_requirement=21,
                tak_prereq=prerequisite, file_size=len(payload),
                publish_time=datetime(2026, 12, 9, tzinfo=timezone.utc), atak_version=version,
                install_on_enrollment=False, install_on_connection=False))
    db.session.commit()
    for version in [None, '5.5.1', '0.0.0']:
        create_product_infz(version)
`

const USAGE = `Usage: node tools/ts/reference/plugin_distribution_reference.ts [--help]

RT-28d: inert plugin catalog fixture and ordinary HTTPS reads on disposable pinned OTS.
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
  const ports = await allocateFreePorts(2)
  const cotPort = ports[0]!
  const httpsPort = ports[1]!
  const project = `rustytak-rt28d-${randomHex(4)}`
  let roundNumber = 0
  console.log(JSON.stringify({ project, cot_port: cotPort, https_port: httpsPort, bind: "127.0.0.1" }))

  const verify = async (dataDir: string, port: number): Promise<void> => {
    roundNumber += 1
    const caPath = path.join(dataDir, "ca", "ca.pem")
    const composePath = path.join(path.dirname(dataDir), "compose.json")

    const container = (code: string): string => {
      const result = runCommand(
        "docker",
        ["compose", "-p", project, "-f", composePath, "exec", "-T", "web", "python", "-c", code],
        { timeoutMs: 120_000 }
      )
      if (result.status !== 0) {
        fs.writeFileSync(
          path.join(path.dirname(dataDir), "fixture-error.log"),
          result.stdout + result.stderr,
          "utf8"
        )
        throw new Error("Fixture container command failed; output withheld")
      }
      return result.stdout
    }

    container(SEED)
    if (roundNumber === 1) {
      console.log(
        container(
          "import hashlib, pathlib, opentakserver; root=pathlib.Path(opentakserver.__file__).parent; " +
            "paths=['blueprints/ots_api/package_api.py','models/Packages.py','blueprints/marti_api/marti_api.py']; " +
            "[print(p, hashlib.sha256((root/p).read_bytes()).hexdigest()) for p in paths]"
        ).trimEnd()
      )
    }

    const request = async (
      identity: string | null,
      method: string,
      reqPath: string,
      headers?: Record<string, string>
    ) =>
      await httpsRequest({
        host: "127.0.0.1",
        port,
        method,
        path: reqPath,
        caPath,
        servername: "localhost",
        ...(headers ? { headers } : {}),
        timeoutMs: 15_000,
        ...(identity !== null
          ? {
              certPath: path.join(dataDir, "ca", "certs", identity, `${identity}.pem`),
              keyPath: path.join(dataDir, "ca", "certs", identity, `${identity}.nopass.key`)
            }
          : {})
      })

    await waitFor(async () => {
      try {
        return (await request(null, "GET", "/api/health")).status === 200
      } catch {
        return false
      }
    }, "RT-28d HTTPS")

    const capture = async (
      identity: string | null,
      method: string,
      reqPath: string,
      expected: number,
      headers?: Record<string, string>,
      label?: string
    ): Promise<Buffer> => {
      const resp = await request(identity, method, reqPath, headers)
      const filteredHeaders: Record<string, string> = {}
      for (const [k, v] of Object.entries(resp.headers)) {
        if (
          k === "content-type" ||
          k === "content-length" ||
          k === "content-disposition" ||
          k === "content-range"
        ) {
          filteredHeaders[k] = v
        }
      }
      const record: Record<string, unknown> = {
        round: roundNumber,
        identity,
        method,
        path: reqPath,
        case: label ?? null,
        status: resp.status,
        expected_status: expected,
        headers: filteredHeaders
      }
      if (resp.body.subarray(0, 2).equals(Buffer.from("PK"))) {
        const entries = readZipEntries(resp.body)
        record.entries = Array.from(entries.keys())
        record["product.inf"] = entries.get("product.inf")?.toString("utf8") ?? ""
      } else if (reqPath.endsWith(".apk") && (resp.status === 200 || resp.status === 206)) {
        record.size = resp.body.byteLength
        record.sha256 = sha256Bytes(resp.body)
        record.body = resp.body.toString("utf8")
      } else if (resp.status !== 404) {
        record.body = resp.body.toString("utf8")
      }
      console.log(JSON.stringify(record, Object.keys(record).sort()))
      assert.equal(resp.status, expected, `${label ?? reqPath}: expected ${expected}, got ${resp.status}`)
      return resp.body
    }

    const prefix = "/api/packages"
    const artifact = "/rt28d-compatible-label.apk"
    for (const identity of ["rustytak-sender", "rustytak-recipient", null] as const) {
      for (const p of [
        "/repositories.inf",
        "/product.infz",
        "/5.5.1/product.infz",
        "/0.0.0/product.infz",
        artifact
      ] as const) {
        const payload = await capture(identity, "GET", prefix + p, identity ? 200 : 401)
        if (identity && p === artifact) {
          assert.equal(
            payload.toString("utf8"),
            "RT-28d inert bytes: compatible-label; NOT AN APK\n"
          )
        }
      }
    }
    for (const p of ["/product.infz", "/5.5.1/product.infz", artifact] as const) {
      await capture("rustytak-recipient", "HEAD", prefix + p, 200)
      await capture(null, "HEAD", prefix + p, 401)
    }
    await capture("rustytak-recipient", "GET", `${prefix}/missing/product.infz`, 404)
    await capture("rustytak-recipient", "GET", `${prefix}/missing.apk`, 404)
    await capture(
      "rustytak-recipient",
      "GET",
      `${prefix}/0.0.0${artifact}`,
      200,
      undefined,
      "version prefix does not restrict artifact"
    )
    await capture("rustytak-recipient", "GET", prefix + artifact, 206, { Range: "bytes=0-6" }, "range")
    const credentials = JSON.parse(
      fs.readFileSync(path.join(dataDir, "credentials.json"), "utf8")
    ) as Record<string, string>
    const basic = Buffer.from(
      `rustytak-recipient:${credentials["rustytak-recipient"]!}`,
      "utf8"
    ).toString("base64")
    await capture(
      null,
      "GET",
      prefix + artifact,
      401,
      { Authorization: `Basic ${basic}` },
      "valid Basic without certificate"
    )

    // Fixture administration only: show whether channel/account state is consulted.
    container(
      "import sqlite3; db=sqlite3.connect('/data/ots.db'); " +
        "db.execute(\"DELETE FROM groups_users WHERE user_id=(SELECT id FROM user WHERE username='rustytak-recipient')\"); " +
        "db.execute(\"UPDATE user SET active=0 WHERE username='rustytak-recipient'\"); db.commit()"
    )
    for (const p of ["/5.5.1/product.infz", artifact] as const) {
      await capture(
        "rustytak-recipient",
        "GET",
        prefix + p,
        200,
        undefined,
        "disabled account with no channel memberships"
      )
    }
    container(
      "import sqlite3; db=sqlite3.connect('/data/ots.db'); " +
        "db.execute(\"UPDATE user SET active=1 WHERE username='rustytak-recipient'\"); " +
        "db.execute(\"INSERT INTO groups_users SELECT recipient.id, gu.group_id, gu.direction, gu.enabled FROM groups_users gu JOIN user sender ON gu.user_id=sender.id JOIN user recipient ON recipient.username='rustytak-recipient' WHERE sender.username='rustytak-sender'\"); db.commit()"
    )
  }

  await using tempDir = TempDir.create("rustytak-rt28d-")
  await runRound(tempDir.path, project, cotPort, { httpsPort, httpsVerify: verify })
  console.log("PASS RT-28d ordinary HTTPS capture, restart, and disposable cleanup")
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
