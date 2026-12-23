import assert from "node:assert/strict"
import fs from "node:fs"
import path from "node:path"
import { describe, it } from "node:test"
import { Schema } from "effect"
import {
  ReadyzResponseSchema,
  TracksSmokeSchema,
  main as checkContainerMain
} from "../check_container.ts"
import {
  decodeRehearsalManifest,
  isInsideOrEqual,
  main as releaseRehearsalMain,
  parseCargoLock
} from "../release_rehearsal.ts"
import { REPO_ROOT } from "./map_harness.ts"

describe("release_rehearsal helpers", () => {
  it("parses the repository Cargo.lock cleanly and validates with Effect Schema", () => {
    const raw = fs.readFileSync(path.join(REPO_ROOT, "Cargo.lock"), "utf8")
    const lock = parseCargoLock(raw)
    assert.ok(lock.version >= 3)
    assert.ok(lock.package.length > 10)
    const rootPkg = lock.package.find((p) => p.name === "rusty-tak")
    assert.ok(rootPkg !== undefined, "Expected rusty-tak package entry in Cargo.lock")
    assert.ok(
      Array.isArray(rootPkg.dependencies) && rootPkg.dependencies.length > 0,
      "Expected rusty-tak dependencies list"
    )
  })

  it("rejects malformed Cargo.lock input", () => {
    assert.throws(() => parseCargoLock("[[package]]\nname = \"x\"\n"))
    assert.throws(() => parseCargoLock("version = 4\n[[package]]\nname = \"x\"\ndependencies = [\n"))
  })

  it("validates RehearsalManifest with Effect Schema", () => {
    const manifest = decodeRehearsalManifest({
      schema: "rusty-tak-local-release-v1",
      revision: "deadbeef",
      source_tar_sha256: "a".repeat(64),
      cargo_lock_sha256: "b".repeat(64),
      rust_toolchain_sha256: "c".repeat(64),
      platform: "darwin-25.0.0-arm64",
      node: "v24.21.0",
      environment: { CARGO_INCREMENTAL: "0", cargo_network: "offline" },
      commands: [
        {
          name: "state-backup",
          argv: ["cargo", "test", "--release", "--locked", "--offline", "--test", "state_backup"],
          exit_code: 0,
          log: "state-backup.log",
          sha256: "d".repeat(64)
        }
      ],
      result: "passed"
    })
    assert.equal(manifest.result, "passed")
    assert.equal(manifest.commands.length, 1)

    assert.throws(() =>
      decodeRehearsalManifest({
        schema: "wrong-schema",
        revision: "deadbeef"
      })
    )
  })

  it("detects output paths inside or equal to the repository checkout", () => {
    assert.equal(isInsideOrEqual(REPO_ROOT, REPO_ROOT), true)
    assert.equal(isInsideOrEqual(path.join(REPO_ROOT, "out"), REPO_ROOT), true)
    assert.equal(isInsideOrEqual("/tmp/outside-release-dir", REPO_ROOT), false)
  })

  it("handles --help and rejects paths inside the checkout", () => {
    assert.equal(releaseRehearsalMain(["--help"]), 0)
    assert.equal(releaseRehearsalMain([]), 2)
    assert.throws(
      () => releaseRehearsalMain([path.join(REPO_ROOT, "bad-out")]),
      /outside the checkout/
    )
  })
})

describe("check_container helpers", () => {
  it("validates /readyz and /map/api/tracks schemas", () => {
    const decodeReadyz = Schema.decodeUnknownSync(ReadyzResponseSchema)
    const decodeTracks = Schema.decodeUnknownSync(TracksSmokeSchema)

    assert.deepEqual(decodeReadyz({ ready: true }), { ready: true })
    assert.throws(() => decodeReadyz({ ready: false }))

    assert.deepEqual(decodeTracks({ tracks: [] }), { tracks: [] })
    assert.throws(() => decodeTracks({}))
  })

  it("exits 0 on --help without invoking Docker", async () => {
    assert.equal(await checkContainerMain(["--help"]), 0)
  })
})
