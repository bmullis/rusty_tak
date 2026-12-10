#!/usr/bin/env python3
"""Build and inspect two local-only APKs. Never contacts a device or runs ADB."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import secrets
import shutil
import struct
import subprocess
import tempfile
import zipfile
import zlib

SDK_SHA = "c92139d4600f6684fcf9b640fc0fb67a6105940e9bdc2e578ae26f08f477bf56"
JAR_SHA = "d3ee41ead8bdd98a24c2a3c20d6be4498854189f8650bef207170973c478a307"
SOURCE = Path(__file__).resolve().parent


def sha(path):
    return hashlib.file_digest(open(path, "rb"), "sha256").hexdigest()


def run(*args):
    result = subprocess.run([str(a) for a in args], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    if result.returncode:
        raise RuntimeError(result.stdout.decode())
    return result.stdout.decode()


def png():
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 32, 32, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress((b"\0" + b"\x24\x68\xa0" * 32) * 32)) + chunk(b"IEND", b""))


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--sdk-zip", type=Path, required=True)
    p.add_argument("--android-sdk", type=Path, required=True)
    p.add_argument("--java-home", type=Path, required=True)
    p.add_argument("--output", type=Path, required=True, help="New directory outside Git; retains private key")
    p.add_argument("--signing-dir", type=Path, help="Reuse a previous output directory's signing subdirectory")
    args = p.parse_args()
    out = args.output.resolve()
    repo = SOURCE.parents[2]
    if out == repo or repo in out.parents:
        p.error("output must be outside this Git checkout")
    if out.exists():
        p.error("output must not exist; cached artifacts are never overwritten")
    if sha(args.sdk_zip) != SDK_SHA:
        p.error("SDK archive digest mismatch")
    os.environ["JAVA_HOME"] = str(args.java_home.resolve())
    os.environ["PATH"] = str(args.java_home / "bin") + os.pathsep + os.environ["PATH"]
    bt = args.android_sdk / "build-tools/35.0.0"
    android = args.android_sdk / "platforms/android-36/android.jar"
    pins = {str(x.relative_to(args.android_sdk)): sha(x) for x in
            [android, bt / "aapt", bt / "aapt2", bt / "zipalign", bt / "lib/d8.jar", bt / "lib/apksigner.jar",
             args.android_sdk / "platforms/android-36/source.properties", bt / "source.properties"]}
    out.mkdir(parents=True, mode=0o700)
    signing = args.signing_dir.resolve() if args.signing_dir else out / "signing"
    if args.signing_dir is None:
        signing.mkdir(mode=0o700)
        (signing / "password").write_text(secrets.token_hex(32))
        (signing / "password").chmod(0o600)
        run(args.java_home / "bin/keytool", "-genkeypair", "-keystore", signing / "fixture.p12",
            "-storetype", "PKCS12", "-alias", "rt28d", "-keyalg", "RSA", "-keysize", "3072",
            "-validity", "3650", "-dname", "CN=Rusty TAK RT-28d Synthetic Fixture",
            "-storepass:file", signing / "password")
        (signing / "fixture.p12").chmod(0o600)
    report = {"sdk_archive_sha256": SDK_SHA, "main_jar_sha256": JAR_SHA,
              "java": run(args.java_home / "bin/java", "-version"),
              "javac": run(args.java_home / "bin/javac", "-version"),
              "d8": run(bt / "d8", "--version"), "aapt": run(bt / "aapt", "version"),
              "tool_input_sha256": pins, "artifacts": {}}
    with tempfile.TemporaryDirectory(prefix="rt28d-compile-") as temp:
        work = Path(temp)
        jar = work / "main.jar"
        with zipfile.ZipFile(args.sdk_zip) as archive:
            jar.write_bytes(archive.read("ATAK-CIV-5.5.1.8-SDK/main.jar"))
        assert sha(jar) == JAR_SHA
        classes = work / "classes"
        classes.mkdir()
        run(args.java_home / "bin/javac", "--release", "8", "-classpath", f"{jar}{os.pathsep}{android}",
            "-d", classes, SOURCE / "FixturePlugin.java")
        run(bt / "d8", "--release", "--min-api", "21", "--lib", android,
            "--classpath", jar, "--output", work, classes / "org/rustytak/rt28d/FixturePlugin.class")
        assets = work / "assets"
        assets.mkdir()
        shutil.copyfile(SOURCE / "plugin.xml", assets / "plugin.xml")
        res = work / "res/drawable"
        res.mkdir(parents=True)
        (res / "icon.png").write_bytes(png())
        (res.parent / "values").mkdir()
        (res.parent / "values/strings.xml").write_text(
            '<resources><string name="description">RT28d synthetic no-op lifecycle fixture</string></resources>')
        run(bt / "aapt2", "compile", "--dir", res.parent, "-o", work / "resources.zip")
        for variant, api in [("compatible", "5.5.1"), ("incompatible", "0.0.0")]:
            package = f"org.rustytak.rt28d.{variant}"
            manifest = work / "AndroidManifest.xml"
            manifest.write_text(f'''<manifest xmlns:android="http://schemas.android.com/apk/res/android"
 package="{package}" android:versionCode="1" android:versionName="1.0">
 <uses-sdk android:minSdkVersion="21" android:targetSdkVersion="35" />
 <application android:label="RT28d {variant}" android:icon="@drawable/icon" android:allowBackup="false"
   android:hasCode="true" android:description="@string/description">
  <meta-data android:name="plugin-api" android:value="com.atakmap.app@{api}.CIV" />
  <meta-data android:name="app_desc" android:value="RT28d synthetic no-op lifecycle fixture" />
  <activity android:name="com.atakmap.app.component" android:exported="true">
   <intent-filter><action android:name="com.atakmap.app.component" /></intent-filter>
  </activity>
 </application>
</manifest>''')
            raw = work / f"{variant}-raw.apk"
            run(bt / "aapt2", "link", "--manifest", manifest, work / "resources.zip",
                "-A", assets, "-I", android, "-o", raw)
            unsigned = work / f"{variant}-unsigned.apk"
            with zipfile.ZipFile(raw) as src, zipfile.ZipFile(unsigned, "w") as dst:
                content = {n: src.read(n) for n in src.namelist()}
                content["classes.dex"] = (work / "classes.dex").read_bytes()
                for name, data in sorted(content.items()):
                    entry = zipfile.ZipInfo(name, (2020, 1, 1, 0, 0, 0))
                    entry.external_attr = 0o100644 << 16
                    dst.writestr(entry, data)
            aligned = work / f"{variant}-aligned.apk"
            run(bt / "zipalign", "-p", "4", unsigned, aligned)
            apk = out / f"rt28d-{variant}.apk"
            run(bt / "apksigner", "sign", "--ks", signing / "fixture.p12", "--ks-key-alias", "rt28d",
                "--ks-pass", f"file:{signing / 'password'}", "--v4-signing-enabled", "false", "--out", apk, aligned)
            cert = run(bt / "apksigner", "verify", "--verbose", "--print-certs", apk)
            badging = run(bt / "aapt", "dump", "badging", apk)
            xml = run(bt / "aapt", "dump", "xmltree", apk, "AndroidManifest.xml")
            run(bt / "zipalign", "-c", "4", apk)
            assert f"name='{package}'" in badging and f"com.atakmap.app@{api}.CIV" in xml
            assert "uses-permission:" not in badging
            for suffix, data in [("badging.txt", badging), ("manifest.txt", xml), ("signature.txt", cert)]:
                (out / f"{variant}-{suffix}").write_text(data)
            report["artifacts"][variant] = {"file": apk.name, "sha256": sha(apk), "size": apk.stat().st_size,
                "package": package, "plugin_api": f"com.atakmap.app@{api}.CIV", "signature": cert}
    (out / "pins.json").write_text(json.dumps(report, indent=2) + "\n")
    print(out / "pins.json")


if __name__ == "__main__":
    main()
