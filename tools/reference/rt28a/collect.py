"""Collect public RT-28a observations; never copy runtime secrets or keys."""
from pathlib import Path
import hashlib
import json
import subprocess
import sys

base = Path(sys.argv[1])
out = Path("docs/evidence/rt-28a-live")
out.mkdir(exist_ok=True)
env = dict(line.split("=",1) for line in (base/"runtime.env").read_text().splitlines() if "=" in line)
secrets = {env[key] for key in ["PASS","CAPASS","POSTGRES_PASSWORD"]}

def save(name,text):
    for secret in secrets:
        text = text.replace(secret,"REDACTED")
    assert "PRIVATE KEY-----" not in text
    (out/name).write_text("\n".join(line.rstrip() for line in text.splitlines()).rstrip()+"\n")

for name in ["reference.json","rusty.json","retry.json","rusty-retry.json","schema.txt","rusty-address.txt"]:
    save(name,(base/name).read_text())
for name in ["CoreConfig.xml","TAKIgniteConfig.xml","UserAuthenticationFile.xml"]:
    save(name,(base/"node"/name).read_text())
for name in ["takserver-messaging.log","takserver-config.log"]:
    save(name,(base/"node/logs"/name).read_text(errors="replace"))
save("rusty.log",(base/"rusty.log").read_text())
metadata = {"runtime_path":str(base),"rusty_commit":subprocess.check_output(["git","rev-parse","HEAD"],text=True).strip(),
            "reference_commit":"5187abd46d827d37cfc5708805eced197a837e49","sha256":{}}
for name,path in [("takserver.war",base/"node/takserver.war"),("schemamanager.jar",base/"node/schemamanager.jar"),("rusty-tak",Path("target/debug/rusty-tak"))]:
    metadata["sha256"][name] = hashlib.sha256(path.read_bytes()).hexdigest()
metadata["client_certificates"] = {}
for name in ["ca","rt26-a","rt26-sender","rt26-receiver"]:
    der = subprocess.check_output(["openssl","x509","-in",str(base/"node/certs/files"/(name+".pem")),"-outform","DER"])
    metadata["client_certificates"][name] = hashlib.sha256(der).hexdigest()
metadata["containers"] = []
for name in ["rt28a-live-db","rt28a-live-config","rt28a-live-messaging"]:
    item = json.loads(subprocess.check_output(["docker","inspect",name]))[0]
    metadata["containers"].append({"name":name,"image":item["Image"],"network_mode":item["HostConfig"]["NetworkMode"],
        "published_ports":item["NetworkSettings"]["Ports"],"state":item["State"],"command":[item["Path"],*item["Args"]]})
save("metadata.json",json.dumps(metadata,indent=2))
print("Collected public observations, configuration and artifact identities")
