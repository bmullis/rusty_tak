"""Run the same scripted exchange against a private managed Rusty listener.

Usage: python3 tools/reference/rt28a/rusty_live.py PRIVATE_RUNTIME_DIRECTORY
Requires cargo build --locked; reuses only the copied synthetic reference PKI.
"""
from pathlib import Path
import os
import subprocess
import sys

base = Path(sys.argv[1])
certs = base / "node/certs/files"
env = os.environ.copy()
env.update(line.split("=",1) for line in (base / "runtime.env").read_text().splitlines() if "=" in line)
subprocess.run(["openssl","pkey","-in",str(certs / "rt26-a.key"),"-passin","env:PASS",
                "-out",str(base / "rusty-server.key")],env=env,check=True,capture_output=True)
(base / "rusty-server.key").chmod(0o600)
binary = str(Path("target/debug/rusty-tak").resolve())
store = str(base / "rusty-devices.db")

def command(*args):
    return subprocess.run([binary,*args],capture_output=True,text=True,check=True).stdout.strip()

command("device","init","--store",store)
command("channel","create","--store",store,"--name","RT28A")
for name in ["rt26-sender","rt26-receiver"]:
    leaf = base / (name+"-leaf.pem")
    subprocess.run(["openssl","x509","-in",str(certs/(name+".pem")),"-out",str(leaf)],check=True,capture_output=True)
    identity = command("device","create","--store",store,"--cert",str(leaf))
    command("channel","set","--store",store,"--name","RT28A","--id",identity,"--mode","both")
with (base / "rusty.log").open("w") as log:
    server = subprocess.Popen([binary,"--bind","127.0.0.1:0","--cert",str(certs/"rt26-a.pem"),
        "--key",str(base/"rusty-server.key"),"--client-ca",str(certs/"ca.pem"),"--device-store",store,
        "--encoding","tak-v1"],stdout=subprocess.PIPE,stderr=log,text=True)
    try:
        line = server.stdout.readline().strip()
        if not line.startswith("Listening on "):
            raise RuntimeError("Rusty listener did not start")
        address = line.removeprefix("Listening on ")
        (base / "rusty-address.txt").write_text(address+"\n")
        print(line,flush=True)
        result = subprocess.run([sys.executable,"tools/reference/rt28a/live.py","--root",str(certs),
            "--port",address.rsplit(":",1)[1],"--label","rusty-integrated-main","--output",str(base/"rusty.json")],env=env)
    finally:
        server.terminate()
        server.wait(timeout=15)
raise SystemExit(result.returncode)
