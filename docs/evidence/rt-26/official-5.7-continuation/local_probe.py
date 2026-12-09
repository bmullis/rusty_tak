"""Local TLS admission/delivery gate; run inside the isolated network namespace."""
import datetime
import json
import os
import socket
import ssl
import time

root = '/opt/tak/certs/files/'
port = int(os.environ.get('RT26_PORT', '8089'))
hostname = os.environ.get('RT26_HOSTNAME', 'rt26-a')
now = datetime.datetime.now(datetime.timezone.utc)
stamp = lambda t: t.isoformat(timespec='seconds').replace('+00:00', 'Z')
fixture = (f'<event version="2.0" uid="rt26-readiness-001" type="a-f-G-U-C" '
           f'time="{stamp(now)}" start="{stamp(now)}" '
           f'stale="{stamp(now + datetime.timedelta(minutes=5))}" how="m-g">'
           '<point lat="35" lon="-110" hae="100" ce="10" le="10"/>'
           '<detail><contact callsign="RT26-READY"/></detail></event>')
result = {'fixture': fixture, 'target': f'127.0.0.1:{port}',
          'peer_hostname': hostname, 'federation': 'not tested'}

def connect(identity):
    ctx = ssl.create_default_context(cafile=root + 'ca.pem')
    ctx.load_cert_chain(root + identity + '.pem', root + identity + '.key',
                        password=os.environ['PASS'])
    return ctx.wrap_socket(socket.create_connection(('127.0.0.1', port), timeout=5),
                           server_hostname=hostname)

try:
    with connect('rt26-receiver') as receiver, connect('rt26-sender') as sender:
        result['tls'] = receiver.version()
        time.sleep(2)
        sender.sendall(fixture.encode())
        receiver.settimeout(1)
        data = b''
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            try:
                chunk = receiver.recv(65536)
                if not chunk:
                    break
                data += chunk
                if b'uid="rt26-readiness-001"' in data and b'</event>' in data:
                    break
            except socket.timeout:
                pass
        result['received'] = data.decode(errors='replace')
        result['passed'] = (b'uid="rt26-readiness-001"' in data
                            and b'lat="35' in data and b'lon="-110' in data)
except Exception as exc:
    result.update(passed=False, error=type(exc).__name__ + ': ' + str(exc))
print(json.dumps(result, indent=2))
raise SystemExit(0 if result['passed'] else 2)
