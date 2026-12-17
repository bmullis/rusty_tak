"""Isolated official TAK Server 5.7-RELEASE-14 native ppolicy and continuous-session probes."""
import hashlib
import json
import os
import pathlib
import secrets
import ssl
import subprocess
import sys
import time
import xml.etree.ElementTree as ET

JAVA = 'eclipse-temurin@sha256:8fa8154a51eb54bcc7d2579576ed1003beeb81e1efd6b9b2e2bee92d3e42ece3'
DB = 'postgis/postgis@sha256:a2fc46b52819d25add4ed93d3da83e106e17ea3ace6883cce3791631c9820bb2'
PYTHON = 'sha256:aba912311cb843648d30f0817e36120f4627fb2ea38ad91e83a190344b75bf16'

CONT_PROBE = r'''
import datetime, json, pathlib, socket, ssl, sys, time

WORK = pathlib.Path('/fixture')
MODE = sys.argv[1]
PORT = int(sys.argv[2])
USER = sys.argv[3]
TAG = sys.argv[4]
PW_PORT = 28089
PASSWORD = (WORK / 'user.pass').read_text().strip()

def iso(offset=0):
    dt = datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=offset)
    return dt.strftime('%Y-%m-%dT%H:%M:%S.%f')[:-3] + 'Z'

def connect(user):
    ctx = ssl.create_default_context(cafile=str(WORK / 'ca.crt'))
    ctx.load_cert_chain(str(WORK / f'{user}.crt'), str(WORK / f'{user}.key'))
    s = ctx.wrap_socket(socket.create_connection(('127.0.0.1', PORT), timeout=10), server_hostname='localhost')
    s.settimeout(1.0)
    if PORT == PW_PORT:
        s.sendall(f'<auth><cot username="{user}" password="{PASSWORD}" uid="rt28b-{user}"/></auth>\n'.encode())
    return s

def send_cot(sock, uid):
    now, stale = iso(), iso(300)
    xml = (f'<event version="2.0" uid="{uid}" type="a-f-G-U-C" how="m-g" time="{now}" start="{now}" stale="{stale}">'
           f'<point lat="35.0" lon="-110.0" hae="0.0" ce="10.0" le="10.0"/>'
           f'<detail><contact callsign="{uid}"/></detail></event>\n').encode()
    sock.sendall(xml)

def wait_uid(sock, uid, timeout=6.0):
    buf = b''
    deadline = time.monotonic() + timeout
    needle = uid.encode()
    closed = False
    while time.monotonic() < deadline:
        try:
            chunk = sock.recv(65536)
            if not chunk:
                closed = True
                break
            buf += chunk
            if needle in buf:
                return True, closed
        except socket.timeout:
            continue
        except OSError:
            closed = True
            break
    return (needle in buf), closed

def check_closed(sock, wait=1.5):
    sock.settimeout(0.3)
    deadline = time.monotonic() + wait
    while time.monotonic() < deadline:
        try:
            chunk = sock.recv(4096)
            if chunk == b'':
                return True
        except socket.timeout:
            continue
        except OSError:
            return True
    return False

if MODE == 'oneshot':
    out = {'case': TAG, 'port': PORT, 'user': USER, 'delivered': False, 'sender_closed': False}
    r = s = None
    try:
        r = connect('recipient')
        s = connect(USER)
        time.sleep(2.0)
        uid = f'rt28b-off-{TAG}'
        try:
            send_cot(s, uid)
        except OSError:
            out['sender_closed'] = True
        got, _ = wait_uid(r, uid, timeout=6.0)
        out['delivered'] = got
        if not out['sender_closed']:
            out['sender_closed'] = check_closed(s, wait=1.0)
    except OSError as exc:
        out['error'] = type(exc).__name__
    finally:
        for sock in (s, r):
            if sock:
                try: sock.close()
                except OSError: pass
    print(json.dumps(out))
elif MODE == 'continuous':
    # Interactive two-phase continuous session synchronized via stdin newline.
    out = {'case': TAG, 'port': PORT, 'user': USER}
    r = s = None
    try:
        r = connect('recipient')
        s = connect(USER)
        time.sleep(2.0)
        uid_before = f'rt28b-off-{TAG}-before'
        send_cot(s, uid_before)
        got_before, _ = wait_uid(r, uid_before, timeout=6.0)
        out['before_delivered'] = got_before
        print('READY', flush=True)
        # Wait for parent to mutate LDAP and wait past updateinterval.
        sys.stdin.readline()
        out['sender_closed_before_send'] = check_closed(s, wait=1.0)
        uid_after_1 = f'rt28b-off-{TAG}-after1'
        send1_err = None
        try:
            send_cot(s, uid_after_1)
        except OSError as exc:
            send1_err = type(exc).__name__
        got_after_1, _ = wait_uid(r, uid_after_1, timeout=4.0)
        time.sleep(2.0)
        uid_after_2 = f'rt28b-off-{TAG}-after2'
        send2_err = None
        try:
            send_cot(s, uid_after_2)
        except OSError as exc:
            send2_err = type(exc).__name__
        got_after_2, _ = wait_uid(r, uid_after_2, timeout=4.0)
        out['after1_delivered'] = got_after_1
        out['after2_delivered'] = got_after_2
        out['send1_error'] = send1_err
        out['send2_error'] = send2_err
        out['sender_closed_after_send'] = check_closed(s, wait=1.0)
    except OSError as exc:
        out['error'] = type(exc).__name__
    finally:
        for sock in (s, r):
            if sock:
                try: sock.close()
                except OSError: pass
    print(json.dumps(out), flush=True)
'''


def exercise(f):
    work, run, write = f['WORK'], f['run'], f['write']
    name, base, dn, group = f['NAME'], f['BASE'], f['dn'], f['GROUP']
    modify = f['modify']

    build_src = os.environ.get('RT28B_OFFICIAL_SRC')
    if not build_src:
        raise RuntimeError('Set RT28B_OFFICIAL_SRC to the pinned official 5.7-RELEASE-14 build directory')
    src_root = pathlib.Path(build_src)
    artifact_map = {
        'takserver.war': src_root / 'src/takserver-core/build/libs/takserver-core-5.7-RELEASE-14.war',
        'schemamanager.jar': src_root / 'src/takserver-schemamanager/build/libs/schemamanager-5.7-RELEASE-14-uber.jar',
        'setenv.sh': src_root / 'src/takserver-core/scripts/setenv.sh',
        'logging-restrictsize.xml': src_root / 'src/takserver-core/example/logging-restrictsize.xml',
    }

    runtime = work / 'official'
    runtime.mkdir(mode=0o700)
    report = f['REPORT']['official_policy'] = {
        'source_commit': '5187abd46d827d37cfc5708805eced197a837e49',
        'updateinterval_secs': 5,
        'artifacts': {},
        'cases': [],
    }
    for target_name, src_path in artifact_map.items():
        run('cp', '-c', src_path, runtime / target_name)
        report['artifacts'][target_name] = hashlib.sha256((runtime / target_name).read_bytes()).hexdigest()

    # Enable OpenLDAP ppolicy and seed native locked user (employeeType=active, pwdAccountLockedTime set).
    write('ppolicy-mod.ldif', 'dn: cn=module{0},cn=config\nchangetype: modify\nadd: olcModuleLoad\nolcModuleLoad: ppolicy\n')
    run('docker', 'cp', work / 'ppolicy-mod.ldif', name + ':/tmp/ppolicy-mod.ldif')
    run('docker', 'exec', name, 'ldapmodify', '-Y', 'EXTERNAL', '-H', 'ldapi:///', '-f', '/tmp/ppolicy-mod.ldif')

    write('ppolicy-overlay.ldif',
          'dn: olcOverlay=ppolicy,olcDatabase={1}mdb,cn=config\n'
          'objectClass: olcOverlayConfig\n'
          'objectClass: olcPPolicyConfig\n'
          'olcOverlay: ppolicy\n'
          f'olcPPolicyDefault: cn=default,ou=policies,{base}\n')
    run('docker', 'cp', work / 'ppolicy-overlay.ldif', name + ':/tmp/ppolicy-overlay.ldif')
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
    run('docker', 'cp', work / 'pp-seed.ldif', name + ':/tmp/pp-seed.ldif')
    run('docker', 'exec', name, 'ldapmodify', '-a', '-x', '-D', 'cn=admin,' + base, '-y', '/tmp/admin.pass', '-f', '/tmp/pp-seed.ldif')

    # Allow authenticated users to read directory entries (required by official DS password-mode group lookup).
    write('official-acl.ldif',
          'dn: olcDatabase={1}mdb,cn=config\nchangetype: modify\nreplace: olcAccess\n'
          'olcAccess: {0}to attrs=userPassword by self write by anonymous auth by * none\n'
          'olcAccess: {1}to * by users read by * none\n')
    run('docker', 'cp', work / 'official-acl.ldif', name + ':/tmp/official-acl.ldif')
    run('docker', 'exec', name, 'ldapmodify', '-Y', 'EXTERNAL', '-H', 'ldapi:///', '-f', '/tmp/official-acl.ldif')

    for user in ['sender', 'recipient', 'locked', 'outsider']:
        f['cert'](user)

    secret = secrets.token_hex(32)
    write('store.pass', secret)
    write('official.env', 'PASS=' + secret + '\nPOSTGRES_PASSWORD=' + secret + '\nPOSTGRES_USER=martiuser\nPOSTGRES_DB=cot\n')
    run('openssl', 'pkcs12', '-export', '-in', 'server.crt', '-inkey', 'server.key', '-certfile', 'ca.crt',
        '-name', 'server', '-out', 'official/server.p12', '-passout', 'file:store.pass')

    def java(*args):
        result = run('docker', 'run', '--rm', '--platform', 'linux/amd64', '--network', 'container:' + name,
                     '--env-file', work / 'official.env', '-v', str(work) + ':/fixture',
                     '-v', str(runtime) + ':/opt/tak', '-w', '/opt/tak', JAVA, *args, ok=False)
        write('official-java-last.log', result.stdout + result.stderr)
        if result.returncode:
            raise RuntimeError('Java command failed; see private official-java-last.log')
        return result

    java('keytool', '-importcert', '-noprompt', '-alias', 'root', '-file', '/fixture/ca.crt',
         '-keystore', '/opt/tak/trust.jks', '-storetype', 'JKS', '-storepass:env', 'PASS')

    ns = 'http://bbn.com/marti/xml/config'
    ET.register_namespace('', ns)
    tree = ET.parse(f['ROOT'] / 'docs/evidence/rt-26/official-5.7-continuation/a-CoreConfig.xml')
    cfg = tree.getroot()
    q = lambda tag: '{' + ns + '}' + tag
    network = cfg.find(q('network'))
    network.set('serverId', secrets.token_hex(16))
    for el in list(network):
        network.remove(el)
    ET.SubElement(network, q('input'), {'_name': 'ldap-password', 'protocol': 'tls', 'port': '28089', 'auth': 'ldap'})
    ET.SubElement(network, q('input'), {'_name': 'ldap-certificate', 'protocol': 'tls', 'port': '28090'})
    ET.SubElement(network, q('connector'), {'_name': 'https', 'port': '28443'})
    auth = cfg.find(q('auth'))
    auth.set('default', 'ldap')
    for el in list(auth):
        auth.remove(el)
    ET.SubElement(auth, q('ldap'), {
        'url': 'ldaps://localhost:636', 'userstring': 'uid={username},' + base,
        'style': 'DS', 'nestedGroupLookup': 'true', 'groupBaseRDN': base,
        'groupNameExtractorRegex': '(?i)cn=(.*?)(?:,|$)', 'groupprefix': 'cn=blue',
        'updateinterval': '5', 'serviceAccountDN': f['service'],
        'serviceAccountCredential': f['reader_password'],
        'ldapsTruststore': 'JKS', 'ldapsTruststoreFile': 'trust.jks',
        'ldapsTruststorePass': secret, 'x509groups': 'true', 'x509addAnonymous': 'false',
    })
    ET.SubElement(auth, q('File'), {'location': 'UserAuthenticationFile.xml'})
    repository = cfg.find(q('repository'))
    repository.set('numDbConnections', '10')
    repository.find(q('connection')).set('password', secret)
    tls = cfg.find(q('security')).find(q('tls'))
    tls.attrib.update(keystore='PKCS12', keystoreFile='server.p12', keystorePass=secret,
                      truststore='JKS', truststoreFile='trust.jks', truststorePass=secret)
    fed = cfg.find(q('federation'))
    fed.set('enableFederation', 'false')
    for el in list(fed):
        if el.tag != q('federation-server'):
            fed.remove(el)
    fs = fed.find(q('federation-server'))
    fs.attrib.update(port='29000', v2port='29001', v1enabled='false', v2enabled='false')
    fs.find(q('tls')).attrib.update(tls.attrib)
    fs.find(q('federation-token-authentication')).set('port', '29002')
    tree.write(runtime / 'CoreConfig.xml', encoding='unicode')
    (runtime / 'CoreConfig.xml').chmod(0o600)
    write('official/UserAuthenticationFile.xml', '<UserAuthenticationFile xmlns="http://bbn.com/marti/xml/bindings"/>')
    write('official/TAKIgniteConfig.xml', '<TAKIgniteConfiguration xmlns="http://bbn.com/marti/xml/config" igniteHost="127.0.0.1" ignitePoolSize="4"/>')
    write('cont_probe.py', CONT_PROBE)

    containers = [name + '-db', name + '-config', name + '-messaging']
    try:
        run('docker', 'run', '-d', '--platform', 'linux/amd64', '--name', containers[0],
            '--network', 'container:' + name, '--env-file', work / 'official.env', DB)
        for attempt in range(90):
            if run('docker', 'exec', containers[0], 'pg_isready', '-h', '127.0.0.1', '-U', 'martiuser', '-d', 'cot', ok=False).returncode == 0:
                break
            if attempt == 89:
                raise RuntimeError('database unavailable')
            time.sleep(1)
        result = java('java', '-XX:ActiveProcessorCount=2', '-jar', 'schemamanager.jar', 'upgrade')
        write('official-schema.log', result.stdout + result.stderr)
        for profile, container in zip(['config', 'messaging'], containers[1:]):
            command = f'. ./setenv.sh; exec java -XX:ActiveProcessorCount=2 -Xmx1024m -Dspring.profiles.active={profile},duplicatelogs -jar takserver.war'
            run('docker', 'run', '-d', '--platform', 'linux/amd64', '--name', container,
                '--network', 'container:' + name, '-v', str(runtime) + ':/opt/tak', '-w', '/opt/tak', JAVA, 'sh', '-c', command)
            time.sleep(3)

        def oneshot(tag, port, user):
            res = run('docker', 'run', '--rm', '--network', 'container:' + name,
                      '-v', str(work) + ':/fixture:ro', '--entrypoint', 'python', PYTHON,
                      '/fixture/cont_probe.py', 'oneshot', str(port), user, tag)
            return json.loads(res.stdout)

        def continuous(tag, port, user, mutate_fn, wait_secs=8.0):
            proc = subprocess.Popen(
                ['docker', 'run', '--rm', '-i', '--network', 'container:' + name,
                 '-v', str(work) + ':/fixture:ro', '--entrypoint', 'python', PYTHON,
                 '/fixture/cont_probe.py', 'continuous', str(port), user, tag],
                stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
            )
            try:
                ready = proc.stdout.readline().strip()
                assert ready == 'READY', f'continuous probe failed to become READY: {ready} err={proc.stderr.read()}'
                mutate_fn()
                time.sleep(wait_secs)
                proc.stdin.write('\n')
                proc.stdin.flush()
                line = proc.stdout.readline().strip()
                proc.wait(timeout=30)
                return json.loads(line)
            finally:
                if proc.poll() is None:
                    proc.kill()

        # Wait for official messaging readiness (both cert and password ports).
        for attempt in range(90):
            val = oneshot('readiness', 28090, 'sender')
            if val.get('delivered'):
                break
            if attempt == 89:
                raise RuntimeError('official readiness unavailable')
            time.sleep(3)

        # 1. Native OpenLDAP ppolicy lock (pwdAccountLockedTime=000001010000Z, employeeType=active)
        report['cases'].append(oneshot('ppolicy-locked-password', 28089, 'locked'))
        report['cases'].append(oneshot('ppolicy-locked-certificate', 28090, 'locked'))

        # 2. Continuous password session (auth="ldap", updateinterval=5): group removal
        report['cases'].append(continuous(
            'pwd-continuous-group-removal', 28089, 'sender',
            lambda: modify(f'dn: {group}\nchangetype: modify\ndelete: member\nmember: {dn("sender")}\n'),
            wait_secs=8.0,
        ))
        modify(f'dn: {group}\nchangetype: modify\nadd: member\nmember: {dn("sender")}\n')

        # 3. Continuous password session (auth="ldap", updateinterval=5): native ppolicy lock
        report['cases'].append(continuous(
            'pwd-continuous-ppolicy-lock', 28089, 'sender',
            lambda: modify(f'dn: {dn("sender")}\nchangetype: modify\nadd: pwdAccountLockedTime\npwdAccountLockedTime: 000001010000Z\n'),
            wait_secs=8.0,
        ))
        modify(f'dn: {dn("sender")}\nchangetype: modify\ndelete: pwdAccountLockedTime\n')

        # 4. Continuous password session (auth="ldap", updateinterval=5): directory unresponsive (STOP slapd)
        try:
            report['cases'].append(continuous(
                'pwd-continuous-directory-paused', 28089, 'sender',
                lambda: run('docker', 'exec', name, 'sh', '-c', 'pkill -STOP slapd'),
                wait_secs=10.0,
            ))
        finally:
            run('docker', 'exec', name, 'sh', '-c', 'pkill -CONT slapd', ok=False)
        time.sleep(2.0)

        # 5. Continuous certificate session (x509groups="true", updateinterval=5): group removal
        report['cases'].append(continuous(
            'cert-continuous-group-removal', 28090, 'sender',
            lambda: modify(f'dn: {group}\nchangetype: modify\ndelete: member\nmember: {dn("sender")}\n'),
            wait_secs=8.0,
        ))
        modify(f'dn: {group}\nchangetype: modify\nadd: member\nmember: {dn("sender")}\n')

        # 6. Continuous certificate session (x509groups="true", updateinterval=5): native ppolicy lock
        report['cases'].append(continuous(
            'cert-continuous-ppolicy-lock', 28090, 'sender',
            lambda: modify(f'dn: {dn("sender")}\nchangetype: modify\nadd: pwdAccountLockedTime\npwdAccountLockedTime: 000001010000Z\n'),
            wait_secs=8.0,
        ))
        modify(f'dn: {dn("sender")}\nchangetype: modify\ndelete: pwdAccountLockedTime\n')

        report['result'] = 'completed'
    finally:
        for container in containers:
            res = run('docker', 'logs', container, ok=False)
            write(container + '.log', res.stdout + res.stderr)
        run('docker', 'rm', '-f', '-v', *containers, ok=False)
