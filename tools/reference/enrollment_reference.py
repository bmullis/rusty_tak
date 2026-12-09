#!/usr/bin/env python3
"""Capture RT-09 on disposable pinned OTS; secrets never leave the temp directory."""
import base64
import http.client
import json
import os
from pathlib import Path
import secrets
import socket
import sqlite3
import ssl
import subprocess
import tempfile
import xml.etree.ElementTree as ET
from rebuild_ots import run_round, wait_for


def verify(data, port):
    context = ssl.create_default_context(cafile=str(data / "ca/ca.pem"))
    password = json.loads((data / "credentials.json").read_text())["rustytak_https"]
    def request(method, path, body=None, password_value=None, accept="application/json"):
        conn = http.client.HTTPSConnection("localhost", port, context=context, timeout=10)
        headers = {"Accept": accept, "Content-Type": "application/octet-stream"}
        if password_value is not None:
            headers["Authorization"] = "Basic " + base64.b64encode(("rustytak_https:" + password_value).encode()).decode()
        try:
            conn.request(method, path, body, headers)
            res = conn.getresponse()
            return res.status, dict(res.getheaders()), res.read()
        finally:
            conn.close()
    def ready():
        try:
            return request("GET", "/api/health")[0] == 200
        except OSError:
            return False
    wait_for(ready, "enrollment HTTPS")
    status, headers, body = request("GET", "/Marti/api/tls/config")
    assert status == 200
    print("CONFIG", status, headers.get("Content-Type"), body.decode(), flush=True)
    subprocess.run(["openssl", "req", "-new", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=rustytak_https", "-keyout", str(data / "enroll.key"), "-out", str(data / "enroll.csr")], check=True, capture_output=True)
    csr = (data / "enroll.csr").read_text()
    raw = "".join(line for line in csr.splitlines() if not line.startswith("---"))
    path = "/Marti/api/tls/signClient/v2?clientUid=rt09-synthetic"
    for label, pw in [("missing", None), ("wrong", secrets.token_urlsafe(24))]:
        status, headers, body = request("POST", path, raw, pw)
        assert status == 401 and body == b""
        print("DENY", label, status, "empty body", flush=True)
    for index, accept in enumerate(["application/json", "application/xml", "text/plain", "*/*"]):
        target = path.replace("clientUid", "clientUID") if index == 1 else path
        status, headers, body = request("POST", target, csr if index == 1 else raw, password, accept)
        assert status == 200, (status, "sign failed")
        if accept == "application/xml":
            parsed = ET.fromstring(body)
            signed = parsed.findtext("signedCert")
            shape = [child.tag for child in parsed]
        else:
            parsed = json.loads(body)
            signed = parsed["signedCert"]
            assert parsed["ca0"] == parsed["ca1"]
            shape = sorted(parsed)
        cert = data / "enrolled.pem"
        cert.write_text("-----BEGIN CERTIFICATE-----\n" + signed + "\n-----END CERTIFICATE-----\n")
        dates = subprocess.run(["openssl", "x509", "-in", str(cert), "-noout", "-dates", "-serial"], check=True, capture_output=True, text=True).stdout.strip()
        print("ISSUE/RENEW", index, accept, status, headers.get("Content-Type"), shape, dates, flush=True)
        client = ssl.create_default_context(cafile=str(data / "ca/ca.pem"))
        client.maximum_version = ssl.TLSVersion.TLSv1_2
        client.load_cert_chain(cert, data / "enroll.key")
        with socket.create_connection(("localhost", 29089), timeout=5) as raw_socket:
            with client.wrap_socket(raw_socket, server_hostname="localhost") as tls:
                tls.sendall(b"<event uid=\"rt09-synthetic\"/>")
        print("PASS enrolled certificate CoT TLS reconnect", flush=True)
    status, headers, body = request("POST", path, "invalid", password)
    assert status == 500
    print("INVALID CSR", status, sorted(json.loads(body)), flush=True)
    with sqlite3.connect(data / "ots.db") as db:
        db.execute("UPDATE user SET active=0 WHERE username=?", ("rustytak_https",))
    status, headers, body = request("POST", path, raw, password)
    print("DISABLED USER RENEWAL", status, flush=True)
    assert status == 200  # reference gap, intentionally not reproduced by Rust
    with sqlite3.connect(data / "ots.db") as db:
        db.execute("UPDATE user SET active=1 WHERE username=?", ("rustytak_https",))


def main():
    os.umask(0o077)
    for port in (29443, 29089):
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", port))
    with tempfile.TemporaryDirectory(prefix="rustytak-rt09-") as directory:
        run_round(Path(directory), "rustytak-rt09-" + secrets.token_hex(4), 29089,
                  https_port=29443, https_verify=verify)
    print("PASS disposable enrollment credentials and logs removed", flush=True)

if __name__ == "__main__":
    main()
