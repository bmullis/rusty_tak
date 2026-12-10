"""Run only a Python TLS client inside the independent official namespace."""
import datetime, json, pathlib, socket, ssl, sys, time
root = pathlib.Path('/fixture')
case = sys.argv[1]
port = int(sys.argv[2])
user = sys.argv[3]
password = (root/'user.pass').read_text()

def connect(name, wrong=False):
    ctx = ssl.create_default_context(cafile=str(root/'ca.crt'))
    ctx.load_cert_chain(str(root/(name+'.crt')), str(root/(name+'.key')))
    conn = ctx.wrap_socket(socket.create_connection(('127.0.0.1', port), timeout=5), server_hostname='localhost')
    conn.settimeout(.5)
    if port == 28089:
        pw = 'invalid-synthetic-password' if wrong else password
        conn.sendall(f'<auth><cot username="{name}" password="{pw}" uid="{name}"/></auth>'.encode())
    return conn

result = {'case': case, 'port': port, 'sender': user, 'receiver': 'recipient'}
try:
    with connect('recipient') as receiver, connect(user, case == 'invalid-password') as sender:
        time.sleep(2)
        now = datetime.datetime.now(datetime.timezone.utc)
        stamp = lambda d: d.isoformat(timespec='seconds').replace('+00:00', 'Z')
        uid = 'rt28b-'+case+'-'+str(time.time_ns())
        event = f'<event version="2.0" uid="{uid}" type="a-f-G-U-C" time="{stamp(now)}" start="{stamp(now)}" stale="{stamp(now+datetime.timedelta(minutes=5))}" how="m-g"><point lat="35" lon="-110" hae="100" ce="10" le="10"/><detail><contact callsign="RT28B"/></detail></event>'
        sender.sendall(event.encode())
        payload = b''
        deadline = time.monotonic()+8
        while time.monotonic() < deadline:
            try:
                chunk = receiver.recv(65536)
                if not chunk: break
                payload += chunk
                if uid.encode() in payload and b'</event>' in payload: break
            except socket.timeout: pass
        result.update(tls=receiver.version(), delivered=uid.encode() in payload, fixture_uid=uid, fixture_xml=event)
        if uid.encode() in payload:
            start = payload.rfind(b'<event', 0, payload.index(uid.encode()))
            end = payload.find(b'</event>', payload.index(uid.encode()))
            result['received_event'] = payload[start:end+8].decode(errors='replace')
except Exception as exc:
    result.update(delivered=False, error=type(exc).__name__)
print(json.dumps(result))
