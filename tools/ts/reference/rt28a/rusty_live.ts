#!/usr/bin/env node
/**
 * Run the same scripted RT-28a exchange against a private managed Rusty listener.
 *
 * Usage: node tools/ts/reference/rt28a/rusty_live.ts PRIVATE_RUNTIME_DIRECTORY
 * Requires `cargo build --locked`; reuses only the copied synthetic reference PKI.
 */
import { spawn } from "node:child_process"
import fs from "node:fs"
import path from "node:path"
import readline from "node:readline"
import { fileURLToPath } from "node:url"
import { parseArgs } from "node:util"
import {
  REPO_ROOT,
  isMainModule,
  opensslCommand,
  printHelpAndExit,
  runCommand,
  runCommandChecked
} from "../lib.ts"

const THIS_DIR = path.dirname(fileURLToPath(import.meta.url))

const USAGE = `Usage: node tools/ts/reference/rt28a/rusty_live.ts <private-runtime-directory>

Run the RT-28a TAK Protocol v1 live probe against a private managed Rusty TAK listener.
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
  const baseArg = parsed.positionals[0]
  if (!baseArg) {
    process.stderr.write("Usage: node tools/ts/reference/rt28a/rusty_live.ts <private-runtime-dir>\n")
    return 2
  }

  const baseDir = path.resolve(baseArg)
  const certsDir = path.join(baseDir, "node", "certs", "files")
  const env: NodeJS.ProcessEnv = { ...process.env }
  for (const line of fs.readFileSync(path.join(baseDir, "runtime.env"), "utf8").split(/\r?\n/)) {
    const eq = line.indexOf("=")
    if (eq > 0) {
      env[line.slice(0, eq)] = line.slice(eq + 1)
    }
  }

  const openssl = opensslCommand()
  const serverKey = path.join(baseDir, "rusty-server.key")
  runCommandChecked(
    openssl,
    ["pkey", "-in", path.join(certsDir, "rt26-a.key"), "-passin", "env:PASS", "-out", serverKey],
    { env }
  )
  fs.chmodSync(serverKey, 0o600)

  const binary = path.join(REPO_ROOT, "target", "debug", "rusty-tak")
  const store = path.join(baseDir, "rusty-devices.db")
  const admin = (...args: string[]) => runCommandChecked(binary, args).trim()

  admin("device", "init", "--store", store)
  admin("channel", "create", "--store", store, "--name", "RT28A")
  for (const name of ["rt26-sender", "rt26-receiver"] as const) {
    const leaf = path.join(baseDir, `${name}-leaf.pem`)
    runCommandChecked(openssl, ["x509", "-in", path.join(certsDir, `${name}.pem`), "-out", leaf])
    const identity = admin("device", "create", "--store", store, "--cert", leaf)
    admin("channel", "set", "--store", store, "--name", "RT28A", "--id", identity, "--mode", "both")
  }

  const logFd = fs.openSync(path.join(baseDir, "rusty.log"), "w")
  const server = spawn(
    binary,
    [
      "--bind",
      "127.0.0.1:0",
      "--cert",
      path.join(certsDir, "rt26-a.pem"),
      "--key",
      serverKey,
      "--client-ca",
      path.join(certsDir, "ca.pem"),
      "--device-store",
      store,
      "--encoding",
      "tak-v1"
    ],
    { stdio: ["ignore", "pipe", logFd] }
  )
  fs.closeSync(logFd)

  try {
    const serverStdout = server.stdout
    if (!serverStdout) {
      throw new Error("Rusty listener stdout pipe unavailable")
    }
    const firstLine = await new Promise<string>((resolve, reject) => {
      const rl = readline.createInterface({ input: serverStdout })
      const timer = setTimeout(() => {
        rl.close()
        reject(new Error("Timed out waiting for Rusty listener startup"))
      }, 10_000)
      rl.once("line", (line) => {
        clearTimeout(timer)
        rl.close()
        resolve(line.trim())
      })
      server.once("exit", (code) => {
        clearTimeout(timer)
        rl.close()
        reject(new Error(`Rusty listener exited early with code ${String(code)}`))
      })
    })
    if (!firstLine.startsWith("Listening on ")) {
      throw new Error("Rusty listener did not start")
    }
    const address = firstLine.slice("Listening on ".length)
    fs.writeFileSync(path.join(baseDir, "rusty-address.txt"), `${address}\n`, "utf8")
    console.log(firstLine)

    const port = address.slice(address.lastIndexOf(":") + 1)
    const liveResult = runCommand(
      process.execPath,
      [
        path.join(THIS_DIR, "live.ts"),
        "--root",
        certsDir,
        "--port",
        port,
        "--label",
        "rusty-integrated-main",
        "--output",
        path.join(baseDir, "rusty.json")
      ],
      { env, timeoutMs: 180_000 }
    )
    if (liveResult.stdout) process.stdout.write(liveResult.stdout)
    if (liveResult.stderr) process.stderr.write(liveResult.stderr)
    return liveResult.status
  } finally {
    server.kill("SIGTERM")
    await new Promise<void>((resolve) => {
      const timer = setTimeout(() => {
        server.kill("SIGKILL")
        resolve()
      }, 15_000)
      server.once("close", () => {
        clearTimeout(timer)
        resolve()
      })
    })
  }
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
