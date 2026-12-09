#!/usr/bin/env python3
"""RT-13 pinned OTS HTTPS history/reconnect capture, synthetic content only."""
import hashlib
import http.client
import json
import os
from pathlib import Path
import secrets
import ssl
import socket
import subprocess
import tempfile
import xml.etree.ElementTree as ET
from urllib.parse import quote
import https_reference
from rebuild_ots import run_round, wait_for
from send_test_001 import event_bytes


def verify(data, port):
    # RT-07 provisioner replaces OTS's signing key with the localhost key but
    # does not refresh its public half. Repair fixture credentials, not OTS code.
    signing = data / 'ca/certs/opentakserver/opentakserver'
    subprocess.run(['openssl', 'pkey', '-in', str(signing) + '.nopass.key',
                    '-pubout', '-out', str(signing) + '.pub'], check=True, capture_output=True)
    tokens = {}

    def request(identity, method, path, body=None, headers=None):
        context = ssl.create_default_context(cafile=str(data / 'ca/ca.pem'))
        if identity:
            base = data / f'ca/certs/{identity}/{identity}'
            context.load_cert_chain(str(base) + '.pem', str(base) + '.nopass.key')
        conn = http.client.HTTPSConnection('localhost', port, context=context, timeout=15)
        headers = dict(headers or {})
        if identity in tokens:
            headers['Authorization'] = 'Bearer ' + tokens[identity]
        try:
            conn.request(method, path, body, headers)
            response = conn.getresponse()
            payload = response.read()
            if payload.startswith(b'PK'):
                payload = {'sha256': hashlib.sha256(payload).hexdigest()}
            else:
                try:
                    payload = json.loads(payload)
                except ValueError:
                    payload = payload.decode()
            return response.status, payload
        finally:
            conn.close()  # Subscriber is disconnected between every request.

    def ready():
        try:
            return request(None, 'GET', '/api/health')[0] == 200
        except OSError:
            return False
    wait_for(ready, 'mission sync HTTPS')

    def redact(value):
        if isinstance(value, dict):
            return {k: '<redacted>' if k == 'token' else redact(v) for k, v in value.items()}
        if isinstance(value, list):
            return [redact(v) for v in value]
        return value

    def capture(label, identity, method, path, body=None, headers=None, expected=200):
        status, value = request(identity, method, path, body, headers)
        print(json.dumps(dict(case=label, identity=identity, method=method, path=path,
                              request=body if isinstance(body, str) else None,
                              status=status, body=redact(value))), flush=True)
        if status != expected:
            for log in (data / 'logs').glob('*.log'):
                for line in log.read_text().splitlines():
                    if 'Failed to validate mission token:' in line:
                        print(line, flush=True)
        assert status == expected, (label, status)
        return value

    sender, reader = 'rustytak-sender', 'rustytak-recipient'
    mission = '/Marti/api/missions/RT13'
    if getattr(verify, 'restarted', False):
        joined = capture('restart-join', reader, 'PUT', mission + '/subscription?uid=rt13-reader', expected=201)
        tokens[reader] = joined['data']['token']
        capture('restart-state', reader, 'GET', mission)
        capture('restart-history', reader, 'GET', mission + '/changes')
        capture('unsubscribe', reader, 'DELETE', mission + '/subscription')
        capture('revoked-history', reader, 'GET', mission + '/changes')
        return
    sql = "INSERT INTO euds(uid,user_id) SELECT 'rt13-owner',id FROM user WHERE username='rustytak-sender'; INSERT INTO euds(uid,user_id) SELECT 'rt13-reader',id FROM user WHERE username='rustytak-recipient';"
    code = 'import sqlite3; d=sqlite3.connect("/data/ots.db"); d.executescript(' + repr(sql) + '); d.commit()'
    subprocess.run(['docker', 'compose', '-p', project, '-f', str(data.parent / 'compose.json'), 'exec', '-T', 'web', 'python', '-c', code], check=True, capture_output=True)
    created = capture('create', sender, 'PUT', mission + '?creatorUid=rt13-owner&group=__ANON__', expected=201)
    tokens[sender] = created['data'][0]['token']
    joined = capture('join', reader, 'PUT', mission + '/subscription?uid=rt13-reader', expected=201)
    tokens[reader] = joined['data']['token']
    before = capture('before-disconnect', reader, 'GET', mission + '/changes')
    since = before['data'][-1]['serverTime']
    payload = (Path(__file__).parents[2] / 'tests/fixtures/rt11.zip').read_bytes()
    digest = hashlib.sha256(payload).hexdigest()
    boundary = 'rt13-boundary'
    upload = (f'--{boundary}\r\nContent-Disposition: form-data; name="assetfile"; filename="rt13.zip"\r\nContent-Type: application/zip\r\n\r\n'.encode() + payload + f'\r\n--{boundary}--\r\n'.encode())
    capture('upload', sender, 'POST', '/Marti/sync/missionupload?creatorUid=rt13-owner', upload, {'Content-Type': f'multipart/form-data; boundary={boundary}'})
    capture('register-mission-content', sender, 'POST', '/Marti/sync/upload?creatorUid=rt13-owner&name=rt13.zip', payload, {'Content-Type': 'application/zip'})
    context = ssl.create_default_context(cafile=str(data / 'ca/ca.pem'))
    base = data / f'ca/certs/{sender}/{sender}'
    context.load_cert_chain(str(base) + '.pem', str(base) + '.nopass.key')
    with socket.create_connection(('localhost', 33489), timeout=10) as raw:
        with context.wrap_socket(raw, server_hostname='localhost') as stream:
            for uid in ['rt13-keep', 'rt13-remove']:
                event = ET.fromstring(event_bytes())
                event.set('uid', uid)
                event.find('detail/contact').set('callsign', uid)
                payload = ET.tostring(event)
                stream.sendall(payload)
                print(json.dumps({'case': 'synthetic-event', 'uid': uid, 'xml': payload.decode()}), flush=True)
    # Observe parser completion before attaching references. This is a read-only
    # fixture readiness check; event records are written only through TLS.
    def parsed():
        code = 'import sqlite3; d=sqlite3.connect("/data/ots.db"); print(d.execute("SELECT count(*) FROM cot WHERE uid IN (\'rt13-keep\',\'rt13-remove\')").fetchone()[0])'
        result = subprocess.run(['docker', 'compose', '-p', project, '-f', str(data.parent / 'compose.json'), 'exec', '-T', 'web', 'python', '-c', code], check=True, capture_output=True, text=True)
        return result.stdout.strip() == '2'
    wait_for(parsed, 'synthetic CoT parsed')
    for label in ['add-package', 'retry-package']:
        capture(label, sender, 'PUT', mission + '/contents?creatorUid=rt13-owner', json.dumps({'hashes': [digest]}), {'Content-Type': 'application/json'})
    for uid in ['rt13-keep', 'rt13-remove']:
        capture('add-' + uid, sender, 'PUT', mission + '/contents?creatorUid=rt13-owner', json.dumps({'uids': [uid]}), {'Content-Type': 'application/json'})
    capture('remove-uid', sender, 'DELETE', mission + '/contents?creatorUid=rt13-owner&uid=rt13-remove')
    capture('remove-package', sender, 'DELETE', mission + '/contents?creatorUid=rt13-owner&hash=' + digest)
    capture('readd-package', sender, 'PUT', mission + '/contents?creatorUid=rt13-owner', json.dumps({'hashes': [digest]}), {'Content-Type': 'application/json'})
    capture('reconnect-history', reader, 'GET', mission + '/changes?start=' + quote(since) + '&squashed=true')
    capture('reconnect-state', reader, 'GET', mission)
    capture('reconnect-cot', reader, 'GET', mission + '/cot')
    capture('reconnect-digest', reader, 'GET', '/Marti/sync/content?hash=' + digest)
    verify.restarted = True


if __name__ == '__main__':
    os.umask(0o077)
    https_reference.verify_https = verify
    with tempfile.TemporaryDirectory(prefix='rustytak-rt13-') as directory:
        project = 'rustytak-rt13-' + secrets.token_hex(4)
        run_round(Path(directory), project, 33489, https_port=33443)
    print('PASS mission sync capture and cleanup')
