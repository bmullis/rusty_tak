#!/usr/bin/env node
/**
 * Build and inspect two local-only APKs. Never contacts a device or runs ADB.
 * Port of `tools/reference/plugin-fixtures/build.py`.
 */
import assert from "node:assert/strict"
import fs from "node:fs"
import path from "node:path"
import { parseArgs } from "node:util"
import {
  REFERENCE_DIR,
  REPO_ROOT,
  TempDir,
  buildDeterministicZip,
  encodeDosDate,
  encodeDosTime,
  isInsideOrEqual,
  isMainModule,
  makeSolidPng,
  printHelpAndExit,
  randomHex,
  readZipEntries,
  runCommand,
  sha256File
} from "./lib.ts"

export const SDK_SHA = "c92139d4600f6684fcf9b640fc0fb67a6105940e9bdc2e578ae26f08f477bf56"
export const JAR_SHA = "d3ee41ead8bdd98a24c2a3c20d6be4498854189f8650bef207170973c478a307"
export const PLUGIN_FIXTURES_SOURCE = path.join(REFERENCE_DIR, "plugin-fixtures")

export function buildFixtureIconPng(): Buffer {
  return makeSolidPng(32, 32, [0x24, 0x68, 0xa0])
}

export function repackUnsignedApk(rawApkBytes: Buffer, classesDexBytes: Buffer): Buffer {
  const entries = readZipEntries(rawApkBytes)
  entries.set("classes.dex", classesDexBytes)
  const sortedNames = Array.from(entries.keys()).sort()
  const dosDate = encodeDosDate(2020, 1, 1)
  const dosTime = encodeDosTime(0, 0, 0)
  const externalAttr = (0o100644 << 16) >>> 0
  return buildDeterministicZip(
    sortedNames.map((name) => ({
      name,
      data: entries.get(name)!,
      dosDate,
      dosTime,
      externalAttr
    }))
  )
}

function runTool(cmd: string, args: readonly string[], env: NodeJS.ProcessEnv): string {
  const result = runCommand(cmd, args, { env })
  const combined = result.stdout + result.stderr
  if (result.status !== 0) {
    throw new Error(combined)
  }
  return combined
}

const USAGE = `Usage: node tools/ts/reference/plugin_fixtures_build.ts --sdk-zip <zip> --android-sdk <dir> --java-home <dir> --output <dir> [--signing-dir <dir>]

Build and inspect two local-only RT-28d APKs. Never contacts a device or runs ADB.

Options:
  --sdk-zip <path>        Pinned ATAK-CIV-5.5.1.8-SDK zip archive (required)
  --android-sdk <dir>     Android SDK directory containing build-tools/35.0.0 and platforms/android-36 (required)
  --java-home <dir>       JDK installation root (required)
  --output <dir>          New output directory outside this Git checkout (required)
  --signing-dir <dir>     Reuse a previous output directory's signing subdirectory
  -h, --help              Show this help message
`

export async function main(argv: readonly string[] = process.argv.slice(2)): Promise<number> {
  const parsed = parseArgs({
    args: [...argv],
    options: {
      "sdk-zip": { type: "string" },
      "android-sdk": { type: "string" },
      "java-home": { type: "string" },
      output: { type: "string" },
      "signing-dir": { type: "string" },
      help: { type: "boolean", short: "h", default: false }
    },
    allowPositionals: false
  })
  if (parsed.values.help) {
    return printHelpAndExit(USAGE)
  }
  if (
    !parsed.values["sdk-zip"] ||
    !parsed.values["android-sdk"] ||
    !parsed.values["java-home"] ||
    !parsed.values.output
  ) {
    process.stderr.write("Missing required options. Pass --help for usage.\n")
    return 2
  }
  const sdkZip = path.resolve(parsed.values["sdk-zip"])
  const androidSdk = path.resolve(parsed.values["android-sdk"])
  const javaHome = path.resolve(parsed.values["java-home"])
  const outDir = path.resolve(parsed.values.output)
  const signingDirArg = parsed.values["signing-dir"]
    ? path.resolve(parsed.values["signing-dir"])
    : null

  if (isInsideOrEqual(outDir, REPO_ROOT)) {
    process.stderr.write("output must be outside this Git checkout\n")
    return 2
  }
  if (fs.existsSync(outDir)) {
    process.stderr.write("output must not exist; cached artifacts are never overwritten\n")
    return 2
  }
  if (sha256File(sdkZip) !== SDK_SHA) {
    process.stderr.write("SDK archive digest mismatch\n")
    return 2
  }

  const toolEnv: NodeJS.ProcessEnv = {
    ...process.env,
    JAVA_HOME: javaHome,
    PATH: `${path.join(javaHome, "bin")}${path.delimiter}${process.env.PATH ?? ""}`
  }

  const bt = path.join(androidSdk, "build-tools", "35.0.0")
  const androidJar = path.join(androidSdk, "platforms", "android-36", "android.jar")
  const pinPaths = [
    androidJar,
    path.join(bt, "aapt"),
    path.join(bt, "aapt2"),
    path.join(bt, "zipalign"),
    path.join(bt, "lib", "d8.jar"),
    path.join(bt, "lib", "apksigner.jar"),
    path.join(androidSdk, "platforms", "android-36", "source.properties"),
    path.join(bt, "source.properties")
  ]
  const pins: Record<string, string> = {}
  for (const p of pinPaths) {
    pins[path.relative(androidSdk, p)] = sha256File(p)
  }

  fs.mkdirSync(outDir, { recursive: true, mode: 0o700 })
  const signingDir = signingDirArg ?? path.join(outDir, "signing")
  if (signingDirArg === null) {
    fs.mkdirSync(signingDir, { mode: 0o700 })
    const pwPath = path.join(signingDir, "password")
    fs.writeFileSync(pwPath, randomHex(32), { encoding: "utf8", mode: 0o600 })
    fs.chmodSync(pwPath, 0o600)
    const keystorePath = path.join(signingDir, "fixture.p12")
    runTool(
      path.join(javaHome, "bin", "keytool"),
      [
        "-genkeypair",
        "-keystore",
        keystorePath,
        "-storetype",
        "PKCS12",
        "-alias",
        "rt28d",
        "-keyalg",
        "RSA",
        "-keysize",
        "3072",
        "-validity",
        "3650",
        "-dname",
        "CN=Rusty TAK RT-28d Synthetic Fixture",
        "-storepass:file",
        pwPath
      ],
      toolEnv
    )
    fs.chmodSync(keystorePath, 0o600)
  }

  const report: {
    sdk_archive_sha256: string
    main_jar_sha256: string
    java: string
    javac: string
    d8: string
    aapt: string
    tool_input_sha256: Record<string, string>
    artifacts: Record<string, unknown>
  } = {
    sdk_archive_sha256: SDK_SHA,
    main_jar_sha256: JAR_SHA,
    java: runTool(path.join(javaHome, "bin", "java"), ["-version"], toolEnv),
    javac: runTool(path.join(javaHome, "bin", "javac"), ["-version"], toolEnv),
    d8: runTool(path.join(bt, "d8"), ["--version"], toolEnv),
    aapt: runTool(path.join(bt, "aapt"), ["version"], toolEnv),
    tool_input_sha256: pins,
    artifacts: {}
  }

  await using workDir = TempDir.create("rt28d-compile-")
  const jarPath = workDir.join("main.jar")
  const sdkEntries = readZipEntries(fs.readFileSync(sdkZip))
  const mainJarBytes = sdkEntries.get("ATAK-CIV-5.5.1.8-SDK/main.jar")
  assert.ok(mainJarBytes !== undefined, "Missing ATAK-CIV-5.5.1.8-SDK/main.jar in SDK archive")
  fs.writeFileSync(jarPath, mainJarBytes)
  assert.equal(sha256File(jarPath), JAR_SHA)

  const classesDir = workDir.join("classes")
  fs.mkdirSync(classesDir)
  runTool(
    path.join(javaHome, "bin", "javac"),
    [
      "--release",
      "8",
      "-classpath",
      `${jarPath}${path.delimiter}${androidJar}`,
      "-d",
      classesDir,
      path.join(PLUGIN_FIXTURES_SOURCE, "FixturePlugin.java")
    ],
    toolEnv
  )
  runTool(
    path.join(bt, "d8"),
    [
      "--release",
      "--min-api",
      "21",
      "--lib",
      androidJar,
      "--classpath",
      jarPath,
      "--output",
      workDir.path,
      path.join(classesDir, "org", "rustytak", "rt28d", "FixturePlugin.class")
    ],
    toolEnv
  )

  const assetsDir = workDir.join("assets")
  fs.mkdirSync(assetsDir)
  fs.copyFileSync(path.join(PLUGIN_FIXTURES_SOURCE, "plugin.xml"), path.join(assetsDir, "plugin.xml"))

  const resDir = workDir.join("res")
  fs.mkdirSync(path.join(resDir, "drawable"), { recursive: true })
  fs.writeFileSync(path.join(resDir, "drawable", "icon.png"), buildFixtureIconPng())
  fs.mkdirSync(path.join(resDir, "values"), { recursive: true })
  fs.writeFileSync(
    path.join(resDir, "values", "strings.xml"),
    '<resources><string name="description">RT28d synthetic no-op lifecycle fixture</string></resources>',
    "utf8"
  )
  runTool(
    path.join(bt, "aapt2"),
    ["compile", "--dir", resDir, "-o", workDir.join("resources.zip")],
    toolEnv
  )

  const classesDexBytes = fs.readFileSync(workDir.join("classes.dex"))
  for (const [variant, api] of [
    ["compatible", "5.5.1"],
    ["incompatible", "0.0.0"]
  ] as const) {
    const pkg = `org.rustytak.rt28d.${variant}`
    const manifestPath = workDir.join("AndroidManifest.xml")
    fs.writeFileSync(
      manifestPath,
      `<manifest xmlns:android="http://schemas.android.com/apk/res/android"
 package="${pkg}" android:versionCode="1" android:versionName="1.0">
 <uses-sdk android:minSdkVersion="21" android:targetSdkVersion="35" />
 <application android:label="RT28d ${variant}" android:icon="@drawable/icon" android:allowBackup="false"
   android:hasCode="true" android:description="@string/description">
  <meta-data android:name="plugin-api" android:value="com.atakmap.app@${api}.CIV" />
  <meta-data android:name="app_desc" android:value="RT28d synthetic no-op lifecycle fixture" />
  <activity android:name="com.atakmap.app.component" android:exported="true">
   <intent-filter><action android:name="com.atakmap.app.component" /></intent-filter>
  </activity>
 </application>
</manifest>`,
      "utf8"
    )
    const rawApk = workDir.join(`${variant}-raw.apk`)
    runTool(
      path.join(bt, "aapt2"),
      [
        "link",
        "--manifest",
        manifestPath,
        workDir.join("resources.zip"),
        "-A",
        assetsDir,
        "-I",
        androidJar,
        "-o",
        rawApk
      ],
      toolEnv
    )
    const unsignedApk = workDir.join(`${variant}-unsigned.apk`)
    fs.writeFileSync(unsignedApk, repackUnsignedApk(fs.readFileSync(rawApk), classesDexBytes))

    const alignedApk = workDir.join(`${variant}-aligned.apk`)
    runTool(path.join(bt, "zipalign"), ["-p", "4", unsignedApk, alignedApk], toolEnv)

    const apkPath = path.join(outDir, `rt28d-${variant}.apk`)
    runTool(
      path.join(bt, "apksigner"),
      [
        "sign",
        "--ks",
        path.join(signingDir, "fixture.p12"),
        "--ks-key-alias",
        "rt28d",
        "--ks-pass",
        `file:${path.join(signingDir, "password")}`,
        "--v4-signing-enabled",
        "false",
        "--out",
        apkPath,
        alignedApk
      ],
      toolEnv
    )
    const cert = runTool(
      path.join(bt, "apksigner"),
      ["verify", "--verbose", "--print-certs", apkPath],
      toolEnv
    )
    const badging = runTool(path.join(bt, "aapt"), ["dump", "badging", apkPath], toolEnv)
    const xml = runTool(
      path.join(bt, "aapt"),
      ["dump", "xmltree", apkPath, "AndroidManifest.xml"],
      toolEnv
    )
    runTool(path.join(bt, "zipalign"), ["-c", "4", apkPath], toolEnv)
    assert.ok(badging.includes(`name='${pkg}'`) && xml.includes(`com.atakmap.app@${api}.CIV`))
    assert.ok(!badging.includes("uses-permission:"))

    fs.writeFileSync(path.join(outDir, `${variant}-badging.txt`), badging, "utf8")
    fs.writeFileSync(path.join(outDir, `${variant}-manifest.txt`), xml, "utf8")
    fs.writeFileSync(path.join(outDir, `${variant}-signature.txt`), cert, "utf8")
    report.artifacts[variant] = {
      file: path.basename(apkPath),
      sha256: sha256File(apkPath),
      size: fs.statSync(apkPath).size,
      package: pkg,
      plugin_api: `com.atakmap.app@${api}.CIV`,
      signature: cert
    }
  }

  const pinsPath = path.join(outDir, "pins.json")
  fs.writeFileSync(pinsPath, `${JSON.stringify(report, null, 2)}\n`, "utf8")
  console.log(pinsPath)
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
