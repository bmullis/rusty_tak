#!/usr/bin/env python3
"""RT-28d: inert catalog fixture and ordinary HTTPS reads; no APK installation."""
import base64
import hashlib
import http.client
import io
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import tempfile
import zipfile

from rebuild_ots import run_round, wait_for


SEED = '''
import hashlib
from datetime import datetime, timezone
from pathlib import Path
from opentakserver.app import create_app
from opentakserver.extensions import db
app = create_app(cli=True)
from opentakserver.models.Packages import Packages
from opentakserver.blueprints.ots_api.package_api import create_product_infz
with app.app_context():
    folder = Path('/data/packages')
    folder.mkdir(exist_ok=True)
    for suffix, version, prerequisite in [('compatible-label', '5.5.1', 'com.atakmap.app@5.5.1.CIV'), ('incompatible-label', '0.0.0', 'com.atakmap.app@0.0.0.CIV')]:
        name = 'rt28d-' + suffix
        payload = ('RT-28d inert bytes: ' + suffix + '; NOT AN APK\\n').encode()
        (folder / (name + '.apk')).write_bytes(payload)
        if not Packages.query.filter_by(package_name='org.example.' + name).first():
            db.session.add(Packages(platform='Android', plugin_type='plugin',
                package_name='org.example.' + name, name=name, file_name=name + '.apk',
                version='1.0', revision_code=1, description='Synthetic metadata only',
                apk_hash=hashlib.sha256(payload).hexdigest(), os_requirement=21,
                tak_prereq=prerequisite, file_size=len(payload),
                publish_time=datetime(2026, 12, 9, tzinfo=timezone.utc), atak_version=version,
                install_on_enrollment=False, install_on_connection=False))
    db.session.commit()
    for version in [None, '5.5.1', '0.0.0']:
        create_product_infz(version)
'''


def verify(data, port):
    global round_number
    round_number += 1
    command = ['docker', 'compose', '-p', project, '-f', str(data.parent / 'compose.json')]

    def container(code):
        result = subprocess.run(command + ['exec', '-T', 'web', 'python', '-c', code],
                                capture_output=True, text=True, timeout=120)
        if result.returncode:
            (data.parent / 'fixture-error.log').write_text(result.stdout + result.stderr)
            raise RuntimeError('Fixture container command failed; output withheld')
        return result.stdout

    container(SEED)
    if round_number == 1:
        print(container("import hashlib, pathlib, opentakserver; root=pathlib.Path(opentakserver.__file__).parent; "
                        "paths=['blueprints/ots_api/package_api.py','models/Packages.py','blueprints/marti_api/marti_api.py']; "
                        "[print(p, hashlib.sha256((root/p).read_bytes()).hexdigest()) for p in paths]"), flush=True)

    def request(identity, method, path, headers=None):
        context = ssl.create_default_context(cafile=str(data / 'ca/ca.pem'))
        if identity:
            base = data / f'ca/certs/{identity}/{identity}'
            context.load_cert_chain(str(base) + '.pem', str(base) + '.nopass.key')
        connection = http.client.HTTPSConnection('localhost', port, context=context, timeout=15)
        try:
            connection.request(method, path, headers=headers or {})
            response = connection.getresponse()
            payload = response.read()
            return response.status, dict(response.getheaders()), payload
        finally:
            connection.close()

    def ready():
        try:
            return request(None, 'GET', '/api/health')[0] == 200
        except OSError:
            return False
    wait_for(ready, 'RT-28d HTTPS')

    def capture(identity, method, path, expected, headers=None, label=None):
        status, response_headers, payload = request(identity, method, path, headers)
        record = dict(round=round_number, identity=identity, method=method, path=path,
                      case=label, status=status, expected_status=expected,
                      headers={k: v for k, v in response_headers.items()
                               if k.lower() in ('content-type', 'content-length', 'content-disposition', 'content-range')})
        if payload.startswith(b'PK'):
            with zipfile.ZipFile(io.BytesIO(payload)) as archive:
                record['entries'] = archive.namelist()
                record['product.inf'] = archive.read('product.inf').decode()
        elif path.endswith('.apk') and status in (200, 206):
            record.update(size=len(payload), sha256=hashlib.sha256(payload).hexdigest(), body=payload.decode())
        elif status != 404:
            record['body'] = payload.decode()
        print(json.dumps(record, sort_keys=True), flush=True)
        assert status == expected, (label, status, expected)
        return payload

    prefix = '/api/packages'
    artifact = '/rt28d-compatible-label.apk'
    for identity in ('rustytak-sender', 'rustytak-recipient', None):
        for path in ('/repositories.inf', '/product.infz', '/5.5.1/product.infz', '/0.0.0/product.infz', artifact):
            payload = capture(identity, 'GET', prefix + path, 200 if identity else 401)
            if identity and path == artifact:
                assert payload == b'RT-28d inert bytes: compatible-label; NOT AN APK\n'
    for path in ('/product.infz', '/5.5.1/product.infz', artifact):
        capture('rustytak-recipient', 'HEAD', prefix + path, 200)
        capture(None, 'HEAD', prefix + path, 401)
    capture('rustytak-recipient', 'GET', prefix + '/missing/product.infz', 404)
    capture('rustytak-recipient', 'GET', prefix + '/missing.apk', 404)
    capture('rustytak-recipient', 'GET', prefix + '/0.0.0' + artifact, 200,
            label='version prefix does not restrict artifact')
    capture('rustytak-recipient', 'GET', prefix + artifact, 206, {'Range': 'bytes=0-6'}, 'range')
    credentials = json.loads((data / 'credentials.json').read_text())
    basic = base64.b64encode(('rustytak-recipient:' + credentials['rustytak-recipient']).encode()).decode()
    capture(None, 'GET', prefix + artifact, 401, {'Authorization': 'Basic ' + basic}, 'valid Basic without certificate')
    # Fixture administration only: show whether channel/account state is consulted.
    container("import sqlite3; db=sqlite3.connect('/data/ots.db'); "
              "db.execute(\"DELETE FROM groups_users WHERE user_id=(SELECT id FROM user WHERE username='rustytak-recipient')\"); "
              "db.execute(\"UPDATE user SET active=0 WHERE username='rustytak-recipient'\"); db.commit()")
    for path in ('/5.5.1/product.infz', artifact):
        capture('rustytak-recipient', 'GET', prefix + path, 200, label='disabled account with no channel memberships')
    container("import sqlite3; db=sqlite3.connect('/data/ots.db'); "
              "db.execute(\"UPDATE user SET active=1 WHERE username='rustytak-recipient'\"); "
              "db.execute(\"INSERT INTO groups_users SELECT recipient.id, gu.group_id, gu.direction, gu.enabled FROM groups_users gu JOIN user sender ON gu.user_id=sender.id JOIN user recipient ON recipient.username='rustytak-recipient' WHERE sender.username='rustytak-sender'\"); db.commit()")


if __name__ == '__main__':
    os.umask(0o077)
    ports = []
    sockets = []
    for _ in range(2):
        probe = socket.socket()
        probe.bind(('127.0.0.1', 0))
        ports.append(probe.getsockname()[1])
        sockets.append(probe)
    for probe in sockets:
        probe.close()
    round_number = 0
    project = 'rustytak-rt28d-' + secrets.token_hex(4)
    print(json.dumps(dict(project=project, cot_port=ports[0], https_port=ports[1], bind='127.0.0.1')), flush=True)
    with tempfile.TemporaryDirectory(prefix='rustytak-rt28d-') as directory:
        run_round(Path(directory), project, ports[0], https_port=ports[1], https_verify=verify)
    print('PASS RT-28d ordinary HTTPS capture, restart, and disposable cleanup')
