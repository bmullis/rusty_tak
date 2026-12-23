#!/usr/bin/env node
/**
 * RT-26 synthetic CoT admission probe; run inside an isolated reference container.
 *
 * This is a prerequisite check, not proof of federation or remote delivery.
 * Exit 2 records connection failure; exit 0 only means socket write completed.
 */
import net from "node:net"
import { parseArgs } from "node:util"
import { formatUtcIso, isMainModule, printHelpAndExit } from "../lib.ts"

const USAGE = `Usage: node tools/ts/reference/rt26/probe.ts <port>

RT-26 synthetic CoT admission probe against 127.0.0.1:<port>.
`

export async function main(argv: readonly string[] = process.argv.slice(2)): Promise<number> {
  const parsed = parseArgs({
    args: [...argv],
    options: { help: { type: "boolean", short: "h", default: false } },
    allowPositionals: true
  })
  if (parsed.values.help) {
    return printHelpAndExit(USAGE)
  }
  const portRaw = parsed.positionals[0]
  const port = portRaw ? Number.parseInt(portRaw, 10) : Number.NaN
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    process.stderr.write("Usage: node tools/ts/reference/rt26/probe.ts <port>\n")
    return 2
  }

  const now = new Date()
  const stale = new Date(now.getTime() + 120_000)
  const event =
    `<event version="2.0" uid="rt-26-synthetic-001" type="a-f-G-U-C" ` +
    `how="m-g" time="${formatUtcIso(now)}" start="${formatUtcIso(now)}" ` +
    `stale="${formatUtcIso(stale)}">` +
    `<point lat="35.0" lon="-110.0" hae="0" ce="9999999" le="9999999"/>` +
    `<detail><contact callsign="RT26-TEST"/></detail></event>`

  const result: Record<string, unknown> = {
    endpoint: `127.0.0.1:${port}`,
    event,
    client: `node ${process.version}`,
    remote_delivery: "not tested"
  }

  let status = 0
  try {
    await new Promise<void>((resolve, reject) => {
      const sock = net.createConnection({ host: "127.0.0.1", port })
      const timer = setTimeout(() => {
        sock.destroy()
        reject(new Error("Connection timed out after 2000ms"))
      }, 2_000)
      sock.once("error", (err) => {
        clearTimeout(timer)
        reject(err)
      })
      sock.once("connect", () => {
        sock.write(Buffer.from(event, "utf8"), (err) => {
          clearTimeout(timer)
          sock.end()
          if (err) reject(err)
          else resolve()
        })
      })
    })
    result.admission = "write completed; receipt not verified"
  } catch (err) {
    result.admission = "failed before send"
    result.error = err instanceof Error ? err.message : String(err)
    status = 2
  }
  console.log(JSON.stringify(result, null, 2))
  return status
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
