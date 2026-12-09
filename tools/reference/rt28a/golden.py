"""Regenerate the source-derived TAK v1 fixture using only Python's stdlib.

This is an independent wire encoder, not a capture from an official server.
Run from the repository root; stdout is hex, --output writes the binary fixture.
"""
import argparse
import datetime
from pathlib import Path
import struct
import xml.etree.ElementTree as ET


def varint(number):
    output = bytearray()
    while number >= 128:
        output.append((number & 127) | 128)
        number >>= 7
    output.append(number)
    return bytes(output)


def field(number, value):
    if isinstance(value, str):
        value = value.encode()
    return varint(number * 8 + 2) + varint(len(value)) + value


def encode(xml):
    root = ET.fromstring(xml)
    point = root.find("point")
    body = b""
    for number, key in [(1, "type"), (5, "uid")]:
        body += field(number, root.attrib[key])
    for number, key in [(6, "time"), (7, "start"), (8, "stale")]:
        instant = datetime.datetime.fromisoformat(root.attrib[key])
        body += varint(number * 8) + varint(int(instant.timestamp() * 1000))
    body += field(9, root.attrib["how"])
    for number, key in [(10, "lat"), (11, "lon"), (12, "hae"), (13, "ce"), (14, "le")]:
        body += varint(number * 8 + 1) + struct.pack("<d", float(point.attrib[key]))
    detail = xml.split("<detail>")[1].split("</detail>")[0]
    body += field(15, field(1, detail))
    message = field(2, body)
    return b"\xbf" + varint(len(message)) + message


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    frame = encode(Path("tests/fixtures/rt28a-event.xml").read_text())
    print(frame.hex())
    if args.output:
        args.output.write_bytes(frame)
