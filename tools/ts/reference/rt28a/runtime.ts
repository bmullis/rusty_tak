#!/usr/bin/env node
/**
 * Start an isolated RT-28a reference from the retained RT-26 synthetic runtime.
 *
 * Prints only the private runtime path and public process results, never secrets.
 * Usage: node tools/ts/reference/rt28a/runtime.ts
 * Cleanup: docker rm -f -v rt28a-live-config rt28a-live-messaging rt28a-live-db
 */
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { parseArgs } from "node:util"
import {
  isMainModule,
  printHelpAndExit,
  runCommand,
  runCommandChecked,
  sleep
} from "../lib.ts"

export const JAVA =
  "eclipse-temurin:17-jdk-jammy@sha256:8fa8154a51eb54bcc7d2579576ed1003beeb81e1efd6b9b2e2bee92d3e42ece3"
export const DB =
  "postgis/postgis:15-3.3@sha256:a2fc46b52819d25add4ed93d3da83e106e17ea3ace6883cce3791631c9820bb2"

function setXmlAttr(tagText: string, attr: string, value: string): string {
  const re = new RegExp(`(\\b${attr}\\s*=\\s*)(?:"[^"]*"|'[^']*')`)
  if (re.test(tagText)) {
    return tagText.replace(re, `$1"${value}"`)
  }
  return tagText.replace(/(\s*\/?>)$/, ` ${attr}="${value}"$1`)
}

export function patchCoreConfigXml(xml: string): string {
  let out = xml
  out = out.replace(/<(?:[\w.-]+:)?input\b[^>]*>/g, (tag) => setXmlAttr(tag, "port", "28089"))
  out = out.replace(/<(?:[\w.-]+:)?connector\b[^>]*>/g, (tag) => {
    const m = tag.match(/\bport\s*=\s*"(\d+)"/)
    if (!m?.[1]) return tag
    return setXmlAttr(tag, "port", String(Number.parseInt(m[1], 10) + 20000))
  })
  out = out.replace(/<(?:[\w.-]+:)?connection\b[^>]*>/g, (tag) =>
    /\burl\s*=\s*"jdbc:/.test(tag)
      ? setXmlAttr(tag, "url", "jdbc:postgresql://127.0.0.1:15432/cot")
      : tag
  )
  out = out.replace(/<(?:[\w.-]+:)?federation\b[^>]*>/g, (tag) =>
    setXmlAttr(tag, "enableFederation", "false")
  )
  out = out.replace(/<(?:[\w.-]+:)?federation-outgoing\b[^>]*>/g, (tag) =>
    setXmlAttr(tag, "enabled", "false")
  )
  return out
}

const USAGE = `Usage: node tools/ts/reference/rt28a/runtime.ts [--help]

Start an isolated RT-28a reference from the retained RT-26 synthetic runtime (/tmp/rt26-official-runtime).
Cleanup: docker rm -f -v rt28a-live-config rt28a-live-messaging rt28a-live-db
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

  const oldDir = "/tmp/rt26-official-runtime"
  const baseDir = fs.mkdtempSync(path.join(os.tmpdir(), "rt28a-live-"))
  fs.writeFileSync("/tmp/rt28a-live-path", baseDir, "utf8")

  const nodeDir = path.join(baseDir, "node")
  fs.mkdirSync(nodeDir, { mode: 0o700 })
  for (const name of [
    "CoreConfig.xml",
    "TAKIgniteConfig.xml",
    "UserAuthenticationFile.xml",
    "setenv.sh",
    "logging-restrictsize.xml",
    "takserver.war",
    "schemamanager.jar"
  ] as const) {
    fs.copyFileSync(path.join(oldDir, "a", name), path.join(nodeDir, name))
  }
  fs.cpSync(path.join(oldDir, "a", "certs"), path.join(nodeDir, "certs"), { recursive: true })
  fs.copyFileSync(path.join(oldDir, "runtime.env"), path.join(baseDir, "runtime.env"))

  const coreConfigPath = path.join(nodeDir, "CoreConfig.xml")
  const patched = patchCoreConfigXml(fs.readFileSync(coreConfigPath, "utf8"))
  fs.writeFileSync(coreConfigPath, patched, "utf8")
  console.log("Private runtime:", baseDir)

  runCommandChecked("docker", [
    "run",
    "-d",
    "--name",
    "rt28a-live-db",
    "--platform",
    "linux/amd64",
    "--network",
    "none",
    "--env-file",
    path.join(baseDir, "runtime.env"),
    DB,
    "postgres",
    "-c",
    "listen_addresses=127.0.0.1",
    "-p",
    "15432"
  ])

  let dbReady = false
  for (let attempt = 0; attempt < 60; attempt += 1) {
    const ready = runCommand("docker", [
      "exec",
      "rt28a-live-db",
      "pg_isready",
      "-p",
      "15432",
      "-U",
      "martiuser",
      "-d",
      "cot"
    ])
    if (ready.status === 0) {
      dbReady = true
      break
    }
    await sleep(1_000)
  }
  if (!dbReady) {
    throw new Error("database not ready")
  }

  runCommandChecked("docker", [
    "exec",
    "rt28a-live-db",
    "psql",
    "-p",
    "15432",
    "-U",
    "martiuser",
    "-d",
    "cot",
    "-c",
    "CREATE EXTENSION IF NOT EXISTS postgis"
  ])

  const common = [
    "--platform",
    "linux/amd64",
    "--network",
    "container:rt28a-live-db",
    "--mount",
    `type=bind,src=${nodeDir},dst=/opt/tak`,
    "-w",
    "/opt/tak"
  ]
  const schema = runCommandChecked("docker", [
    "run",
    "--rm",
    ...common,
    JAVA,
    "java",
    "-XX:ActiveProcessorCount=2",
    "-jar",
    "schemamanager.jar",
    "upgrade"
  ])
  fs.writeFileSync(path.join(baseDir, "schema.txt"), schema, "utf8")

  for (const [profile, heap] of [
    ["config", 512],
    ["messaging", 1024]
  ] as const) {
    const cmd =
      `. ./setenv.sh; exec java -XX:ActiveProcessorCount=2 ` +
      `-Xmx${heap}m -Dkeystore.pkcs12.legacy ` +
      `-Dspring.profiles.active=${profile},duplicatelogs -jar takserver.war`
    runCommandChecked("docker", [
      "run",
      "-d",
      "--name",
      `rt28a-live-${profile}`,
      ...common,
      JAVA,
      "bash",
      "-c",
      cmd
    ])
    console.log("Started", profile)
  }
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
