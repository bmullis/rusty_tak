"""Probe the pinned reference heartbeat; RT06_CA_DIR contains private QA material."""
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import socket
import ssl
import sys
import xml.etree.ElementTree as ET

ca = Path(os.environ["RT06_CA_DIR"])
context = ssl.create_default_context(cafile=str(ca / "ca.pem"))
context.load_cert_chain(
    ca / "certs/rustytak-sender/rustytak-sender.pem",
    ca / "certs/rustytak-sender/rustytak-sender.nopass.key",
)
now = datetime.now(timezone.utc)
stamp = lambda t: t.isoformat(timespec="milliseconds").replace("+00:00", "Z")
event = ET.Element("event", {
    "version": "2.0", "uid": "rustytak-rt06a-ping", "type": "t-x-c-t",
    "how": "m-g", "time": stamp(now), "start": stamp(now),
    "stale": stamp(now + timedelta(seconds=30)),
})
ET.SubElement(event, "point", {"lat": "0", "lon": "0", "hae": "0", "ce": "9999999", "le": "9999999"})
ET.SubElement(event, "detail")
payload = ET.tostring(event)
with socket.create_connection(("127.0.0.1", int(sys.argv[1])), timeout=3) as raw:
    with context.wrap_socket(raw, server_hostname="localhost") as tls:
        tls.sendall(payload)
        received = b""
        while b"</event>" not in received:
            chunk = tls.recv(4096)
            received += chunk
            if not chunk or len(received) > 1024 * 1024:
                raise RuntimeError("No bounded heartbeat response")
        reply = ET.fromstring(received)
        assert reply.get("type") == "t-x-c-t"
        assert reply.get("uid") == event.get("uid")
        print(json.dumps({"port": int(sys.argv[1]), "tls": tls.version(),
                          "sent": payload.decode(), "received": received.decode()}, indent=2))
