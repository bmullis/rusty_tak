"""Unmodified OTS 1.7.0 live qualification with AD-like scalar cn schema and SSL streaming.

Forwards every LDAP bind and search verbatim to the pinned osixia/openldap:1.5.0
container over verified LDAPS, rewriting only the 2.5.4.3 (cn) attributeTypes
schema line in cn=subschema to add SINGLE-VALUE (matching Active Directory's cn
schema definition). Also tests OpenLDAP ppolicy native account lock, Marti group
endpoints, admin group routes, live OTS eud_handler SSL streaming, and OTS LDAPS
peer-certificate/hostname validation.
"""
import base64
import datetime
import http.client
import http.cookiejar
import json
import secrets
import socket
import sqlite3
import ssl
import subprocess
import time
import urllib.error
import urllib.parse
import urllib.request

OTS = 'ghcr.io/brian7704/opentakserver@sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341'
RABBIT = 'rabbitmq@sha256:d74949457982b2e9d353f8c983f6b490b3b19b83c75209761c338df4c886fc52'
NGINX = 'nginx@sha256:a8b39bd9cf0f83869a2162827a0caf6137ddf759d50a171451b335cecc87d236'
PYTHON = 'sha256:aba912311cb843648d30f0817e36120f4627fb2ea38ad91e83a190344b75bf16'

PROXY_SCRIPT = r'''
import socket, ssl, sys, threading

LISTEN_CERT, LISTEN_KEY, UPSTREAM_CA, UPSTREAM_HOST, UPSTREAM_PORT, LOG_PATH = sys.argv[1:7]
UPSTREAM_PORT = int(UPSTREAM_PORT)
LOG_LOCK = threading.Lock()

def log(line):
    with LOG_LOCK:
        with open(LOG_PATH, "a") as fh:
            fh.write(line + "\n")

def read_exact(sock, n):
    buf = bytearray()
    while len(buf) < n:
        chunk = sock.recv(n - len(buf))
        if not chunk:
            return None
        buf.extend(chunk)
    return bytes(buf)

def read_ber_message(sock):
    first = read_exact(sock, 2)
    if not first:
        return None
    tag = first[0]
    b1 = first[1]
    if b1 < 0x80:
        length = b1
        hdr = first
    else:
        nlen = b1 & 0x7f
        lbytes = read_exact(sock, nlen)
        if not lbytes:
            return None
        length = int.from_bytes(lbytes, "big")
        hdr = first + lbytes
    body = read_exact(sock, length)
    if body is None:
        return None
    return hdr + body

def parse_tlv(data, pos=0):
    tag = data[pos]
    pos += 1
    b1 = data[pos]
    pos += 1
    if b1 < 0x80:
        length = b1
    else:
        nlen = b1 & 0x7f
        length = int.from_bytes(data[pos:pos+nlen], "big")
        pos += nlen
    val = data[pos:pos+length]
    return tag, val, pos + length

def encode_tlv(tag, val):
    n = len(val)
    if n < 0x80:
        lbytes = bytes([n])
    else:
        raw = n.to_bytes((n.bit_length() + 7) // 8, "big")
        lbytes = bytes([0x80 | len(raw)]) + raw
    return bytes([tag]) + lbytes + val

def rewrite_subschema_cn(msg):
    tag, seq_val, end = parse_tlv(msg, 0)
    if tag != 0x30 or end != len(msg):
        return msg, False
    t_id, v_id, p = parse_tlv(seq_val, 0)
    t_op, v_op, p2 = parse_tlv(seq_val, p)
    rest = seq_val[p2:]
    if t_op != 0x64:  # SearchResultEntry
        return msg, False
    t_dn, v_dn, ep = parse_tlv(v_op, 0)
    if t_dn != 0x04 or v_dn.lower() != b"cn=subschema":
        return msg, False
    t_attrs, v_attrs, _ = parse_tlv(v_op, ep)
    if t_attrs != 0x30:
        return msg, False
    out_attrs = bytearray()
    changed = False
    ap = 0
    while ap < len(v_attrs):
        t_pa, v_pa, ap = parse_tlv(v_attrs, ap)
        t_name, v_name, pp = parse_tlv(v_pa, 0)
        t_vals, v_vals, _ = parse_tlv(v_pa, pp)
        if v_name.lower() == b"attributetypes" and t_vals == 0x31:
            new_vals = bytearray()
            vp = 0
            while vp < len(v_vals):
                t_v, v_v, vp = parse_tlv(v_vals, vp)
                if t_v == 0x04 and v_v.startswith(b"( 2.5.4.3 ") and b"SINGLE-VALUE" not in v_v:
                    idx = v_v.rfind(b")")
                    if idx != -1:
                        v_v = v_v[:idx] + b"SINGLE-VALUE )"
                        changed = True
                new_vals.extend(encode_tlv(t_v, v_v))
            out_attrs.extend(encode_tlv(t_pa, encode_tlv(t_name, v_name) + encode_tlv(t_vals, bytes(new_vals))))
        else:
            out_attrs.extend(encode_tlv(t_pa, v_pa))
    if not changed:
        return msg, False
    new_entry = encode_tlv(0x04, v_dn) + encode_tlv(0x30, bytes(out_attrs))
    new_seq = encode_tlv(t_id, v_id) + encode_tlv(0x64, new_entry) + rest
    return encode_tlv(0x30, new_seq), True

def handle(client_sock):
    up_ctx = ssl.create_default_context(cafile=UPSTREAM_CA)
    upstream = None
    try:
        raw_up = socket.create_connection((UPSTREAM_HOST, UPSTREAM_PORT), timeout=5)
        upstream = up_ctx.wrap_socket(raw_up, server_hostname="localhost")
        log("session: client connected -> verified upstream LDAPS established")
        def c2u():
            try:
                while True:
                    msg = read_ber_message(client_sock)
                    if not msg:
                        break
                    tag, seq_val, _ = parse_tlv(msg, 0)
                    if tag == 0x30:
                        _, _, p = parse_tlv(seq_val, 0)
                        t_op, _, _ = parse_tlv(seq_val, p)
                        log(f"c->u op=0x{t_op:02x}")
                    upstream.sendall(msg)
            except OSError:
                pass
            finally:
                try: upstream.shutdown(socket.SHUT_WR)
                except OSError: pass
        def u2c():
            try:
                while True:
                    msg = read_ber_message(upstream)
                    if not msg:
                        break
                    msg, rewritten = rewrite_subschema_cn(msg)
                    if rewritten:
                        log("u->c subschema 2.5.4.3 (cn) rewritten with SINGLE-VALUE")
                    client_sock.sendall(msg)
            except OSError:
                pass
            finally:
                try: client_sock.shutdown(socket.SHUT_WR)
                except OSError: pass
        t1 = threading.Thread(target=c2u, daemon=True)
        t2 = threading.Thread(target=u2c, daemon=True)
        t1.start(); t2.start()
        t1.join(); t2.join()
    except Exception as exc:
        log(f"session error: {type(exc).__name__}: {exc}")
    finally:
        for s in (client_sock, upstream):
            if s:
                try: s.close()
                except OSError: pass

srv_ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
srv_ctx.load_cert_chain(LISTEN_CERT, LISTEN_KEY)
srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
srv.bind(("0.0.0.0", 636))
srv.listen(32)
log("proxy listening on 0.0.0.0:636")
while True:
    conn, _ = srv.accept()
    try:
        tls_conn = srv_ctx.wrap_socket(conn, server_side=True)
        threading.Thread(target=handle, args=(tls_conn,), daemon=True).start()
    except OSError as exc:
        log(f"accept tls error: {exc}")
        try: conn.close()
        except OSError: pass
'''


def _iso_now(offset_secs=0):
    dt = datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=offset_secs)
    return dt.strftime('%Y-%m-%dT%H:%M:%S.%f')[:-3] + 'Z'


def _cot_sa(uid, callsign):
    now, stale = _iso_now(), _iso_now(300)
    return (
        f'<event version="2.0" uid="{uid}" type="a-f-G-U-C" how="m-g" '
        f'time="{now}" start="{now}" stale="{stale}">'
        f'<point lat="35.0" lon="-110.0" hae="0.0" ce="10.0" le="10.0"/>'
        f'<detail><contact callsign="{callsign}"/>'
        f'<takv device="Synthetic" platform="ATAK-CIV" os="34" version="5.5.1.8"/>'
        f'<__group name="Cyan" role="Team Member"/></detail></event>'
    ).encode()


def _cot_marker(uid, callsign):
    now, stale = _iso_now(), _iso_now(300)
    return (
        f'<event version="2.0" uid="{uid}" type="a-u-G" how="h-g-i-g-o" '
        f'time="{now}" start="{now}" stale="{stale}">'
        f'<point lat="35.05" lon="-110.05" hae="0.0" ce="10.0" le="10.0"/>'
        f'<detail><contact callsign="{callsign}"/></detail></event>'
    ).encode()


def _read_for(sock, needle, timeout=4.0):
    sock.settimeout(0.3)
    buf = b''
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            chunk = sock.recv(65536)
            if not chunk:
                break
            buf += chunk
            if needle in buf:
                return True, buf.decode('utf-8', 'replace')
        except (TimeoutError, socket.timeout, ssl.SSLWantReadError):
            continue
        except OSError:
            break
    return (needle in buf), buf.decode('utf-8', 'replace')


def exercise(f):
    run, write, work = f['run'], f['write'], f['WORK']
    name, base = f['NAME'], f['BASE']
    dn = f['dn']
    network = name + '-net'
    proxy_name = name + '-adproxy'
    rabbit_name = name + '-rabbit'
    web_name = name + '-web'
    parser_name = name + '-parser'
    eud_name = name + '-eud'
    https_name = name + '-https'
    all_containers = [proxy_name, rabbit_name, web_name, parser_name, eud_name, https_name]

    report = f['REPORT']['ots_ad'] = {
        'image': OTS,
        'schema_shim': 'Transparent LDAPS proxy over pinned osixia/openldap:1.5.0 adding SINGLE-VALUE only to 2.5.4.3 (cn) in cn=subschema',
        'ldaps_peer_cert': 'Unrelated synthetic CA with mismatched hostname CN=wrong-host.invalid, SAN=DNS:wrong-host.invalid',
        'login_cases': [],
        'enrollment_cases': [],
        'marti_group_cases': [],
        'admin_group_cases': [],
        'streaming_cases': [],
    }

    # 1. Enable OpenLDAP ppolicy overlay and seed directional ots_blue_READ/WRITE groups + locked & admin accounts.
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

    ad_seed = (
        f'dn: ou=policies,{base}\nobjectClass: organizationalUnit\nou: policies\n\n'
        f'dn: cn=default,ou=policies,{base}\nobjectClass: device\nobjectClass: pwdPolicy\n'
        f'cn: default\npwdAttribute: userPassword\npwdLockout: TRUE\n\n'
        f'dn: {dn("locked")}\nobjectClass: inetOrgPerson\ncn: locked\nsn: Synthetic\nuid: locked\n'
        f'employeeType: active\nuserPassword: {f["password"]}\npwdAccountLockedTime: 000001010000Z\n\n'
        f'dn: {dn("adminuser")}\nobjectClass: inetOrgPerson\ncn: adminuser\nsn: Synthetic\nuid: adminuser\n'
        f'employeeType: active\nuserPassword: {f["password"]}\n\n'
        f'dn: cn=ots_admin,{base}\nobjectClass: groupOfNames\ncn: ots_admin\nmember: {dn("adminuser")}\n\n'
        f'dn: cn=ots_blue_WRITE,{base}\nobjectClass: groupOfNames\ncn: ots_blue_WRITE\n'
        f'member: {dn("sender")}\nmember: {dn("recipient")}\nmember: {dn("disabled")}\nmember: {dn("locked")}\n\n'
        f'dn: cn=ots_blue_READ,{base}\nobjectClass: groupOfNames\ncn: ots_blue_READ\n'
        f'member: {dn("sender")}\nmember: {dn("recipient")}\nmember: {dn("disabled")}\nmember: {dn("locked")}\n\n'
        f'dn: cn=ots_blue,{base}\nobjectClass: groupOfNames\ncn: ots_blue\n'
        f'member: {dn("sender")}\nmember: {dn("recipient")}\nmember: {dn("disabled")}\nmember: {dn("locked")}\n'
    )
    write('ad-seed.ldif', ad_seed)
    run('docker', 'cp', work/'ad-seed.ldif', name+':/tmp/ad-seed.ldif')
    run('docker', 'exec', name, 'ldapadd', '-x', '-D', 'cn=admin,'+base, '-y', '/tmp/admin.pass', '-f', '/tmp/ad-seed.ldif')

    # Verify native ppolicy lock rejects simple bind directly on OpenLDAP before starting OTS.
    write('user.pass', f['password'])
    run('docker', 'cp', work/'user.pass', name+':/tmp/user.pass')
    locked_bind = run('docker', 'exec', name, 'ldapwhoami', '-x', '-D', dn('locked'), '-y', '/tmp/user.pass', ok=False)
    active_bind = run('docker', 'exec', name, 'ldapwhoami', '-x', '-D', dn('sender'), '-y', '/tmp/user.pass', ok=False)
    assert active_bind.returncode == 0 and locked_bind.returncode != 0, (active_bind.stderr, locked_bind.stderr)
    report['openldap_ppolicy_direct_bind'] = {
        'active_sender_rc': active_bind.returncode,
        'locked_user_rc': locked_bind.returncode,
    }

    # 2. Generate a deliberately untrusted CA + mismatched-hostname server cert for the AD-schema LDAPS proxy.
    run('openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-keyout', 'rogue-ca.key', '-out', 'rogue-ca.crt',
        '-days', '1', '-subj', '/CN=Untrusted Rogue LDAP CA',
        '-addext', 'basicConstraints=critical,CA:TRUE', '-addext', 'keyUsage=critical,keyCertSign,cRLSign')
    run('openssl', 'req', '-new', '-newkey', 'rsa:2048', '-nodes', '-keyout', 'rogue-ldap.key', '-out', 'rogue-ldap.csr',
        '-subj', '/CN=wrong-host.invalid')
    write('rogue-ext', 'basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature,keyEncipherment\n'
          'subjectAltName=DNS:wrong-host.invalid\nextendedKeyUsage=serverAuth\n')
    run('openssl', 'x509', '-req', '-in', 'rogue-ldap.csr', '-CA', 'rogue-ca.crt', '-CAkey', 'rogue-ca.key',
        '-CAcreateserial', '-out', 'rogue-ldap.crt', '-days', '1', '-extfile', 'rogue-ext')
    write('ad_schema_proxy.py', PROXY_SCRIPT)

    data = work/'ots-data'
    data.mkdir(mode=0o700)
    config = {
        'OTS_DATA_FOLDER': '/data', 'OTS_CA_FOLDER': '/data/ca',
        'SQLALCHEMY_DATABASE_URI': 'sqlite:////data/ots.db',
        'OTS_RABBITMQ_SERVER_ADDRESS': 'rabbitmq',
        'OTS_CA_PASSWORD': secrets.token_hex(32),
        'SECURITY_PASSWORD_SALT': secrets.token_hex(32), 'SECRET_KEY': secrets.token_hex(32),
        'OTS_ENABLE_TCP_STREAMING_PORT': False, 'OTS_MEDIAMTX_ENABLE': False,
        'OTS_ENABLE_PLUGINS': False, 'OTS_LISTENER_ADDRESS': '0.0.0.0',
        'OTS_ENABLE_CHANNELS': True,
        'DEBUG': True,
        'OTS_ENABLE_LDAP': True, 'LDAP_HOST': 'directory-ad', 'LDAP_PORT': 636,
        'LDAP_USE_SSL': True, 'LDAP_BASE_DN': base, 'LDAP_USER_DN': '', 'LDAP_GROUP_DN': '',
        'LDAP_BIND_USER_DN': f['service'], 'LDAP_BIND_USER_PASSWORD': f['reader_password'],
        'LDAP_ALWAYS_SEARCH_BIND': True,
        'LDAP_USER_OBJECT_FILTER': '(&(objectClass=inetOrgPerson)(employeeType=active))',
        'LDAP_GROUP_OBJECT_FILTER': '(objectClass=groupOfNames)',
        'LDAP_GROUP_MEMBERS_ATTR': 'member', 'LDAP_USER_SEARCH_SCOPE': 'SUBTREE',
        'LDAP_GROUP_SEARCH_SCOPE': 'SUBTREE', 'LDAP_FAIL_AUTH_ON_MULTIPLE_FOUND': True,
        'OTS_LDAP_GROUP_PREFIX': 'ots_',
        'OTS_LDAP_PREFERENCE_ATTRIBUTE_PREFIX': 'ots_',
        'OTS_LDAP_ADMIN_GROUP': 'ots_admin',
    }
    write('ots-data/config.yml', json.dumps(config))
    write('rabbitmq.conf', 'deprecated_features.permit.transient_nonexcl_queues = true\n')
    (work/'rabbitmq.conf').chmod(0o644)

    try:
        run('docker', 'network', 'create', network)
        run('docker', 'network', 'connect', '--alias', 'directory', network, name)
        run('docker', 'run', '-d', '--name', proxy_name, '--network', network, '--network-alias', 'directory-ad',
            '-v', str(work)+':/fixture', '--entrypoint', 'python', PYTHON,
            '/fixture/ad_schema_proxy.py', '/fixture/rogue-ldap.crt', '/fixture/rogue-ldap.key',
            '/fixture/ca.crt', 'directory', '636', '/fixture/ad-proxy.log')
        run('docker', 'run', '-d', '--name', rabbit_name, '--network', network, '--network-alias', 'rabbitmq',
            '-v', str(work/'rabbitmq.conf')+':/etc/rabbitmq/conf.d/20-reference.conf:ro', RABBIT)
        for attempt in range(90):
            if run('docker', 'exec', '--user', 'rabbitmq', rabbit_name, 'rabbitmq-diagnostics', '-q', 'ping', ok=False).returncode == 0:
                break
            if attempt == 89:
                raise RuntimeError('RabbitMQ unavailable')
            time.sleep(2)
        run('docker', 'run', '-d', '--platform', 'linux/amd64', '--user', '0:0', '--name', web_name,
            '--network', network, '--network-alias', 'web', '-e', 'OTS_DATA_FOLDER=/data',
            '-v', str(data)+':/data', OTS)

        # Wait until OTS creates its CA and database before starting nginx (which loads /data/ca/ca.pem) and eud_handler.
        for attempt in range(120):
            if (data/'ca/ca.pem').is_file() and (data/'ots.db').is_file():
                p = run('docker', 'exec', web_name, 'python', '-c',
                        'import urllib.request; print(urllib.request.urlopen("http://127.0.0.1:8081/api/health", timeout=5).status)', ok=False)
                if p.returncode == 0 and p.stdout.strip() == '200':
                    break
            if attempt == 119:
                raise RuntimeError('OTS web health unavailable')
            time.sleep(2)

        write('nginx.conf', '''events {}
http {
  access_log off;
  server {
    listen 8443 ssl;
    server_name localhost;
    ssl_certificate /fixture/server.crt;
    ssl_certificate_key /fixture/server.key;
    ssl_client_certificate /ots-data/ca/ca.pem;
    ssl_verify_client optional;
    location / {
      proxy_pass http://web:8081;
      proxy_set_header Host $http_host;
      proxy_set_header X-Forwarded-Proto https;
      proxy_set_header X-Ssl-Cert $ssl_client_escaped_cert;
    }
  }
}
''')
        run('docker', 'run', '-d', '--name', https_name, '--network', network, '-p', '127.0.0.1::8443',
            '-v', str(work/'nginx.conf')+':/etc/nginx/nginx.conf:ro',
            '-v', str(work)+':/fixture:ro',
            '-v', str(data)+':/ots-data:ro', NGINX)
        https_port = int(run('docker', 'port', https_name, '8443').stdout.strip().rsplit(':', 1)[1])
        report['https'] = '127.0.0.1:' + str(https_port)

        run('docker', 'run', '-d', '--platform', 'linux/amd64', '--user', '0:0', '--name', parser_name,
            '--network', network, '-e', 'OTS_DATA_FOLDER=/data',
            '-v', str(data)+':/data', '--entrypoint', 'cot_parser', OTS)
        for attempt in range(30):
            exch = run('docker', 'exec', '--user', 'rabbitmq', rabbit_name,
                       'rabbitmqctl', 'list_exchanges', '-q', 'name', ok=False).stdout.splitlines()
            if 'cot' in exch:
                break
            time.sleep(1)

        run('docker', 'run', '-d', '--platform', 'linux/amd64', '--user', '0:0', '--name', eud_name,
            '--network', network, '-p', '127.0.0.1::8089', '-e', 'OTS_DATA_FOLDER=/data',
            '-v', str(data)+':/data', '--entrypoint', 'eud_handler', OTS, '--ssl')
        ssl_port = int(run('docker', 'port', eud_name, '8089').stdout.strip().rsplit(':', 1)[1])
        report['ssl_streaming'] = '127.0.0.1:' + str(ssl_port)

        report['version'] = run('docker', 'exec', web_name, 'python', '-c',
                                'import importlib.metadata; print(importlib.metadata.version("opentakserver"))').stdout.strip()
        assert report['version'] == '1.7.0'

        # Verify HTTPS frontend health
        tls_ctx = ssl.create_default_context(cafile=str(work/'ca.crt'))
        origin = f'https://localhost:{https_port}'

        def make_opener(certfile=None, keyfile=None):
            ctx = ssl.create_default_context(cafile=str(work/'ca.crt'))
            if certfile and keyfile:
                ctx.load_cert_chain(str(certfile), str(keyfile))
            return urllib.request.build_opener(
                urllib.request.HTTPSHandler(context=ctx),
                urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()),
            )

        def req(client, path, method='GET', body=None, headers=None):
            hdrs = {'Accept': 'application/json'}
            raw = None
            if body is not None:
                if isinstance(body, (bytes, bytearray)):
                    raw = bytes(body)
                else:
                    raw = json.dumps(body).encode()
                    hdrs['Content-Type'] = 'application/json'
            if headers:
                hdrs.update(headers)
            r = urllib.request.Request(origin + path, data=raw, method=method, headers=hdrs)
            try:
                with client.open(r, timeout=15) as resp:
                    text = resp.read().decode('utf-8', 'replace')
                    try:
                        return resp.status, json.loads(text)
                    except ValueError:
                        return resp.status, text
            except urllib.error.HTTPError as exc:
                text = exc.read().decode('utf-8', 'replace')
                try:
                    return exc.code, json.loads(text)
                except ValueError:
                    return exc.code, text

        for attempt in range(30):
            try:
                if req(make_opener(), '/api/health')[0] == 200:
                    break
            except OSError:
                pass
            time.sleep(1)

        def db_snapshot(user):
            db = sqlite3.connect(f'file:{data}/ots.db?mode=ro', uri=True)
            try:
                roles = [r[0] for r in db.execute(
                    'SELECT role.name FROM role JOIN roles_users ON role.id=roles_users.role_id '
                    'JOIN user ON user.id=roles_users.user_id WHERE user.username=? ORDER BY role.name', (user,))]
                groups_count = db.execute('SELECT COUNT(*) FROM groups').fetchone()[0]
                gu_count = db.execute('SELECT COUNT(*) FROM groups_users').fetchone()[0]
                return roles, groups_count, gu_count
            finally:
                db.close()

        def ldap_login(label, user, password):
            client = make_opener()
            st, setup = req(client, '/api/login')
            assert st == 200
            csrf = setup['response']['csrf_token']
            st, _ = req(client, '/api/ldap_login', method='POST',
                        body={'username': user, 'password': password, 'csrf_token': csrf})
            me_st, _ = req(client, '/api/me')
            roles, g_cnt, gu_cnt = db_snapshot(user)
            entry = {
                'case': label, 'user': user, 'login_status': st, 'me_status': me_st,
                'roles': roles, 'db_groups_count': g_cnt, 'db_groups_users_count': gu_cnt,
            }
            report['login_cases'].append(entry)
            return client, entry

        # A. Web LDAP login cases with scalar cn (including directional _READ/_WRITE + ots_blue + ppolicy locked)
        ldap_login('active member (scalar cn + _READ/_WRITE)', 'sender', f['password'])
        ldap_login('active recipient (scalar cn + _READ/_WRITE)', 'recipient', f['password'])
        ldap_login('active outsider (no groups)', 'outsider', f['password'])
        admin_client, _ = ldap_login('admin member (ots_admin)', 'adminuser', f['password'])
        ldap_login('disabled marker (employeeType=disabled)', 'disabled', f['password'])
        ldap_login('native ppolicy locked (employeeType=active)', 'locked', f['password'])
        ldap_login('wrong password', 'sender', secrets.token_hex(16))

        # B. Admin group mutation routes reject local GroupUser creation in LDAP mode
        for label, method, path, payload in [
            ('POST /api/groups', 'POST', '/api/groups', {'name': 'ots_blue'}),
            ('PUT /api/groups', 'PUT', '/api/groups', {'users': ['sender'], 'group_name': 'ots_blue', 'direction': 'IN'}),
            ('PUT /api/users/groups', 'PUT', '/api/users/groups', {'username': 'sender', 'groups': ['ots_blue'], 'direction': 'IN'}),
        ]:
            st, body = req(admin_client, path, method=method, body=payload)
            report['admin_group_cases'].append({
                'case': label, 'status': st,
                'error': body.get('error') if isinstance(body, dict) else str(body)[:120],
            })

        # C. Enroll sender, recipient, outsider through OTS Marti TLS enrollment (Basic auth -> LDAP)
        def enroll(user, password, client_uid):
            run('openssl', 'req', '-new', '-newkey', 'rsa:2048', '-nodes',
                '-keyout', f'ots-{user}.key', '-out', f'ots-{user}.csr', '-subj', f'/CN={user}')
            csr_pem = (work/f'ots-{user}.csr').read_bytes()
            basic = base64.b64encode(f'{user}:{password}'.encode()).decode()
            q = urllib.parse.urlencode({'clientUid': client_uid, 'version': '2'})
            st, body = req(make_opener(), f'/Marti/api/tls/signClient/v2?{q}', method='POST',
                           body=csr_pem, headers={'Authorization': 'Basic ' + basic, 'Content-Type': 'application/octet-stream'})
            cert_issued = False
            if st == 200 and isinstance(body, dict) and body.get('signedCert'):
                cert_pem = body['signedCert']
                if 'BEGIN CERTIFICATE' not in cert_pem:
                    cert_pem = '-----BEGIN CERTIFICATE-----\n' + cert_pem.strip() + '\n-----END CERTIFICATE-----\n'
                write(f'ots-{user}.crt', cert_pem)
                cert_issued = True
            report['enrollment_cases'].append({'user': user, 'status': st, 'cert_issued': cert_issued})
            return st, cert_issued

        assert enroll('sender', f['password'], 'ots-sender-uid') == (200, True)
        assert enroll('recipient', f['password'], 'ots-recipient-uid') == (200, True)
        assert enroll('outsider', f['password'], 'ots-outsider-uid') == (200, True)
        enroll('disabled', f['password'], 'ots-disabled-uid')
        enroll('locked', f['password'], 'ots-locked-uid')

        # D. Marti /Marti/api/groups/all & /Marti/api/groups/active
        sender_mtls = make_opener(work/'ots-sender.crt', work/'ots-sender.key')
        st, body = req(sender_mtls, '/Marti/api/groups/all')
        report['marti_group_cases'].append({
            'case': 'GET /Marti/api/groups/all with enrolled cert CN=sender',
            'status': st,
            'group_count': len(body.get('data', [])) if isinstance(body, dict) else None,
            'data': body.get('data') if isinstance(body, dict) else str(body)[:120],
        })

        # Sign a diagnostic cert with OTS's own CA whose CN is the full LDAP DN so get_user_groups(CN) matches groupOfNames member=<DN>.
        run('openssl', 'req', '-new', '-newkey', 'rsa:2048', '-nodes',
            '-keyout', 'ots-dn-sender.key', '-out', 'ots-dn-sender.csr', '-subj', f'/CN={dn("sender")}')
        write('client-ext', 'basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=clientAuth\n')
        run('openssl', 'x509', '-req', '-in', 'ots-dn-sender.csr',
            '-CA', str(data/'ca/ca.pem'), '-CAkey', str(data/'ca/ca-do-not-share.key'),
            '-passin', 'pass:' + config['OTS_CA_PASSWORD'],
            '-CAcreateserial', '-out', 'ots-dn-sender.crt', '-days', '1', '-extfile', 'client-ext')
        dn_mtls = make_opener(work/'ots-dn-sender.crt', work/'ots-dn-sender.key')
        st, body = req(dn_mtls, '/Marti/api/groups/all')
        _, g_cnt, gu_cnt = db_snapshot('sender')
        report['marti_group_cases'].append({
            'case': 'GET /Marti/api/groups/all with diagnostic cert CN=full LDAP DN',
            'status': st,
            'group_count': len(body.get('data', [])) if isinstance(body, dict) else None,
            'groups': [{'name': g.get('name'), 'direction': g.get('direction'), 'type': g.get('type')}
                       for g in body.get('data', [])] if isinstance(body, dict) else None,
            'db_groups_count_after': g_cnt,
            'db_groups_users_count_after': gu_cnt,
        })

        st, body = req(sender_mtls, '/Marti/api/groups/active?clientUid=ots-sender-uid', method='PUT',
                       body=[{'name': 'ots_blue', 'direction': 'IN', 'active': True}])
        report['marti_group_cases'].append({
            'case': 'PUT /Marti/api/groups/active with enrolled cert CN=sender',
            'status': st,
            'body': body if isinstance(body, dict) else str(body)[:120],
        })

        # E. Live SSL CoT streaming via unmodified OTS eud_handler --ssl
        # Wait until SSL port accepts connections.
        for attempt in range(40):
            try:
                with socket.create_connection(('127.0.0.1', ssl_port), timeout=1):
                    break
            except OSError:
                time.sleep(0.5)

        def connect_ssl_eud(user, cert_path=None, key_path=None):
            ctx = ssl.create_default_context(cafile=str(data/'ca/ca.pem'))
            # OTS generates its server cert with its own container CN/SAN, not localhost.
            ctx.check_hostname = False
            ctx.load_cert_chain(str(cert_path or work/f'ots-{user}.crt'),
                                str(key_path or work/f'ots-{user}.key'))
            raw = socket.create_connection(('127.0.0.1', ssl_port), timeout=10)
            return ctx.wrap_socket(raw)

        # E1. mTLS enrolled clients (sender, recipient, outsider)
        s_sock = connect_ssl_eud('sender')
        r_sock = connect_ssl_eud('recipient')
        o_sock = connect_ssl_eud('outsider')
        try:
            time.sleep(1.0)
            s_sock.sendall(_cot_sa('ots-sender-uid', 'SENDER'))
            r_sock.sendall(_cot_sa('ots-recipient-uid', 'RECIPIENT'))
            o_sock.sendall(_cot_sa('ots-outsider-uid', 'OUTSIDER'))
            time.sleep(2.5)
            # Drain initial SA announcements
            _read_for(r_sock, b'__drain__', timeout=0.6)
            _read_for(o_sock, b'__drain__', timeout=0.6)

            bindings_raw = run('docker', 'exec', '--user', 'rabbitmq', rabbit_name,
                               'rabbitmqctl', 'list_bindings', '-q', 'source_name', 'destination_name', 'routing_key').stdout
            group_bindings = sorted(
                line.replace('\t', ' ') for line in bindings_raw.splitlines()
                if line.startswith('groups\t')
            )

            marker_uid = 'rt28b-ots-ad-001'
            s_sock.sendall(_cot_marker(marker_uid, 'OTS-AD-TEST'))
            rec_got, _ = _read_for(r_sock, marker_uid.encode(), timeout=5.0)
            out_got, _ = _read_for(o_sock, marker_uid.encode(), timeout=5.0)
            _, g_cnt, gu_cnt = db_snapshot('sender')
            report['streaming_cases'].append({
                'case': 'mTLS SSL streaming: active ots_blue_WRITE/READ member -> recipient and outsider',
                'marker_uid': marker_uid,
                'recipient_delivered': rec_got,
                'outsider_delivered': out_got,
                'rabbitmq_groups_bindings': group_bindings,
                'db_groups_count': g_cnt,
                'db_groups_users_count': gu_cnt,
            })
        finally:
            for sock in (s_sock, r_sock, o_sock):
                try: sock.close()
                except OSError: pass

        # E2. CoT <auth> LDAP password authentication on SSL port (unregistered cert CN -> hits client_controller.py:175-211)
        run('openssl', 'req', '-new', '-newkey', 'rsa:2048', '-nodes',
            '-keyout', 'ots-unreg.key', '-out', 'ots-unreg.csr', '-subj', '/CN=not-a-db-user')
        run('openssl', 'x509', '-req', '-in', 'ots-unreg.csr',
            '-CA', str(data/'ca/ca.pem'), '-CAkey', str(data/'ca/ca-do-not-share.key'),
            '-passin', 'pass:' + config['OTS_CA_PASSWORD'],
            '-CAcreateserial', '-out', 'ots-unreg.crt', '-days', '1', '-extfile', 'client-ext')
        auth_sock = connect_ssl_eud('unreg', work/'ots-unreg.crt', work/'ots-unreg.key')
        try:
            auth_xml = f'<auth><cot username="sender" password="{f["password"]}" uid="ots-auth-uid"/></auth>'.encode()
            auth_sock.sendall(auth_xml)
            auth_sock.settimeout(3.0)
            closed_after_auth = False
            try:
                data_in = auth_sock.recv(4096)
                closed_after_auth = (data_in == b'')
            except (ConnectionResetError, ssl.SSLError, OSError):
                closed_after_auth = True
            report['streaming_cases'].append({
                'case': 'SSL CoT <auth> with valid LDAP password (unregistered cert CN)',
                'closed_immediately': closed_after_auth,
            })
        finally:
            try: auth_sock.close()
            except OSError: pass

        # E3. Native OpenLDAP ppolicy lock of sender AFTER enrollment -> check new web login AND new mTLS CoT session
        f['modify'](f'dn: {dn("sender")}\nchangetype: modify\nadd: pwdAccountLockedTime\npwdAccountLockedTime: 000001010000Z\n')
        _, locked_login = ldap_login('sender after native ppolicy lock', 'sender', f['password'])
        s2_sock = connect_ssl_eud('sender')
        r2_sock = connect_ssl_eud('recipient')
        try:
            time.sleep(1.0)
            s2_sock.sendall(_cot_sa('ots-sender-uid', 'SENDER'))
            r2_sock.sendall(_cot_sa('ots-recipient-uid', 'RECIPIENT'))
            time.sleep(2.0)
            _read_for(r2_sock, b'__drain__', timeout=0.5)
            locked_uid = 'rt28b-ots-ad-locked-002'
            s2_sock.sendall(_cot_marker(locked_uid, 'LOCKED-SENDER'))
            rec_got_locked, _ = _read_for(r2_sock, locked_uid.encode(), timeout=4.0)
            report['streaming_cases'].append({
                'case': 'New mTLS SSL session for previously-enrolled sender after native OpenLDAP ppolicy lock',
                'web_login_status_after_lock': locked_login['login_status'],
                'marker_uid': locked_uid,
                'recipient_delivered_despite_ldap_lock': rec_got_locked,
            })
        finally:
            for sock in (s2_sock, r2_sock):
                try: sock.close()
                except OSError: pass

        proxy_log = (work/'ad-proxy.log').read_text(errors='replace') if (work/'ad-proxy.log').is_file() else ''
        report['proxy_subschema_rewrites'] = proxy_log.count('rewritten with SINGLE-VALUE')
        report['ldaps_untrusted_wrong_host_accepted'] = (report['proxy_subschema_rewrites'] > 0)
        report['result'] = 'completed'
    finally:
        for container in all_containers:
            p = run('docker', 'logs', container, ok=False)
            write(container + '.log', p.stdout + p.stderr)
        run('docker', 'rm', '-f', *all_containers, ok=False)
        run('docker', 'network', 'disconnect', network, name, ok=False)
        run('docker', 'network', 'rm', network, ok=False)
