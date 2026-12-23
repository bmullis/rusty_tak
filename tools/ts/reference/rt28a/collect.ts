#!/usr/bin/env node
/**
 * Collect public RT-28a observations; never copy runtime secrets or keys.
 */
import assert from "node:assert/strict"
import fs from "node:fs"
import path from "node:path"
import { parseArgs } from "node:util"
import {
  REPO_ROOT,
  certPemSha256,
  gitHead,
  isMainModule,
  printHelpAndExit,
  runCommandChecked,
  sha256File
} from "../lib.ts"

export function sanitizeObservationText(text: string, secrets: ReadonlySet<string>): string {
  let redacted = text
  for (const secret of secrets) {
    if (secret.length > 0) {
      redacted = redacted.split(secret).join("REDACTED")
    }
  }
  assert.ok(!redacted.includes("PRIVATE KEY-----"), "Refusing to write private key material")
  return `${redacted
    .split(/\r?\n/)
    .map((line) => line.replace(/[ \t]+$/, ""))
    .join("\n")
    .trimEnd()}\n`
}

const USAGE = `Usage: node tools/ts/reference/rt28a/collect.ts <private-runtime-directory>

Collect sanitized public RT-28a observations into docs/evidence/rt-28a-live/.
`

export function main(argv: readonly string[] = process.argv.slice(2)): number {
  const parsed = parseArgs({
    args: [...argv],
    options: { help: { type: "boolean", short: "h", default: false } },
    allowPositionals: true
  })
  if (parsed.values.help) {
    return printHelpAndExit(USAGE)
  }
  const baseArg = parsed.positionals[0]
  if (!baseArg) {
    process.stderr.write("Usage: node tools/ts/reference/rt28a/collect.ts <private-runtime-dir>\n")
    return 2
  }

  const baseDir = path.resolve(baseArg)
  const outDir = path.join(REPO_ROOT, "docs", "evidence", "rt-28a-live")
  fs.mkdirSync(outDir, { recursive: true })

  const envMap: Record<string, string> = {}
  for (const line of fs.readFileSync(path.join(baseDir, "runtime.env"), "utf8").split(/\r?\n/)) {
    const eq = line.indexOf("=")
    if (eq > 0) {
      envMap[line.slice(0, eq)] = line.slice(eq + 1)
    }
  }
  const secrets = new Set<string>(
    ["PASS", "CAPASS", "POSTGRES_PASSWORD"]
      .map((k) => envMap[k])
      .filter((v): v is string => v !== undefined && v.length > 0)
  )

  const save = (name: string, text: string) => {
    fs.writeFileSync(path.join(outDir, name), sanitizeObservationText(text, secrets), "utf8")
  }

  for (const name of [
    "reference.json",
    "rusty.json",
    "retry.json",
    "rusty-retry.json",
    "schema.txt",
    "rusty-address.txt"
  ] as const) {
    save(name, fs.readFileSync(path.join(baseDir, name), "utf8"))
  }
  for (const name of [
    "CoreConfig.xml",
    "TAKIgniteConfig.xml",
    "UserAuthenticationFile.xml"
  ] as const) {
    save(name, fs.readFileSync(path.join(baseDir, "node", name), "utf8"))
  }
  for (const name of ["takserver-messaging.log", "takserver-config.log"] as const) {
    save(name, fs.readFileSync(path.join(baseDir, "node", "logs", name), "utf8"))
  }
  save("rusty.log", fs.readFileSync(path.join(baseDir, "rusty.log"), "utf8"))

  const sha256Map: Record<string, string> = {}
  for (const [name, p] of [
    ["takserver.war", path.join(baseDir, "node", "takserver.war")],
    ["schemamanager.jar", path.join(baseDir, "node", "schemamanager.jar")],
    ["rusty-tak", path.join(REPO_ROOT, "target", "debug", "rusty-tak")]
  ] as const) {
    sha256Map[name] = sha256File(p)
  }

  const clientCertificates: Record<string, string> = {}
  for (const name of ["ca", "rt26-a", "rt26-sender", "rt26-receiver"] as const) {
    clientCertificates[name] = certPemSha256(
      path.join(baseDir, "node", "certs", "files", `${name}.pem`)
    )
  }

  const containers: Array<Record<string, unknown>> = []
  for (const name of ["rt28a-live-db", "rt28a-live-config", "rt28a-live-messaging"] as const) {
    const inspected = JSON.parse(runCommandChecked("docker", ["inspect", name])) as Array<{
      Image: string
      HostConfig: { NetworkMode: string }
      NetworkSettings: { Ports: unknown }
      State: unknown
      Path: string
      Args: string[]
    }>
    const item = inspected[0]!
    containers.push({
      name,
      image: item.Image,
      network_mode: item.HostConfig.NetworkMode,
      published_ports: item.NetworkSettings.Ports,
      state: item.State,
      command: [item.Path, ...item.Args]
    })
  }

  const metadata = {
    runtime_path: baseDir,
    rusty_commit: gitHead(REPO_ROOT),
    reference_commit: "5187abd46d827d37cfc5708805eced197a837e49",
    sha256: sha256Map,
    client_certificates: clientCertificates,
    containers
  }
  save("metadata.json", JSON.stringify(metadata, null, 2))
  console.log("Collected public observations, configuration and artifact identities")
  return 0
}

if (isMainModule(import.meta.url)) {
  process.exitCode = main()
}
