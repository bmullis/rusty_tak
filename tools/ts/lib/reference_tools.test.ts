import assert from "node:assert/strict"
import fs from "node:fs"
import net from "node:net"
import path from "node:path"
import { describe, it } from "node:test"
import tls from "node:tls"
import { Schema } from "effect"
import { fixture, main as compareExchangeMain, summarizeExchange } from "../reference/compare_exchange.ts"
import { main as enrollmentReferenceMain } from "../reference/enrollment_reference.ts"
import { main as httpsReferenceMain } from "../reference/https_reference.ts"
import {
  CookieJar,
  HttpsRequestCaseListSchema,
  REFERENCE_DIR,
  REPO_ROOT,
  TempDir,
  buildDeterministicZip,
  buildTest001EventBytes,
  connectTlsSocket,
  decodeTakV1Frame,
  decodeVarint,
  encodeDosDate,
  encodeDosTime,
  encodeTakV1Frame,
  encodeVarint,
  extractPreferenceEntries,
  opensslCommand,
  parseCsvRows,
  parseXmlEventSummary,
  readZipEntries,
  redactTokens,
  runCommandChecked,
  withTimeout
} from "../reference/lib.ts"
import { main as missionReferenceMain } from "../reference/mission_reference.ts"
import { main as missionSyncReferenceMain } from "../reference/mission_sync_reference.ts"
import { buildRt11SyntheticPackage, main as packageReferenceMain } from "../reference/package_reference.ts"
import { main as pluginDistributionReferenceMain } from "../reference/plugin_distribution_reference.ts"
import {
  buildFixtureIconPng,
  main as pluginFixturesBuildMain,
  repackUnsignedApk
} from "../reference/plugin_fixtures_build.ts"
import { main as pluginUploadReferenceMain } from "../reference/plugin_upload_reference.ts"
import { main as profileReferenceMain } from "../reference/profile_reference.ts"
import { OTS_PROVISION_SCRIPT, main as provisionOtsMain } from "../reference/provision_ots.ts"
import { main as rebuildOtsMain } from "../reference/rebuild_ots.ts"
import { main as rt26ProbeMain } from "../reference/rt26/probe.ts"
import { main as rt27ProbeMain } from "../reference/rt27_probe.ts"
import { main as rt28aCollectMain, sanitizeObservationText } from "../reference/rt28a/collect.ts"
import { main as rt28aGoldenMain } from "../reference/rt28a/golden.ts"
import { buildRt28aEvent, main as rt28aLiveMain } from "../reference/rt28a/live.ts"
import { main as rt28aRetryMain } from "../reference/rt28a/retry.ts"
import { main as rt28aRuntimeMain, patchCoreConfigXml } from "../reference/rt28a/runtime.ts"
import { main as rt28aRustyLiveMain } from "../reference/rt28a/rusty_live.ts"
import { main as sendTest001Main, parseTlsServerUrl, sendOneTest001 } from "../reference/send_test_001.ts"
import { main as smokeTestMain } from "../reference/smoke_test.ts"

describe("TAK Protocol v1 protobuf/varint codec", () => {
  it("round-trips varints across 1-byte and multi-byte boundaries", () => {
    for (const value of [0n, 1n, 127n, 128n, 300n, 16384n, 1_765_238_400_000n]) {
      const encoded = encodeVarint(value)
      const decoded = decodeVarint(encoded, 0)
      assert.equal(decoded.value, value)
      assert.equal(decoded.nextOffset, encoded.byteLength)
    }
    assert.throws(() => encodeVarint(-1n))
    assert.throws(() => decodeVarint(Buffer.from([0x80])))
  })

  it("encodes tests/fixtures/rt28a-event.xml byte-for-byte equal to rt28a-event.pb", () => {
    const xml = fs.readFileSync(path.join(REPO_ROOT, "tests", "fixtures", "rt28a-event.xml"), "utf8")
    const goldenPb = fs.readFileSync(path.join(REPO_ROOT, "tests", "fixtures", "rt28a-event.pb"))
    const encoded = encodeTakV1Frame(xml)
    assert.equal(encoded.toString("hex"), goldenPb.toString("hex"))

    const decoded = decodeTakV1Frame(encoded)
    assert.equal(decoded.encoding, "protobuf")
    assert.equal(decoded.uid, "rt28a-synthetic")
    assert.equal(decoded.type, "a-f-G-U-C")
    assert.equal(decoded.how, "m-g")
    assert.equal(decoded.point.lat, 35)
    assert.equal(decoded.point.lon, -110)
    assert.equal(decoded.point.hae, 12)
    assert.equal(decoded.point.ce, 3)
    assert.equal(decoded.point.le, 4)
    assert.ok(decoded.detail.includes('<contact callsign="RT28A"/>'))
    assert.ok(decoded.detail.includes('<unfamiliar version="42">'))
  })

  it("round-trips live RT-28a synthetic events through TAK v1", () => {
    const xml = buildRt28aEvent("rt28a-unit-1")
    const frame = encodeTakV1Frame(xml)
    const decoded = decodeTakV1Frame(frame)
    assert.equal(decoded.uid, "rt28a-unit-1")
    assert.equal(decoded.point.lat, 35)
    assert.equal(decoded.point.lon, -110)
    assert.ok(decoded.detail.includes("a&amp;b"))
  })
})

describe("CoT XML, exchange comparison, and redaction helpers", () => {
  it("builds and parses TEST-001 events with fresh UTC timestamps and 5-minute expiry", () => {
    const fixedNow = new Date("2026-12-09T12:00:00.000Z")
    const buf = buildTest001EventBytes({ now: fixedNow })
    const summary = parseXmlEventSummary(buf.toString("utf8"))
    assert.equal(summary.uid, "rustytak-test-001")
    assert.equal(summary.type, "a-f-G-U-C")
    assert.equal(summary.callsign, "TEST-001")
    assert.equal(summary.point.lat, "35.0000")
    assert.equal(summary.point.lon, "-110.0000")
    assert.equal(summary.time, "2026-12-09T12:00:00.000Z")
    assert.equal(summary.stale, "2026-12-09T12:05:00.000Z")
    assert.equal(summary.remarks, "Synthetic local interoperability test")
  })

  it("summarizes RT-05 ordered delivery and reconnect replay accurately", () => {
    const fixtures = [1, 2, 3, 4].map((n) => fixture(n))
    const summary = summarizeExchange(
      {
        ordered: [fixtures[0]!.toString("utf8"), fixtures[1]!.toString("utf8")],
        fresh_after_reconnect: [fixtures[3]!.toString("utf8")],
        reconnect_before_ready: [],
        reconnect_after_ready: []
      },
      fixtures
    )
    assert.equal(summary.ordered_values_match, true)
    assert.equal(summary.fresh_values_match, true)
    assert.equal(summary.ordered_bytes_match, true)
    assert.deepEqual(summary.replayed_marker_events, [])
  })

  it("recursively redacts token fields and strips secrets in observation text", () => {
    const input = {
      token: "secret-top",
      nested: [{ token: "secret-nested", keep: "ok" }]
    }
    assert.deepEqual(redactTokens(input), {
      token: "<redacted>",
      nested: [{ token: "<redacted>", keep: "ok" }]
    })

    const cleaned = sanitizeObservationText("pass=abc123  \nline2\t\n", new Set(["abc123"]))
    assert.equal(cleaned, "pass=REDACTED\nline2\n")
    assert.throws(() =>
      sanitizeObservationText("-----BEGIN PRIVATE KEY-----\nabc", new Set())
    )
  })

  it("extracts ATAK preference entries and parses CSV rows", () => {
    const prefXml =
      '<preferences><preference><entry key="rustytakSyntheticProfile">alpha</entry>' +
      '<entry key="other">ignored</entry></preference></preferences>'
    assert.deepEqual(extractPreferenceEntries(prefXml, "rustytakSyntheticProfile"), ["alpha"])
    assert.deepEqual(extractPreferenceEntries(prefXml, "missing"), [])

    const rows = parseCsvRows('Android,plugin,org.rustytak.rt28d.compatible,"desc,quoted",1.0\n')
    assert.deepEqual(rows, [["Android", "plugin", "org.rustytak.rt28d.compatible", "desc,quoted", "1.0"]])
  })
})

describe("ZIP, APK repack, XML patching, URL parsing, and Schema validation", () => {
  it("builds deterministic ZIP archives and repacks unsigned APKs cleanly", () => {
    const pkg = buildRt11SyntheticPackage()
    const entries = readZipEntries(pkg)
    assert.deepEqual(Array.from(entries.keys()), ["synthetic.txt"])
    assert.equal(entries.get("synthetic.txt")?.toString("utf8"), "RT-11 synthetic package\n")

    const rawApk = buildDeterministicZip([
      {
        name: "AndroidManifest.xml",
        data: Buffer.from("manifest-bytes"),
        dosDate: encodeDosDate(2020, 1, 1),
        dosTime: encodeDosTime(0, 0, 0)
      },
      { name: "resources.arsc", data: Buffer.from("arsc-bytes") }
    ])
    const dex = Buffer.from("dex\n035\0")
    const repacked = repackUnsignedApk(rawApk, dex)
    const repackedEntries = readZipEntries(repacked)
    assert.deepEqual(Array.from(repackedEntries.keys()), [
      "AndroidManifest.xml",
      "classes.dex",
      "resources.arsc"
    ])
    assert.ok(repackedEntries.get("classes.dex")?.equals(dex))

    // Verify Central Directory version-made-by sets UNIX host OS (0x0314) when POSIX attrs are present
    const cdSig = Buffer.from([0x50, 0x4b, 0x01, 0x02])
    const cdOffset = repacked.indexOf(cdSig)
    assert.ok(cdOffset >= 0)
    assert.equal(repacked.readUInt16LE(cdOffset + 4), 0x0314)

    const dosCdOffset = pkg.indexOf(cdSig)
    assert.ok(dosCdOffset >= 0)
    assert.equal(pkg.readUInt16LE(dosCdOffset + 4), 20)

    const icon = buildFixtureIconPng()
    assert.equal(icon.subarray(0, 8).toString("hex"), "89504e470d0a1a0a")
  })

  it("patches RT-28a CoreConfig.xml ports, JDBC URL, and federation flags", () => {
    const sample =
      '<?xml version="1.0" encoding="UTF-8"?>\n' +
      '<Configuration xmlns="http://bbn.com/marti/xml/config">' +
      '<network><input port="8089" /><connector port="8443" /></network>' +
      '<repository><connection url="jdbc:postgresql://db:5432/cot" /></repository>' +
      '<federation enableFederation="true"><federation-outgoing enabled="true" /></federation>' +
      "</Configuration>"
    const patched = patchCoreConfigXml(sample)
    assert.ok(patched.includes('port="28089"'))
    assert.ok(patched.includes('port="28443"'))
    assert.ok(patched.includes('url="jdbc:postgresql://127.0.0.1:15432/cot"'))
    assert.ok(patched.includes('enableFederation="false"'))
    assert.ok(patched.includes('enabled="false"'))
  })

  it("validates tls:// URLs, CookieJar, OTS provision payload, and https_requests.json", () => {
    assert.deepEqual(parseTlsServerUrl("tls://localhost:8089"), { hostname: "localhost", port: 8089 })
    assert.deepEqual(parseTlsServerUrl("tls://[::1]:8089"), { hostname: "::1", port: 8089 })
    assert.throws(() => parseTlsServerUrl("http://localhost:8089"))
    assert.throws(() => parseTlsServerUrl("tls://localhost:8089/extra"))
    assert.throws(() => parseTlsServerUrl("tls://user@localhost:8089"))

    const jar = new CookieJar()
    jar.ingest(["session=abc123; Path=/; HttpOnly", "csrf=xyz; SameSite=Lax"])
    assert.equal(jar.toHeader(), "session=abc123; csrf=xyz")

    assert.ok(OTS_PROVISION_SCRIPT.includes("CertificateAuthority"))

    const decodeCases = Schema.decodeUnknownSync(HttpsRequestCaseListSchema)
    const manifest = decodeCases(
      JSON.parse(fs.readFileSync(path.join(REFERENCE_DIR, "https_requests.json"), "utf8"))
    )
    assert.equal(manifest.length, 2)
    assert.equal(manifest[0]?.path, "/api/me")
  })
})

describe("CLI --help smoke checks across all 22 ported reference scripts", () => {
  it("exits 0 on --help for every ported script without side effects", async () => {
    const syncMains: readonly (readonly [string, (argv?: readonly string[]) => number])[] = [
      ["provision_ots.ts", provisionOtsMain],
      ["rt28a/collect.ts", rt28aCollectMain],
      ["rt28a/golden.ts", rt28aGoldenMain]
    ]
    for (const [name, fn] of syncMains) {
      assert.equal(fn(["--help"]), 0, `${name} --help failed`)
    }

    const asyncMains: readonly (readonly [string, (argv?: readonly string[]) => Promise<number>])[] = [
      ["compare_exchange.ts", compareExchangeMain],
      ["enrollment_reference.ts", enrollmentReferenceMain],
      ["https_reference.ts", httpsReferenceMain],
      ["mission_reference.ts", missionReferenceMain],
      ["mission_sync_reference.ts", missionSyncReferenceMain],
      ["package_reference.ts", packageReferenceMain],
      ["plugin_distribution_reference.ts", pluginDistributionReferenceMain],
      ["plugin_fixtures_build.ts", pluginFixturesBuildMain],
      ["plugin_upload_reference.ts", pluginUploadReferenceMain],
      ["profile_reference.ts", profileReferenceMain],
      ["rebuild_ots.ts", rebuildOtsMain],
      ["rt26/probe.ts", rt26ProbeMain],
      ["rt27_probe.ts", rt27ProbeMain],
      ["rt28a/live.ts", rt28aLiveMain],
      ["rt28a/retry.ts", rt28aRetryMain],
      ["rt28a/runtime.ts", rt28aRuntimeMain],
      ["rt28a/rusty_live.ts", rt28aRustyLiveMain],
      ["send_test_001.ts", sendTest001Main],
      ["smoke_test.ts", smokeTestMain]
    ]
    for (const [name, fn] of asyncMains) {
      assert.equal(await fn(["--help"]), 0, `${name} --help failed`)
    }
  })
})

function generateLoopbackPki(root: string): {
  readonly ca: string
  readonly serverCert: string
  readonly serverKey: string
  readonly clientCert: string
  readonly clientKey: string
} {
  const openssl = opensslCommand()
  const runSsl = (...args: string[]) => runCommandChecked(openssl, args, { cwd: root })
  runSsl(
    "req",
    "-x509",
    "-newkey",
    "rsa:2048",
    "-nodes",
    "-days",
    "1",
    "-subj",
    "/CN=Test CA",
    "-keyout",
    "ca.key",
    "-out",
    "ca.pem"
  )
  for (const [name, eku] of [
    ["server", "serverAuth"],
    ["client", "clientAuth"]
  ] as const) {
    runSsl(
      "req",
      "-newkey",
      "rsa:2048",
      "-nodes",
      "-subj",
      `/CN=${name}`,
      "-keyout",
      `${name}.key`,
      "-out",
      `${name}.csr`
    )
    fs.writeFileSync(
      path.join(root, `${name}.ext`),
      `extendedKeyUsage=${eku}\nsubjectAltName=DNS:localhost\n`,
      "utf8"
    )
    runSsl(
      "x509",
      "-req",
      "-in",
      `${name}.csr`,
      "-CA",
      "ca.pem",
      "-CAkey",
      "ca.key",
      "-CAcreateserial",
      "-days",
      "1",
      "-extfile",
      `${name}.ext`,
      "-out",
      `${name}.pem`
    )
  }
  return {
    ca: path.join(root, "ca.pem"),
    serverCert: path.join(root, "server.pem"),
    serverKey: path.join(root, "server.key"),
    clientCert: path.join(root, "client.pem"),
    clientKey: path.join(root, "client.key")
  }
}

describe("TLS lifecycle, timeout cleanup, and sendOneTest001 teardown", () => {
  it("withTimeout resolves cleanly without firing onTimeout and rejects on expiry", async () => {
    let timedOut = false
    const val = await withTimeout(Promise.resolve(42), 5_000, "should not expire", () => {
      timedOut = true
    })
    assert.equal(val, 42)
    assert.equal(timedOut, false)

    await assert.rejects(
      () =>
        withTimeout(
          new Promise<never>(() => {}),
          30,
          "expected timeout",
          () => {
            timedOut = true
          }
        ),
      /expected timeout/
    )
    assert.equal(timedOut, true)
  })

  it("removes handshake listeners after connectTlsSocket and exits promptly against a half-open TLS peer or stalling peer", async () => {
    await using tempDir = TempDir.create("rustytak-ref-tls-test-")
    const pki = generateLoopbackPki(tempDir.path)
    const openServerSockets: tls.TLSSocket[] = []
    let receivedBytes = 0

    const halfOpenServer = tls.createServer(
      {
        cert: fs.readFileSync(pki.serverCert),
        key: fs.readFileSync(pki.serverKey),
        ca: fs.readFileSync(pki.ca),
        requestCert: true,
        rejectUnauthorized: true
      },
      (sock) => {
        // Deliberately half-open: read data but never call sock.end()
        openServerSockets.push(sock)
        sock.on("data", (chunk: Buffer) => {
          receivedBytes += chunk.byteLength
        })
        sock.on("error", () => {})
      }
    )
    halfOpenServer.on("tlsClientError", () => {})
    await new Promise<void>((resolve, reject) => {
      halfOpenServer.once("error", reject)
      halfOpenServer.listen(0, "127.0.0.1", () => resolve())
    })
    const halfOpenAddr = halfOpenServer.address()
    assert.ok(halfOpenAddr && typeof halfOpenAddr !== "string")

    // Also start a raw TCP server that accepts connections and stalls the TLS handshake
    const stallSockets: net.Socket[] = []
    const stallServer = net.createServer((sock) => {
      stallSockets.push(sock)
      sock.on("error", () => {})
    })
    await new Promise<void>((resolve, reject) => {
      stallServer.once("error", reject)
      stallServer.listen(0, "127.0.0.1", () => resolve())
    })
    const stallAddr = stallServer.address()
    assert.ok(stallAddr && typeof stallAddr !== "string")

    try {
      // 1. Verify connectTlsSocket removes its handshake listeners post-connect
      const rawSock = await connectTlsSocket({
        host: "127.0.0.1",
        port: halfOpenAddr.port,
        servername: "localhost",
        caPath: pki.ca,
        certPath: pki.clientCert,
        keyPath: pki.clientKey,
        timeoutMs: 3_000
      })
      assert.equal(rawSock.listenerCount("secureConnect"), 0)
      assert.equal(rawSock.listenerCount("error"), 0)
      rawSock.destroy()

      // 2. Verify sendOneTest001 exits promptly against a half-open TLS peer (does not hang waiting for peer FIN)
      const startHalfOpen = Date.now()
      const sent = await sendOneTest001({
        server: `tls://localhost:${halfOpenAddr.port}`,
        ca: pki.ca,
        cert: pki.clientCert,
        key: pki.clientKey,
        timeoutSeconds: 3
      })
      const elapsedHalfOpen = Date.now() - startHalfOpen
      assert.ok(sent > 0)
      assert.ok(
        elapsedHalfOpen < 2_500,
        `sendOneTest001 stalled against half-open peer: ${elapsedHalfOpen}ms`
      )
      assert.equal(receivedBytes, sent)

      // 3. Verify sendOneTest001 times out promptly against a stalling peer without hanging
      const startStall = Date.now()
      await assert.rejects(
        () =>
          sendOneTest001({
            server: `tls://localhost:${stallAddr.port}`,
            ca: pki.ca,
            cert: pki.clientCert,
            key: pki.clientKey,
            timeoutSeconds: 0.15
          }),
        /timed out/i
      )
      const elapsedStall = Date.now() - startStall
      assert.ok(elapsedStall < 1_500, `sendOneTest001 timeout stalled: ${elapsedStall}ms`)
    } finally {
      for (const s of openServerSockets) s.destroy()
      for (const s of stallSockets) s.destroy()
      await new Promise<void>((resolve) => halfOpenServer.close(() => resolve()))
      await new Promise<void>((resolve) => stallServer.close(() => resolve()))
    }
  })
})
