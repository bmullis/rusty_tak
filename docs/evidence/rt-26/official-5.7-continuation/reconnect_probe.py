"""Operator disable/enable observation with a persistent B receiver."""
import datetime,http.client,json,os,re,socket,ssl,time,xml.etree.ElementTree as E
def context(node,identity):
    root=f'/runtime/{node}/certs/files/'
    ctx=ssl.create_default_context(cafile=root+'ca.pem')
    ctx.load_cert_chain(root+identity+'.pem',root+identity+'.key',os.environ['PASS'])
    return ctx
def connect(node,identity,port):
    return context(node,identity).wrap_socket(socket.create_connection(('127.0.0.1',port),timeout=10),server_hostname='rt26-'+node)
transitions=[]
def api(query,method='GET'):
    c=http.client.HTTPSConnection('127.0.0.1',8443,timeout=15)
    c.sock=connect('a','rt26-admin',8443)
    c.request(method,'/Marti/api/outgoingconnectionstatus/rt26-a-to-b'+query)
    r=c.getresponse();body=json.loads(r.read());c.close()
    transitions.append({'time':datetime.datetime.now(datetime.timezone.utc).isoformat(),'method':method,'query':query,'status':r.status,'body':body})
    assert r.status==200
    return body['data']
data=b'';fixtures={}
with connect('b','rt26-receiver',18089) as rx,connect('a','rt26-sender',8089) as tx:
    rx.settimeout(0.5)
    def collect(seconds):
        global data
        end=time.monotonic()+seconds
        while time.monotonic()<end:
            try:
                chunk=rx.recv(65536)
                if not chunk:raise RuntimeError('Receiver closed')
                data+=chunk
            except socket.timeout:pass
    def send(phase):
        now=datetime.datetime.now(datetime.timezone.utc)
        stamp=lambda t:t.isoformat(timespec='seconds').replace('+00:00','Z')
        uid='rt26-reconnect-'+phase
        fixture=f'<event version="2.0" uid="{uid}" type="a-f-G-U-C" time="{stamp(now)}" start="{stamp(now)}" stale="{stamp(now+datetime.timedelta(minutes=5))}" how="m-g"><point lat="35" lon="-110" hae="100" ce="10" le="10"/><detail><contact callsign="RT26-TEST"/></detail></event>'
        fixtures[phase]=fixture;tx.sendall(fixture.encode())
    collect(2);send('before');collect(5)
    api('?newStatus=false','POST')
    state=api('');assert state['connectionStatusValue']=='DISABLED',state
    send('offline');collect(5)
    api('?newStatus=true','POST')
    end=time.monotonic()+25
    while api('')['connectionStatusValue']!='CONNECTED':
        if time.monotonic()>end:raise TimeoutError('No connected state')
        collect(1)
    send('after');collect(15)
events=[]
for xml in re.findall(rb'<event\b.*?</event>',data,re.S):
    el=E.fromstring(xml)
    if (el.get('uid') or '').startswith('rt26-reconnect-'):
        events.append({'uid':el.get('uid'),'xml':xml.decode()})
print(json.dumps({'mode':'operator disable/enable, persistent receiver','fixtures':fixtures,'transitions':transitions,'counts':{p:sum(e['uid']=='rt26-reconnect-'+p for e in events) for p in fixtures},'events':events,'windows_seconds':{'before':5,'offline':5,'after':15}},indent=2))
