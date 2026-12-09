#!/usr/bin/env python3
"""Send exactly one synthetic CoT event over verified mutual TLS with PyTAK 7.6.1."""

import argparse
import asyncio
import configparser
from datetime import datetime, timedelta, timezone
from importlib.metadata import version
from pathlib import Path
import sys
from urllib.parse import urlsplit
import xml.etree.ElementTree as ET


def event_bytes():
    now = datetime.now(timezone.utc)
    stamp = lambda value: value.isoformat(timespec="milliseconds").replace("+00:00", "Z")
    event = ET.Element("event", {
        "version": "2.0", "uid": "rustytak-test-001", "type": "a-f-G-U-C",
        "how": "m-g", "time": stamp(now), "start": stamp(now),
        "stale": stamp(now + timedelta(minutes=5)),
    })
    ET.SubElement(event, "point", {
        "lat": "35.0000", "lon": "-110.0000", "hae": "0",
        "ce": "9999999", "le": "9999999",
    })
    detail = ET.SubElement(event, "detail")
    ET.SubElement(detail, "contact", {"callsign": "TEST-001"})
    ET.SubElement(detail, "remarks").text = "Synthetic local interoperability test"
    return ET.tostring(event, encoding="utf-8") + b"\n"


async def send(args):
    import pytak

    config = configparser.ConfigParser(interpolation=None)
    config["sender"] = {
        "COT_URL": args.server,
        "PYTAK_TLS_CLIENT_CAFILE": str(args.ca),
        "PYTAK_TLS_CLIENT_CERT": str(args.cert),
        "PYTAK_TLS_CLIENT_KEY": str(args.key),
        "PYTAK_TLS_DONT_VERIFY": "0",
        "PYTAK_TLS_DONT_CHECK_HOSTNAME": "0",
        "PYTAK_TLS_SERVER_EXPECTED_HOSTNAME": urlsplit(args.server).hostname,
    }
    async with asyncio.timeout(args.timeout):
        _, writer = await pytak.protocol_factory(config["sender"])
        try:
            payload = event_bytes()
            writer.write(payload)
            await writer.drain()
        finally:
            writer.close()
            await writer.wait_closed()
    print(f"Sent one TEST-001 event ({len(payload)} bytes) to {args.server}; "
          "this is a local transport write, not a recipient-delivery acknowledgement.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", help="Local test listener URL, e.g. tls://localhost:8089")
    for name in ("ca", "cert", "key"):
        parser.add_argument(f"--{name}", type=Path, required=True, help=f"{name} PEM file")
    parser.add_argument("--timeout", type=float, default=10, help="Total timeout in seconds (default: 10)")
    args = parser.parse_args()
    try:
        address = urlsplit(args.server)
        if (address.scheme != "tls" or not address.hostname or not address.port
                or address.username is not None or address.password is not None
                or address.path or address.query or address.fragment):
            raise ValueError("server must be tls://hostname:port (IPv6 uses brackets)")
        if not 0 < args.timeout < float("inf"):
            raise ValueError("timeout must be finite and positive")
        for path in (args.ca, args.cert, args.key):
            if not path.is_file():
                raise ValueError(f"PEM file not found: {path}")
        if version("pytak") != "7.6.1":
            raise ValueError("This reference sender requires pytak==7.6.1")
        asyncio.run(send(args))
    except (Exception, KeyboardInterrupt) as exc:
        # PyTAK's verification exception suggests insecure bypass flags; expose
        # its underlying verification error instead, with no bypass option.
        print(f"Send failed: {exc.__cause__ or exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
