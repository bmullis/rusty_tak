#!/usr/bin/env node
/**
 * Isolated compiled Rust peer acceptance. Generates and removes all credentials.
 *
 * Run after `cargo build --locked`:
 *   node tools/ts/reference/rt27_probe.ts target/debug/rusty-tak
 * Requires Node 24 and OpenSSL. No official wire compatibility assertion.
 */
import assert from "node:assert/strict"
import { spawn, type ChildProcess } from "node:child_process"
import fs from "node:fs"
import net from "node:net"
import path from "node:path"
import { parseArgs } from "node:util"
import {
  FramedTlsClient,
  TempDir,
  allocateFreePorts,
  certPemSha256,
  connectTlsSocket,
  extractTagAttributes,
  isMainModule,
  opensslCommand,
  printHelpAndExit,
  runCommandChecked,
  sha256File,
  sleep
} from "./lib.ts"

function buildEvent(uid: string, lat: number = 35): Buffer {
  return Buffer.from(
    `<event version="2.0" uid="${uid}" type="a-f-G-U-C" time="2026-12-09T00:00:00Z" ` +
      `start="2026-12-09T00:00:00Z" stale="2026-12-10T00:00:00Z" how="m-g">` +
      `<point lat="${lat}" lon="-110" hae="1" ce="1" le="1"/>` +
      `<detail><rt27 unknown="preserved"/></detail></event>`,
    "utf8"
  )
}

interface ProbeResult {
  transport: string
  cases: Record<string, unknown>
  ports?: Record<string, number>
  fingerprints?: Record<string, string>
  binary_sha256?: string
  unclean_shutdown?: Array<Record<string, number>>
  final_monitor?: string[]
}

class Rt27Probe implements AsyncDisposable {
  readonly bin: string
  readonly root: string
  readonly result: ProbeResult
  readonly ports: Record<string, number> = {}
  readonly ids: Record<string, string> = {}
  private readonly processes = new Map<string, ChildProcess>()
  private readonly clients: FramedTlsClient[] = []
  private readonly logPaths: string[] = []
  private readonly openssl: string

  private constructor(bin: string, root: string, ports: Record<string, number>, result: ProbeResult) {
    this.bin = bin
    this.root = root
    this.ports = ports
    this.result = result
    this.openssl = opensslCommand()
  }

  static async create(bin: string, root: string, result: ProbeResult): Promise<Rt27Probe> {
    const portNums = await allocateFreePorts(4)
    const ports: Record<string, number> = {
      a: portNums[0]!,
      b: portNums[1]!,
      af: portNums[2]!,
      bf: portNums[3]!
    }
    const probe = new Rt27Probe(bin, root, ports, result)
    probe.setupPkiAndStores()
    return probe
  }

  private p(name: string): string {
    return path.join(this.root, name)
  }

  private setupPkiAndStores(): void {
    fs.writeFileSync(
      this.p("ca.conf"),
      "[req]\ndistinguished_name=dn\nx509_extensions=ca\n[dn]\n[ca]\n" +
        "basicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign,cRLSign\n" +
        "subjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid:always\n",
      "utf8"
    )
    for (const ca of ["ca", "foreign"] as const) {
      runCommandChecked(this.openssl, [
        "req",
        "-x509",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-keyout",
        this.p(`${ca}.key`),
        "-out",
        this.p(`${ca}.pem`),
        "-days",
        "2",
        "-subj",
        `/CN=rt27-${ca}`,
        "-config",
        this.p("ca.conf")
      ])
    }

    fs.writeFileSync(
      this.p("extensions"),
      "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\n" +
        "extendedKeyUsage=serverAuth,clientAuth\nsubjectAltName=DNS:localhost\n" +
        "subjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid,issuer\n",
      "utf8"
    )

    const identities = ["a", "b", "sender", "receiver", "outsider", "foreign-leaf"] as const
    for (const name of identities) {
      const ca = name === "foreign-leaf" ? "foreign" : "ca"
      runCommandChecked(this.openssl, [
        "req",
        "-new",
        "-newkey",
        "rsa:2048",
        "-nodes",
        "-keyout",
        this.p(`${name}.key`),
        "-out",
        this.p(`${name}.csr`),
        "-subj",
        `/CN=rt27-${name}`
      ])
      runCommandChecked(this.openssl, [
        "x509",
        "-req",
        "-in",
        this.p(`${name}.csr`),
        "-CA",
        this.p(`${ca}.pem`),
        "-CAkey",
        this.p(`${ca}.key`),
        "-CAcreateserial",
        "-out",
        this.p(`${name}.pem`),
        "-days",
        "2",
        "-extfile",
        this.p("extensions")
      ])
      runCommandChecked(this.openssl, [
        "pkcs8",
        "-topk8",
        "-nocrypt",
        "-in",
        this.p(`${name}.key`),
        "-out",
        this.p(`${name}.pk8`)
      ])
      fs.renameSync(this.p(`${name}.pk8`), this.p(`${name}.key`))
      this.ids[name] = certPemSha256(this.p(`${name}.pem`))
    }

    for (const node of ["a", "b"] as const) {
      this.admin(node, "device", "init")
      for (const name of identities) {
        this.admin(node, "device", "create", "--cert", this.p(`${name}.pem`))
      }
      for (const channel of ["RT27", "OTHER"] as const) {
        this.admin(node, "channel", "create", "--name", channel)
      }
      for (const name of identities) {
        this.mode(node, name, "both")
      }
    }

    this.result.ports = this.ports
    this.result.fingerprints = this.ids
    this.result.binary_sha256 = sha256File(this.bin)
  }

  admin(node: string, kind: string, action: string, ...args: string[]): string {
    return runCommandChecked(this.bin, [kind, action, "--store", this.p(`${node}.db`), ...args]).trim()
  }

  mode(node: string, name: string, mode: string, channel: string = "RT27"): void {
    this.admin(node, "channel", "set", "--name", channel, "--id", this.ids[name]!, "--mode", mode)
  }

  async start(
    node: "a" | "b",
    options?: { readonly connect?: boolean; readonly peer?: string; readonly hostname?: string }
  ): Promise<void> {
    const remote = node === "a" ? "b" : "a"
    const peerName = options?.peer ?? remote
    const hostname = options?.hostname ?? "localhost"
    const args = [
      "--bind",
      `127.0.0.1:${this.ports[node]!}`,
      "--cert",
      this.p(`${node}.pem`),
      "--key",
      this.p(`${node}.key`),
      "--client-ca",
      this.p("ca.pem"),
      "--device-store",
      this.p(`${node}.db`),
      "--federation-bind",
      `127.0.0.1:${this.ports[`${node}f`]!}`,
      "--federation-cert",
      this.p(`${node}.pem`),
      "--federation-key",
      this.p(`${node}.key`),
      "--federation-ca",
      this.p("ca.pem"),
      "--federation-peer",
      this.ids[peerName]!,
      "--federation-channel",
      "RT27",
      "--federation-hostname",
      hostname
    ]
    if (options?.connect) {
      args.push("--federation-connect", `127.0.0.1:${this.ports[`${remote}f`]!}`)
    }
    const logPath = this.p(`${node}-${this.logPaths.length}.log`)
    this.logPaths.push(logPath)
    const fd = fs.openSync(logPath, "w")
    const proc = spawn(this.bin, args, { stdio: ["ignore", fd, fd] })
    fs.closeSync(fd)
    this.processes.set(node, proc)

    const deadline = Date.now() + 5_000
    while (Date.now() < deadline) {
      if (proc.exitCode !== null) {
        throw new Error(fs.readFileSync(logPath, "utf8"))
      }
      const ok = await new Promise<boolean>((resolve) => {
        const sock = net.createConnection({ host: "127.0.0.1", port: this.ports[node]! })
        const t = setTimeout(() => {
          sock.destroy()
          resolve(false)
        }, 200)
        sock.once("connect", () => {
          clearTimeout(t)
          sock.destroy()
          resolve(true)
        })
        sock.once("error", () => {
          clearTimeout(t)
          sock.destroy()
          resolve(false)
        })
      })
      if (ok) {
        await sleep(350)
        return
      }
      await sleep(25)
    }
    throw new Error("server readiness timeout")
  }

  async stop(node: string): Promise<void> {
    const proc = this.processes.get(node)
    if (!proc) return
    this.processes.delete(node)
    proc.kill("SIGTERM")
    const code = await new Promise<number | null>((resolve, reject) => {
      const timer = setTimeout(() => {
        proc.kill("SIGKILL")
        reject(new Error(`Timed out waiting for node ${node} to exit`))
      }, 12_000)
      proc.once("close", (exitCode) => {
        clearTimeout(timer)
        resolve(exitCode)
      })
    })
    if (code !== 0) {
      this.result.unclean_shutdown ??= []
      this.result.unclean_shutdown.push({ [node]: code ?? -1 })
    }
  }

  async client(
    portKey: string,
    name: string | null,
    hostname: string = "localhost"
  ): Promise<FramedTlsClient> {
    const sock = await connectTlsSocket({
      host: "127.0.0.1",
      port: this.ports[portKey]!,
      servername: hostname,
      caPath: this.p("ca.pem"),
      timeoutMs: 2_000,
      ...(name !== null
        ? { certPath: this.p(`${name}.pem`), keyPath: this.p(`${name}.key`) }
        : {})
    })
    const wrapped = new FramedTlsClient(sock)
    this.clients.push(wrapped)
    await sleep(100)
    return wrapped
  }

  async check(
    label: string,
    receiver: FramedTlsClient,
    expected: Record<string, number>,
    seconds: number = 1
  ): Promise<void> {
    const frames = await receiver.collectXmlEvents(seconds * 1000)
    const counts: Record<string, number> = {}
    for (const frame of frames) {
      const eventAttrs = extractTagAttributes(frame, "event")
      const uid = eventAttrs.uid ?? ""
      counts[uid] = (counts[uid] ?? 0) + 1
      const rt27Attrs = extractTagAttributes(frame, "rt27")
      const pointAttrs = extractTagAttributes(frame, "point")
      assert.equal(rt27Attrs.unknown, "preserved")
      assert.equal(pointAttrs.lon, "-110")
    }
    this.result.cases[label] = { window_seconds: seconds, expected, received: counts }
    assert.deepEqual(counts, expected, `${label}: ${JSON.stringify({ counts, expected })}`)
  }

  async denied(
    label: string,
    portKey: string,
    name: string | null,
    receiver: FramedTlsClient
  ): Promise<void> {
    let rejected = false
    try {
      const c = await this.client(portKey, name)
      await c.write(buildEvent(label))
      try {
        const chunk = await c.readRawChunk(1_000)
        rejected = chunk === null
      } catch {
        rejected = true
      }
    } catch {
      rejected = true
    }
    assert.ok(rejected, `${label} transport must close`)
    await this.check(label, receiver, {})
  }

  async close(): Promise<void> {
    for (const c of this.clients) {
      await c.close()
    }
    for (const node of Array.from(this.processes.keys())) {
      await this.stop(node)
    }
    for (const logPath of this.logPaths) {
      if (!fs.existsSync(logPath)) continue
      const lines = fs.readFileSync(logPath, "utf8").split(/\r?\n/).filter((l) => l.length > 0)
      const tail = lines.slice(-4).filter((x) => x.startsWith("monitor_v1"))
      if (tail.length > 0) {
        this.result.final_monitor ??= []
        this.result.final_monitor.push(...tail)
      }
    }
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.close()
  }
}

const USAGE = `Usage: node tools/ts/reference/rt27_probe.ts <path-to-rusty-tak-binary>

Isolated compiled Rust peer acceptance probe (25 federation & channel cases).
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
  const binaryArg = parsed.positionals[0]
  if (!binaryArg) {
    process.stderr.write("Usage: node tools/ts/reference/rt27_probe.ts <path-to-rusty-tak>\n")
    return 2
  }
  const bin = path.resolve(binaryArg)
  const result: ProbeResult = {
    transport: "experimental Rust XML mTLS, not official federation v2",
    cases: {}
  }

  await using tempDir = TempDir.create("rt27-")
  const p = await Rt27Probe.create(bin, tempDir.path, result)
  try {
    await p.start("b")
    await p.start("a", { connect: true })
    let sender = await p.client("a", "sender")
    let receiver = await p.client("b", "receiver")

    await sender.write(buildEvent("authorized"))
    await p.check("authorized", receiver, { authorized: 1 })

    // The frame is split and coalesced; repeated UIDs must preserve updates.
    const data = Buffer.concat([buildEvent("updated", 36), buildEvent("updated", 37)])
    await sender.write(data.subarray(0, 19))
    await sender.write(data.subarray(19))
    await p.check("fragmented_and_updated", receiver, { updated: 2 })

    p.mode("a", "b", "send")
    await sender.write(buildEvent("export-denied"))
    await p.check("export_denied", receiver, {})

    p.mode("a", "b", "both")
    p.mode("b", "a", "receive")
    await sender.write(buildEvent("import-denied"))
    await p.check("import_denied", receiver, {})

    // A common OTHER channel must not circumvent RT27 scope.
    for (const [node, names] of [
      ["a", ["sender", "b"]],
      ["b", ["a", "receiver"]]
    ] as const) {
      for (const name of names) {
        p.mode(node, name, "both", "OTHER")
      }
    }
    await sender.write(buildEvent("other-denied"))
    await p.check("out_of_scope_common_channel", receiver, {})

    p.mode("b", "a", "both")
    await sender.write(buildEvent("restored"))
    await p.check("restored", receiver, { restored: 1 })

    await p.denied("foreign_ca", "bf", "foreign-leaf", receiver)
    await p.denied("same_ca_unconfigured", "bf", "outsider", receiver)
    await p.denied("anonymous", "bf", null, receiver)
    await p.denied("peer_on_client_ingress", "b", "a", receiver)
    // Actual reciprocal TLS connection using B identity while A->B is active.
    await p.denied("reciprocal_link", "af", "b", receiver)

    await sender.write(buildEvent("cycle-bounded"))
    await p.check("after_reciprocal_attempt", receiver, { "cycle-bounded": 1 }, 3)

    const localReceiver = await p.client("a", "receiver")
    const reverse = await p.client("b", "sender")
    await reverse.write(buildEvent("reverse"))
    await p.check("reverse_on_same_transport", localReceiver, { reverse: 1 })
    await p.check("reverse_local", receiver, { reverse: 1 })

    // Keep B recipient continuous while A restarts without its outgoing link.
    await sender.write(buildEvent("before"))
    await p.check("before_disconnect", receiver, { before: 1 })
    await p.stop("a")
    await p.start("a")

    const peer = await p.client("bf", "a")
    await peer.write('<event uid="heartbeat" type="t-x-c-t"/>')
    await p.check("peer_heartbeat_not_echoed", peer, {})
    await p.check("peer_heartbeat_not_relayed", receiver, {})
    await peer.close()
    await sleep(100)

    sender = await p.client("a", "sender")
    await sender.write(buildEvent("offline"))
    await p.check("disconnected", receiver, {})

    await p.stop("a")
    await p.start("a", { connect: true })
    sender = await p.client("a", "sender")
    await sender.write(buildEvent("after"))
    await p.check("reconnected_no_replay", receiver, { after: 1 }, 3)

    // Force an automatic retry with the target temporarily absent.
    await p.stop("b")
    await sleep(1200)
    await p.start("b")
    await sleep(1300)
    receiver = await p.client("b", "receiver")
    await sender.write(buildEvent("automatic-retry"))
    await p.check("automatic_retry", receiver, { "automatic-retry": 1 })

    // Outbound certificate pin and hostname failures, bracketed by success.
    await p.stop("a")
    await p.start("a", { connect: true, peer: "outsider" })
    sender = await p.client("a", "sender")
    await sender.write(buildEvent("wrong-pin"))
    await p.check("outbound_wrong_pin", receiver, {})

    await p.stop("a")
    await p.start("a", { connect: true, hostname: "wrong.invalid" })
    sender = await p.client("a", "sender")
    await sender.write(buildEvent("wrong-host"))
    await p.check("outbound_wrong_hostname", receiver, {})

    await p.stop("a")
    await p.start("a", { connect: true })
    sender = await p.client("a", "sender")
    await sender.write(buildEvent("final-control"))
    await p.check("final_control", receiver, { "final-control": 1 })

    await p.stop("b")
    await p.start("b", { connect: true })
    await sleep(1500)
    receiver = await p.client("b", "receiver")
    await sender.write(buildEvent("two-connectors"))
    await p.check("two_rust_reciprocal_connectors", receiver, { "two-connectors": 1 }, 3)

    p.admin("b", "device", "disable", "--id", p.ids.a!)
    await sleep(300)
    await sender.write(buildEvent("disabled-peer"))
    await p.check("disabled_peer", receiver, {})
  } finally {
    await p.close()
    console.log(JSON.stringify(result, null, 2))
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
