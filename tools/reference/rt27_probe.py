#!/usr/bin/env python3
"""Isolated compiled Rust peer acceptance. Generates and removes all credentials.

Run after cargo build --locked: python3 tools/reference/rt27_probe.py target/debug/rusty-tak
Requires Python 3 and OpenSSL. No official wire compatibility assertion.
"""
import collections
import hashlib
import json
import pathlib
import signal
import socket
import ssl
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET


BIN = str(pathlib.Path(sys.argv[1]).resolve())
RESULT = {"transport": "experimental Rust XML mTLS, not official federation v2", "cases": {}}


def run(*args):
    return subprocess.run(args, check=True, capture_output=True, text=True).stdout.strip()


def event(uid, lat=35):
    return (f'<event version="2.0" uid="{uid}" type="a-f-G-U-C" time="2026-12-09T00:00:00Z" '
            f'start="2026-12-09T00:00:00Z" stale="2026-12-10T00:00:00Z" how="m-g">'
            f'<point lat="{lat}" lon="-110" hae="1" ce="1" le="1"/>'
            '<detail><rt27 unknown="preserved"/></detail></event>').encode()


class Probe:
    def __init__(self, root):
        self.root = pathlib.Path(root)
        self.processes = {}
        self.sockets = []
        self.logs = []
        self.ports = {}
        for name in ["a", "b", "af", "bf"]:
            with socket.socket() as s:
                s.bind(("127.0.0.1", 0))
                self.ports[name] = s.getsockname()[1]
        self.root.joinpath("ca.conf").write_text("[req]\ndistinguished_name=dn\nx509_extensions=ca\n[dn]\n[ca]\nbasicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign,cRLSign\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid:always\n")
        for ca in ["ca", "foreign"]:
            run("openssl", "req", "-x509", "-newkey", "rsa:2048",
                "-nodes", "-keyout", self.path(ca + ".key"), "-out", self.path(ca + ".pem"),
                "-days", "2", "-subj", "/CN=rt27-" + ca, "-config", self.path("ca.conf"))
        self.ids = {}
        for name in ["a", "b", "sender", "receiver", "outsider", "foreign-leaf"]:
            ca = "foreign" if name == "foreign-leaf" else "ca"
            run("openssl", "req", "-new", "-newkey", "rsa:2048",
                "-nodes", "-keyout", self.path(name + ".key"), "-out", self.path(name + ".csr"),
                "-subj", "/CN=rt27-" + name)
            self.root.joinpath("extensions").write_text(
                "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\n"
                "extendedKeyUsage=serverAuth,clientAuth\nsubjectAltName=DNS:localhost\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid,issuer\n")
            run("openssl", "x509", "-req", "-in", self.path(name + ".csr"), "-CA", self.path(ca + ".pem"),
                "-CAkey", self.path(ca + ".key"), "-CAcreateserial", "-out", self.path(name + ".pem"),
                "-days", "2", "-extfile", self.path("extensions"))
            run("openssl", "pkcs8", "-topk8", "-nocrypt", "-in", self.path(name + ".key"), "-out", self.path(name + ".pk8"))
            self.root.joinpath(name + ".pk8").replace(self.root / (name + ".key"))
            der = ssl.PEM_cert_to_DER_cert(self.root.joinpath(name + ".pem").read_text())
            self.ids[name] = hashlib.sha256(der).hexdigest()
        for node in ["a", "b"]:
            self.admin(node, "device", "init")
            for name in self.ids:
                self.admin(node, "device", "create", "--cert", self.path(name + ".pem"))
            for channel in ["RT27", "OTHER"]:
                self.admin(node, "channel", "create", "--name", channel)
            for name in ["a", "b", "sender", "receiver", "outsider", "foreign-leaf"]:
                self.mode(node, name, "both")
        RESULT.update(ports=self.ports, fingerprints=self.ids, binary_sha256=hashlib.sha256(pathlib.Path(BIN).read_bytes()).hexdigest())

    def path(self, name):
        return str(self.root / name)

    def admin(self, node, kind, action, *args):
        return run(BIN, kind, action, "--store", self.path(node + ".db"), *args)

    def mode(self, node, name, mode, channel="RT27"):
        self.admin(node, "channel", "set", "--name", channel, "--id", self.ids[name], "--mode", mode)

    def start(self, node, connect=False, peer=None, hostname="localhost"):
        remote = "b" if node == "a" else "a"
        args = [BIN, "--bind", f'127.0.0.1:{self.ports[node]}', "--cert", self.path(node + ".pem"),
                "--key", self.path(node + ".key"), "--client-ca", self.path("ca.pem"),
                "--device-store", self.path(node + ".db"),
                "--federation-bind", f'127.0.0.1:{self.ports[node + "f"]}',
                "--federation-cert", self.path(node + ".pem"), "--federation-key", self.path(node + ".key"),
                "--federation-ca", self.path("ca.pem"), "--federation-peer", self.ids[peer or remote],
                "--federation-channel", "RT27", "--federation-hostname", hostname]
        if connect:
            args += ["--federation-connect", f'127.0.0.1:{self.ports[remote + "f"]}']
        log = open(self.path(f'{node}-{len(self.logs)}.log'), "w+")
        self.logs.append(log)
        self.processes[node] = subprocess.Popen(args, stdout=log, stderr=log)
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            if self.processes[node].poll() is not None:
                log.seek(0)
                raise AssertionError(log.read())
            try:
                with socket.create_connection(("127.0.0.1", self.ports[node]), timeout=.2):
                    break
            except OSError:
                time.sleep(.025)
        else:
            raise AssertionError("server readiness timeout")
        time.sleep(.35)

    def stop(self, node):
        process = self.processes.pop(node)
        process.send_signal(signal.SIGTERM)
        process.wait(timeout=12)
        if process.returncode != 0:
            RESULT.setdefault("unclean_shutdown", []).append({node: process.returncode})

    def client(self, port, name, hostname="localhost"):
        context = ssl.create_default_context(cafile=self.path("ca.pem"))
        if name:
            context.load_cert_chain(self.path(name + ".pem"), self.path(name + ".key"))
        stream = context.wrap_socket(socket.create_connection(("127.0.0.1", self.ports[port]), timeout=2), server_hostname=hostname)
        stream.settimeout(.1)
        self.sockets.append(stream)
        time.sleep(.1)
        return stream

    def collect(self, receiver, seconds=1):
        end = time.monotonic() + seconds
        data = b""
        while time.monotonic() < end:
            try:
                chunk = receiver.recv(65536)
                assert chunk, "recipient disconnected"
                data += chunk
            except socket.timeout:
                pass
        events = ET.fromstring(b"<events>" + data + b"</events>")
        return list(events)

    def check(self, label, receiver, expected, seconds=1):
        events = self.collect(receiver, seconds)
        counts = dict(collections.Counter(e.attrib["uid"] for e in events))
        RESULT["cases"][label] = {"window_seconds": seconds, "expected": expected, "received": counts}
        for e in events:
            assert e.find("detail/rt27").attrib["unknown"] == "preserved"
            assert e.find("point").attrib["lon"] == "-110"
        assert counts == expected, (label, counts, expected)

    def denied(self, label, port, name, receiver):
        rejected = False
        try:
            s = self.client(port, name)
            s.sendall(event(label))
            try:
                rejected = not s.recv(1)
            except (ssl.SSLError, ConnectionError):
                rejected = True
        except (ssl.SSLError, ConnectionError):
            rejected = True
        assert rejected, label + " transport must close"
        self.check(label, receiver, {})

    def close(self):
        for s in self.sockets:
            s.close()
        for node in list(self.processes):
            self.stop(node)
        for log in self.logs:
            log.seek(0)
            lines = log.read().splitlines()
            RESULT.setdefault("final_monitor", []).extend(x for x in lines[-4:] if x.startswith("monitor_v1"))
            log.close()


with tempfile.TemporaryDirectory(prefix="rt27-") as root:
    p = Probe(root)
    try:
        p.start("b")
        p.start("a", connect=True)
        sender = p.client("a", "sender")
        receiver = p.client("b", "receiver")
        sender.sendall(event("authorized"))
        p.check("authorized", receiver, {"authorized": 1})
        # The frame is split and coalesced; repeated UIDs must preserve updates.
        data = event("updated", 36) + event("updated", 37)
        sender.sendall(data[:19])
        sender.sendall(data[19:])
        p.check("fragmented_and_updated", receiver, {"updated": 2})
        p.mode("a", "b", "send")
        sender.sendall(event("export-denied"))
        p.check("export_denied", receiver, {})
        p.mode("a", "b", "both")
        p.mode("b", "a", "receive")
        sender.sendall(event("import-denied"))
        p.check("import_denied", receiver, {})
        # A common OTHER channel must not circumvent RT27 scope.
        for node, names in [("a", ["sender", "b"]), ("b", ["a", "receiver"])]:
            for name in names:
                p.mode(node, name, "both", "OTHER")
        sender.sendall(event("other-denied"))
        p.check("out_of_scope_common_channel", receiver, {})
        p.mode("b", "a", "both")
        sender.sendall(event("restored"))
        p.check("restored", receiver, {"restored": 1})
        p.denied("foreign_ca", "bf", "foreign-leaf", receiver)
        p.denied("same_ca_unconfigured", "bf", "outsider", receiver)
        p.denied("anonymous", "bf", None, receiver)
        p.denied("peer_on_client_ingress", "b", "a", receiver)
        # Actual reciprocal TLS connection using B identity while A->B is active.
        p.denied("reciprocal_link", "af", "b", receiver)
        sender.sendall(event("cycle-bounded"))
        p.check("after_reciprocal_attempt", receiver, {"cycle-bounded": 1}, 3)
        local_receiver = p.client("a", "receiver")
        reverse = p.client("b", "sender")
        reverse.sendall(event("reverse"))
        p.check("reverse_on_same_transport", local_receiver, {"reverse": 1})
        p.check("reverse_local", receiver, {"reverse": 1})
        # Keep B recipient continuous while A restarts without its outgoing link.
        sender.sendall(event("before"))
        p.check("before_disconnect", receiver, {"before": 1})
        p.stop("a")
        p.start("a")
        peer = p.client("bf", "a")
        peer.sendall(b"<event uid=\"heartbeat\" type=\"t-x-c-t\"/>")
        p.check("peer_heartbeat_not_echoed", peer, {})
        p.check("peer_heartbeat_not_relayed", receiver, {})
        peer.close()
        time.sleep(.1)
        sender = p.client("a", "sender")
        sender.sendall(event("offline"))
        p.check("disconnected", receiver, {})
        p.stop("a")
        p.start("a", connect=True)
        sender = p.client("a", "sender")
        sender.sendall(event("after"))
        p.check("reconnected_no_replay", receiver, {"after": 1}, 3)
        # Force an automatic retry with the target temporarily absent.
        p.stop("b")
        time.sleep(1.2)
        p.start("b")
        time.sleep(1.3)
        receiver = p.client("b", "receiver")
        sender.sendall(event("automatic-retry"))
        p.check("automatic_retry", receiver, {"automatic-retry": 1})
        # Outbound certificate pin and hostname failures, bracketed by success.
        p.stop("a")
        p.start("a", connect=True, peer="outsider")
        sender = p.client("a", "sender")
        sender.sendall(event("wrong-pin"))
        p.check("outbound_wrong_pin", receiver, {})
        p.stop("a")
        p.start("a", connect=True, hostname="wrong.invalid")
        sender = p.client("a", "sender")
        sender.sendall(event("wrong-host"))
        p.check("outbound_wrong_hostname", receiver, {})
        p.stop("a")
        p.start("a", connect=True)
        sender = p.client("a", "sender")
        sender.sendall(event("final-control"))
        p.check("final_control", receiver, {"final-control": 1})
        p.stop("b")
        p.start("b", connect=True)
        time.sleep(1.5)
        receiver = p.client("b", "receiver")
        sender.sendall(event("two-connectors"))
        p.check("two_rust_reciprocal_connectors", receiver, {"two-connectors": 1}, 3)
        p.admin("b", "device", "disable", "--id", p.ids["a"])
        time.sleep(.3)
        sender.sendall(event("disabled-peer"))
        p.check("disabled_peer", receiver, {})
    finally:
        p.close()
        print(json.dumps(RESULT, indent=2))
