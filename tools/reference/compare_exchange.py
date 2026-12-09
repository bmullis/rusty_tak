#!/usr/bin/env python3
"""RT-05: disposable OTS/Rusty TAK exchange; requires pinned PyTAK and Docker."""

import argparse
import asyncio
import configparser
from datetime import datetime, timezone
import hashlib
from importlib.metadata import version
import json
import os
from pathlib import Path
import platform
import secrets
import socket
import ssl
import subprocess
import tempfile
import time
import xml.etree.ElementTree as ET

from rebuild_ots import OTS, RABBIT, run_round
from send_test_001 import event_bytes

REPO = Path(__file__).resolve().parents[2]


def fixture(sequence):
    event = ET.fromstring(event_bytes())
    event.find("detail/remarks").text = f"RT05 sequence {sequence}"
    return ET.tostring(event) + b"\n"


class Recipient:
    def __init__(self, reader, writer):
        self.reader, self.writer = reader, writer
        self.buffer = b""

    async def collect(self, seconds):
        events = []
        deadline = asyncio.get_running_loop().time() + seconds
        while True:
            while b"</event>" in self.buffer:
                end = self.buffer.index(b"</event>") + len(b"</event>")
                frame, self.buffer = self.buffer[:end].strip(), self.buffer[end:]
                # Retain complete server events, including any control events.
                events.append(frame.decode())
            remaining = deadline - asyncio.get_running_loop().time()
            if remaining <= 0:
                return events
            try:
                data = await asyncio.wait_for(self.reader.read(65536), remaining)
            except TimeoutError:
                return events
            if not data:
                raise RuntimeError("Peer closed during observation")
            self.buffer += data
            if len(self.buffer) > 1024 * 1024:
                raise RuntimeError("Recipient frame exceeds 1 MiB")

    async def close(self):
        self.writer.close()
        await self.writer.wait_closed()


async def connect(ca, port, name, pytak_sender=False):
    cert = ca / f"certs/{name}/{name}.pem"
    key = ca / f"certs/{name}/{name}.nopass.key"
    if pytak_sender:
        import pytak
        config = configparser.ConfigParser(interpolation=None)
        config["sender"] = {
            "COT_URL": f"tls://localhost:{port}",
            "PYTAK_TLS_CLIENT_CAFILE": str(ca / "ca.pem"),
            "PYTAK_TLS_CLIENT_CERT": str(cert),
            "PYTAK_TLS_CLIENT_KEY": str(key),
            "PYTAK_TLS_DONT_VERIFY": "0",
            "PYTAK_TLS_DONT_CHECK_HOSTNAME": "0",
            "PYTAK_TLS_SERVER_EXPECTED_HOSTNAME": "localhost",
        }
        reader, writer = await pytak.protocol_factory(config["sender"])
    else:
        context = ssl.create_default_context(cafile=str(ca / "ca.pem"))
        context.load_cert_chain(cert, key)
        reader, writer = await asyncio.open_connection(
            "127.0.0.1", port, ssl=context, server_hostname="localhost")
    return Recipient(reader, writer)


async def exchange(ca, port, fixtures):
    sender = await connect(ca, port, "rustytak-sender", True)
    recipient = await connect(ca, port, "rustytak-recipient")
    result = {"tls": sender.writer.get_extra_info("ssl_object").version(),
              "recipient_tls": recipient.writer.get_extra_info("ssl_object").version()}

    async def barrier():
        # Recipient-to-sender receipt proves routing membership, not just TLS.
        probe = ET.fromstring(fixtures[0])
        probe.set("uid", "rt05-recipient-ready")
        probe.find("detail/contact").set("callsign", "RT05-READY")
        ET.SubElement(probe.find("detail"), "takv", {
            "device": "script", "platform": "RT05", "os": "Python", "version": "1"})
        result["recipient_announcement"] = ET.tostring(probe).decode()
        for _ in range(10):
            recipient.writer.write(ET.tostring(probe) + b"\n")
            await recipient.writer.drain()
            observed = await sender.collect(0.5)
            if any(ET.fromstring(frame).get("uid") == "rt05-recipient-ready"
                   for frame in observed):
                return
        raise RuntimeError("Recipient routing readiness was not observed")

    try:
        # Record the unannounced baseline before satisfying OTS EUD registration.
        probe = ET.fromstring(fixtures[0])
        probe.set("uid", "rt05-recipient-ready")
        result["unannounced_probe"] = ET.tostring(probe).decode()
        recipient.writer.write(ET.tostring(probe) + b"\n")
        await recipient.writer.drain()
        result["unannounced_sender_received"] = await sender.collect(1)
        sender.writer.write(fixtures[0])
        await sender.writer.drain()
        result["unannounced_recipient_received"] = await recipient.collect(1)
        announcement = ET.fromstring(fixtures[0])
        announcement.set("uid", "rt05-sender")
        announcement.find("detail/contact").set("callsign", "RT05-SENDER")
        ET.SubElement(announcement.find("detail"), "takv", {
            "device": "script", "platform": "PyTAK", "os": "Python", "version": "7.6.1"})
        result["sender_announcement"] = ET.tostring(announcement).decode()
        sender.writer.write(ET.tostring(announcement) + b"\n")
        await sender.writer.drain()
        await barrier()
        result["before_send"] = await recipient.collect(0.3)
        # Same concatenated bytes for each server; sequence lives in remarks.
        sender.writer.write(fixtures[0] + fixtures[1])
        await sender.writer.drain()
        result["ordered"] = await recipient.collect(2)
        result["sender_after_send"] = await sender.collect(0.3)
        await recipient.close()
        await asyncio.sleep(0.5)
        sender.writer.write(fixtures[2])
        await sender.writer.drain()
        await asyncio.sleep(0.5)
        recipient = await connect(ca, port, "rustytak-recipient")
        result["reconnect_before_ready"] = await recipient.collect(1)
        await barrier()
        result["reconnect_after_ready"] = await recipient.collect(0.3)
        sender.writer.write(fixtures[3])
        await sender.writer.drain()
        result["fresh_after_reconnect"] = await recipient.collect(2)
        return result
    finally:
        await recipient.close()
        await sender.close()


def summarize(result, fixtures):
    def points(frames):
        values = []
        for frame in frames:
            event = ET.fromstring(frame)
            if event.get("uid") != "rustytak-test-001":
                continue
            values.append({"uid": event.get("uid"),
                           "point": event.find("point").attrib,
                           "callsign": event.find("detail/contact").get("callsign"),
                           "remarks": event.findtext("detail/remarks")})
        return values
    expected = points([f.decode() for f in fixtures])
    ordered = points(result["ordered"])
    fresh = points(result["fresh_after_reconnect"])
    replay = points(result["reconnect_before_ready"] + result["reconnect_after_ready"])
    return {"ordered_values_match": ordered == expected[:2],
            "fresh_values_match": fresh == expected[3:],
            "replayed_marker_events": replay,
            "ordered": ordered,
            "ordered_bytes_match": [f.strip() for f in result["ordered"]
                                     if ET.fromstring(f).get("uid") == "rustytak-test-001"]
                                    == [f.decode().strip() for f in fixtures[:2]]}


async def bounded_exchange(ca, port, fixtures):
    async with asyncio.timeout(40):
        return await exchange(ca, port, fixtures)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True,
                        help="Non-secret JSON evidence (outside temporary credentials)")
    parser.add_argument("--ots-port", type=int, default=25089)
    parser.add_argument("--rust-port", type=int, default=25090)
    args = parser.parse_args()
    assert version("pytak") == "7.6.1", "Install tools/reference/requirements.txt"
    if args.ots_port == args.rust_port or any(
            not 1024 <= port <= 65535 or port == 18089
            for port in (args.ots_port, args.rust_port)):
        parser.error("Use distinct nonprivileged ports other than QA 18089")
    for port in (args.ots_port, args.rust_port):
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", port))
    subprocess.run(["cargo", "build", "--locked"], cwd=REPO, check=True)
    binary = REPO / "target/debug/rusty-tak"
    report = {"started_utc": datetime.now(timezone.utc).isoformat(),
              "git_head": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=REPO, text=True).strip(),
              "rust_binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
              "ots_image": OTS, "rabbitmq_image": RABBIT,
              "python": platform.python_version(), "pytak": version("pytak"),
              "ports": {"ots": args.ots_port, "rust": args.rust_port},
              "source_sha256": {name: hashlib.sha256(Path(__file__).with_name(name).read_bytes()).hexdigest()
                                for name in ("compare_exchange.py", "rebuild_ots.py",
                                             "provision_ots.py", "send_test_001.py")},
              "fixtures": []}
    os.umask(0o077)
    try:
        with tempfile.TemporaryDirectory(prefix="rustytak-rt05-") as directory:
            root = Path(directory)

            def exercise(data, port):
                ca = data / "ca"
                fixtures = [fixture(i) for i in range(1, 5)]
                report["fixtures"] = [f.decode() for f in fixtures]
                report["ots"] = asyncio.run(bounded_exchange(ca, port, fixtures))
                report["ots_summary"] = summarize(report["ots"], fixtures)
                print("OTS", json.dumps(report["ots_summary"]), flush=True)
                with (root / "rust.log").open("w") as log:
                    process = subprocess.Popen([
                        str(binary), "--bind", f"127.0.0.1:{args.rust_port}",
                        "--cert", str(ca / "certs/localhost/localhost.pem"),
                        "--key", str(ca / "certs/localhost/localhost.nopass.key"),
                        "--client-ca", str(ca / "ca.pem")], stdout=log, stderr=log)
                    try:
                        deadline = time.monotonic() + 10
                        while True:
                            if process.poll() is not None:
                                raise RuntimeError("Rusty TAK exited at startup")
                            try:
                                with socket.create_connection(("127.0.0.1", args.rust_port), timeout=0.2):
                                    break
                            except OSError:
                                if time.monotonic() >= deadline:
                                    raise
                                time.sleep(0.1)
                        report["rust"] = asyncio.run(bounded_exchange(ca, args.rust_port, fixtures))
                        report["rust_summary"] = summarize(report["rust"], fixtures)
                        print("Rusty TAK", json.dumps(report["rust_summary"]), flush=True)
                    finally:
                        process.terminate()
                        try:
                            process.wait(timeout=5)
                        except subprocess.TimeoutExpired:
                            process.kill()
                            process.wait()

            report["certificate_sha256"] = run_round(
                root, "rustytak-rt05-" + secrets.token_hex(4), args.ots_port, exercise=exercise)
    except Exception as error:
        report["error"] = str(error)
        raise
    finally:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(f"Evidence: {args.output}; disposable services and credentials removed", flush=True)
    if not all(report[name + "_summary"][check] for name in ("ots", "rust")
               for check in ("ordered_values_match", "fresh_values_match")):
        raise SystemExit("Delivery comparison failed; inspect retained evidence")


if __name__ == "__main__":
    main()
