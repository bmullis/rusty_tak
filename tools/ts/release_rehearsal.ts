#!/usr/bin/env node
/**
 * Build and exercise HEAD offline in a fresh private directory outside the checkout.
 *
 * Usage: node tools/ts/release_rehearsal.ts /absolute/new/private/directory
 * Requires Node 24+, installed Rust 1.94.1/rustfmt/clippy and cached crates.
 * Never publishes, installs tools, or reads existing operator credentials/data.
 */
import { execFileSync, spawnSync } from "node:child_process"
import crypto from "node:crypto"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { fileURLToPath } from "node:url"
import { parseArgs } from "node:util"
import { Schema } from "effect"
import { REPO_ROOT } from "./lib/map_harness.ts"

export const CommandRecordSchema = Schema.Struct({
  name: Schema.String,
  argv: Schema.Array(Schema.String),
  exit_code: Schema.Number,
  log: Schema.String,
  sha256: Schema.String
})
export type CommandRecord = typeof CommandRecordSchema.Type

export const FileDigestSchema = Schema.Struct({
  file: Schema.String,
  sha256: Schema.String
})
export type FileDigest = typeof FileDigestSchema.Type

export const RehearsalManifestSchema = Schema.Struct({
  schema: Schema.Literal("rusty-tak-local-release-v1"),
  revision: Schema.String,
  source_tar_sha256: Schema.String,
  cargo_lock_sha256: Schema.String,
  rust_toolchain_sha256: Schema.String,
  platform: Schema.String,
  node: Schema.String,
  environment: Schema.Struct({
    CARGO_INCREMENTAL: Schema.Literal("0"),
    cargo_network: Schema.Literal("offline")
  }),
  commands: Schema.Array(CommandRecordSchema),
  artifact: Schema.optional(FileDigestSchema),
  dependencies: Schema.optional(FileDigestSchema),
  result: Schema.optional(Schema.Literal("passed"))
})
export type RehearsalManifest = typeof RehearsalManifestSchema.Type

export const CargoLockPackageSchema = Schema.Struct({
  name: Schema.String,
  version: Schema.String,
  source: Schema.optional(Schema.String),
  checksum: Schema.optional(Schema.String),
  dependencies: Schema.optional(Schema.Array(Schema.String))
})
export type CargoLockPackage = typeof CargoLockPackageSchema.Type

export const CargoLockSchema = Schema.Struct({
  version: Schema.Number,
  package: Schema.Array(CargoLockPackageSchema)
})
export type CargoLock = typeof CargoLockSchema.Type

export const decodeRehearsalManifest = Schema.decodeUnknownSync(RehearsalManifestSchema)
export const decodeCargoLock = Schema.decodeUnknownSync(CargoLockSchema)

export function sha256File(filePath: string): string {
  const hash = crypto.createHash("sha256")
  hash.update(fs.readFileSync(filePath))
  return hash.digest("hex")
}

function unquoteTomlString(raw: string): string {
  const trimmed = raw.trim()
  if (!trimmed.startsWith('"') || !trimmed.endsWith('"') || trimmed.length < 2) {
    throw new Error(`Expected quoted TOML string, got: ${raw}`)
  }
  return JSON.parse(trimmed) as string
}

/**
 * Parse Cargo's structured `Cargo.lock` TOML into a validated JSON-serializable object
 * with zero external TOML dependencies.
 */
export function parseCargoLock(raw: string): CargoLock {
  const lines = raw.split(/\r?\n/)
  let lockVersion: number | undefined
  const packages: Array<Record<string, unknown>> = []
  let current: Record<string, unknown> | null = null
  let inDependencies = false
  let currentDeps: string[] = []

  const flushPackage = () => {
    if (inDependencies) {
      throw new Error("Unterminated dependencies array in Cargo.lock")
    }
    if (current !== null) {
      packages.push(current)
      current = null
    }
  }

  for (const rawLine of lines) {
    const line = rawLine.trim()
    if (line.length === 0 || line.startsWith("#")) {
      continue
    }

    if (inDependencies) {
      if (line === "]") {
        if (current === null) {
          throw new Error("dependencies array outside [[package]]")
        }
        current.dependencies = currentDeps
        currentDeps = []
        inDependencies = false
        continue
      }
      const item = line.endsWith(",") ? line.slice(0, -1).trim() : line
      currentDeps.push(unquoteTomlString(item))
      continue
    }

    if (line === "[[package]]") {
      flushPackage()
      current = {}
      continue
    }

    const eqIdx = line.indexOf("=")
    if (eqIdx === -1) {
      throw new Error(`Unexpected Cargo.lock line: ${line}`)
    }
    const key = line.slice(0, eqIdx).trim()
    const value = line.slice(eqIdx + 1).trim()

    if (current === null) {
      if (key === "version") {
        const parsed = Number.parseInt(value, 10)
        if (!Number.isInteger(parsed) || String(parsed) !== value) {
          throw new Error(`Invalid Cargo.lock version: ${value}`)
        }
        lockVersion = parsed
      } else {
        throw new Error(`Unexpected top-level Cargo.lock key: ${key}`)
      }
      continue
    }

    if (key === "dependencies") {
      if (value === "[") {
        inDependencies = true
        currentDeps = []
      } else if (value.startsWith("[") && value.endsWith("]")) {
        const inner = value.slice(1, -1).trim()
        current.dependencies =
          inner.length === 0
            ? []
            : inner
                .split(",")
                .map((part) => part.trim())
                .filter((part) => part.length > 0)
                .map(unquoteTomlString)
      } else {
        throw new Error(`Invalid dependencies value in Cargo.lock: ${value}`)
      }
    } else if (key === "name" || key === "version" || key === "source" || key === "checksum") {
      current[key] = unquoteTomlString(value)
    } else {
      throw new Error(`Unsupported Cargo.lock package key: ${key}`)
    }
  }

  flushPackage()
  if (lockVersion === undefined) {
    throw new Error("Missing top-level version in Cargo.lock")
  }
  return decodeCargoLock({ version: lockVersion, package: packages })
}

export function isInsideOrEqual(candidate: string, parent: string): boolean {
  const rel = path.relative(path.resolve(parent), path.resolve(candidate))
  return rel === "" || (!rel.startsWith("..") && !path.isAbsolute(rel))
}

export function usage(): string {
  return [
    "Usage: node tools/ts/release_rehearsal.ts <destination-dir>",
    "",
    "Build and exercise HEAD offline in a fresh private directory outside the checkout.",
    "Requires Node 24+, installed Rust 1.94.1/rustfmt/clippy and cached crates.",
    "Never publishes, installs tools, or reads existing operator credentials/data.",
    "",
    "Options:",
    "  -h, --help   Show this help message"
  ].join("\n")
}

function writeManifest(destination: string, manifest: RehearsalManifest): void {
  const validated = decodeRehearsalManifest(manifest)
  fs.writeFileSync(
    path.join(destination, "manifest.json"),
    `${JSON.stringify(validated, null, 2)}\n`,
    { mode: 0o600 }
  )
}

export function main(argv: readonly string[] = process.argv.slice(2)): number {
  const parsed = parseArgs({
    args: [...argv],
    allowPositionals: true,
    options: {
      help: { type: "boolean", short: "h", default: false }
    }
  })

  if (parsed.values.help) {
    process.stdout.write(`${usage()}\n`)
    return 0
  }

  if (parsed.positionals.length !== 1 || !parsed.positionals[0]) {
    process.stderr.write(`${usage()}\n`)
    return 2
  }

  const destination = path.resolve(parsed.positionals[0])
  if (isInsideOrEqual(destination, REPO_ROOT)) {
    throw new Error("Release output must be outside the checkout")
  }

  const statusOut = execFileSync("git", ["status", "--porcelain"], {
    cwd: REPO_ROOT,
    encoding: "utf8"
  })
  if (statusOut.length > 0) {
    throw new Error("Commit all source changes before rehearsing HEAD")
  }

  const revision = execFileSync("git", ["rev-parse", "HEAD"], {
    cwd: REPO_ROOT,
    encoding: "utf8"
  }).trim()

  fs.mkdirSync(path.dirname(destination), { recursive: true })
  // Exclusive creation: fail if destination already exists.
  fs.mkdirSync(destination, { mode: 0o700 })
  fs.chmodSync(destination, 0o700)

  const snapshot = path.join(destination, "source.tar")
  execFileSync("git", ["archive", "--format=tar", "-o", snapshot, revision], {
    cwd: REPO_ROOT
  })

  const source = path.join(destination, "source")
  fs.mkdirSync(source, { mode: 0o700 })
  execFileSync("tar", ["-xf", snapshot, "-C", source])

  const target = path.join(destination, "target")
  const temporary = path.join(destination, "tmp")
  fs.mkdirSync(temporary, { mode: 0o700 })

  const environment: NodeJS.ProcessEnv = {
    ...process.env,
    CARGO_INCREMENTAL: "0",
    CARGO_TARGET_DIR: target,
    TMPDIR: temporary,
    TMP: temporary,
    TEMP: temporary
  }

  const commandRecords: CommandRecord[] = []
  let manifest: RehearsalManifest = decodeRehearsalManifest({
    schema: "rusty-tak-local-release-v1",
    revision,
    source_tar_sha256: sha256File(snapshot),
    cargo_lock_sha256: sha256File(path.join(source, "Cargo.lock")),
    rust_toolchain_sha256: sha256File(path.join(source, "rust-toolchain.toml")),
    platform: `${os.platform()}-${os.release()}-${os.arch()}`,
    node: process.version,
    environment: { CARGO_INCREMENTAL: "0", cargo_network: "offline" },
    commands: commandRecords
  })

  const releaseBin = path.join(target, "release", "rusty-tak")
  const commands: ReadonlyArray<readonly [string, readonly string[]]> = [
    ["rustc", ["rustc", "-Vv"]],
    ["cargo", ["cargo", "-V"]],
    ["build", ["cargo", "build", "--release", "--frozen", "--offline"]],
    ["test", ["cargo", "test", "--release", "--frozen", "--offline"]],
    ["fmt", ["cargo", "fmt", "--check"]],
    [
      "clippy",
      [
        "cargo",
        "clippy",
        "--release",
        "--frozen",
        "--offline",
        "--all-targets",
        "--",
        "-D",
        "warnings"
      ]
    ],
    [
      "state-backup",
      ["cargo", "test", "--release", "--locked", "--offline", "--test", "state_backup"]
    ],
    ["version", [releaseBin, "--version"]]
  ]

  for (const [name, command] of commands) {
    process.stdout.write(`Running ${name}\n`)
    const logPath = path.join(destination, `${name}.log`)
    const [program, ...cmdArgs] = command
    if (!program) {
      throw new Error(`Empty command for step ${name}`)
    }
    const fd = fs.openSync(logPath, "w", 0o600)
    let exitCode: number
    try {
      const result = spawnSync(program, cmdArgs, {
        cwd: source,
        env: environment,
        stdio: ["ignore", fd, fd]
      })
      if (result.error) {
        throw result.error
      }
      exitCode = result.status ?? 1
    } finally {
      fs.closeSync(fd)
    }

    commandRecords.push({
      name,
      argv: [...command],
      exit_code: exitCode,
      log: path.basename(logPath),
      sha256: sha256File(logPath)
    })
    manifest = decodeRehearsalManifest({
      ...manifest,
      commands: [...commandRecords]
    })
    writeManifest(destination, manifest)
    if (exitCode !== 0) {
      throw new Error(`${name} failed; inspect ${logPath}`)
    }
  }

  const inventoryPath = path.join(destination, "dependencies.json")
  const lock = parseCargoLock(fs.readFileSync(path.join(source, "Cargo.lock"), "utf8"))
  fs.writeFileSync(inventoryPath, `${JSON.stringify(lock, null, 2)}\n`, { mode: 0o600 })

  const artifactPath = path.join(destination, "rusty-tak")
  fs.copyFileSync(releaseBin, artifactPath)
  fs.chmodSync(artifactPath, 0o700)

  manifest = decodeRehearsalManifest({
    ...manifest,
    artifact: { file: path.basename(artifactPath), sha256: sha256File(artifactPath) },
    dependencies: { file: path.basename(inventoryPath), sha256: sha256File(inventoryPath) },
    result: "passed"
  })
  writeManifest(destination, manifest)

  const logFiles = fs
    .readdirSync(destination)
    .filter((entry) => entry.endsWith(".log"))
    .sort()
    .map((entry) => path.join(destination, entry))
  const checksumFiles = [
    snapshot,
    artifactPath,
    inventoryPath,
    path.join(destination, "manifest.json"),
    ...logFiles
  ]
  const sums = checksumFiles.map((p) => `${sha256File(p)}  ${path.basename(p)}\n`).join("")
  fs.writeFileSync(path.join(destination, "SHA256SUMS"), sums, { mode: 0o600 })

  process.stdout.write(`PASS: ${destination}\n`)
  return 0
}

const isEntrypoint =
  process.argv[1] !== undefined && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)

if (isEntrypoint) {
  try {
    process.exitCode = main()
  } catch (err: unknown) {
    process.stderr.write(`${err instanceof Error ? err.message : String(err)}\n`)
    process.exitCode = 1
  }
}
