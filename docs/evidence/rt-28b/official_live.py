"""Independent official 5.7 runtime; never mounts the RT-26 cache writable."""
import hashlib, json, pathlib, secrets, shutil, sys, time, xml.etree.ElementTree as ET

JAVA = 'eclipse-temurin@sha256:8fa8154a51eb54bcc7d2579576ed1003beeb81e1efd6b9b2e2bee92d3e42ece3'
DB = 'postgis/postgis@sha256:a2fc46b52819d25add4ed93d3da83e106e17ea3ace6883cce3791631c9820bb2'
PYTHON = 'sha256:aba912311cb843648d30f0817e36120f4627fb2ea38ad91e83a190344b75bf16'

def exercise(f):
    work, run, write = f['WORK'], f['run'], f['write']
    name = f['NAME']
    runtime = work/'official'
    runtime.mkdir(mode=0o700)
    report = f['REPORT']['official'] = {'source_commit': '5187abd46d827d37cfc5708805eced197a837e49', 'cases': [], 'artifacts': {}}
    for filename in ['takserver.war', 'schemamanager.jar', 'setenv.sh', 'logging-restrictsize.xml']:
        run('cp', '-c', pathlib.Path('/tmp/rt26-official-runtime/a')/filename, runtime/filename)
        report['artifacts'][filename] = hashlib.sha256((runtime/filename).read_bytes()).hexdigest()
    assert report['artifacts']['takserver.war'] == '7c1ecac74e88a98ef73d34ca4b2d5e773dea06c741e71c39e305df2581ea2401'
    assert report['artifacts']['schemamanager.jar'] == 'b08ea6ce9a3437fceb1bf381b067ef353351664bd8ed72482ad1e83933dae30e'
    for user in ['sender', 'recipient', 'disabled', 'outsider']:
        f['cert'](user)
    secret = secrets.token_hex(32)
    write('store.pass', secret)
    write('official.env', 'PASS='+secret+'\nPOSTGRES_PASSWORD='+secret+'\nPOSTGRES_USER=martiuser\nPOSTGRES_DB=cot\n')
    # DS password-authenticated queries run as the user; allow directory reads,
    # while the existing password-attribute ACL still denies password reads.
    write('official-acl.ldif', 'dn: olcDatabase={1}mdb,cn=config\nchangetype: modify\nreplace: olcAccess\nolcAccess: {0}to attrs=userPassword by self write by anonymous auth by * none\nolcAccess: {1}to * by users read by * none\n')
    run('docker', 'cp', work/'official-acl.ldif', name+':/tmp/official-acl.ldif')
    run('docker', 'exec', name, 'ldapmodify', '-Y', 'EXTERNAL', '-H', 'ldapi:///', '-f', '/tmp/official-acl.ldif')
    run('openssl', 'pkcs12', '-export', '-in', 'server.crt', '-inkey', 'server.key', '-certfile', 'ca.crt', '-name', 'server', '-out', 'official/server.p12', '-passout', 'file:store.pass')
    def java(*args):
        result = run('docker', 'run', '--rm', '--platform', 'linux/amd64', '--network', 'container:'+name, '--env-file', work/'official.env', '-v', str(work)+':/fixture', '-v', str(runtime)+':/opt/tak', '-w', '/opt/tak', JAVA, *args, ok=False)
        write('official-java-last.log', result.stdout+result.stderr)
        if result.returncode: raise RuntimeError('Java command failed; private official-java-last.log retained')
        return result
    java('keytool', '-importcert', '-noprompt', '-alias', 'root', '-file', '/fixture/ca.crt', '-keystore', '/opt/tak/trust.jks', '-storetype', 'JKS', '-storepass:env', 'PASS')
    trust_check = '--official-trust-check' in sys.argv
    if trust_check:
        run('openssl', 'req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-keyout', 'other-ca.key', '-out', 'other-ca.crt', '-days', '1', '-subj', '/CN=Unrelated synthetic CA')
        java('keytool', '-importcert', '-noprompt', '-alias', 'unrelated-root', '-file', '/fixture/other-ca.crt', '-keystore', '/opt/tak/unrelated-ldap-trust.jks', '-storetype', 'JKS', '-storepass:env', 'PASS')
        exported = java('keytool', '-exportcert', '-rfc', '-alias', 'unrelated-root', '-keystore', '/opt/tak/unrelated-ldap-trust.jks', '-storetype', 'JKS', '-storepass:env', 'PASS')
        assert exported.stdout.strip() == (work/'other-ca.crt').read_text().strip()
        assert exported.stdout.strip() != (work/'ca.crt').read_text().strip()
    ns = 'http://bbn.com/marti/xml/config'
    ET.register_namespace('', ns)
    tree = ET.parse(f['ROOT']/'docs/evidence/rt-26/official-5.7-continuation/a-CoreConfig.xml')
    cfg = tree.getroot()
    q = lambda tag: '{'+ns+'}'+tag
    network = cfg.find(q('network'))
    network.set('serverId', secrets.token_hex(16))
    for element in list(network): network.remove(element)
    ET.SubElement(network, q('input'), {'_name':'ldap-password','protocol':'tls','port':'28089','auth':'ldap'})
    ET.SubElement(network, q('input'), {'_name':'ldap-certificate','protocol':'tls','port':'28090'})
    ET.SubElement(network, q('connector'), {'_name':'https','port':'28443'})
    auth = cfg.find(q('auth'))
    auth.set('default', 'ldap')
    for element in list(auth): auth.remove(element)
    ldap = ET.SubElement(auth, q('ldap'), {'url':'ldaps://localhost:636','userstring':'uid={username},'+f['BASE'], 'style':'DS','nestedGroupLookup':'true','groupBaseRDN':f['BASE'],'groupNameExtractorRegex':'(?i)cn=(.*?)(?:,|$)','groupprefix':'cn=blue','updateinterval':'5','serviceAccountDN':f['service'],'serviceAccountCredential':f['reader_password'],'ldapsTruststore':'JKS','ldapsTruststoreFile':'unrelated-ldap-trust.jks' if trust_check else 'trust.jks','ldapsTruststorePass':secret,'x509groups':'true','x509addAnonymous':'false'})
    ET.SubElement(auth, q('File'), {'location':'UserAuthenticationFile.xml'})
    repository = cfg.find(q('repository'))
    repository.set('numDbConnections','10')
    repository.find(q('connection')).set('password',secret)
    tls = cfg.find(q('security')).find(q('tls'))
    tls.attrib.update(keystore='PKCS12',keystoreFile='server.p12',keystorePass=secret,truststore='JKS',truststoreFile='trust.jks',truststorePass=secret)
    fed = cfg.find(q('federation'))
    fed.set('enableFederation','false')
    for element in list(fed):
        if element.tag != q('federation-server'): fed.remove(element)
    fs = fed.find(q('federation-server'))
    fs.attrib.update(port='29000', v2port='29001', v1enabled='false', v2enabled='false')
    fs.find(q('tls')).attrib.update(tls.attrib)
    fs.find(q('federation-token-authentication')).set('port','29002')
    tree.write(runtime/'CoreConfig.xml', encoding='unicode')
    (runtime/'CoreConfig.xml').chmod(0o600)
    write('official/UserAuthenticationFile.xml', '<UserAuthenticationFile xmlns="http://bbn.com/marti/xml/bindings"/>')
    write('official/TAKIgniteConfig.xml', '<TAKIgniteConfiguration xmlns="http://bbn.com/marti/xml/config" igniteHost="127.0.0.1" ignitePoolSize="4"/>')
    shutil.copyfile(pathlib.Path(__file__).with_name('official_probe.py'), work/'official_probe.py')
    containers = [name+'-db', name+'-config', name+'-messaging']
    try:
        run('docker','run','-d','--platform','linux/amd64','--name',containers[0],'--network','container:'+name,'--env-file',work/'official.env',DB)
        for attempt in range(90):
            if run('docker','exec',containers[0],'pg_isready','-h','127.0.0.1','-U','martiuser','-d','cot',ok=False).returncode == 0: break
            if attempt == 89: raise RuntimeError('database unavailable')
            time.sleep(1)
        result = java('java','-XX:ActiveProcessorCount=2','-jar','schemamanager.jar','upgrade')
        write('official-schema.log',result.stdout+result.stderr)
        for profile, container in zip(['config','messaging'], containers[1:]):
            command = f'. ./setenv.sh; exec java -XX:ActiveProcessorCount=2 -Xmx1024m -Dspring.profiles.active={profile},duplicatelogs -jar takserver.war'
            run('docker','run','-d','--platform','linux/amd64','--name',container,'--network','container:'+name,'-v',str(runtime)+':/opt/tak','-w','/opt/tak',JAVA,'sh','-c',command)
            time.sleep(3)
        def probe(case, port, user):
            result = run('docker','run','--rm','--network','container:'+name,'-v',str(work)+':/fixture:ro','--entrypoint','python',PYTHON,'/fixture/official_probe.py',case,str(port),user)
            value = json.loads(result.stdout)
            report['cases'].append(value)
            write('official-progress.json', json.dumps(report, indent=2))
            return value
        if trust_check:
            # Keep the client-facing mTLS trust fixed. Change only the LDAP
            # trust store between the isolated negative and positive rounds.
            for attempt in range(90):
                value = probe('wrong-ldap-ca-certificate', 28090, 'sender')
                if value.get('tls'):
                    break
                if attempt == 89:
                    raise RuntimeError('client-facing certificate listener did not become ready')
                time.sleep(3)
            probe('wrong-ldap-ca-password', 28089, 'sender')
            probe('wrong-ldap-ca-outsider', 28090, 'outsider')
            errors = run('docker', 'logs', containers[2])
            logs = errors.stdout + errors.stderr
            messaging_log = runtime/'logs/takserver-messaging.log'
            if messaging_log.is_file():
                logs += messaging_log.read_text(errors='replace')
            write('official-wrong-ldap-ca.log', logs)
            report['ldap_trust_failure_logged'] = 'PKIX path building failed' in logs
            directory = run('docker', 'logs', name)
            write('official-wrong-ldap-ca-directory.log', directory.stdout + directory.stderr)

            run('docker', 'stop', *containers[1:])
            ldap.set('ldapsTruststoreFile', 'trust.jks')
            tree.write(runtime/'CoreConfig.xml', encoding='unicode')
            for container in containers[1:]:
                run('docker', 'start', container)
                time.sleep(3)
            for attempt in range(90):
                if probe('restored-ldap-ca-certificate', 28090, 'sender')['delivered']:
                    break
                if attempt == 89:
                    raise RuntimeError('trusted LDAP CA did not restore certificate delivery')
                time.sleep(3)
            assert probe('restored-ldap-ca-password', 28089, 'sender')['delivered']
            outsider = probe('restored-ldap-ca-outsider', 28090, 'outsider')
            assert outsider.get('tls') and not outsider['delivered'], outsider['case']
            report['result'] = 'completed'
            return
        for attempt in range(90):
            # No unverified connection is counted as readiness.
            value = probe('readiness',28090,'sender')
            if value.get('delivered'): break
            if attempt == 89: raise RuntimeError('official delivery readiness unavailable; private logs retained')
            time.sleep(3)
        for case, port, user in [('password-allowed',28089,'sender'),('invalid-password',28089,'sender'),('password-outsider',28089,'outsider'),('disabled-marker-password',28089,'disabled'),('certificate-outsider',28090,'outsider'),('disabled-marker-certificate',28090,'disabled')]:
            probe(case,port,user)
        f['modify'](f'dn: {f["GROUP"]}\nchangetype: modify\ndelete: member\nmember: {f["dn"]("sender")}\n')
        probe('removed-group-certificate',28090,'sender')
        f['modify'](f'dn: {f["GROUP"]}\nchangetype: modify\nadd: member\nmember: {f["dn"]("sender")}\n')
        probe('restored-group-certificate',28090,'sender')
        # Stop only slapd, keeping its network namespace alive for Java/Postgres.
        run('docker','exec',name,'sh','-c','pkill -STOP slapd')
        probe('directory-unresponsive-certificate',28090,'sender')
        run('docker','exec',name,'sh','-c','pkill -CONT slapd')
        report['result']='completed'
    finally:
        for container in containers:
            result=run('docker','logs',container,ok=False)
            write(container+'.log',result.stdout+result.stderr)
        run('docker','rm','-f','-v',*containers,ok=False)
        # Save only a redacted config in public evidence later.
        report['ports']={'password_tls':28089,'certificate_tls':28090,'ldap':636,'database':5432,'https_not_started':28443}
