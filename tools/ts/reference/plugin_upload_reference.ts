#!/usr/bin/env node
/**
 * Upload retained RT-28d APK fixtures through ordinary verified HTTPS APIs.
 *
 * No package seeding, server patches, installation, device access or execution.
 * Only sanitized response projections reach stdout; credentials stay temporary.
 */
import assert from "node:assert/strict"
import fs from "node:fs"
import path from "node:path"
import { parseArgs } from "node:util"
import {
  CookieJar,
  TempDir,
  allocateFreePorts,
  buildMultipartFormData,
  certPemSha256,
  httpsRequest,
  isMainModule,
  parseCsvRows,
  printHelpAndExit,
  randomHex,
  readZipEntries,
  sha256Bytes,
  waitFor
} from "./lib.ts"
import { OTS, runRound } from "./rebuild_ots.ts"

const PINS: Record<"compatible" | "incompatible", readonly [string, string]> = {
  compatible: [
    "5.5.1",
    "8bd43301e38ad9ce378a2ff824111166e06432d86f6243e496e49e791afcf714"
  ],
  incompatible: [
    "0.0.0",
    "9735ffecc20514a77749ff6ffd13e9133986deff67b1926c36f9d3ce58ed50ec"
  ]
}

function emit(record: Record<string, unknown>): void {
  console.log(JSON.stringify(record, Object.keys(record).sort()))
}

const USAGE = `Usage: node tools/ts/reference/plugin_upload_reference.ts --fixtures <dir>

Upload retained RT-28d APK fixtures through ordinary verified OTS HTTPS APIs.

Options:
  --fixtures <dir>    Directory containing rt28d-compatible.apk and rt28d-incompatible.apk (required)
  -h, --help          Show this help message
`

export async function main(argv: readonly string[] = process.argv.slice(2)): Promise<number> {
  const parsed = parseArgs({
    args: [...argv],
    options: {
      fixtures: { type: "string" },
      help: { type: "boolean", short: "h", default: false }
    },
    allowPositionals: false
  })
  if (parsed.values.help) {
    return printHelpAndExit(USAGE)
  }
  if (!parsed.values.fixtures) {
    process.stderr.write("Missing required --fixtures <dir>\n")
    return 2
  }
  process.umask(0o077)
  const fixturesDir = path.resolve(parsed.values.fixtures)
  const fixtures: Record<"compatible" | "incompatible", Buffer> = {
    compatible: Buffer.alloc(0),
    incompatible: Buffer.alloc(0)
  }
  for (const variant of ["compatible", "incompatible"] as const) {
    const [, digest] = PINS[variant]
    const payload = fs.readFileSync(path.join(fixturesDir, `rt28d-${variant}.apk`))
    assert.equal(sha256Bytes(payload), digest, `Fixture digest mismatch for ${variant}`)
    fixtures[variant] = payload
  }

  let roundNumber = 0
  const verify = async (dataDir: string, port: number): Promise<void> => {
    roundNumber += 1
    const caPath = path.join(dataDir, "ca", "ca.pem")
    const credentials = JSON.parse(
      fs.readFileSync(path.join(dataDir, "credentials.json"), "utf8")
    ) as Record<string, string>
    const peerDigest = certPemSha256(
      path.join(dataDir, "ca", "certs", "localhost", "localhost.pem")
    )
    emit({
      round: roundNumber,
      verified_chain_and_hostname: "localhost",
      server_certificate_sha256: peerDigest,
      image: OTS
    })

    const request = async (
      method: string,
      reqPath: string,
      options?: {
        readonly body?: Buffer | string
        readonly headers?: Record<string, string>
        readonly identity?: string | null
        readonly cookies?: CookieJar
      }
    ) => {
      const headers: Record<string, string> = {
        Accept: "application/json",
        ...(options?.headers ?? {})
      }
      const identity = options?.identity ?? null
      return await httpsRequest({
        host: "127.0.0.1",
        port,
        method,
        path: reqPath,
        caPath,
        servername: "localhost",
        headers,
        ...(options?.body !== undefined ? { body: options.body } : {}),
        timeoutMs: 30_000,
        expectedPeerSha256: peerDigest,
        ...(options?.cookies ? { cookies: options.cookies } : {}),
        ...(identity !== null
          ? {
              certPath: path.join(dataDir, "ca", "certs", identity, `${identity}.pem`),
              keyPath: path.join(dataDir, "ca", "certs", identity, `${identity}.nopass.key`)
            }
          : {})
      })
    }

    await waitFor(async () => {
      try {
        return (await request("GET", "/api/health")).status === 200
      } catch {
        return false
      }
    }, "verified HTTPS upload API")

    const login = async (username: string): Promise<string> => {
      const cookies = new CookieJar()
      const getResp = await request("GET", "/api/login", { cookies })
      assert.equal(getResp.status, 200)
      const csrf = (
        JSON.parse(getResp.body.toString("utf8")) as { response: { csrf_token: string } }
      ).response.csrf_token
      const postResp = await request("POST", "/api/login?include_auth_token", {
        body: JSON.stringify({
          username,
          password: credentials[username],
          csrf_token: csrf
        }),
        headers: { "Content-Type": "application/json" },
        cookies
      })
      assert.equal(postResp.status, 200, `${username} login status ${postResp.status}`)
      return (
        JSON.parse(postResp.body.toString("utf8")) as {
          response: { user: { authentication_token: string } }
        }
      ).response.user.authentication_token
    }

    const admin = await login("administrator")
    const user = await login("rustytak_https")

    const capture = async (
      method: string,
      reqPath: string,
      label: string,
      options?: {
        readonly token?: string | null
        readonly body?: Buffer | string
        readonly headers?: Record<string, string>
        readonly identity?: string | null
      }
    ) => {
      const headers: Record<string, string> = { ...(options?.headers ?? {}) }
      if (options?.token) {
        headers["Authentication-Token"] = options.token
      }
      const resp = await request(method, reqPath, {
        ...(options?.body !== undefined ? { body: options.body } : {}),
        headers,
        ...(options?.identity !== undefined ? { identity: options.identity } : {})
      })
      const record: Record<string, unknown> = {
        round: roundNumber,
        method,
        path: reqPath,
        identity: label,
        status: resp.status
      }
      if (resp.status === 200 && reqPath.endsWith(".infz")) {
        const entries = readZipEntries(resp.body)
        record.entries = Array.from(entries.keys())
        record["product.inf"] = entries.get("product.inf")?.toString("utf8") ?? ""
      } else if (resp.status === 200 && reqPath.endsWith(".apk")) {
        record.size = resp.body.byteLength
        record.sha256 = sha256Bytes(resp.body)
      } else if (resp.status === 200 && reqPath.endsWith("repositories.inf")) {
        record.repositories = resp.body.toString("utf8").split(/\r?\n/).filter((l) => l.length > 0)
      } else if (reqPath === "/api/packages" && resp.status === 200) {
        // Package API only: never capture login/me bodies or tokens.
        record.response = JSON.parse(resp.body.toString("utf8"))
      }
      emit(record)
      return resp
    }

    const upload = async (
      variant: "compatible" | "incompatible",
      label: string,
      token?: string
    ) => {
      const boundary = `rt28d-${randomHex(16)}`
      const body = buildMultipartFormData(
        boundary,
        [
          { name: "platform", value: "Android" },
          { name: "plugin_type", value: "plugin" },
          { name: "description", value: "Synthetic no-op RT-28d fixture" },
          { name: "atak_version", value: PINS[variant][0] },
          { name: "install_on_enrollment", value: "false" },
          { name: "install_on_connection", value: "false" }
        ],
        {
          fieldName: "apk",
          filename: `rt28d-${variant}.apk`,
          contentType: "application/vnd.android.package-archive",
          content: fixtures[variant]
        }
      )
      return await capture("POST", "/api/packages", label, {
        ...(token ? { token } : {}),
        body,
        headers: { "Content-Type": `multipart/form-data; boundary=${boundary}` }
      })
    }

    // These requests cannot publish anything; a normal authenticated user
    // lacks the administrator role. No identity state is mutated directly.
    assert.equal((await upload("compatible", "anonymous")).status, 401)
    assert.equal((await upload("compatible", "ordinary-user", user)).status, 403)
    assert.equal((await capture("GET", "/api/packages", "anonymous")).status, 401)
    assert.equal(
      (await capture("GET", "/api/packages", "ordinary-user", { token: user })).status,
      403
    )

    if (roundNumber === 1) {
      for (const variant of ["compatible", "incompatible"] as const) {
        const res = await upload(variant, "administrator", admin)
        assert.equal(res.status, 200)
        assert.equal((JSON.parse(res.body.toString("utf8")) as { success: boolean }).success, true)
      }
    }

    assert.equal(
      (await capture("GET", "/api/packages", "administrator", { token: admin })).status,
      200
    )

    for (const variant of ["compatible", "incompatible"] as const) {
      const [version, digest] = PINS[variant]
      const infzPath = `/api/packages/${version}/product.infz`
      const infzResp = await capture("GET", infzPath, "recipient-certificate", {
        identity: "rustytak-recipient"
      })
      assert.equal(infzResp.status, 200)
      const entries = readZipEntries(infzResp.body)
      const productInf = entries.get("product.inf")?.toString("utf8") ?? ""
      const rows = parseCsvRows(productInf)
      assert.equal(rows.length, 1)
      const row = rows[0]!
      assert.equal(row[2], `org.rustytak.rt28d.${variant}`)
      emit({
        round: roundNumber,
        variant,
        published_tak_prereq: row[11],
        expected_tak_prereq: `com.atakmap.app@${version}.CIV`,
        prerequisite_matches_manifest: row[11] === `com.atakmap.app@${version}.CIV`
      })
      assert.equal(Number.parseInt(row[12] ?? "0", 10), fixtures[variant].byteLength)

      const authCases: readonly (readonly [string | null, string | null, string])[] = [
        [null, null, "anonymous"],
        [null, user, "ordinary-user-token"],
        ["rustytak-recipient", null, "recipient-certificate"]
      ]
      for (const [identity, token, label] of authCases) {
        const dlResp = await capture("GET", `/api/packages/${row[6]}`, label, {
          token,
          identity
        })
        assert.equal(dlResp.status, identity ? 200 : 401)
        if (identity) {
          assert.ok(dlResp.body.equals(fixtures[variant]))
          emit({
            round: roundNumber,
            variant,
            exact_download_bytes_match: true,
            published_sha256: row[9],
            actual_sha256: digest,
            published_digest_matches_bytes: row[9] === digest
          })
        }
      }
      assert.equal((await capture("GET", infzPath, "anonymous")).status, 401)
    }

    assert.equal(
      (
        await capture("GET", "/api/packages/repositories.inf", "recipient-certificate", {
          identity: "rustytak-recipient"
        })
      ).status,
      200
    )
    // Record the unversioned index as produced by the upload workflow;
    // never generate or repair it with an internal function.
    await capture("GET", "/api/packages/product.infz", "recipient-certificate", {
      identity: "rustytak-recipient"
    })
  }

  const ports = await allocateFreePorts(2)
  const cotPort = ports[0]!
  const httpsPort = ports[1]!
  const project = `rustytak-rt28d-upload-${randomHex(4)}`
  emit({ project, bind: "127.0.0.1", cot_port: cotPort, https_port: httpsPort })
  await using tempDir = TempDir.create("rustytak-rt28d-upload-")
  await runRound(tempDir.path, project, cotPort, { httpsPort, httpsVerify: verify })
  emit({
    result:
      "Completed upload observation, restart replay and disposable cleanup; native acceptance open"
  })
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
