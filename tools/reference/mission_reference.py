#!/usr/bin/env python3
"""RT-12 isolated OTS mission capture; tokens are recursively redacted."""
import http.client
import json
import os
from pathlib import Path
import secrets
import ssl
import subprocess
import tempfile
import https_reference
from rebuild_ots import run_round, wait_for


def verify(data, port):
    def sql(statement):
        code = 'import sqlite3; d=sqlite3.connect("/data/ots.db"); d.executescript(' + repr(statement) + '); d.commit()'
        subprocess.run(['docker', 'compose', '-p', project, '-f', str(data.parent / 'compose.json'), 'exec', '-T', 'web', 'python', '-c', code], check=True, capture_output=True)

    def request(identity, method, path):
        context = ssl.create_default_context(cafile=str(data / 'ca/ca.pem'))
        if identity:
            base = data / f'ca/certs/{identity}/{identity}'
            context.load_cert_chain(str(base) + '.pem', str(base) + '.nopass.key')
        conn = http.client.HTTPSConnection('localhost', port, context=context, timeout=15)
        try:
            conn.request(method, path, headers={'Accept': 'application/json'})
            response = conn.getresponse()
            body = response.read()
            try:
                body = json.loads(body)
            except ValueError:
                body = body.decode()
            return response.status, body
        finally:
            conn.close()

    def ready():
        try:
            return request(None, 'GET', '/api/health')[0] == 200
        except OSError:
            return False
    wait_for(ready, 'mission HTTPS')

    def redact(value):
        if isinstance(value, dict):
            return {k: '<redacted>' if k == 'token' else redact(v) for k, v in value.items()}
        if isinstance(value, list):
            return [redact(v) for v in value]
        return value

    def capture(label, identity, method, path, expected):
        status, body = request(identity, method, path)
        print(json.dumps(dict(case=label, identity=identity, method=method, path=path, status=status, body=redact(body))), flush=True)
        assert status == expected, (label, status)
        return body

    sender, recipient = 'rustytak-sender', 'rustytak-recipient'
    root = '/Marti/api/missions'
    mission = root + '/RT12'
    if getattr(verify, 'restarted', False):
        capture('persisted-read', recipient, 'GET', mission, 200)
        capture('persisted-subscribe', recipient, 'PUT', mission + '/subscription?uid=rt12-recipient', 201)
        return
    sql("INSERT INTO euds(uid,user_id) SELECT 'rt12-sender',id FROM user WHERE username='rustytak-sender'; INSERT INTO euds(uid,user_id) SELECT 'rt12-recipient',id FROM user WHERE username='rustytak-recipient';")
    body = capture('create', sender, 'PUT', mission + '?creatorUid=rt12-sender&description=Synthetic&group=__ANON__', 201)
    guid = body['data'][0]['guid']
    capture('discover', recipient, 'GET', root, 200)
    capture('join', recipient, 'PUT', mission + '/subscription?uid=rt12-recipient', 201)
    capture('repeat-join', recipient, 'PUT', mission + '/subscription?uid=rt12-recipient', 201)
    sql("INSERT INTO groups(created,bitpos,name,type) VALUES(datetime('now'),2,'RT12-OTHER','SYSTEM'); UPDATE groups_users SET group_id=(SELECT id FROM groups WHERE name='RT12-OTHER') WHERE user_id=(SELECT id FROM user WHERE username='rustytak-recipient');")
    capture('outside-group-discover', recipient, 'GET', root, 200)
    capture('outside-group-join', recipient, 'PUT', mission + '/subscription?uid=rt12-recipient', 201)
    capture('outside-group-read-name', recipient, 'GET', mission, 200)
    capture('outside-group-read-guid', recipient, 'GET', root + '/guid/' + guid, 200)
    capture('no-cert-discover', None, 'GET', root, 401)
    capture('no-cert-read', None, 'GET', mission, 200)
    verify.restarted = True


if __name__ == '__main__':
    os.umask(0o077)
    https_reference.verify_https = verify
    with tempfile.TemporaryDirectory(prefix='rustytak-rt12-') as directory:
        project = 'rustytak-rt12-' + secrets.token_hex(4)
        run_round(Path(directory), project, 32489, https_port=32443)
    print('PASS mission capture and cleanup')
