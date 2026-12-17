#!/usr/bin/env python3
"""Local synthetic LDAP + real Rust mTLS delivery. Secrets stay in a mode-0700 temp dir."""
import http.client, json, os, pathlib, secrets, socket, sqlite3, ssl, subprocess, sys, tempfile, time
sys.dont_write_bytecode = True

ROOT = pathlib.Path(__file__).resolve().parents[3]
BIN = ROOT / 'target/debug/rusty-tak'
IMAGE = 'osixia/openldap@sha256:18742e9c449c9c1afe129d3f2f3ee15fb34cc43e5f940a20f3399728f41d7c28'
WORK = pathlib.Path(tempfile.mkdtemp(prefix='rt-28b-'))
os.chmod(WORK, 0o700)
NAME = 'rt28b-' + secrets.token_hex(4)
BASE = 'dc=example,dc=test'
GROUP = 'cn=blue,' + BASE
REPORT = {'workspace': str(WORK), 'image': IMAGE, 'observations': []}

def run(*args, ok=True, data=None):
    p = subprocess.run(list(map(str, args)), cwd=WORK, input=data, text=True, capture_output=True)
    if ok and p.returncode:
        raise RuntimeError(f'{args[0]} failed: {p.stderr}')
    return p

def write(name, content):
    (WORK/name).write_text(content)
    os.chmod(WORK/name, 0o600)

def cert(name, server=False):
    run('openssl', 'req', '-new', '-newkey', 'rsa:2048', '-nodes', '-keyout', name+'.key', '-out', name+'.csr', '-subj', '/CN='+name)
    write('ext', 'basicConstraints=critical,CA:FALSE\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid,issuer\nkeyUsage=critical,digitalSignature,keyEncipherment\nsubjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage='+('serverAuth' if server else 'clientAuth')+'\n')
    run('openssl', 'x509', '-req', '-in', name+'.csr', '-CA', 'ca.crt', '-CAkey', 'ca.key', '-CAcreateserial', '-out', name+'.crt', '-days', '1', '-extfile', 'ext')

def dn(user): return 'uid='+user+','+BASE
def cli(*args, **kwargs): return run(BIN, *args, **kwargs)
def auth(user, password='user.pass', expected=True):
    p = cli('directory', '--store', 'devices.sqlite', '--config', 'config.json', '--id', ids[user], '--dn', dn(user), '--password-file', password, ok=False)
    assert (p.returncode == 0) == expected, p.stderr
    REPORT['observations'].append(f'{user} authentication {"granted" if not p.returncode else "denied"} ({password})')

def modify(ldif):
    write('modify.ldif', ldif)
    run('docker', 'cp', WORK/'modify.ldif', NAME+':/tmp/modify.ldif')
    run('docker', 'exec', NAME, 'ldapmodify', '-x', '-H', 'ldap://localhost', '-D', 'cn=admin,'+BASE, '-y', '/tmp/admin.pass', '-f', '/tmp/modify.ldif')

server = None
try:
    run('openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-keyout', 'ca.key', '-out', 'ca.crt', '-days', '1', '-subj', '/CN=RT28b Synthetic CA', '-addext', 'basicConstraints=critical,CA:TRUE', '-addext', 'keyUsage=critical,keyCertSign,cRLSign', '-addext', 'subjectKeyIdentifier=hash')
    cert('server', True)
    admin, password = secrets.token_hex(24), secrets.token_hex(24)
    write('admin.pass', admin)
    write('user.pass', password)
    write('wrong.pass', secrets.token_hex(24))
    write('empty.pass', '')
    write('docker.env', 'LDAP_DOMAIN=example.test\nLDAP_ORGANISATION=RT28b\nLDAP_ADMIN_PASSWORD='+admin+'\nLDAP_TLS_VERIFY_CLIENT=never\nLDAP_TLS_CRT_FILENAME=server.crt\nLDAP_TLS_KEY_FILENAME=server.key\nLDAP_TLS_CA_CRT_FILENAME=ca.crt\n')
    # osixia copies these files into its private service tree before changing ownership.
    run('docker', 'run', '-d', '--name', NAME, '--hostname', 'localhost', '--env-file', WORK/'docker.env', '-p', '127.0.0.1::636', '-v', str(WORK)+':/container/service/slapd/assets/certs', IMAGE, '--copy-service')
    port = int(run('docker', 'port', NAME, '636').stdout.strip().rsplit(':', 1)[1])
    REPORT['ldap'] = '127.0.0.1:'+str(port)
    run('docker', 'cp', WORK/'admin.pass', NAME+':/tmp/admin.pass')
    for _ in range(60):
        if run('docker', 'exec', NAME, 'ldapwhoami', '-x', '-D', 'cn=admin,'+BASE, '-y', '/tmp/admin.pass', ok=False).returncode == 0: break
        time.sleep(1)
    probe = ssl.create_default_context(cafile=str(WORK/'ca.crt'))
    for attempt in range(120):
        try:
            with probe.wrap_socket(socket.create_connection(('127.0.0.1', port), timeout=1), server_hostname='localhost'):
                break
        except ssl.SSLCertVerificationError:
            raise
        except (OSError, ssl.SSLError):
            if attempt == 119: raise
            time.sleep(1)
    users = ['sender', 'recipient', 'disabled', 'outsider']
    seed = ''
    for user in users:
        seed += f'dn: {dn(user)}\nobjectClass: inetOrgPerson\ncn: {user}\nsn: Synthetic\nuid: {user}\nemployeeType: '+('disabled' if user == 'disabled' else 'active')+f'\nuserPassword: {password}\n\n'
    seed += f'dn: {GROUP}\nobjectClass: groupOfNames\ncn: blue\n'+''.join(f'member: {dn(u)}\n' for u in users if u != 'outsider')+'\n'
    write('seed.ldif', seed)
    run('docker', 'cp', WORK/'seed.ldif', NAME+':/tmp/seed.ldif')
    run('docker', 'exec', NAME, 'ldapadd', '-x', '-D', 'cn=admin,'+BASE, '-y', '/tmp/admin.pass', '-f', '/tmp/seed.ldif')
    # Dedicated read-only bind account gets an explicit search/read ACL, not admin.
    service = 'uid=reader,'+BASE
    write('reader.ldif', f'dn: {service}\nobjectClass: inetOrgPerson\ncn: reader\nsn: Synthetic\nuid: reader\nuserPassword: {secrets.token_hex(24)}\n')
    reader_password = (WORK/'reader.ldif').read_text().split('userPassword: ')[1].strip()
    write('service.pass', reader_password)
    run('docker', 'cp', WORK/'reader.ldif', NAME+':/tmp/reader.ldif')
    run('docker', 'exec', NAME, 'ldapadd', '-x', '-D', 'cn=admin,'+BASE, '-y', '/tmp/admin.pass', '-f', '/tmp/reader.ldif')
    write('acl.ldif', f'dn: olcDatabase={{1}}mdb,cn=config\nchangetype: modify\nreplace: olcAccess\nolcAccess: {{0}}to attrs=userPassword by self write by anonymous auth by * none\nolcAccess: {{1}}to * by dn.exact="{service}" read by * none\n')
    run('docker', 'cp', WORK/'acl.ldif', NAME+':/tmp/acl.ldif')
    run('docker', 'exec', NAME, 'ldapmodify', '-Y', 'EXTERNAL', '-H', 'ldapi:///', '-f', '/tmp/acl.ldif')
    config = {'url': f'ldaps://127.0.0.1:{port}', 'ca': str(WORK/'ca.crt'), 'service_dn': service, 'service_password_file': str(WORK/'service.pass'), 'group_base': BASE, 'groups': {GROUP: {'channel': 'blue', 'mode': 'both'}}}
    write('config.json', json.dumps(config))
    if '--rust-policy' in sys.argv:
        from rust_policy_live import exercise
        exercise(globals())
        raise SystemExit(0)
    if '--enrollment' in sys.argv:
        from enrollment_live import exercise
        exercise(globals())
        raise SystemExit(0)
    if '--official-policy' in sys.argv:
        from official_policy_live import exercise
        exercise(globals())
        raise SystemExit(0)
    if '--official' in sys.argv or '--official-trust-check' in sys.argv:
        from official_live import exercise
        exercise(globals())
        raise SystemExit(0)
    if '--ots-ad' in sys.argv:
        from ots_ad_live import exercise
        exercise(globals())
        raise SystemExit(0)
    if '--ots' in sys.argv:
        from ots_live import exercise
        exercise(globals())
        raise SystemExit(0)
    cli('device', 'init', '--store', 'devices.sqlite')
    cli('channel', 'create', '--store', 'devices.sqlite', '--name', 'blue')
    ids = {}
    for user in users:
        cert(user)
        ids[user] = cli('device', 'create', '--store', 'devices.sqlite', '--cert', user+'.crt').stdout.strip()
    auth('sender'); auth('recipient'); auth('disabled', expected=False); auth('outsider', expected=False)
    auth('sender', 'wrong.pass', False); auth('sender', 'empty.pass', False); auth('sender')
    config['ca'] = str(WORK/'sender.crt')
    write('config.json', json.dumps(config))
    auth('sender', expected=False)
    REPORT['observations'].append('untrusted LDAP certificate denied')
    config['ca'] = str(WORK/'ca.crt')
    write('config.json', json.dumps(config))
    auth('sender')
    fresh = '--fresh' in sys.argv
    admission = ['--directory-admission', 'fresh', '--directory-config', str(WORK/'config.json')] if fresh else ['--directory-admission', 'cached']
    REPORT['admission'] = 'fresh' if fresh else 'cached'
    if fresh:
        cli('profile', 'init', '--store', 'profiles.sqlite')
        write('enrollment.pass', secrets.token_hex(32))
        cli('enrollment', 'grant', '--store', 'devices.sqlite', '--name', 'unused', '--uid', 'unused', '--secret-file', 'enrollment.pass')
        cli('enrollment', 'disable', '--store', 'devices.sqlite', '--name', 'unused')
        admission += ['--https-bind', '127.0.0.1:0', '--enrollment-ca-key', 'ca.key', '--profile-store', 'profiles.sqlite']
    server = subprocess.Popen([str(BIN), '--bind', '127.0.0.1:0', '--cert', 'server.crt', '--key', 'server.key', '--client-ca', 'ca.crt', '--device-store', 'devices.sqlite', *admission], cwd=WORK, stdout=subprocess.PIPE, stderr=(WORK/'server.log').open('w'), text=True)
    address = server.stdout.readline().strip().split()[-1]
    REPORT['cot'] = address
    cotport = int(address.rsplit(':', 1)[1])
    if fresh:
        https_address = server.stdout.readline().strip().split()[-1]
        REPORT['https'] = https_address
        https_port = int(https_address.rsplit(':', 1)[1])
    def profile_status(user):
        ctx = ssl.create_default_context(cafile=str(WORK/'ca.crt'))
        ctx.load_cert_chain(str(WORK/(user+'.crt')), str(WORK/(user+'.key')))
        conn = http.client.HTTPSConnection('localhost', https_port, context=ctx, timeout=12)
        try:
            conn.request('GET', '/api/connection')
            return conn.getresponse().status
        finally: conn.close()
    if fresh:
        assert profile_status('sender') == 204
        REPORT['observations'].append('fresh HTTPS profile admission allowed active directory member')
    def client(user):
        ctx = ssl.create_default_context(cafile=str(WORK/'ca.crt'))
        ctx.load_cert_chain(str(WORK/(user+'.crt')), str(WORK/(user+'.key')))
        s = ctx.wrap_socket(socket.create_connection(('127.0.0.1', cotport)), server_hostname='localhost')
        s.settimeout(12)
        return s
    with sqlite3.connect(WORK/'devices.sqlite') as db:
        expiry = db.execute('SELECT expires FROM directory_leases WHERE device=?', (ids['sender'],)).fetchone()[0]
    sender, recipient = client('sender'), client('recipient')
    time.sleep(.2)
    event = b'<event uid="rt28b"/>'
    sender.sendall(event)
    assert recipient.recv(4096) == event
    REPORT['observations'].append('allowed real mTLS delivery sender -> recipient')
    with sqlite3.connect(WORK/'devices.sqlite') as db:
        assert db.execute('SELECT expires FROM directory_leases WHERE device=?', (ids['sender'],)).fetchone()[0] == expiry
    REPORT['observations'].append('admission did not extend password-authenticated lease')
    outsider = client('outsider')
    try:
        outsider.sendall(event)
        assert outsider.recv(4096) == b''
    except (ssl.SSLError, ConnectionResetError): pass
    REPORT['observations'].append('outsider real mTLS application access denied')
    def rejected(user):
        s = client(user)
        try:
            s.sendall(event)
            assert s.recv(4096) == b''
        except (ssl.SSLError, ConnectionResetError): pass
        finally: s.close()
    if fresh:
        config['service_password_file'] = str(WORK/'wrong.pass')
        write('config.json', json.dumps(config))
        rejected('sender')
        assert sender.recv(4096) == b''
        REPORT['observations'].append('fresh admission rejected invalid service credential and revoked existing session')
        config['service_password_file'] = str(WORK/'service.pass')
        write('config.json', json.dumps(config))
        auth('sender')
        sender = client('sender')
        # Admission rechecks account eligibility even while its old lease is valid.
        modify(f'dn: {dn("sender")}\nchangetype: modify\nreplace: employeeType\nemployeeType: disabled\n')
        assert profile_status('sender') == 403
        REPORT['observations'].append('fresh HTTPS profile admission denied newly disabled account')
        rejected('sender')
        assert sender.recv(4096) == b''
        REPORT['observations'].append('fresh admission denied newly disabled account and revoked existing session without password refresh')
        modify(f'dn: {dn("sender")}\nchangetype: modify\nreplace: employeeType\nemployeeType: active\n')
        auth('sender')
        sender = client('sender')
    modify(f'dn: {GROUP}\nchangetype: modify\ndelete: member\nmember: {dn("recipient")}\n')
    if fresh:
        rejected('recipient')
        REPORT['observations'].append('fresh admission denied group-removed recipient without password refresh')
    else:
        cached = client('recipient')
        time.sleep(.2)
        cached.sendall(event)
        assert sender.recv(4096) == event
        assert recipient.recv(4096) == event
        cached.close()
        REPORT['observations'].append('explicit cached mode permitted reconnect before lease expiry despite group removal')
        auth('recipient', expected=False)
    time.sleep(.3)
    assert recipient.recv(4096) == b''
    REPORT['observations'].append('group removal + admission or explicit refresh disconnected existing recipient')
    run('docker', 'stop', NAME)
    if fresh:
        rejected('sender')
        REPORT['observations'].append('fresh admission denied directory outage while old lease was valid')
    else:
        auth('sender', expected=False)
    time.sleep(.3)
    assert sender.recv(4096) == b''
    REPORT['observations'].append('directory outage + admission or explicit refresh disconnected existing sender')
    REPORT['result'] = 'passed'
finally:
    if server:
        server.terminate(); server.wait(timeout=10)
    (WORK/'ldap.log').write_text(run('docker', 'logs', NAME, ok=False).stderr)
    run('docker', 'rm', '-f', NAME, ok=False)
    print(json.dumps(REPORT, indent=2))
