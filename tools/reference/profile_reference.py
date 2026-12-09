#!/usr/bin/env python3
"""Disposable RT-14 profile observation; never prints secret-bearing ZIPs."""
import http.client
import io
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import ssl
import tempfile
import xml.etree.ElementTree as ET
import zipfile

import https_reference
from rebuild_ots import run_round, wait_for


def verify(data, port):
    def request(identity, path):
        context = ssl.create_default_context(cafile=str(data / "ca/ca.pem"))
        if identity:
            base = data / f"ca/certs/{identity}/{identity}"
            context.load_cert_chain(str(base) + ".pem", str(base) + ".nopass.key")
        conn = http.client.HTTPSConnection("localhost", port, context=context, timeout=10)
        try:
            conn.request("GET", path, headers={"Accept": "application/zip"})
            response = conn.getresponse()
            body = response.read()
            return response.status, response.getheader("Content-Type"), body
        finally:
            conn.close()

    def ready():
        try:
            return request(None, "/api/health")[0] == 200
        except OSError:
            return False
    wait_for(ready, "profile HTTPS")
    def mutate(sql, values):
        code = "import sqlite3; db=sqlite3.connect(\"/data/ots.db\"); db.execute(" + repr(sql) + ", " + repr(values) + "); db.commit(); db.close()"
        subprocess.run(["docker", "compose", "-p", project, "-f", str(data.parent / "compose.json"), "exec", "-T", "web", "python", "-c", code], check=True, capture_output=True)
    key = "rustytakSyntheticProfile"
    def put(value):
        mutate("INSERT OR REPLACE INTO device_profiles VALUES (?, ?, ?, 0, 1, NULL, 1, datetime('now'))",
                   (key, value, "class java.lang.String"))
    def capture(label, identity, path, expected):
        status, content_type, body = request(identity, path)
        projection = None
        if status == 200:
            archive = zipfile.ZipFile(io.BytesIO(body))
            prefs = ET.fromstring(archive.read("5c2bfcae3d98c9f4d262172df99ebac5/preference.pref"))
            projection = [e.text for e in prefs.iter("entry") if e.get("key") == key]
            assert projection == expected, (label, projection)
        assert status == 200, (label, status)
        print(json.dumps(dict(case=label, identity=identity, method="GET", path=path,
                              status=status, content_type=content_type, synthetic_values=projection,
                              archive_entries=archive.namelist())), flush=True)
    path = "/Marti/api/device/profile/connection?syncSecago=0"
    if getattr(verify, "restarted", False):
        capture("persisted-after-restart", "rustytak-sender", path, ["alpha"])
    put("alpha")
    capture("assigned", "rustytak-sender", path, ["alpha"])
    capture("other-identity-guessed-name", "rustytak-recipient", path + "&name=" + key, ["alpha"])
    capture("no-certificate", None, path, ["alpha"])
    put("beta")
    capture("replaced", "rustytak-sender", path, ["beta"])
    mutate("DELETE FROM device_profiles WHERE preference_key=?", (key,))
    capture("removed", "rustytak-sender", "/api/connection?syncSecago=0", [])
    put("alpha")
    verify.restarted = True


if __name__ == "__main__":
    os.umask(0o077)
    for port in (31443, 31489):
        with socket.socket() as probe:
            probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            probe.bind(("127.0.0.1", port))
    https_reference.verify_https = verify
    with tempfile.TemporaryDirectory(prefix="rustytak-rt14-") as directory:
        project = "rustytak-rt14-" + secrets.token_hex(4)
        run_round(Path(directory), project, 31489, https_port=31443)
    print("PASS profile observation and cleanup")
