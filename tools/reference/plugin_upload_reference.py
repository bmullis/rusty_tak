#!/usr/bin/env python3
"""Upload retained RT-28d APK fixtures through ordinary verified HTTPS APIs.

No package seeding, server patches, installation, device access or execution.
Only sanitized response projections reach stdout; credentials stay temporary.
"""
import argparse
import csv
import hashlib
import http.client
from http.cookies import SimpleCookie
import io
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import tempfile
import zipfile

from rebuild_ots import run_round, wait_for, OTS

PINS = {
    'compatible': ('5.5.1', '8bd43301e38ad9ce378a2ff824111166e06432d86f6243e496e49e791afcf714'),
    'incompatible': ('0.0.0', '9735ffecc20514a77749ff6ffd13e9133986deff67b1926c36f9d3ce58ed50ec'),
}


def emit(**record):
    print(json.dumps(record, sort_keys=True), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--fixtures', required=True, type=Path)
    args = parser.parse_args()
    os.umask(0o077)
    fixtures = {}
    for variant, (_, digest) in PINS.items():
        payload = (args.fixtures / f'rt28d-{variant}.apk').read_bytes()
        assert hashlib.sha256(payload).hexdigest() == digest
        fixtures[variant] = payload
    round_number = 0

    def verify(data, port):
        nonlocal round_number
        round_number += 1
        credentials = json.loads((data / 'credentials.json').read_text())
        leaf = (data / 'ca/certs/localhost/localhost.pem').read_text().split(
            '-----END CERTIFICATE-----', 1)[0] + '-----END CERTIFICATE-----\n'
        peer_digest = hashlib.sha256(ssl.PEM_cert_to_DER_cert(leaf)).hexdigest()
        emit(round=round_number, verified_chain_and_hostname='localhost',
             server_certificate_sha256=peer_digest, image=OTS)

        def request(method, path, body=None, headers=None, identity=None, cookies=None):
            context = ssl.create_default_context(cafile=str(data / 'ca/ca.pem'))
            if identity:
                base = data / f'ca/certs/{identity}/{identity}'
                context.load_cert_chain(str(base) + '.pem', str(base) + '.nopass.key')
            connection = http.client.HTTPSConnection('localhost', port, context=context, timeout=30)
            headers = dict(headers or {})
            headers['Accept'] = 'application/json'
            if cookies:
                headers['Cookie'] = '; '.join(f'{k}={v.value}' for k, v in cookies.items())
            try:
                connection.connect()
                assert hashlib.sha256(connection.sock.getpeercert(binary_form=True)).hexdigest() == peer_digest
                connection.request(method, path, body=body, headers=headers)
                response = connection.getresponse()
                if cookies is not None:
                    for key, value in response.getheaders():
                        if key.lower() == 'set-cookie':
                            cookies.load(value)
                return response.status, response.read()
            finally:
                connection.close()

        def ready():
            try:
                return request('GET', '/api/health')[0] == 200
            except (OSError, http.client.HTTPException):
                return False
        wait_for(ready, 'verified HTTPS upload API')

        def login(username):
            cookies = SimpleCookie()
            status, payload = request('GET', '/api/login', cookies=cookies)
            assert status == 200
            csrf = json.loads(payload)['response']['csrf_token']
            status, payload = request('POST', '/api/login?include_auth_token',
                json.dumps(dict(username=username, password=credentials[username], csrf_token=csrf)),
                {'Content-Type': 'application/json'}, cookies=cookies)
            assert status == 200, f'{username} login status {status}'
            return json.loads(payload)['response']['user']['authentication_token']

        admin = login('administrator')
        user = login('rustytak_https')

        def capture(method, path, label, *, token=None, body=None, headers=None, identity=None):
            headers = dict(headers or {})
            if token:
                headers['Authentication-Token'] = token
            status, payload = request(method, path, body, headers, identity)
            record = dict(round=round_number, method=method, path=path, identity=label, status=status)
            if status == 200 and path.endswith('.infz'):
                with zipfile.ZipFile(io.BytesIO(payload)) as archive:
                    record['entries'] = archive.namelist()
                    record['product.inf'] = archive.read('product.inf').decode()
            elif status == 200 and path.endswith('.apk'):
                record.update(size=len(payload), sha256=hashlib.sha256(payload).hexdigest())
            elif status == 200 and path.endswith('repositories.inf'):
                record['repositories'] = payload.decode().splitlines()
            elif path == '/api/packages' and status == 200:
                parsed = json.loads(payload)
                # Package API only: never capture login/me bodies or tokens.
                record['response'] = parsed
            emit(**record)
            return status, payload

        def upload(variant, label, token=None):
            boundary = 'rt28d-' + secrets.token_hex(16)
            fields = dict(platform='Android', plugin_type='plugin',
                          description='Synthetic no-op RT-28d fixture',
                          atak_version=PINS[variant][0],
                          install_on_enrollment='false', install_on_connection='false')
            chunks = []
            for key, value in fields.items():
                chunks.append(f'--{boundary}\r\nContent-Disposition: form-data; name="{key}"\r\n\r\n{value}\r\n'.encode())
            chunks.append(f'--{boundary}\r\nContent-Disposition: form-data; name="apk"; filename="rt28d-{variant}.apk"\r\nContent-Type: application/vnd.android.package-archive\r\n\r\n'.encode())
            chunks.extend([fixtures[variant], f'\r\n--{boundary}--\r\n'.encode()])
            return capture('POST', '/api/packages', label, token=token,
                body=b''.join(chunks), headers={'Content-Type': f'multipart/form-data; boundary={boundary}'})

        # These requests cannot publish anything; a normal authenticated user
        # lacks the administrator role. No identity state is mutated directly.
        assert upload('compatible', 'anonymous')[0] == 401
        assert upload('compatible', 'ordinary-user', user)[0] == 403
        assert capture('GET', '/api/packages', 'anonymous')[0] == 401
        assert capture('GET', '/api/packages', 'ordinary-user', token=user)[0] == 403
        if round_number == 1:
            for variant in PINS:
                status, payload = upload(variant, 'administrator', admin)
                assert status == 200 and json.loads(payload)['success']

        status, payload = capture('GET', '/api/packages', 'administrator', token=admin)
        assert status == 200
        for variant, (version, digest) in PINS.items():
            path = f'/api/packages/{version}/product.infz'
            status, payload = capture('GET', path, 'recipient-certificate', identity='rustytak-recipient')
            assert status == 200
            with zipfile.ZipFile(io.BytesIO(payload)) as archive:
                rows = list(csv.reader(io.StringIO(archive.read('product.inf').decode())))
            assert len(rows) == 1 and rows[0][2] == f'org.rustytak.rt28d.{variant}'
            row = rows[0]
            emit(round=round_number, variant=variant, published_tak_prereq=row[11],
                 expected_tak_prereq=f'com.atakmap.app@{version}.CIV',
                 prerequisite_matches_manifest=(row[11] == f'com.atakmap.app@{version}.CIV'))
            assert int(row[12]) == len(fixtures[variant])
            for identity, token, label in [(None, None, 'anonymous'), (None, user, 'ordinary-user-token'),
                                           ('rustytak-recipient', None, 'recipient-certificate')]:
                status, downloaded = capture('GET', f'/api/packages/{row[6]}', label, token=token, identity=identity)
                assert status == (200 if identity else 401)
                if identity:
                    assert downloaded == fixtures[variant]
                    emit(round=round_number, variant=variant, exact_download_bytes_match=True,
                         published_sha256=row[9], actual_sha256=digest,
                         published_digest_matches_bytes=(row[9] == digest))
            assert capture('GET', path, 'anonymous')[0] == 401
        assert capture('GET', '/api/packages/repositories.inf', 'recipient-certificate',
                       identity='rustytak-recipient')[0] == 200
        # Record the unversioned index as produced by the upload workflow;
        # never generate or repair it with an internal function.
        capture('GET', '/api/packages/product.infz', 'recipient-certificate', identity='rustytak-recipient')

    sockets = [socket.socket(), socket.socket()]
    for probe in sockets:
        probe.bind(('127.0.0.1', 0))
    ports = [probe.getsockname()[1] for probe in sockets]
    for probe in sockets:
        probe.close()
    project = 'rustytak-rt28d-upload-' + secrets.token_hex(4)
    emit(project=project, bind='127.0.0.1', cot_port=ports[0], https_port=ports[1])
    with tempfile.TemporaryDirectory(prefix='rustytak-rt28d-upload-') as directory:
        run_round(Path(directory), project, ports[0], https_port=ports[1], https_verify=verify)
    emit(result='Completed upload observation, restart replay and disposable cleanup; native acceptance open')


if __name__ == '__main__':
    main()
