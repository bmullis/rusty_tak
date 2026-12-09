#!/usr/bin/env python3
"""Temporary loopback mTLS smoke test; this is not an OTS parity test."""

import asyncio
from datetime import datetime, timezone
from pathlib import Path
import ssl
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET


def certificates(root):
    def openssl(*args):
        subprocess.run(["openssl", *args], cwd=root, check=True, capture_output=True)

    for ca in ("ca", "untrusted"):
        openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
                "-subj", f"/CN=Temporary {ca}", "-keyout", f"{ca}.key", "-out", f"{ca}.pem")
    for name, purpose in (("server", "serverAuth"), ("client", "clientAuth")):
        openssl("req", "-newkey", "rsa:2048", "-nodes", "-subj", f"/CN={name}",
                "-keyout", f"{name}.key", "-out", f"{name}.csr")
        (root / f"{name}.ext").write_text(
            f"extendedKeyUsage={purpose}\nsubjectAltName=DNS:localhost\n")
        openssl("x509", "-req", "-in", f"{name}.csr", "-CA", "ca.pem", "-CAkey",
                "ca.key", "-CAcreateserial", "-days", "1", "-extfile", f"{name}.ext",
                "-out", f"{name}.pem")


async def smoke(root):
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(root / "server.pem", root / "server.key")
    context.load_verify_locations(root / "ca.pem")
    context.verify_mode = ssl.CERT_REQUIRED
    received = []
    finished = asyncio.Event()

    async def receive(reader, writer):
        try:
            data = await reader.read()
            received.append((data, writer.get_extra_info("peercert")))
        finally:
            writer.close()
            await writer.wait_closed()
            finished.set()

    server = await asyncio.start_server(receive, "127.0.0.1", 0, ssl=context)
    port = server.sockets[0].getsockname()[1]
    async with server:
        for hostname, ca, success in (("localhost", "ca", True),
                                      ("127.0.0.1", "ca", False),
                                      ("localhost", "untrusted", False)):
            command = [sys.executable, str(Path(__file__).with_name("send_test_001.py")),
                       f"tls://{hostname}:{port}", "--ca", str(root / f"{ca}.pem"),
                       "--cert", str(root / "client.pem"), "--key", str(root / "client.key")]
            process = await asyncio.create_subprocess_exec(
                *command, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE)
            stdout, stderr = await asyncio.wait_for(process.communicate(), 15)
            assert (process.returncode == 0) == success, (stdout, stderr)
            if not success:
                assert b"CERTIFICATE_VERIFY_FAILED" in stderr, stderr
            print(f"PASS hostname={hostname}, trust={ca}, expected_success={success}")
        await asyncio.wait_for(finished.wait(), 5)
    assert len(received) == 1, received
    data, peer = received[0]
    assert peer, "receiver must authenticate a client certificate"
    event = ET.fromstring(data)
    assert event.tag == "event" and event.attrib["uid"] == "rustytak-test-001"
    assert event.find("detail/contact").attrib["callsign"] == "TEST-001"
    assert event.find("point").attrib["lat"] == "35.0000"
    assert event.find("point").attrib["lon"] == "-110.0000"
    timestamp = datetime.fromisoformat(event.attrib["time"])
    expiry = datetime.fromisoformat(event.attrib["stale"])
    assert 0 <= (datetime.now(timezone.utc) - timestamp).total_seconds() < 30
    assert (expiry - timestamp).total_seconds() == 300
    print("PASS exactly one authenticated CoT event; UID, callsign, location and fresh expiry preserved")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="rustytak-sender-smoke-") as directory:
        root = Path(directory)
        certificates(root)
        asyncio.run(smoke(root))
