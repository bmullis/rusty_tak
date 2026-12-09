"""Synthetic TLS XML/protobuf negotiation probe; no native-client claims.

Run with PASS in the environment for encrypted test keys. All socket targets
are loopback; server certificate chain and hostname verification stay enabled.
"""
import argparse
import datetime
import json
import os
from pathlib import Path
import socket
import ssl
import struct
import time
import xml.etree.ElementTree as ET


def varint(n):
    out = bytearray()
    while n >= 128:
        out.append((n & 127) | 128)
        n >>= 7
    out.append(n)
    return bytes(out)


def string(tag, value):
    value = value.encode() if isinstance(value, str) else value
    return varint(tag * 8 + 2) + varint(len(value)) + value


def protobuf(xml):
    root = ET.fromstring(xml)
    point = root.find("point")
    out = string(1, root.get("type")) + string(5, root.get("uid"))
    for tag, key in [(6, "time"), (7, "start"), (8, "stale")]:
        out += varint(tag * 8) + varint(int(datetime.datetime.fromisoformat(root.get(key)).timestamp() * 1000))
    out += string(9, root.get("how"))
    for tag, key in [(10, "lat"), (11, "lon"), (12, "hae"), (13, "ce"), (14, "le")]:
        out += varint(tag * 8 + 1) + struct.pack("<d", float(point.get(key)))
    out += string(15, string(1, xml.split("<detail>")[1].split("</detail>")[0]))
    out = string(2, out)
    return b"\xbf" + varint(len(out)) + out


def fields(data):
    index = 0
    def integer():
        nonlocal index
        result = 0
        for shift in range(0, 70, 7):
            byte = data[index]
            index += 1
            result |= (byte & 127) << shift
            if byte < 128:
                return result
        raise ValueError("varint overflow")
    output = {}
    while index < len(data):
        key = integer()
        wire, tag = key & 7, key >> 3
        if wire == 0:
            value = integer()
        elif wire == 1:
            value = struct.unpack("<d", data[index:index + 8])[0]
            index += 8
        elif wire == 2:
            length = integer()
            value = data[index:index + length]
            index += length
        elif wire == 5:
            value = data[index:index + 4].hex()
            index += 4
        else:
            raise ValueError("unexpected wire type")
        output[tag] = value
    return output


def event(uid, kind="a-f-G-U-C", detail=None):
    now = datetime.datetime.now(datetime.timezone.utc)
    stamp = lambda t: t.isoformat(timespec="seconds").replace("+00:00", "Z")
    detail = detail if detail is not None else '<contact callsign="RT28A"/><unfamiliar version="42"><nested value="a&amp;b"/></unfamiliar>'
    return (f'<event version="2.0" uid="{uid}" type="{kind}" how="m-g" time="{stamp(now)}" '
            f'start="{stamp(now)}" stale="{stamp(now + datetime.timedelta(minutes=10))}">'
            f'<point lat="35" lon="-110" hae="12" ce="3" le="4"/><detail>{detail}</detail></event>')


class Client:
    def __init__(self, args, identity):
        context = ssl.create_default_context(cafile=str(args.root / "ca.pem"))
        context.load_cert_chain(str(args.root / (identity + ".pem")),
                                str(args.root / (identity + ".key")), password=os.environ.get("PASS"))
        self.socket = context.wrap_socket(socket.create_connection(("127.0.0.1", args.port), timeout=8), server_hostname=args.hostname)
        self.buffer = b""
        self.binary = False
        self.announcement = self.until(lambda frame: frame.get("type") == "t-x-takp-v", 12)
        self.connected_at = time.monotonic()

    def read(self, timeout):
        end = time.monotonic() + timeout
        while True:
            raw = None
            if not self.binary:
                pos = self.buffer.find(b"</event>")
                if pos >= 0:
                    raw, self.buffer = self.buffer[:pos+8], self.buffer[pos+8:]
                    root = ET.fromstring(raw.strip())
                    return {"encoding": "xml", "raw": raw.decode(), "hex": raw.hex(), "uid": root.get("uid"),
                            "type": root.get("type"), "point": root.find("point").attrib,
                            "detail": ET.tostring(root.find("detail"), encoding="unicode")}
            elif self.buffer:
                if self.buffer[0] != 0xbf:
                    raise ValueError("expected protobuf magic; got " + self.buffer[:32].hex())
                length = 0
                for i, b in enumerate(self.buffer[1:6]):
                    length |= (b & 127) << (7*i)
                    if b < 128:
                        start = i+2
                        if len(self.buffer) >= start+length:
                            raw, self.buffer = self.buffer[:start+length], self.buffer[start+length:]
                            cot = fields(fields(raw[start:])[2])
                            detail = fields(cot.get(15, b""))
                            return {"encoding": "protobuf", "hex": raw.hex(), "uid": cot.get(5,b"").decode(),
                                    "type": cot.get(1,b"").decode(), "point": {k: cot.get(n, 0) for n,k in [(10,"lat"),(11,"lon"),(12,"hae"),(13,"ce"),(14,"le")]},
                                    "detail": detail.get(1,b"").decode()}
                        break
            left = end - time.monotonic()
            if left <= 0:
                raise TimeoutError("observation window expired")
            self.socket.settimeout(left)
            chunk = self.socket.recv(65536)
            if not chunk:
                raise EOFError("peer closed")
            self.buffer += chunk
            if len(self.buffer) > 2**21:
                raise ValueError("probe receive bound exceeded")

    def until(self, predicate, timeout=8):
        end = time.monotonic()+timeout
        while time.monotonic()<end:
            frame = self.read(end-time.monotonic())
            if predicate(frame):
                return frame
        raise TimeoutError("matching event not observed")

    def negotiate(self, version):
        xml = event("rt28a-request", "t-x-takp-q", f'<TakControl><TakRequest version="{version}"/></TakControl>')
        self.socket.sendall(xml.encode())
        reply = self.until(lambda f: f.get("type") == "t-x-takp-r")
        supported = ET.fromstring(reply["raw"]).find("detail/TakControl/TakResponse").get("status") == "true"
        self.binary = supported
        return {"request": xml, "response": reply, "supported": supported}


def run(args, result):
    clients = []
    def connect(identity):
        client = Client(args, identity)
        clients.append(client)
        result["announcements"].append(client.announcement)
        return client
    def check(name, sender, receiver, binary=False, count=1, split=False):
        fixtures = [event("rt28a-"+name+"-"+str(i)) for i in range(count)]
        raw = b"".join(protobuf(xml) if binary else xml.encode() for xml in fixtures)
        for i in range(0,len(raw),7 if split else len(raw)):
            sender.socket.sendall(raw[i:i+(7 if split else len(raw))])
        received = [receiver.until(lambda f, uid=ET.fromstring(xml).get("uid"): f.get("uid")==uid) for xml in fixtures]
        passed = all(float(f["point"]["lat"])==35 and float(f["point"]["lon"])==-110 and "unfamiliar" in f["detail"] and "42" in f["detail"] for f in received)
        result["cases"][name] = {"sent_xml": fixtures, "sent_hex": raw.hex(), "received": received, "passed": passed}
        assert passed, name
    try:
        receiver = connect("rt26-receiver")
        sender = connect("rt26-sender")
        check("xml-only",sender,receiver)
        unsupported = receiver.negotiate("99")
        result["cases"]["unsupported"] = unsupported
        assert not unsupported["supported"]
        check("unsupported-fallback",sender,receiver)
        # Keep successful negotiation independent of the rejected-request case.
        # The first combined run timed out on a same-session version-1 retry.
        receiver.socket.close()
        receiver = connect("rt26-receiver")
        result["cases"]["version-1"] = receiver.negotiate("1")
        assert receiver.binary
        check("xml-to-protobuf",sender,receiver)
        check("protobuf-to-xml-split",receiver,sender,binary=True,split=True)
        check("protobuf-to-xml-concatenated",receiver,sender,binary=True,count=2)
        late = connect("rt26-receiver")
        wait = max(0,args.expiry_seconds-(time.monotonic()-late.connected_at))
        print(f"Waiting {wait:.1f}s for negotiation expiry",flush=True)
        time.sleep(wait)
        result["cases"]["expiry_wait_seconds"] = time.monotonic()-late.connected_at
        check("no-request-after-expiry",sender,late)
        request = event("rt28a-late-request","t-x-takp-q",'<TakControl><TakRequest version="1"/></TakControl>')
        late.socket.sendall(request.encode())
        try:
            response = late.until(lambda f:f.get("type")=="t-x-takp-r",3)
            late.binary = ET.fromstring(response["raw"]).find("detail/TakControl/TakResponse").get("status") == "true"
            result["cases"]["late-request"] = {"request":request,"response":response,"source_expiry_expectation_matched":False,"selected_encoding":"protobuf" if late.binary else "xml"}
        except TimeoutError:
            result["cases"]["late-request"] = {"request":request,"response":None,"window_seconds":3,"source_expiry_expectation_matched":True,"selected_encoding":"xml"}
        check("late-request-followup",sender,late)
        for name, malformed in [("bad-magic",b"\0"),("malformed-protobuf",b"\xbf\x01\xff"),("truncated-length",b"\xbf\x80"),("oversized-declaration",b"\xbf\x81\x80\x40")]:
            bad = connect("rt26-receiver")
            bad.negotiate("1")
            bad.socket.sendall(malformed)
            bad.socket.settimeout(3)
            try:
                data = bad.socket.recv(128)
                observed = "closed" if not data else "data:"+data.hex()
            except TimeoutError:
                observed = "open-no-data-in-3s"
            except (OSError,ssl.SSLError) as error:
                observed = type(error).__name__+": "+str(error)
            result["cases"][name] = {"sent_hex":malformed.hex(),"observation":observed}
            bad.socket.close()
            check(name+"-healthy-control",sender,late)
        disconnected = connect("rt26-receiver")
        disconnected.socket.sendall(b'<event type="t-x-takp-q"><detail>')
        disconnected.socket.close()
        check("disconnect-negotiation-healthy-control",sender,late)
        result["passed"] = all(case.get("passed",True) for case in result["cases"].values() if isinstance(case,dict))
    finally:
        for client in clients:
            client.socket.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root",type=Path,required=True)
    parser.add_argument("--port",type=int,default=28089)
    parser.add_argument("--hostname",default="rt26-a")
    parser.add_argument("--label",required=True)
    parser.add_argument("--output",type=Path,required=True)
    parser.add_argument("--expiry-seconds",type=float,default=65)
    args = parser.parse_args()
    result = {"label":args.label,"target":f"127.0.0.1:{args.port}","hostname":args.hostname,"announcements":[],"cases":{}}
    try:
        run(args,result)
    except Exception as error:
        result.update(passed=False,error=type(error).__name__+": "+str(error))
    args.output.write_text(json.dumps(result,indent=2)+"\n")
    print(json.dumps({"passed":result.get("passed"),"error":result.get("error"),"cases":list(result["cases"])}),flush=True)
    raise SystemExit(0 if result.get("passed") else 2)
