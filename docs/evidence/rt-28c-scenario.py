#!/usr/bin/env python3
"""Synthetic loopback scenario: setup DIR, verify DIR, stop DIR. No host trust edits."""
import hashlib
import http.client
import http.server
import json
import os
from pathlib import Path
import signal
import socket
import sqlite3
import ssl
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
BIN = ROOT / 'target/debug/rusty-tak'
mode, directory = sys.argv[1:]
d = Path(directory).resolve()

def run(*args):
    return subprocess.check_output([str(a) for a in args], cwd=d, stderr=subprocess.DEVNULL).decode().strip()

def setup():
    d.mkdir(mode=0o700)
    run('openssl','req','-x509','-newkey','rsa:2048','-nodes','-keyout','ca.key','-out','ca.pem','-days','2','-subj','/CN=RT28c Synthetic CA')
    for name in ['server','sender','recipient']:
        run('openssl','req','-newkey','rsa:2048','-nodes','-keyout',name+'.key','-out',name+'.csr','-subj','/CN=RT28c '+name)
        (d/'extensions').write_text('basicConstraints=CA:FALSE\nsubjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage='+('serverAuth' if name=='server' else 'clientAuth')+'\n')
        run('openssl','x509','-req','-in',name+'.csr','-CA','ca.pem','-CAkey','ca.key','-CAcreateserial','-out',name+'.pem','-days','2','-extfile','extensions')
    for name in ['admin','viewer']:
        (d/(name+'.token')).write_text(os.urandom(32).hex())
    (d/'operators.json').write_text(json.dumps({hashlib.sha256((d/(name+'.token')).read_bytes()).hexdigest(): role for name,role in [('admin','admin'),('viewer','non-admin')]}))
    run(BIN,'device','init','--store','devices.db')
    sender=run(BIN,'device','create','--store','devices.db','--cert','sender.pem')
    run(BIN,'channel','create','--store','devices.db','--name','rescue')
    run(BIN,'channel','set','--store','devices.db','--name','rescue','--id',sender,'--mode','send')
    common=['--cert','server.pem','--key','server.key','--client-ca','ca.pem','--device-store','devices.db']
    state={}
    for name,args in [('relay',['--bind','127.0.0.1:0']+common),('admin',['admin','--bind','127.0.0.1:0']+common+['--operators','operators.json'])]:
        with open(d/(name+'.stdout'),'w') as out,open(d/(name+'.audit'),'w') as err:
            child=subprocess.Popen([str(BIN)]+args,cwd=d,stdout=out,stderr=err,start_new_session=True)
        for _ in range(100):
            line=(d/(name+'.stdout')).read_text().splitlines()
            if line: break
            time.sleep(.05)
        assert line, name+' failed startup'
        state[name]={'pid':child.pid,'port':int(line[0].rsplit(':',1)[1]),'command':[str(BIN)]+args}
    (d/'state.json').write_text(json.dumps(state,indent=2))
    print(json.dumps(state,indent=2))

def api(state, token, method, path, body=None, cert=None):
    context=ssl.create_default_context(cafile=str(d/'ca.pem'));context.verify_flags &= ~ssl.VERIFY_X509_STRICT
    if cert: context.load_cert_chain(str(d/(cert+'.pem')),str(d/(cert+'.key')))
    conn=http.client.HTTPSConnection('localhost',state['admin']['port'],context=context,timeout=5)
    headers={'Content-Type':'application/json'}
    if token: headers['Authorization']='Bearer '+(d/(token+'.token')).read_text()
    conn.request(method,path,json.dumps(body) if body else None,headers)
    response=conn.getresponse(); result=response.status,response.read().decode();conn.close();return result

def verify():
    state=json.loads((d/'state.json').read_text()); observations=[]
    for token,expected in [('viewer',403),(None,401)]:
        for method,path,body in [('GET','/admin/api/users',None),('POST','/admin/api/users',{'name':'forbidden','certificate':(d/'recipient.pem').read_text()}),('PUT','/admin/api/groups',{'name':'synthetic-recipient','group':'rescue','mode':'both'})]:
            status,_=api(state,token,method,path,body,cert='sender' if token is None else None)
            assert status==expected,(method,status)
            observations.append({'token':token or 'device certificate only','method':method,'path':path,'expected':expected,'actual':status})
    status,users=api(state,'admin','GET','/admin/api/users');assert status==200
    assert json.loads(users)[0]['name']=='synthetic-recipient','Create the local user in the browser first'
    def connect(name):
        context=ssl.create_default_context(cafile=str(d/'ca.pem'));context.verify_flags &= ~ssl.VERIFY_X509_STRICT;context.load_cert_chain(str(d/(name+'.pem')),str(d/(name+'.key')))
        conn=context.wrap_socket(socket.create_connection(('127.0.0.1',state['relay']['port']),timeout=3),server_hostname='localhost');conn.settimeout(.6);return conn
    for permission,expected in [('receive',True),('send',False),('both',True),('none',False)]:
        status,_=api(state,'admin','PUT','/admin/api/groups',{'name':'synthetic-recipient','group':'rescue','mode':permission});assert status==204
        with connect('recipient') as recipient,connect('sender') as sender:
            time.sleep(.15)
            event=('<event uid="rt28c-'+permission+'" type="a-f-G"><detail/></event>').encode()
            sender.sendall(event)
            try: actual=recipient.recv(4096)==event
            except socket.timeout: actual=False
            assert actual==expected,(permission,actual)
            observations.append({'recipient_mode':permission,'sender_mode':'send','reconnected':True,'expected_delivery':expected,'actual_delivery':actual})
    api(state,'admin','PUT','/admin/api/groups',{'name':'synthetic-recipient','group':'rescue','mode':'receive'})
    with sqlite3.connect(d/'devices.db') as db:
        snapshot={table:db.execute('SELECT * FROM '+table).fetchall() for table in ['devices','local_users','channels','memberships']}
    result={'listeners':state,'observations':observations,'snapshot':snapshot,'versions':{tool:run(tool,'--version') for tool in ['rustc','cargo']},'binary_sha256':hashlib.sha256(BIN.read_bytes()).hexdigest()}
    result['versions']['openssl']=run('openssl','version')
    (d/'results.json').write_text(json.dumps(result,indent=2));print(json.dumps(result,indent=2))

if mode=='proxy':
    state=json.loads((d/'state.json').read_text())
    class Proxy(http.server.BaseHTTPRequestHandler):
        def forward(self):
            context=ssl.create_default_context(cafile=str(d/'ca.pem'));context.verify_flags &= ~ssl.VERIFY_X509_STRICT
            conn=http.client.HTTPSConnection('localhost',state['admin']['port'],context=context,timeout=5)
            body=self.rfile.read(int(self.headers.get('Content-Length','0')))
            conn.request(self.command,self.path,body,dict(self.headers))
            response=conn.getresponse();data=response.read()
            self.send_response(response.status)
            for key,value in response.getheaders():
                if key.lower() not in ['connection','content-length']: self.send_header(key,value)
            self.send_header('Content-Length',str(len(data)));self.end_headers();self.wfile.write(data);conn.close()
        do_GET=do_POST=do_PUT=forward
    server=http.server.HTTPServer(('127.0.0.1',0),Proxy)
    (d/'proxy.json').write_text(json.dumps({'pid':os.getpid(),'port':server.server_port}))
    server.serve_forever()
elif mode=='setup': setup()
elif mode=='verify': verify()
elif mode=='stop':
    for value in json.loads((d/'state.json').read_text()).values(): os.kill(value['pid'],signal.SIGTERM)
    if (d/'proxy.json').exists(): os.kill(json.loads((d/'proxy.json').read_text())['pid'],signal.SIGTERM)
else: raise SystemExit('unknown mode')
