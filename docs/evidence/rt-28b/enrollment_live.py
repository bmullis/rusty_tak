"""Exercise directory issuance through the compiled HTTPS and CoT listeners."""

import base64
from contextlib import contextmanager
import hashlib
import http.client
import json
import socket
import ssl
import subprocess
import time


def exercise(fixture):
    work, run, cli = (fixture[key] for key in ('WORK', 'run', 'cli'))
    store = 'devices.sqlite'
    report = fixture['REPORT']
    cases = report['observations']
    config = fixture['config']
    group = fixture['GROUP']
    dn = fixture['dn']
    modify = fixture['modify']
    ca = ssl.create_default_context(cafile=str(work / 'ca.crt'))
    password = (work / 'user.pass').read_text()

    cli('device', 'init', '--store', store)
    cli('channel', 'create', '--store', store, '--name', 'blue')
    cli('profile', 'init', '--store', 'profiles.sqlite')
    for user in ('sender', 'recipient', 'disabled', 'outsider'):
        cli('enrollment', 'grant-directory', '--store', store, '--name', user,
            '--uid', user + '-uid', '--dn', dn(user))

    @contextmanager
    def server(fresh):
        flags = ['--directory-admission', 'fresh', '--directory-config', 'config.json'] if fresh else []
        with (work / 'enrollment-server.log').open('ab') as log:
            child = subprocess.Popen(
                [str(fixture['BIN']), '--bind', '127.0.0.1:0', '--cert', 'server.crt',
                 '--key', 'server.key', '--client-ca', 'ca.crt', '--device-store', store,
                 '--https-bind', '127.0.0.1:0', '--enrollment-ca-key', 'ca.key',
                 '--profile-store', 'profiles.sqlite', *flags],
                cwd=work, stdout=subprocess.PIPE, stderr=log, text=True,
            )
            try:
                ports = []
                for prefix in ('Listening on ', 'HTTPS listening on '):
                    line = child.stdout.readline().strip()
                    assert line.startswith(prefix), 'listener startup failed; see private log'
                    ports.append(int(line.rsplit(':', 1)[1]))
                yield ports
            finally:
                child.terminate()
                try:
                    child.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait()
                child.stdout.close()

    def issue(port, name, key_name, status, secret=password, uid=None, csr=None):
        key = work / (key_name + '.key')
        if csr is None:
            run('openssl', 'req', '-new', '-newkey', 'rsa:2048', '-nodes',
                '-keyout', key, '-subj', '/CN=ignored-csr-subject',
                '-outform', 'DER', '-out', key_name + '.csr')
            body = base64.b64encode((work / (key_name + '.csr')).read_bytes()) + b'\n'
        else:
            body = csr
        headers = {'Authorization': 'Basic ' + base64.b64encode(f'{name}:{secret}'.encode()).decode(),
                   'Accept': 'application/json'}
        conn = http.client.HTTPSConnection('localhost', port, context=ca, timeout=12)
        try:
            conn.request('POST', '/Marti/api/tls/signClient/v2?clientUid=' + (uid or name + '-uid'),
                         body, headers)
            response = conn.getresponse()
            result = response.read()
            assert response.status == status, (key_name, response.status, status)
            cases.append({'case': key_name, 'status': status})
        finally:
            conn.close()
        if status != 200:
            assert result == b''
            return None
        payload = json.loads(result)
        assert base64.b64decode(payload['ca0']) == ssl.PEM_cert_to_DER_cert((work / 'ca.crt').read_text())
        cert = work / (key_name + '.pem')
        cert.write_text(ssl.DER_cert_to_PEM_cert(base64.b64decode(payload['signedCert'])))
        return hashlib.sha256(base64.b64decode(payload['signedCert'])).hexdigest()

    def client_context(name):
        context = ssl.create_default_context(cafile=str(work / 'ca.crt'))
        context.load_cert_chain(str(work / (name + '.pem')), str(work / (name + '.key')))
        return context

    def relay(port, name, uid):
        with (client_context('recipient-first').wrap_socket(
                    socket.create_connection(('localhost', port), timeout=8),
                    server_hostname='localhost') as recipient,
              client_context(name).wrap_socket(
                    socket.create_connection(('localhost', port), timeout=8),
                    server_hostname='localhost') as sender):
            time.sleep(.3)
            event = ('<event uid="' + uid + '"/>').encode()
            sender.sendall(event)
            actual = b''
            while len(actual) < len(event):
                chunk = recipient.recv(4096)
                if not chunk:
                    break
                actual += chunk
            assert actual == event
        cases.append({'case': name + '-relay', 'delivered': True})

    def profile_status(port, name, expected):
        conn = http.client.HTTPSConnection('localhost', port, context=client_context(name), timeout=12)
        try:
            conn.request('GET', '/api/connection')
            assert conn.getresponse().status == expected
        finally:
            conn.close()
        cases.append({'case': name + '-profile', 'status': expected})

    with server(fresh=False) as (_, https):
        issue(https, 'sender', 'cached-without-config', 401)
    with server(fresh=True) as (cot, https):
        issue(https, 'disabled', 'disabled-first', 401)
        issue(https, 'outsider', 'outsider-first', 401)
        issue(https, 'sender', 'wrong-password', 401, secret='wrong-synthetic-password')
        issue(https, 'sender', 'empty-password', 401, secret='')
        issue(https, 'sender', 'wrong-uid', 403, uid='recipient-uid')
        issue(https, 'sender', 'invalid-csr', 400, csr=b'invalid?')
        config['groups'][group]['channel'] = 'not-provisioned'
        fixture['write']('config.json', json.dumps(config))
        issue(https, 'sender', 'unknown-channel', 500)
        assert not cli('device', 'list', '--store', store).stdout.strip()
        config['groups'][group]['channel'] = 'blue'
        fixture['write']('config.json', json.dumps(config))
        first = issue(https, 'sender', 'sender-first', 200)
        issue(https, 'recipient', 'recipient-first', 200)
        relay(cot, 'sender-first', 'enrollment-first')
        profile_status(https, 'sender-first', 204)
        assert cli('channel', 'set', '--store', store, '--name', 'blue', '--id', first,
                   '--mode', 'receive', ok=False).returncode != 0

    with server(fresh=False) as (_, https):
        profile_status(https, 'sender-first', 403)

    with server(fresh=True) as (cot, https):
        config['groups'][group]['mode'] = 'send'
        fixture['write']('config.json', json.dumps(config))
        renewed = issue(https, 'sender', 'sender-renewed', 200)
        assert renewed != first
        channels = cli('channel', 'list', '--store', store).stdout.splitlines()
        assert f'blue {renewed} send=true receive=false' in channels, channels
        config['groups'][group]['mode'] = 'both'
        fixture['write']('config.json', json.dumps(config))
        relay(cot, 'sender-renewed', 'enrollment-renewed-after-restart')
        config['ca'] = str(work / 'server.crt')
        fixture['write']('config.json', json.dumps(config))
        issue(https, 'sender', 'untrusted-directory-renewal', 401)
        config['ca'] = str(work / 'ca.crt')
        fixture['write']('config.json', json.dumps(config))
        modify(f'dn: {dn("sender")}\nchangetype: modify\nreplace: employeeType\nemployeeType: disabled\n')
        issue(https, 'sender', 'disabled-renewal', 401)
        modify(f'dn: {dn("sender")}\nchangetype: modify\nreplace: employeeType\nemployeeType: active\n')
        modify(f'dn: {group}\nchangetype: modify\ndelete: member\nmember: {dn("sender")}\n')
        issue(https, 'sender', 'removed-group-renewal', 401)
        modify(f'dn: {group}\nchangetype: modify\nadd: member\nmember: {dn("sender")}\n')
        cli('enrollment', 'disable', '--store', store, '--name', 'sender')
        issue(https, 'sender', 'operator-disabled-renewal', 401)
        states = cli('device', 'list', '--store', store).stdout.splitlines()
        assert f'{first} disabled' in states and f'{renewed} disabled' in states
        assert len(states) == 3
        profile_status(https, 'sender-renewed', 403)
        run('docker', 'stop', fixture['NAME'])
        issue(https, 'recipient', 'directory-outage-renewal', 401)
        assert cli('device', 'list', '--store', store).stdout.splitlines() == states
    report['result'] = 'passed'
