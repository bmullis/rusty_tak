#!/usr/bin/env python3
"""Replay ordinary OTS HTTPS requests before and after an isolated stack restart."""

import argparse
import hashlib
import http.client
from http.cookies import SimpleCookie
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import tempfile

from rebuild_ots import run_round, wait_for

NGINX = "nginx@sha256:a8b39bd9cf0f83869a2162827a0caf6137ddf759d50a171451b335cecc87d236"


def configure_https(root, services, port):
    # The HTTP backend has no host port. Replace caller-supplied certificate
    # headers with the certificate actually verified by the TLS terminator.
    (root / "nginx.conf").write_text('''events {}
http {
  access_log off;
  server {
    listen 8443 ssl;
    server_name localhost;
    ssl_certificate /data/ca/certs/localhost/localhost.pem;
    ssl_certificate_key /data/ca/certs/localhost/localhost.nopass.key;
    ssl_client_certificate /data/ca/ca.pem;
    ssl_verify_client optional;
    ssl_protocols TLSv1.2 TLSv1.3;
    location / {
      proxy_pass http://web:8081;
      proxy_set_header Host $http_host;
      proxy_set_header X-Forwarded-Proto https;
      proxy_set_header X-Ssl-Cert $ssl_client_escaped_cert;
    }
  }
}
''')
    services["https"] = {
        "image": NGINX,
        "ports": [f"127.0.0.1:{port}:8443"],
        "volumes": ["./nginx.conf:/etc/nginx/nginx.conf:ro", "./data/ca:/data/ca:ro"],
        "depends_on": ["web"],
    }


def verify_https(data, port):
    context = ssl.create_default_context(cafile=str(data / "ca/ca.pem"))
    # OTS appends the CA to server PEM files; fingerprint only the leaf.
    leaf = (data / "ca/certs/localhost/localhost.pem").read_text().split(
        "-----END CERTIFICATE-----", 1)[0] + "-----END CERTIFICATE-----\n"
    expected_peer = hashlib.sha256(ssl.PEM_cert_to_DER_cert(leaf)).hexdigest()
    cookies = SimpleCookie()

    def request(method, path, body=None, token=None, login=False):
        connection = http.client.HTTPSConnection("localhost", port, context=context, timeout=10)
        try:
            connection.connect()
            fingerprint = hashlib.sha256(connection.sock.getpeercert(binary_form=True)).hexdigest()
            assert fingerprint == expected_peer, "Unexpected server certificate"
            headers = {"Accept": "application/json"}
            if body is not None:
                headers["Content-Type"] = "application/json"
            if token:
                headers["Authentication-Token"] = token
            if login and cookies:
                headers["Cookie"] = "; ".join(f"{key}={value.value}" for key, value in cookies.items())
            connection.request(method, path, json.dumps(body) if body is not None else None, headers)
            response = connection.getresponse()
            if login:
                for key, value in response.getheaders():
                    if key.lower() == "set-cookie":
                        cookies.load(value)
            payload = response.read()
            return response.status, payload
        finally:
            connection.close()

    def ready():
        try:
            return request("GET", "/api/health")[0] == 200
        except (OSError, http.client.HTTPException):
            return False

    wait_for(ready, "CA/hostname-verified HTTPS health")
    credentials = json.loads((data / "credentials.json").read_text())
    status, payload = request("GET", "/api/login", login=True)
    assert status == 200, f"Login setup returned {status}"
    csrf = json.loads(payload)["response"]["csrf_token"]
    status, payload = request("POST", "/api/login?include_auth_token", {
        "username": "rustytak_https", "password": credentials["rustytak_https"],
        "csrf_token": csrf}, login=True)
    if status != 200:
        errors = json.loads(payload).get("response", {}).get("errors", [])
        raise AssertionError(f"Login returned {status}: {errors}")
    token = json.loads(payload)["response"]["user"]["authentication_token"]
    cases = json.loads(Path(__file__).with_name("https_requests.json").read_text())
    for case in cases:
        status, payload = request(case["method"], case["path"],
                                  token=token if case["authenticated"] else None)
        assert status == case["status"], f"{case['name']}: HTTP {status}"
        body = json.loads(payload)
        # Never serialize arbitrary response bodies: /api/me itself returns a token.
        projection = {key: body[key] for key in case.get("response_fields", [])}
        assert projection == case.get("response", {}), case["name"]
        print(json.dumps({"case": case["name"], "method": case["method"],
                          "path": case["path"], "status": status,
                          "response_projection": projection,
                          "server_certificate_sha256": expected_peer,
                          "verified_chain_and_hostname": "localhost"}), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=27443)
    parser.add_argument("--cot-port", type=int, default=27089)
    args = parser.parse_args()
    ports = (args.port, args.cot_port)
    if len(set(ports)) != 2 or any(p in (18089, 24089) or not 1024 <= p <= 65535 for p in ports):
        parser.error("Choose distinct nonprivileged ports, excluding 18089 and 24089")
    os.umask(0o077)
    for port in ports:
        with socket.socket() as probe:
            probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            probe.bind(("127.0.0.1", port))
    with tempfile.TemporaryDirectory(prefix="rustytak-rt07-") as directory:
        project = "rustytak-rt07-" + secrets.token_hex(4)
        print(f"Fresh disposable fixture: {project}", flush=True)
        run_round(Path(directory), project, args.cot_port, https_port=args.port)
    print("PASS disposable HTTPS credentials and logs removed", flush=True)


if __name__ == "__main__":
    main()
