#!/usr/bin/env python3
"""RT-26 synthetic CoT admission probe; run inside an isolated reference container.

This is a prerequisite check, not proof of federation or remote delivery.
Exit 2 records connection failure; exit 0 only means sendall completed.
"""
import datetime
import json
import socket
import sys


def main():
    port = int(sys.argv[1])
    now = datetime.datetime.now(datetime.timezone.utc)
    stamp = lambda value: value.isoformat(timespec="milliseconds").replace("+00:00", "Z")
    event = (
        f'<event version="2.0" uid="rt-26-synthetic-001" type="a-f-G-U-C" '
        f'how="m-g" time="{stamp(now)}" start="{stamp(now)}" '
        f'stale="{stamp(now + datetime.timedelta(minutes=2))}">'
        '<point lat="35.0" lon="-110.0" hae="0" ce="9999999" le="9999999"/>'
        '<detail><contact callsign="RT26-TEST"/></detail></event>'
    )
    result = {"endpoint": f"127.0.0.1:{port}", "event": event,
              "client": sys.version.split()[0], "remote_delivery": "not tested"}
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=2) as connection:
            connection.sendall(event.encode())
        result["admission"] = "sendall completed; receipt not verified"
        status = 0
    except OSError as error:
        result.update(admission="failed before send", error=str(error))
        status = 2
    print(json.dumps(result, indent=2))
    return status


if __name__ == "__main__":
    sys.exit(main())
