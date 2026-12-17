"""Live Rusty TAK native OpenLDAP ppolicy lock and continuous-session refresh qualification."""
import http.client
import json
import secrets
import socket
import sqlite3
import ssl
import subprocess
import time


def _expect_eof(sock, timeout=8.0):
    sock.settimeout(timeout)
    try:
        data = sock.recv(4096)
        return data == b''
    except (ssl.SSLError, ConnectionResetError, BrokenPipeError):
        return True
    except socket.timeout:
        return False


def exercise(f):
    run, write, work, cli = f['run'], f['write'], f['WORK'], f['cli']
    name, base, dn, group = f['NAME'], f['BASE'], f['dn'], f['GROUP']
    modify, cert = f['modify'], f['cert']
    config = dict(f['config'])

    report = f['REPORT']['rust_policy'] = {
        'refresh_interval_secs': 2,
        'observations': [],
    }

    # Enable OpenLDAP ppolicy overlay on the pinned OpenLDAP container.
    write('ppolicy-mod.ldif', 'dn: cn=module{0},cn=config\nchangetype: modify\nadd: olcModuleLoad\nolcModuleLoad: ppolicy\n')
    run('docker', 'cp', work/'ppolicy-mod.ldif', name+':/tmp/ppolicy-mod.ldif')
    run('docker', 'exec', name, 'ldapmodify', '-Y', 'EXTERNAL', '-H', 'ldapi:///', '-f', '/tmp/ppolicy-mod.ldif')

    write('ppolicy-overlay.ldif',
          'dn: olcOverlay=ppolicy,olcDatabase={1}mdb,cn=config\n'
          'objectClass: olcOverlayConfig\n'
          'objectClass: olcPPolicyConfig\n'
          'olcOverlay: ppolicy\n'
          f'olcPPolicyDefault: cn=default,ou=policies,{base}\n')
    run('docker', 'cp', work/'ppolicy-overlay.ldif', name+':/tmp/ppolicy-overlay.ldif')
    run('docker', 'exec', name, 'ldapadd', '-Y', 'EXTERNAL', '-H', 'ldapi:///', '-f', '/tmp/ppolicy-overlay.ldif')

    pp_seed = (
        f'dn: ou=policies,{base}\nobjectClass: organizationalUnit\nou: policies\n\n'
        f'dn: cn=default,ou=policies,{base}\nobjectClass: device\nobjectClass: pwdPolicy\n'
        f'cn: default\npwdAttribute: userPassword\npwdLockout: TRUE\n\n'
        f'dn: {dn("locked")}\nobjectClass: inetOrgPerson\ncn: locked\nsn: Synthetic\nuid: locked\n'
        f'employeeType: active\nuserPassword: {f["password"]}\npwdAccountLockedTime: 000001010000Z\n\n'
        f'dn: {group}\nchangetype: modify\nadd: member\nmember: {dn("locked")}\n'
    )
    write('pp-seed.ldif', pp_seed)
    run('docker', 'cp', work/'pp-seed.ldif', name+':/tmp/pp-seed.ldif')
    run('docker', 'exec', name, 'ldapmodify', '-a', '-x', '-D', 'cn=admin,'+base, '-y', '/tmp/admin.pass', '-f', '/tmp/pp-seed.ldif')

    # Configure native user_filter (no synthetic employeeType required) + 2s continuous-session refresh.
    config['user_filter'] = '(objectClass=inetOrgPerson)'
    config['refresh_interval_secs'] = 2
    write('config.json', json.dumps(config))

    cli('device', 'init', '--store', 'devices.sqlite')
    cli('profile', 'init', '--store', 'profiles.sqlite')
    cli('channel', 'create', '--store', 'devices.sqlite', '--name', 'blue')
    write('enrollment.pass', secrets.token_hex(32))
    cli('enrollment', 'grant', '--store', 'devices.sqlite', '--name', 'unused', '--uid', 'unused', '--secret-file', 'enrollment.pass')
    cli('enrollment', 'disable', '--store', 'devices.sqlite', '--name', 'unused')

    users = ['sender', 'recipient', 'locked', 'outsider']
    ids = {}
    for user in users:
        cert(user)
        ids[user] = cli('device', 'create', '--store', 'devices.sqlite', '--cert', user+'.crt').stdout.strip()

    def auth(user, expected=True):
        p = cli('directory', '--store', 'devices.sqlite', '--config', 'config.json',
                '--id', ids[user], '--dn', dn(user), '--password-file', 'user.pass', ok=False)
        assert (p.returncode == 0) == expected, f'{user}: rc={p.returncode} stderr={p.stderr}'

    auth('sender', True)
    auth('recipient', True)
    auth('locked', False)
    auth('outsider', False)
    report['observations'].append('native ppolicy locked user denied CLI auth while active blue members granted')

    server = subprocess.Popen(
        [str(f['BIN']), '--bind', '127.0.0.1:0', '--cert', 'server.crt', '--key', 'server.key',
         '--client-ca', 'ca.crt', '--device-store', 'devices.sqlite',
         '--directory-admission', 'fresh', '--directory-config', str(work/'config.json'),
         '--https-bind', '127.0.0.1:0', '--enrollment-ca-key', 'ca.key', '--profile-store', 'profiles.sqlite'],
        cwd=work, stdout=subprocess.PIPE, stderr=(work/'server.log').open('w'), text=True,
    )
    try:
        cot_addr = server.stdout.readline().strip().split()[-1]
        https_addr = server.stdout.readline().strip().split()[-1]
        report['cot'] = cot_addr
        report['https'] = https_addr
        cot_port = int(cot_addr.rsplit(':', 1)[1])
        https_port = int(https_addr.rsplit(':', 1)[1])

        def connect(user):
            ctx = ssl.create_default_context(cafile=str(work/'ca.crt'))
            ctx.load_cert_chain(str(work/(user+'.crt')), str(work/(user+'.key')))
            s = ctx.wrap_socket(socket.create_connection(('127.0.0.1', cot_port)), server_hostname='localhost')
            s.settimeout(8)
            return s

        def profile_status(user):
            ctx = ssl.create_default_context(cafile=str(work/'ca.crt'))
            ctx.load_cert_chain(str(work/(user+'.crt')), str(work/(user+'.key')))
            conn = http.client.HTTPSConnection('localhost', https_port, context=ctx, timeout=10)
            try:
                conn.request('GET', '/api/connection')
                return conn.getresponse().status
            finally:
                conn.close()

        with sqlite3.connect(work/'devices.sqlite') as db:
            orig_expiry = db.execute('SELECT expires FROM directory_leases WHERE device=?', (ids['sender'],)).fetchone()[0]

        s_sock, r_sock = connect('sender'), connect('recipient')
        time.sleep(0.3)
        event = b'<event uid="rt28b-rust-policy-1"/>'
        s_sock.sendall(event)
        assert r_sock.recv(4096) == event
        report['observations'].append('control mTLS delivery succeeded with native user_filter and refresh_interval_secs=2')

        # Wait past one periodic refresh tick (>2.5s) and verify connection stays open, delivers, and does NOT extend lease.
        time.sleep(2.7)
        event2 = b'<event uid="rt28b-rust-policy-2"/>'
        s_sock.sendall(event2)
        assert r_sock.recv(4096) == event2
        with sqlite3.connect(work/'devices.sqlite') as db:
            after_expiry = db.execute('SELECT expires FROM directory_leases WHERE device=?', (ids['sender'],)).fetchone()[0]
        assert after_expiry == orig_expiry, (orig_expiry, after_expiry)
        report['observations'].append('periodic refresh kept valid continuous session alive without extending 60s lease')

        # 1. Continuous-session group removal (NO new connection or CLI refresh): recipient must disconnect automatically.
        modify(f'dn: {group}\nchangetype: modify\ndelete: member\nmember: {dn("recipient")}\n')
        assert _expect_eof(r_sock, timeout=6.0), 'recipient continuous session did not close after group removal'
        r_sock.close()
        report['observations'].append('continuous-session watcher automatically disconnected idle recipient after LDAP group removal')

        # Restore recipient and re-authenticate.
        modify(f'dn: {group}\nchangetype: modify\nadd: member\nmember: {dn("recipient")}\n')
        auth('recipient', True)
        r_sock = connect('recipient')
        time.sleep(0.3)
        event3 = b'<event uid="rt28b-rust-policy-3"/>'
        s_sock.sendall(event3)
        assert r_sock.recv(4096) == event3

        # 2. Continuous-session native OpenLDAP ppolicy lock (employeeType stays active!):
        #    sender must disconnect automatically AND fresh HTTPS admission must return 403.
        modify(f'dn: {dn("sender")}\nchangetype: modify\nadd: pwdAccountLockedTime\npwdAccountLockedTime: 000001010000Z\n')
        assert _expect_eof(s_sock, timeout=6.0), 'sender continuous session did not close after native ppolicy lock'
        s_sock.close()
        assert profile_status('sender') == 403
        report['observations'].append('continuous-session watcher disconnected sender and fresh HTTPS returned 403 after native OpenLDAP ppolicy lock (employeeType remained active)')

        # 3. Unlock sender, re-authenticate, then test continuous-session directory outage -> automatic disconnect.
        modify(f'dn: {dn("sender")}\nchangetype: modify\ndelete: pwdAccountLockedTime\n')
        auth('sender', True)
        s_sock = connect('sender')
        time.sleep(0.3)
        event4 = b'<event uid="rt28b-rust-policy-4"/>'
        s_sock.sendall(event4)
        assert r_sock.recv(4096) == event4

        run('docker', 'stop', name)
        assert _expect_eof(s_sock, timeout=8.0), 'sender continuous session did not close during directory outage'
        assert _expect_eof(r_sock, timeout=8.0), 'recipient continuous session did not close during directory outage'
        s_sock.close()
        r_sock.close()
        report['observations'].append('continuous-session watcher automatically disconnected open sessions during directory outage')
        report['result'] = 'passed'
    finally:
        server.terminate()
        server.wait(timeout=10)
