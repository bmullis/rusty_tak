"""Capture verified TLS and the two federation event RPCs without event injection."""
import sys
sys.path.insert(0, '/tmp/rt27a-proto')
from pathlib import Path
import grpc
import fig_pb2 as p
import fig_pb2_grpc as rpc
import ssl
import socket
import json
import queue
import time
import subprocess

base = Path('/tmp/rt27a-official-runtime')
secret = dict(line.split('=', 1) for line in (base/'runtime.env').read_text().splitlines())['PASS']
cert = base/'rusty/certs/files/rt27a-rusty.pem'
key = base/'rusty/certs/files/rt27a-rusty.key'
ca = base/'official/certs/files/ca.pem'
ctx = ssl.create_default_context(cafile=str(ca))
ctx.load_cert_chain(cert, key, secret)
ctx.set_alpn_protocols(['h2'])
result = {}
with ctx.wrap_socket(socket.create_connection(('127.0.0.1',29001), timeout=10), server_hostname='rt27a-official') as tls:
    result['tls'] = {'version': tls.version(), 'alpn': tls.selected_alpn_protocol(), 'cipher': tls.cipher()[0]}
# Decrypt only in memory for grpc; never emit private key material.
private = subprocess.check_output(['openssl','pkey','-in',str(key),'-passin','stdin'], input=secret.encode())
credentials = grpc.ssl_channel_credentials(ca.read_bytes(), private, cert.read_bytes())
with grpc.secure_channel('127.0.0.1:29001', credentials, options=[('grpc.ssl_target_name_override','rt27a-official'), ('grpc.max_receive_message_length', 65536)]) as channel:
    grpc.channel_ready_future(channel).result(timeout=10)
    stub = rpc.FederatedChannelStub(channel)
    subscription = p.Subscription(identity=p.Identity(name='rt27a-rusty',uid='rt27a-rusty',serverId='rt27a-rusty-server',type=3), version=p.TakServerVersion(major=5,minor=7))
    incoming = stub.ClientEventStream(subscription, timeout=10)
    outgoing_queue = queue.Queue()
    def events():
        while True:
            event = outgoing_queue.get()
            if event is None: return
            yield event
    outgoing = stub.ServerEventStream.future(events(), timeout=10)
    time.sleep(2)
    try:
        result['health'] = stub.HealthCheck(p.ClientHealth(status=1),timeout=5).status
    except grpc.RpcError as e:
        result['health_error'] = {'code':str(e.code()), 'details':e.details()}
    result['client_stream_active'] = incoming.is_active()
    result['server_stream_active'] = outgoing.running()
    incoming.cancel()
    outgoing.cancel()
    outgoing_queue.put(None)
print(json.dumps(result, indent=2))
