#!/usr/bin/env node
/**
 * Run all 9 CI browser-map Playwright E2E suites sequentially against a compiled `rusty-tak` binary.
 */
import { execFileSync } from "node:child_process"
import path from "node:path"
import { fileURLToPath } from "node:url"
import { parseArgs } from "node:util"
import { REPO_ROOT } from "../lib/map_harness.ts"

const E2E_DIR = path.dirname(fileURLToPath(import.meta.url))

const CI_SUITES: readonly (readonly [string, readonly string[]])[] = [
  ["check_isolation.ts", ["--browser"]],
  ["check_admin_console.ts", []],
  ["check_cop.ts", []],
  ["check_geofences.ts", []],
  ["check_mbtiles.ts", []],
  ["check_sse.ts", []],
  ["check_toc_wave3.ts", []],
  ["check_toc_wave4.ts", []],
  ["check_watchlist.ts", []]
]

function main(): void {
  const parsed = parseArgs({
    args: process.argv.slice(2),
    allowPositionals: true,
    options: {
      openssl: { type: "string" },
      "browser-channel": { type: "string" }
    }
  })

  const binary = path.resolve(
    parsed.positionals[0] ?? path.join(REPO_ROOT, "target", "debug", "rusty-tak")
  )
  const extraFlags: string[] = []
  if (parsed.values.openssl) extraFlags.push("--openssl", parsed.values.openssl)
  if (parsed.values["browser-channel"]) {
    extraFlags.push("--browser-channel", parsed.values["browser-channel"])
  }

  for (const [script, suiteFlags] of CI_SUITES) {
    const scriptPath = path.join(E2E_DIR, script)
    process.stdout.write(`\n=== Running ${script} ===\n`)
    execFileSync(process.execPath, [scriptPath, binary, ...suiteFlags, ...extraFlags], {
      cwd: REPO_ROOT,
      stdio: "inherit"
    })
  }
  process.stdout.write(`\nAll ${CI_SUITES.length} browser-map E2E suites passed.\n`)
}

main()
