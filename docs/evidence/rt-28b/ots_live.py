"""Real pinned OTS HTTP login over a verified HTTPS frontend, ordinary YAML config."""
import http.cookiejar
import json
import secrets
import sqlite3
import ssl
import time
import sys
import urllib.error
import urllib.request

OTS = 'ghcr.io/brian7704/opentakserver@sha256:03f0e19c9fc114ecce86407ec7e902f04464d2bb906c622d754e08be39b1c341'
RABBIT = 'rabbitmq@sha256:d74949457982b2e9d353f8c983f6b490b3b19b83c75209761c338df4c886fc52'
NGINX = 'nginx@sha256:a8b39bd9cf0f83869a2162827a0caf6137ddf759d50a171451b335cecc87d236'


def exercise(f):
    run, write, work = f['run'], f['write'], f['WORK']
    name, base = f['NAME'], f['BASE']
    network = name + '-net'
    names = [name + suffix for suffix in ['-rabbit', '-web', '-https']]
    report = f['REPORT']['ots'] = {'image': OTS, 'cases': []}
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
        'OTS_ENABLE_LDAP': True, 'LDAP_HOST': 'directory', 'LDAP_PORT': 636,
        'LDAP_USE_SSL': True, 'LDAP_BASE_DN': base, 'LDAP_USER_DN': '', 'LDAP_GROUP_DN': '',
        'LDAP_BIND_USER_DN': f['service'], 'LDAP_BIND_USER_PASSWORD': f['reader_password'],
        'LDAP_ALWAYS_SEARCH_BIND': True,
        'LDAP_USER_OBJECT_FILTER': '(&(objectClass=inetOrgPerson)(employeeType=active))',
        'LDAP_GROUP_OBJECT_FILTER': '(objectClass=groupOfNames)',
        'LDAP_GROUP_MEMBERS_ATTR': 'member', 'LDAP_USER_SEARCH_SCOPE': 'SUBTREE',
        'LDAP_GROUP_SEARCH_SCOPE': 'SUBTREE', 'LDAP_FAIL_AUTH_ON_MULTIPLE_FOUND': True,
        'OTS_LDAP_PREFERENCE_ATTRIBUTE_PREFIX': 'blue',
    }
    if '--ots-cn-only' in sys.argv:
        config['LDAP_GET_GROUP_ATTRIBUTES'] = ['cn']
        report['configuration_variant'] = 'LDAP_GET_GROUP_ATTRIBUTES=[cn]'
    if '--ots-no-groups' in sys.argv:
        config['LDAP_SEARCH_FOR_GROUPS'] = False
        report['configuration_variant'] = 'LDAP_SEARCH_FOR_GROUPS=false (no group qualification)'
    write('ots-data/config.yml', json.dumps(config))
    write('nginx.conf', '''events {}
http { access_log off; server { listen 8443 ssl; server_name localhost;
ssl_certificate /fixture/server.crt; ssl_certificate_key /fixture/server.key;
location / { proxy_pass http://web:8081; proxy_set_header Host $http_host;
proxy_set_header X-Forwarded-Proto https; proxy_set_header X-Ssl-Cert ""; } } }
''')
    write('rabbitmq.conf', 'deprecated_features.permit.transient_nonexcl_queues = true\n')
    (work/'rabbitmq.conf').chmod(0o644)
    try:
        run('docker', 'network', 'create', network)
        run('docker', 'network', 'connect', '--alias', 'directory', network, name)
        run('docker', 'run', '-d', '--name', names[0], '--network', network, '--network-alias', 'rabbitmq', '-v', str(work/'rabbitmq.conf')+':/etc/rabbitmq/conf.d/20-reference.conf:ro', RABBIT)
        for attempt in range(90):
            if run('docker', 'exec', '--user', 'rabbitmq', names[0], 'rabbitmq-diagnostics', '-q', 'ping', ok=False).returncode == 0:
                break
            if attempt == 89: raise RuntimeError('RabbitMQ unavailable')
            time.sleep(2)
        run('docker', 'run', '-d', '--platform', 'linux/amd64', '--user', '0:0', '--name', names[1], '--network', network, '--network-alias', 'web', '-e', 'OTS_DATA_FOLDER=/data', '-v', str(data)+':/data', OTS)
        run('docker', 'run', '-d', '--name', names[2], '--network', network, '-p', '127.0.0.1::8443', '-v', str(work/'nginx.conf')+':/etc/nginx/nginx.conf:ro', '-v', str(work)+':/fixture:ro', NGINX)
        port = int(run('docker', 'port', names[2], '8443').stdout.strip().rsplit(':', 1)[1])
        report['https'] = '127.0.0.1:'+str(port)
        context = ssl.create_default_context(cafile=str(work/'ca.crt'))
        origin = f'https://localhost:{port}'

        def opener():
            return urllib.request.build_opener(urllib.request.HTTPSHandler(context=context), urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))

        def request(client, path, body=None):
            req = urllib.request.Request(origin+path, data=None if body is None else json.dumps(body).encode(), headers={'Accept': 'application/json', 'Content-Type': 'application/json'})
            try:
                with client.open(req, timeout=15) as response:
                    return response.status, json.loads(response.read())
            except urllib.error.HTTPError as e:
                raw = e.read()
                try: payload = json.loads(raw)
                except ValueError: payload = {}
                return e.code, payload

        for attempt in range(120):
            try:
                if request(opener(), '/api/health')[0] == 200: break
            except (OSError, ValueError): pass
            if attempt == 119: raise RuntimeError('OTS health unavailable; see private logs')
            time.sleep(2)
        report['version'] = run('docker', 'exec', names[1], 'python', '-c', 'import importlib.metadata; print(importlib.metadata.version("opentakserver"))').stdout.strip()
        assert report['version'] == '1.7.0'

        def roles(user):
            db = sqlite3.connect(f'file:{data}/ots.db?mode=ro', uri=True)
            try:
                # Read only the user's role names, never password hashes/tokens.
                return [r[0] for r in db.execute('SELECT role.name FROM role JOIN roles_users ON role.id=roles_users.role_id JOIN user ON user.id=roles_users.user_id WHERE user.username=? ORDER BY role.name', (user,))]
            finally: db.close()

        def login(label, user, password):
            client = opener()
            status, setup = request(client, '/api/login')
            assert status == 200
            csrf = setup['response']['csrf_token']
            status, result = request(client, '/api/ldap_login', {'username': user, 'password': password, 'csrf_token': csrf})
            response = result.get('response', {})
            def has_token(value):
                return isinstance(value, dict) and any((key in ('authentication_token', 'auth_token') and bool(item)) or has_token(item) for key, item in value.items())
            granted = has_token(result)
            me_status = request(client, '/api/me')[0]
            report['cases'].append({'case': label, 'status': status, 'token_issued': granted, 'session_me_status': me_status, 'response_keys': sorted(response.keys()), 'roles': roles(user)})
            return client, granted

        _, allowed = login('active member', 'sender', f['password'])
        report['active_member_token_issued'] = allowed
        login('invalid password', 'sender', secrets.token_hex(24))
        login('empty password', 'sender', '')
        login('disabled account under active filter', 'disabled', f['password'])
        outsider_client, _ = login('active outsider', 'outsider', f['password'])
        f['modify'](f'dn: {f["GROUP"]}\nchangetype: modify\ndelete: member\nmember: {f["dn"]("sender")}\n')
        login('removed group next login', 'sender', f['password'])
        run('docker', 'stop', name)
        login('directory outage', 'recipient', f['password'])
        report['existing_outsider_session_during_outage_me_status'] = request(outsider_client, '/api/me')[0]
        report['ldaps_trust'] = 'OTS accepted generated private CA without CA installation or TLS context configuration; encryption observed, peer verification not established'
        report['result'] = 'completed'
    finally:
        for container in names:
            p = run('docker', 'logs', container, ok=False)
            write(container+'.log', p.stdout+p.stderr)
            if container == names[1] and "AttributeError: 'list' object has no attribute 'startswith'" in p.stdout+p.stderr:
                report['observed_group_mapping_exception'] = "ldap_api.py save_user: AttributeError: 'list' object has no attribute 'startswith'"
        run('docker', 'rm', '-f', *names, ok=False)
        run('docker', 'network', 'disconnect', network, name, ok=False)
        run('docker', 'network', 'rm', network, ok=False)
