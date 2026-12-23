#!/usr/bin/env node
/**
 * Regenerate the source-derived TAK v1 fixture using pure Node 24 TypeScript.
 *
 * This is an independent wire encoder, not a capture from an official server.
 * Run from the repository root; stdout is hex, --output writes the binary fixture.
 */
import fs from "node:fs"
import path from "node:path"
import { parseArgs } from "node:util"
import {
  REPO_ROOT,
  encodeTakV1Frame,
  isMainModule,
  printHelpAndExit
} from "../lib.ts"

export { encodeTakV1Frame as encode }

const USAGE = `Usage: node tools/ts/reference/rt28a/golden.ts [--output <path>]

Regenerate the source-derived TAK v1 fixture from tests/fixtures/rt28a-event.xml.

Options:
  --output <path>   Write binary TAK v1 frame to this file
  -h, --help        Show this help message
`

export function main(argv: readonly string[] = process.argv.slice(2)): number {
  const parsed = parseArgs({
    args: [...argv],
    options: {
      output: { type: "string" },
      help: { type: "boolean", short: "h", default: false }
    },
    allowPositionals: false
  })
  if (parsed.values.help) {
    return printHelpAndExit(USAGE)
  }
  const xmlPath = path.join(REPO_ROOT, "tests", "fixtures", "rt28a-event.xml")
  const frame = encodeTakV1Frame(fs.readFileSync(xmlPath, "utf8"))
  console.log(frame.toString("hex"))
  if (parsed.values.output) {
    fs.writeFileSync(path.resolve(parsed.values.output), frame)
  }
  return 0
}

if (isMainModule(import.meta.url)) {
  process.exitCode = main()
}
