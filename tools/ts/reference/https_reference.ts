#!/usr/bin/env node
/**
 * Replay ordinary OTS HTTPS requests before and after an isolated stack restart.
 */
import assert from "node:assert/strict"
import fs from "node:fs"
import path from "node:path"
import { parseArgs } from "node:util"
import { Schema } from "effect"
import {
  CookieJar,
  HttpsRequestCaseListSchema,
  REFERENCE_DIR,
  TempDir,
  certPemSha256,
  checkPortAvailable,
  httpsRequest,
  isMainModule,
  printHelpAndExit,
  randomHex,
  waitFor
} from "./lib.ts"
import { runRound } from "./rebuild_ots.ts"

export const NGINX =
  "nginx@sha256:a8b39bd9cf0f83869a2162827a0caf6137ddf759d50a171451b335cecc87d236"

export function configureHttps(
  root: string,
  services: Record<string, unknown>,
  port: number
): void {
  // The HTTP backend has no host port. Replace caller-supplied certificate
  // headers with the certificate actually verified by the TLS terminator.
  fs.writeFileSync(
    path.join(root, "nginx.conf"),
    `events {}
http {
  access_log off;
  server {
    listen 8443 ssl;
    server_name localhost;
    ssl_certificate /data/ca/certs/localhost/localhost.pem;
    ssl_certificate_key /data/ca/certs/localhost/localhost.nopass.key;
    ssl_client_certificate /data/ca/ca.pem;
    ssl_verify_client optional;
    ssl_protocols TLSv1.2 TLSv1.3;
    location / {
      proxy_pass http://web:8081;
      proxy_set_header Host $http_host;
      proxy_set_header X-Forwarded-Proto https;
      proxy_set_header X-Ssl-Cert $ssl_client_escaped_cert;
    }
  }
}
`,
    "utf8"
  )
  services.https = {
    image: NGINX,
    ports: [`127.0.0.1:${port}:8443`],
    volumes: ["./nginx.conf:/etc/nginx/nginx.conf:ro", "./data/ca:/data/ca:ro"],
    depends_on: ["web"]
  }
}

export async function verifyHttps(dataDir: string, port: number): Promise<void> {
  const caPath = path.join(dataDir, "ca", "ca.pem")
  // OTS appends the CA to server PEM files; fingerprint only the leaf.
  const expectedPeer = certPemSha256(
    path.join(dataDir, "ca", "certs", "localhost", "localhost.pem")
  )
  const cookies = new CookieJar()

  const request = async (
    method: string,
    reqPath: string,
    options?: {
      readonly body?: Record<string, unknown>
      readonly token?: string
      readonly login?: boolean
    }
  ): Promise<{ readonly status: number; readonly payload: Buffer }> => {
    const headers: Record<string, string> = { Accept: "application/json" }
    let encodedBody: string | undefined
    if (options?.body !== undefined) {
      headers["Content-Type"] = "application/json"
      encodedBody = JSON.stringify(options.body)
    }
    if (options?.token) {
      headers["Authentication-Token"] = options.token
    }
    const resp = await httpsRequest({
      host: "127.0.0.1",
      port,
      method,
      path: reqPath,
      caPath,
      servername: "localhost",
      headers,
      ...(encodedBody !== undefined ? { body: encodedBody } : {}),
      timeoutMs: 10_000,
      expectedPeerSha256: expectedPeer,
      ...(options?.login ? { cookies } : {})
    })
    return { status: resp.status, payload: resp.body }
  }

  await waitFor(async () => {
    try {
      return (await request("GET", "/api/health")).status === 200
    } catch {
      return false
    }
  }, "CA/hostname-verified HTTPS health")

  const credentials = JSON.parse(
    fs.readFileSync(path.join(dataDir, "credentials.json"), "utf8")
  ) as Record<string, string>

  const loginGet = await request("GET", "/api/login", { login: true })
  assert.equal(loginGet.status, 200, `Login setup returned ${loginGet.status}`)
  const loginGetJson = JSON.parse(loginGet.payload.toString("utf8")) as {
    response: { csrf_token: string }
  }
  const csrf = loginGetJson.response.csrf_token

  const loginPost = await request("POST", "/api/login?include_auth_token", {
    body: {
      username: "rustytak_https",
      password: credentials.rustytak_https,
      csrf_token: csrf
    },
    login: true
  })
  if (loginPost.status !== 200) {
    const errJson = JSON.parse(loginPost.payload.toString("utf8")) as {
      response?: { errors?: unknown[] }
    }
    assert.fail(`Login returned ${loginPost.status}: ${JSON.stringify(errJson.response?.errors ?? [])}`)
  }
  const loginPostJson = JSON.parse(loginPost.payload.toString("utf8")) as {
    response: { user: { authentication_token: string } }
  }
  const token = loginPostJson.response.user.authentication_token

  const decodeCases = Schema.decodeUnknownSync(HttpsRequestCaseListSchema)
  const cases = decodeCases(
    JSON.parse(fs.readFileSync(path.join(REFERENCE_DIR, "https_requests.json"), "utf8"))
  )

  for (const testCase of cases) {
    const resp = await request(
      testCase.method,
      testCase.path,
      testCase.authenticated ? { token } : undefined
    )
    assert.equal(resp.status, testCase.status, `${testCase.name}: HTTP ${resp.status}`)
    const body = JSON.parse(resp.payload.toString("utf8")) as Record<string, unknown>
    // Never serialize arbitrary response bodies: /api/me itself returns a token.
    const projection: Record<string, unknown> = {}
    for (const key of testCase.response_fields ?? []) {
      projection[key] = body[key]
    }
    assert.deepEqual(projection, testCase.response ?? {}, testCase.name)
    console.log(
      JSON.stringify({
        case: testCase.name,
        method: testCase.method,
        path: testCase.path,
        status: resp.status,
        response_projection: projection,
        server_certificate_sha256: expectedPeer,
        verified_chain_and_hostname: "localhost"
      })
    )
  }
}

const USAGE = `Usage: node tools/ts/reference/https_reference.ts [options]

Replay ordinary OTS HTTPS requests before and after an isolated stack restart.

Options:
  --port <port>       Loopback HTTPS port (default: 27443; excludes 18089, 24089)
  --cot-port <port>   Loopback CoT TLS port (default: 27089; excludes 18089, 24089)
  -h, --help          Show this help message
`

export async function main(argv: readonly string[] = process.argv.slice(2)): Promise<number> {
  const parsed = parseArgs({
    args: [...argv],
    options: {
      port: { type: "string", default: "27443" },
      "cot-port": { type: "string", default: "27089" },
      help: { type: "boolean", short: "h", default: false }
    },
    allowPositionals: false
  })
  if (parsed.values.help) {
    return printHelpAndExit(USAGE)
  }
  const port = Number.parseInt(parsed.values.port, 10)
  const cotPort = Number.parseInt(parsed.values["cot-port"], 10)
  const ports = [port, cotPort]
  if (
    new Set(ports).size !== 2 ||
    ports.some(
      (p) => !Number.isInteger(p) || p === 18089 || p === 24089 || p < 1024 || p > 65535
    )
  ) {
    process.stderr.write("Choose distinct nonprivileged ports, excluding 18089 and 24089\n")
    return 2
  }
  process.umask(0o077)
  for (const p of ports) {
    await checkPortAvailable(p)
  }
  await using tempDir = TempDir.create("rustytak-rt07-")
  const project = `rustytak-rt07-${randomHex(4)}`
  console.log(`Fresh disposable fixture: ${project}`)
  await runRound(tempDir.path, project, cotPort, { httpsPort: port })
  console.log("PASS disposable HTTPS credentials and logs removed")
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
