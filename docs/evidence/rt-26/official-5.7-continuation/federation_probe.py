"""Count one synthetic event at B after sending it to A; no writes outside loopback."""
import datetime, json, os, re, socket, ssl, sys, time
import xml.etree.ElementTree as E
uid = sys.argv[1]
window = int(sys.argv[2]) if len(sys.argv)>2 else 15
def connect(node, identity, port):
    root=f'/runtime/{node}/certs/files/'
    ctx=ssl.create_default_context(cafile=root+'ca.pem')
    ctx.load_cert_chain(root+identity+'.pem',root+identity+'.key',os.environ['PASS'])
    return ctx.wrap_socket(socket.create_connection(('127.0.0.1',port),timeout=10),server_hostname='rt26-'+node)
now=datetime.datetime.now(datetime.timezone.utc)
stamp=lambda t:t.isoformat(timespec='seconds').replace('+00:00','Z')
fixture=f'<event version="2.0" uid="{uid}" type="a-f-G-U-C" time="{stamp(now)}" start="{stamp(now)}" stale="{stamp(now+datetime.timedelta(minutes=5))}" how="m-g"><point lat="35" lon="-110" hae="100" ce="10" le="10"/><detail><contact callsign="RT26-TEST"/></detail></event>'
result={'fixture':fixture,'window_seconds':window,'direction':'A to B'}
try:
    with connect('b','rt26-receiver',18089) as rx,connect('a','rt26-sender',8089) as tx:
        time.sleep(2);tx.sendall(fixture.encode());rx.settimeout(1)
        data=b'';end=time.monotonic()+window
        while time.monotonic()<end:
            try:
                chunk=rx.recv(65536)
                if not chunk:break
                data+=chunk
            except socket.timeout:pass
        events=[]
        for xml in re.findall(rb'<event\b.*?</event>',data,re.S):
            el=E.fromstring(xml)
            if el.get('uid')==uid:
                events.append({'xml':xml.decode(),'point':el.find('point').attrib})
        result.update(count=len(events),events=events,transport_error=None)
except Exception as exc:result['transport_error']=type(exc).__name__+': '+str(exc)
print(json.dumps(result,indent=2))
raise SystemExit(2 if result.get('transport_error') else 0)
