"""Two-peer live acceptance using locally generated identities and bounded windows."""
from pathlib import Path
import collections
import datetime
import hashlib
import json
import signal
import socket
import ssl
import subprocess
import time
import xml.etree.ElementTree as E

BASE = Path('/tmp/rt27a-official-runtime')
BIN = str(Path('target/debug/rusty-tak').resolve())
SECRET = dict(line.split('=',1) for line in (BASE/'runtime.env').read_text().splitlines())['PASS']
RESULT = {'cases': {}, 'binary_sha256': hashlib.sha256(Path(BIN).read_bytes()).hexdigest()}

def path(node, name, ext='pem'):
    return BASE/node/'certs/files'/f'rt27a-{name}.{ext}'

def run(*args):
    return subprocess.check_output([str(a) for a in args], text=True).strip()

def fingerprint(cert):
    return hashlib.sha256(subprocess.check_output(['openssl','x509','-in',str(cert),'-outform','DER'])).hexdigest()

def admin(kind, action, *args):
    return run(BIN, kind, action, '--store', BASE/'rusty.db', *args)

def fixture(uid):
    now = datetime.datetime.now(datetime.timezone.utc)
    stamp = lambda t:t.isoformat(timespec='seconds').replace('+00:00','Z')
    return (f'<event version="2.0" uid="{uid}" type="a-f-G-U-C" how="m-g" time="{stamp(now)}" start="{stamp(now)}" stale="{stamp(now+datetime.timedelta(minutes=5))}">'
        '<point lat="35.125" lon="-110.25" hae="100" ce="10" le="10"/>'
        '<detail><contact callsign="RT27A"/><rt27a unfamiliar="preserved"><nested>synthetic</nested></rt27a></detail></event>').encode()

def connect(node, name):
    ctx = ssl.create_default_context(cafile=str(BASE/node/'certs/files/ca.pem'))
    ctx.load_cert_chain(path(node,name), path(node,name,'key'), SECRET)
    port = 28089 if node == 'official' else 28090
    stream = ctx.wrap_socket(socket.create_connection(('127.0.0.1',port),timeout=5),server_hostname='rt27a-'+node)
    stream.settimeout(.2)
    return stream

def collect(stream, seconds):
    data = b''
    events = []
    deadline = time.monotonic()+seconds
    while time.monotonic()<deadline:
        try:
            chunk = stream.recv(65536)
            if not chunk: raise RuntimeError('recipient disconnected')
            data += chunk
            while b'</event>' in data:
                end = data.index(b'</event>')+8
                xml, data = data[:end], data[end:]
                start = xml.find(b'<event')
                if start >= 0:
                    event = E.fromstring(xml[start:])
                    if event.get('uid','').startswith('rt27a-'):
                        events.append(event)
        except socket.timeout:
            pass
    return events

def check(label, receiver, expected, seconds=3):
    events = collect(receiver,seconds)
    counts = dict(collections.Counter(e.get('uid') for e in events))
    RESULT['cases'][label] = {'window_seconds':seconds,'expected':expected,'received':counts,
        'events':[E.tostring(e,encoding='unicode') for e in events]}
    for event in events:
        assert float(event.find('point').get('lat'))==35.125
        assert float(event.find('point').get('lon'))==-110.25
        assert event.find('detail/rt27a').get('unfamiliar')=='preserved'
    assert counts==expected,(label,counts,expected)

def start(pin=None):
    args = [BIN,'--bind','127.0.0.1:28090','--cert',str(path('rusty','rusty')),
        '--key',str(BASE/'rusty.pk8'),'--client-ca',str(BASE/'rusty/certs/files/ca.pem'),
        '--device-store',str(BASE/'rusty.db'),'--federation-bind','127.0.0.1:0',
        '--federation-cert',str(path('rusty','rusty')),'--federation-key',str(BASE/'rusty.pk8'),
        '--federation-ca',str(BASE/'official/certs/files/ca.pem'),
        '--federation-peer',pin or fingerprint(path('official','official')),
        '--federation-channel','RT27A','--federation-hostname','rt27a-official',
        '--federation-connect','127.0.0.1:29001','--federation-transport','official-v2']
    log = (BASE/('rusty-'+str(time.time_ns())+'.log')).open('w')
    process = subprocess.Popen(args,stdout=log,stderr=log)
    process.rt_log = Path(log.name)
    log.close()
    time.sleep(3)
    assert process.poll() is None
    return process

def stop(process):
    process.send_signal(signal.SIGTERM)
    process.wait(timeout=15)

if __name__=='__main__':
    process = None
    try:
        key = subprocess.check_output(['openssl','pkcs8','-topk8','-nocrypt','-in',str(path('rusty','rusty','key')),'-passin','stdin'],input=SECRET.encode())
        (BASE/'rusty.pk8').write_bytes(key)
        (BASE/'rusty.pk8').chmod(0o600)
        if not (BASE/'rusty.db').exists(): admin('device','init')
        for node,name in [('official','official'),('rusty','sender'),('rusty','receiver')]:
            # Register just the leaf: upstream PEM files include certificate chains.
            leaf = subprocess.check_output(['openssl','x509','-in',str(path(node,name))])
            leaf_path = BASE/(node+'-'+name+'-leaf.pem')
            leaf_path.write_bytes(leaf)
            try: admin('device','create','--cert',leaf_path)
            except subprocess.CalledProcessError: pass
        admin('channel','create','--name','RT27A')
        for node,name in [('official','official'),('rusty','sender'),('rusty','receiver')]:
            admin('channel','set','--name','RT27A','--id',fingerprint(path(node,name)),'--mode','both')
        process = start()
        with connect('official','receiver') as official, connect('official','sender') as official_sender, connect('rusty','receiver') as rusty, connect('rusty','sender') as rusty_sender:
            time.sleep(20)
            peer = fingerprint(path('official','official'))
            log = process.rt_log.read_text()
            opened = log.count('event=session outcome=opened actor=peer identity='+peer)
            closed = log.count('event=session outcome=closed actor=peer identity='+peer)
            RESULT['cases']['idle_health'] = {'window_seconds':20,'peer_sessions_opened':opened,'peer_sessions_closed':closed}
            assert (opened,closed)==(1,0),('idle health',opened,closed)
            rusty_sender.sendall(fixture('rt27a-rusty-to-official'))
            check('rusty_to_official',official,{'rt27a-rusty-to-official':1},5)
            official_sender.sendall(fixture('rt27a-official-to-rusty'))
            # Local sender's event also reached its local receiver.
            check('official_to_rusty',rusty,{'rt27a-rusty-to-official':1,'rt27a-official-to-rusty':1},5)
            peer = fingerprint(path('official','official'))
            admin('channel','set','--name','RT27A','--id',peer,'--mode','receive')
            official_sender.sendall(fixture('rt27a-import-denied'))
            check('import_direction_denied',rusty,{},3)
            admin('channel','set','--name','RT27A','--id',peer,'--mode','both')
            official_sender.sendall(fixture('rt27a-import-restored'))
            check('import_restored',rusty,{'rt27a-import-restored':1},3)
            # Another common channel must not authorize a crossing outside RT27A.
            admin('channel','create','--name','OTHER')
            sender_id = fingerprint(path('rusty','sender'))
            for identity in [peer,sender_id]:
                admin('channel','set','--name','OTHER','--id',identity,'--mode','both')
            admin('channel','set','--name','RT27A','--id',sender_id,'--mode','none')
            collect(official,.5) # Drain the official sender's local broadcasts.
            rusty_sender.sendall(fixture('rt27a-group-denied'))
            check('disallowed_group',official,{},3)
            admin('channel','set','--name','RT27A','--id',sender_id,'--mode','both')
            rusty_sender.sendall(fixture('rt27a-group-restored'))
            check('group_restored',official,{'rt27a-group-restored':1},3)
            # Present an actual independently issued untrusted certificate to official v2.
            ctx = ssl.create_default_context(cafile=str(BASE/'official/certs/files/ca.pem'))
            ctx.maximum_version = ssl.TLSVersion.TLSv1_2
            ctx.set_alpn_protocols(['h2'])
            ctx.load_cert_chain(path('untrusted','untrusted'),path('untrusted','untrusted','key'),SECRET)
            try:
                with ctx.wrap_socket(socket.create_connection(('127.0.0.1',29001),timeout=5),server_hostname='rt27a-official'):
                    raise AssertionError('untrusted certificate accepted')
            except ssl.SSLError as error:
                RESULT['cases']['untrusted_peer'] = {'denied':True,'error':str(error),'certificate_sha256':fingerprint(path('untrusted','untrusted'))}
            stop(process)
            process = start(pin='0'*64)
            with connect('rusty','sender') as offline_sender:
                offline_sender.sendall(fixture('rt27a-offline'))
                check('wrong_pin_and_offline',official,{},3)
            stop(process)
            process = start()
            with connect('rusty','sender') as restored_sender:
                restored_sender.sendall(fixture('rt27a-after-reconnect'))
                check('reconnect_no_offline_replay',official,{'rt27a-after-reconnect':1},15)
    except Exception as error:
        RESULT['error'] = repr(error)
        raise
    finally:
        if process and process.poll() is None: stop(process)
        Path('docs/evidence/rt-27a/probe.json').write_text(json.dumps(RESULT,indent=2)+'\n')
