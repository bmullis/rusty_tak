#!/usr/bin/env node
/**
 * Bounded follow-up to the observed unsupported-version retry timeout.
 */
import fs from "node:fs"
import path from "node:path"
import { parseArgs } from "node:util"
import { isMainModule, printHelpAndExit, sleep } from "../lib.ts"
import { Rt28aClient, buildRt28aEvent } from "./live.ts"

const USAGE = `Usage: node tools/ts/reference/rt28a/retry.ts --root <certs-dir> --output <json> [options]

Bounded follow-up probe for unsupported TAK Protocol version retry behavior.

Options:
  --root <dir>         Directory containing ca.pem and identity PEM/key files (required)
  --port <port>        Loopback target port (default: 28089)
  --hostname <host>    Expected TLS server hostname (default: rt26-a)
  --output <path>      Output JSON report path (required)
  -h, --help           Show this help message
`

export async function main(argv: readonly string[] = process.argv.slice(2)): Promise<number> {
  const parsed = parseArgs({
    args: [...argv],
    options: {
      root: { type: "string" },
      port: { type: "string", default: "28089" },
      hostname: { type: "string", default: "rt26-a" },
      output: { type: "string" },
      help: { type: "boolean", short: "h", default: false }
    },
    allowPositionals: false
  })
  if (parsed.values.help) {
    return printHelpAndExit(USAGE)
  }
  if (!parsed.values.root || !parsed.values.output) {
    process.stderr.write("Missing required --root or --output. Pass --help for usage.\n")
    return 2
  }
  const target = {
    root: path.resolve(parsed.values.root),
    port: Number.parseInt(parsed.values.port, 10),
    hostname: parsed.values.hostname
  }
  const results: Array<Record<string, unknown>> = []
  for (const delay of [0, 1] as const) {
    await using client = await Rt28aClient.connect(target, "rt26-receiver")
    const row: Record<string, unknown> = {
      delay_seconds: delay,
      announcement: client.announcement
    }
    row.unsupported = await client.negotiate("99")
    if (delay > 0) await sleep(delay * 1000)
    const request = buildRt28aEvent(
      `rt28a-retry-${delay}`,
      "t-x-takp-q",
      '<TakControl><TakRequest version="1"/></TakControl>'
    )
    row.retry_request = request
    await client.transport.write(request)
    try {
      row.response = await client.until((f) => f.type === "t-x-takp-r", 3_000)
    } catch {
      row.response = null
      row.observation = "no response in 3 seconds"
    }
    results.push(row)
  }
  fs.writeFileSync(path.resolve(parsed.values.output), `${JSON.stringify(results, null, 2)}\n`, "utf8")
  console.log(
    JSON.stringify(
      results.map((row) => ({
        delay: row.delay_seconds,
        response: row.response !== null && row.response !== undefined
      }))
    )
  )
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
