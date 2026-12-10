"""Save only sanitized runtime evidence; never copy generated identity material."""
from pathlib import Path
import hashlib
import gzip
import json
import subprocess

base = Path('/tmp/rt27a-official-runtime')
out = Path(__file__).parent
secret = dict(line.split('=',1) for line in (base/'runtime.env').read_text().splitlines())['PASS']
for name in ['CoreConfig.xml','TAKIgniteConfig.xml','UserAuthenticationFile.xml']:
    text = (base/'official'/name).read_text().replace(secret,'REDACTED')
    (out/name).write_text(text.rstrip()+'\n')
for name in ['schema.log']:
    (out/name).write_text((base/name).read_text().replace(secret,'REDACTED'))
logs = []
for path in sorted((base/'official/logs').glob('takserver-messaging*')):
    logs.append(gzip.decompress(path.read_bytes()).decode(errors='replace') if path.suffix == '.gz' else path.read_text(errors='replace'))
(out/'official-messaging.log').write_text('\n'.join(line.rstrip() for line in '\n'.join(logs).replace(secret,'REDACTED').splitlines()).rstrip()+'\n')
rust_logs = sorted(base.glob('rusty-[0-9]*.log'))[-3:]
(out/'rusty-runtime.log').write_text('\n'.join(p.read_text() for p in rust_logs).replace(secret,'REDACTED'))
pins = {'source_commit':subprocess.check_output(['git','-C','/tmp/rt26-official-57','rev-parse','HEAD'],text=True).strip(),
    'rust_base_commit':'f6d7d056b0ff897b91c424054cddc18a4c039046',
    'python':subprocess.check_output(['python3','--version'],text=True).strip(),
    'rust':subprocess.check_output(['rustc','--version'],text=True).strip(),
    'grpc_dependencies':subprocess.check_output(['/tmp/rt27a-venv/bin/pip','freeze'],text=True).splitlines(),
    'artifacts':{},'certificates':{}}
for name in ['takserver.war','schemamanager.jar']:
    pins['artifacts'][name] = hashlib.sha256((Path('/tmp/rt26-official-runtime/a')/name).read_bytes()).hexdigest()
for node in ['official','rusty','untrusted']:
    for name in ['ca', 'rt27a-'+node]:
        der = subprocess.check_output(['openssl','x509','-in',str(base/node/'certs/files'/(name+'.pem')),'-outform','DER'])
        pins['certificates'][node+'/'+name] = hashlib.sha256(der).hexdigest()
(out/'pins.json').write_text(json.dumps(pins,indent=2)+'\n')
containers = json.loads(subprocess.check_output(['docker','inspect','rt27a-db','rt27a-config','rt27a-messaging']))
safe = [{'name':c['Name'],'image':c['Image'],'state':c['State'],
         'network_mode':c['HostConfig']['NetworkMode'],'published_ports':c['NetworkSettings']['Ports'],
         'mounts':[{'destination':m['Destination'],'read_write':m['RW']} for m in c['Mounts']]} for c in containers]
(out/'runtime.json').write_text(json.dumps(safe,indent=2)+'\n')
