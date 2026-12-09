"""Start an isolated RT-28a reference from the retained RT-26 synthetic runtime.

Prints only the private runtime path and public process results, never secrets.
Usage: python3 tools/reference/rt28a/runtime.py
Cleanup: docker rm -f -v rt28a-live-config rt28a-live-messaging rt28a-live-db
"""
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import xml.etree.ElementTree as ET

JAVA = "eclipse-temurin:17-jdk-jammy@sha256:8fa8154a51eb54bcc7d2579576ed1003beeb81e1efd6b9b2e2bee92d3e42ece3"
DB = "postgis/postgis:15-3.3@sha256:a2fc46b52819d25add4ed93d3da83e106e17ea3ace6883cce3791631c9820bb2"


def run(*args):
    return subprocess.run(args, check=True, capture_output=True, text=True).stdout


if __name__ == "__main__":
    old = Path("/tmp/rt26-official-runtime")
    base = Path(tempfile.mkdtemp(prefix="rt28a-live-"))
    Path("/tmp/rt28a-live-path").write_text(str(base))
    node = base / "node"
    node.mkdir(mode=0o700)
    for name in ["CoreConfig.xml", "TAKIgniteConfig.xml", "UserAuthenticationFile.xml",
                 "setenv.sh", "logging-restrictsize.xml", "takserver.war", "schemamanager.jar"]:
        shutil.copy2(old / "a" / name, node / name)
    shutil.copytree(old / "a/certs", node / "certs")
    shutil.copy2(old / "runtime.env", base / "runtime.env")
    ns = "http://bbn.com/marti/xml/config"
    ET.register_namespace("", ns)
    tree = ET.parse(node / "CoreConfig.xml")
    root = tree.getroot()
    for element in root.iter():
        if element.tag.endswith("input"):
            element.set("port", "28089")
        if element.tag.endswith("connector"):
            element.set("port", str(int(element.get("port")) + 20000))
        if element.tag.endswith("connection") and element.get("url", "").startswith("jdbc:"):
            element.set("url", "jdbc:postgresql://127.0.0.1:15432/cot")
        if element.tag.endswith("federation"):
            element.set("enableFederation", "false")
        if element.tag.endswith("federation-outgoing"):
            element.set("enabled", "false")
    tree.write(node / "CoreConfig.xml", encoding="UTF-8", xml_declaration=True)
    print("Private runtime:", base, flush=True)
    run("docker", "run", "-d", "--name", "rt28a-live-db", "--platform", "linux/amd64",
        "--network", "none", "--env-file", str(base / "runtime.env"), DB,
        "postgres", "-c", "listen_addresses=127.0.0.1", "-p", "15432")
    for _ in range(60):
        ready = subprocess.run(["docker", "exec", "rt28a-live-db", "pg_isready",
                                "-p", "15432", "-U", "martiuser", "-d", "cot"], capture_output=True)
        if ready.returncode == 0:
            break
        time.sleep(1)
    else:
        raise RuntimeError("database not ready")
    run("docker", "exec", "rt28a-live-db", "psql", "-p", "15432", "-U", "martiuser",
        "-d", "cot", "-c", "CREATE EXTENSION IF NOT EXISTS postgis")
    common = ["--platform", "linux/amd64", "--network", "container:rt28a-live-db",
              "--mount", f"type=bind,src={node},dst=/opt/tak", "-w", "/opt/tak"]
    schema = run("docker", "run", "--rm", *common, JAVA,
                 "java", "-XX:ActiveProcessorCount=2", "-jar", "schemamanager.jar", "upgrade")
    (base / "schema.txt").write_text(schema)
    for profile, heap in [("config", 512), ("messaging", 1024)]:
        command = (". ./setenv.sh; exec java -XX:ActiveProcessorCount=2 "
                   f"-Xmx{heap}m -Dkeystore.pkcs12.legacy "
                   f"-Dspring.profiles.active={profile},duplicatelogs -jar takserver.war")
        run("docker", "run", "-d", "--name", "rt28a-live-" + profile, *common,
            JAVA, "bash", "-c", command)
        print("Started", profile, flush=True)
