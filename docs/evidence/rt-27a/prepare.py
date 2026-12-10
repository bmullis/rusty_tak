"""Prepare isolated resources using the read-only RT26 reference artifacts."""
from pathlib import Path
import secrets
import shutil
import subprocess
import xml.etree.ElementTree as E

BASE = Path('/tmp/rt27a-official-runtime')
JAVA = 'eclipse-temurin:17-jdk-jammy@sha256:8fa8154a51eb54bcc7d2579576ed1003beeb81e1efd6b9b2e2bee92d3e42ece3'
SOURCE = Path('/tmp/rt26-official-57/src/takserver-core')

def run(*args):
    subprocess.run(args, check=True)

if __name__ == '__main__':
    BASE.mkdir(mode=0o700)
    secret = secrets.token_hex(24)
    env = BASE / 'runtime.env'
    env.write_text('\n'.join(['POSTGRES_USER=martiuser', 'POSTGRES_DB=cot',
        'POSTGRES_PASSWORD='+secret, 'PASS='+secret, 'CAPASS='+secret,
        'STATE=Arizona', 'CITY=Synthetic', 'ORGANIZATIONAL_UNIT=RT27A'])+'\n')
    env.chmod(0o600)
    for name in ['official', 'rusty', 'untrusted']:
        node = BASE / name
        node.mkdir(mode=0o700)
        shutil.copytree(SOURCE / 'scripts/certs', node / 'certs')
        with (BASE / (name+'-certs.log')).open('w') as log:
            subprocess.run(['docker', 'run', '--rm', '--network', 'none', '--env-file', str(env),
                '-v', str(node)+':/opt/tak', '-w', '/opt/tak/certs', JAVA, 'bash', '-c',
                './makeRootCa.sh --ca-name rt27a-'+name+'-ca && ./makeCert.sh server rt27a-'+name+
                ' && ./makeCert.sh client rt27a-sender && ./makeCert.sh client rt27a-receiver'],
                check=True, stdout=log, stderr=subprocess.STDOUT)
    node = BASE / 'official'
    for name in ['setenv.sh', 'logging-restrictsize.xml']:
        shutil.copy('/tmp/rt26-official-runtime/a/'+name, node / name)
    ns = 'http://bbn.com/marti/xml/config'
    E.register_namespace('', ns)
    tree = E.parse('docs/evidence/rt-26/official-5.7-continuation/a-CoreConfig.xml')
    root = tree.getroot()
    for el in root.iter():
        for key, value in list(el.attrib.items()):
            if value == 'REDACTED': el.set(key, secret)
            if 'rt26-a.jks' in value: el.set(key, value.replace('rt26-a', 'rt27a-official'))
    root.find('{'+ns+'}network').set('serverId', secrets.token_hex(16))
    fed = root.find('{'+ns+'}federation')
    for el in list(fed):
        if el.tag.rsplit('}', 1)[-1] in ['federation-outgoing', 'federate', 'federateCA']:
            fed.remove(el)
    fingerprint = subprocess.check_output(['openssl', 'x509', '-in', str(BASE/'rusty/certs/files/ca.pem'),
        '-noout', '-fingerprint', '-sha256'], text=True).strip().split('=')[1]
    policy = E.SubElement(fed, '{'+ns+'}federateCA', fingerprint=fingerprint)
    for direction in ['inboundGroup', 'outboundGroup']:
        E.SubElement(policy, '{'+ns+'}'+direction).text = 'RT27A'
    tree.write(node / 'CoreConfig.xml', encoding='UTF-8', xml_declaration=True)
    (node / 'TAKIgniteConfig.xml').write_text('<TAKIgniteConfiguration xmlns="'+ns+'" igniteHost="127.0.0.1" ignitePoolSize="4"/>\n')
    (node / 'UserAuthenticationFile.xml').write_text('<UserAuthenticationFile xmlns="http://bbn.com/marti/xml/bindings"><User identifier="rt27a-sender"><groupList>RT27A</groupList></User><User identifier="rt27a-receiver"><groupList>RT27A</groupList></User></UserAuthenticationFile>\n')
    run('docker', 'run', '--rm', '--network', 'none', '--env-file', str(env), '-v', str(BASE)+':/runtime', JAVA,
        'keytool', '-importcert', '-noprompt', '-alias', 'rt27a-rusty-ca', '-file', '/runtime/rusty/certs/files/ca.pem',
        '-keystore', '/runtime/official/certs/files/fed-truststore.jks', '-storepass:env', 'PASS')
    run('docker', 'network', 'create', '--internal', 'rt27a-isolated')
    run('docker', 'run', '-d', '--name', 'rt27a-db', '--network', 'rt27a-isolated', '--env-file', str(env),
        '-p', '127.0.0.1:29001:9001', '-p', '127.0.0.1:28089:8089',
        'postgis/postgis:15-3.3@sha256:a2fc46b52819d25add4ed93d3da83e106e17ea3ace6883cce3791631c9820bb2')
