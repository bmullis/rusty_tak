#!/usr/bin/env python3
"""Isolated RT-11 package exchange; stdout contains synthetic data only."""
import hashlib
import http.client
import io
import json
import os
from pathlib import Path
import secrets
import ssl
import subprocess
import tempfile
import zipfile

import https_reference
from rebuild_ots import run_round, wait_for


def verify(data, port):
    def request(identity, method, path, body=None, headers=None):
        context = ssl.create_default_context(cafile=str(data / "ca/ca.pem"))
        if identity:
            base = data / f"ca/certs/{identity}/{identity}"
            context.load_cert_chain(str(base) + ".pem", str(base) + ".nopass.key")
        conn = http.client.HTTPSConnection("localhost", port, context=context, timeout=15)
        try:
            conn.request(method, path, body, headers or {})
            response = conn.getresponse()
            payload = response.read()
            result = dict(identity=identity, method=method, path=path,
                          status=response.status, content_type=response.getheader("Content-Type"),
                          content_disposition=response.getheader("Content-Disposition"))
            if payload.startswith(b"PK"):
                result.update(size=len(payload), sha256=hashlib.sha256(payload).hexdigest())
            else:
                result["body"] = payload.decode()
            return result
        finally:
            conn.close()

    def ready():
        try:
            return request(None, "GET", "/api/health")["status"] == 200
        except OSError:
            return False
    wait_for(ready, "package HTTPS")
    archive = io.BytesIO()
    with zipfile.ZipFile(archive, "w") as package:
        package.writestr(zipfile.ZipInfo("synthetic.txt", (2026, 1, 1, 0, 0, 0)), b"RT-11 synthetic package\n")
    payload = archive.getvalue()
    digest = hashlib.sha256(payload).hexdigest()
    def capture(*args, **kwargs):
        result = request(*args, **kwargs)
        print(json.dumps(result, sort_keys=True), flush=True)
        return result
    if not getattr(verify, "uploaded", False):
        boundary = "rt11-synthetic-boundary"
        body = (f'--{boundary}\r\nContent-Disposition: form-data; name="assetfile"; filename="rt11.zip"\r\nContent-Type: application/zip\r\n\r\n'.encode()
                + payload + f"\r\n--{boundary}--\r\n".encode())
        assert capture("rustytak-sender", "POST", "/Marti/sync/missionupload", body,
                       {"Content-Type": f"multipart/form-data; boundary={boundary}"})["status"] == 200
        capture("rustytak-sender", "POST", "/Marti/sync/missionupload", b"")
        verify.uploaded = True
    for identity in ("rustytak-recipient", None):
        capture(identity, "GET", "/Marti/api/sync/search?hash=" + digest)
        result = capture(identity, "GET", "/Marti/sync/content?hash=" + digest)
        assert result["status"] == 200 and result["sha256"] == digest
        capture(identity, "HEAD", "/Marti/sync/content?hash=" + digest)
        capture(identity, "GET", "/Marti/sync/content?hash=" + "0" * 64)
    capture("rustytak-sender", "PUT", f"/Marti/api/sync/metadata/{digest}/tool", b"missionpackage")
    capture("rustytak-recipient", "GET", f"/Marti/api/sync/metadata/{digest}/tool")
    capture("rustytak-recipient", "GET", "/Marti/api/sync/search?hash=" + digest)
    # Fixture-only permission administration, never direct package writes.
    sql = "DELETE FROM groups_users WHERE user_id=(SELECT id FROM user WHERE username='rustytak-recipient')"
    code = "import sqlite3; db=sqlite3.connect('/data/ots.db'); db.execute(" + repr(sql) + "); db.commit()"
    subprocess.run(["docker", "compose", "-p", project, "-f", str(data.parent / "compose.json"),
                    "exec", "-T", "web", "python", "-c", code], check=True, capture_output=True)
    print("Recipient now has no channel memberships", flush=True)
    capture("rustytak-recipient", "GET", "/Marti/api/sync/search?hash=" + digest)
    outside = capture("rustytak-recipient", "GET", "/Marti/sync/content?hash=" + digest)
    assert outside["status"] == 200 and outside["sha256"] == digest
    sql = "INSERT INTO groups_users SELECT recipient.id, gu.group_id, gu.direction, gu.enabled FROM groups_users gu JOIN user sender ON gu.user_id=sender.id JOIN user recipient ON recipient.username='rustytak-recipient' WHERE sender.username='rustytak-sender'"
    code = "import sqlite3; db=sqlite3.connect('/data/ots.db'); db.execute(" + repr(sql) + "); db.commit()"
    subprocess.run(["docker", "compose", "-p", project, "-f", str(data.parent / "compose.json"),
                    "exec", "-T", "web", "python", "-c", code], check=True, capture_output=True)
    print("Recipient channel memberships restored for restart comparison", flush=True)


if __name__ == "__main__":
    os.umask(0o077)
    https_reference.verify_https = verify
    with tempfile.TemporaryDirectory(prefix="rustytak-rt11-") as directory:
        project = "rustytak-rt11-" + secrets.token_hex(4)
        run_round(Path(directory), project, 32489, https_port=32443)
    print("PASS package observation and cleanup")
