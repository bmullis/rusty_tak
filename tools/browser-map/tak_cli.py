"""Install-free CLI for a managed local Rusty TAK workspace."""

import argparse
from contextlib import contextmanager
import fcntl
from http.client import HTTPConnection, HTTPException
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Event, Thread
import time
import webbrowser

from demo import HERE, ROOT, USGS_TILES, build, marker, move_tracks, openssl_command, preview, provision, publish
from local_map import LocalMap

ENTRY = ROOT / "tak"
DEFAULT = Path.home() / ".local/share/rusty-tak/workspaces/default"
UID = re.compile(r"[A-Za-z0-9_.:-]{1,96}\Z")


class Workspace:
    def __init__(self, path):
        self.path = Path(path).expanduser().resolve()
        self.state_file = self.path / "state.json"
        self.log = self.path / "launcher.log"

    def check_directory(self):
        metadata = self.path.stat()
        if metadata.st_uid != os.getuid() or metadata.st_mode & 0o077:
            raise RuntimeError(f"Workspace must be owned by you and private (0700): {self.path}")

    @contextmanager
    def lock(self):
        self.path.mkdir(mode=0o700, parents=True, exist_ok=True)
        self.check_directory()
        with (self.path / ".lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            yield

    def state(self):
        try:
            self.check_directory()
            return json.loads(self.state_file.read_text())
        except FileNotFoundError:
            return None

    def contact(self, state, *, stop=False):
        if state is None:
            return False
        connection = HTTPConnection("127.0.0.1", state["port"], timeout=1)
        path = "/__tak/down" if stop else "/__tak/status"
        try:
            connection.request("POST" if stop else "GET", path,
                               headers={"Authorization": f"Bearer {state['control']}"})
            with connection.getresponse() as response:
                return response.status == 204
        except (OSError, HTTPException):
            return False
        finally:
            connection.close()

    def status(self):
        state = self.state()
        if not self.contact(state):
            return {"running": False, "workspace": str(self.path)}
        return {
            "running": True, "workspace": str(self.path),
            "map_url": f"http://127.0.0.1:{state['port']}/open/{state['view']}",
            "cot_address": f"localhost:{state['cot_port']}",
            "authenticated_map_url": f"https://localhost:{state['map_port']}/map/",
            "imagery": state["imagery"], "demo": state["demo"],
        }

    def up(self, *, demo=False, imagery=False):
        with self.lock():
            current = self.status()
            if current["running"]:
                if (demo and not current["demo"]) or (imagery and not current["imagery"]):
                    raise RuntimeError("Workspace is already running. Run tak down before changing options.")
                return current
            openssl = openssl_command()
            binary = build()
            command = [sys.executable, str(ENTRY), "_serve", str(self.path), str(binary), openssl]
            if demo:
                command.append("--demo")
            if imagery:
                command.append("--imagery")
            with self.log.open("w") as log:
                child = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=log,
                                         stderr=log, start_new_session=True)
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline and child.poll() is None:
                status = self.status()
                if status["running"]:
                    return status
                time.sleep(.1)
            if child.poll() is None:
                child.terminate()
                child.wait(timeout=10)
            raise RuntimeError(f"Workspace failed to start. See {self.log}.")

    def down(self):
        with self.lock():
            state = self.state()
            if not self.contact(state, stop=True):
                return self.status()
            deadline = time.monotonic() + 12
            while self.state_file.exists() and time.monotonic() < deadline:
                time.sleep(.1)
            if self.state_file.exists():
                raise RuntimeError(f"Workspace did not finish shutting down. See {self.log}.")
            return self.status()

    def send(self, name, lat, lon, *, uid=None, ttl=90):
        if not isinstance(name, str) or not name.strip() or len(name) > 80 or not name.isprintable():
            raise ValueError("Marker name must be 1–80 printable characters.")
        if (type(lat) not in (int, float) or type(lon) not in (int, float)
                or not -90 <= lat <= 90 or not -180 <= lon <= 180):
            raise ValueError("Latitude must be between -90 and 90 and longitude between -180 and 180.")
        if type(ttl) is not int or not 1 <= ttl <= 120:
            raise ValueError("Marker lifetime must be an integer from 1 to 120 seconds.")
        if uid is None:
            uid = secrets.token_hex(12)
        if not isinstance(uid, str) or not UID.fullmatch(uid):
            raise ValueError("Use a UID with 1–96 ASCII letters, digits, dots, underscores, colons or hyphens.")
        with self.lock():
            state = self.state()
            if not self.contact(state):
                raise RuntimeError("Workspace is stopped. Run tak up first.")
            session = LocalMap(Path(state["runtime"]), None, None, None)
            publish(session.client("sender"), state["cot_port"], [marker(uid, name, lat, lon, ttl=ttl)])
        return {"sent": True, "uid": uid, "name": name, "latitude": lat, "longitude": lon}

    def serve(self, binary, openssl, *, demo, imagery):
        self.check_directory()
        with (self.path / ".owner").open("a") as owner:
            try:
                fcntl.flock(owner, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                raise RuntimeError("A server already owns this workspace.") from None
            self.state_file.unlink(missing_ok=True)
            self.run_server(binary, openssl, demo=demo, imagery=imagery)

    def run_server(self, binary, openssl, *, demo, imagery):
        stop = Event()
        signal.signal(signal.SIGTERM, lambda *_: stop.set())
        signal.signal(signal.SIGINT, lambda *_: stop.set())
        try:
            with TemporaryDirectory(prefix="run-", dir=self.path) as directory:
                session = LocalMap(Path(directory), Path(binary), openssl, HERE / "dist")
                provision(session)
                session.start(USGS_TILES if imagery else None)
                try:
                    control = secrets.token_urlsafe(32)
                    server, view = preview(session, (control, stop))
                    with server:
                        server.timeout = .25
                        state = {"runtime": directory, "port": server.server_port,
                                 "cot_port": session.cot_port, "map_port": session.map_port,
                                 "control": control, "view": view, "demo": demo, "imagery": imagery}
                        staged = self.state_file.with_suffix(".tmp")
                        staged.write_text(json.dumps(state))
                        staged.replace(self.state_file)
                        publisher = None
                        if demo:
                            publisher = Thread(target=move_tracks, args=(session, stop))
                            publisher.start()
                        try:
                            while not stop.is_set() and session.server.poll() is None:
                                server.handle_request()
                        finally:
                            stop.set()
                            if publisher is not None:
                                publisher.join()
                finally:
                    session.stop()
        finally:
            self.state_file.unlink(missing_ok=True)


def doctor():
    checks = {tool: shutil.which(tool) for tool in ("python3", "cargo", "node", "pnpm")}
    try:
        checks["openssl"] = openssl_command()
    except RuntimeError:
        checks["openssl"] = None
    supported_python = sys.version_info >= (3, 11)
    return {"ready": supported_python and all(checks.values()),
            "python_supported": supported_python, "tools": checks}


def parser():
    cli = argparse.ArgumentParser(prog="tak", description=__doc__)
    cli.add_argument("--workspace", default=os.environ.get("RUSTY_TAK_WORKSPACE", str(DEFAULT)),
                     help="Private workspace directory (default: %(default)s)")
    cli.add_argument("--json", action="store_true", help="Print machine-readable results")
    commands = cli.add_subparsers(dest="command", required=True)
    commands.add_parser("doctor", help="Check local prerequisites")
    commands.add_parser("status", help="Show whether the local server is running")
    commands.add_parser("down", help="Stop this workspace")
    commands.add_parser("mcp", help="Serve this workspace's tools over MCP stdio")
    show = commands.add_parser("map", help="Get the live browser map URL")
    show.add_argument("--open", action="store_true", help="Open the URL in the default browser")
    send = commands.add_parser("send", help="Send a local test marker")
    send.add_argument("name")
    send.add_argument("--lat", type=float, required=True)
    send.add_argument("--lon", type=float, required=True)
    send.add_argument("--uid", help="Repeat the UID to move an existing marker")
    send.add_argument("--ttl", type=int, default=90, help="Marker lifetime in seconds (default: %(default)s)")
    up = commands.add_parser("up", help="Build, provision and start the local server")
    up.add_argument("--demo", action="store_true", help="Publish three moving synthetic tracks")
    up.add_argument("--imagery", action="store_true", help="Enable satellite imagery")
    return cli


def main():
    os.umask(0o077)
    if sys.argv[1:2] == ["_serve"]:
        worker = argparse.ArgumentParser(prog="tak internal worker")
        worker.add_argument("workspace")
        worker.add_argument("binary")
        worker.add_argument("openssl")
        worker.add_argument("--demo", action="store_true")
        worker.add_argument("--imagery", action="store_true")
        args = worker.parse_args(sys.argv[2:])
        Workspace(args.workspace).serve(args.binary, args.openssl, demo=args.demo, imagery=args.imagery)
        return 0
    args = parser().parse_args()
    workspace = Workspace(args.workspace)
    try:
        if args.command == "mcp":
            from tak_mcp import serve
            serve(workspace)
            return 0
        if args.command == "up":
            result = workspace.up(demo=args.demo, imagery=args.imagery)
        elif args.command == "down":
            result = workspace.down()
        elif args.command == "send":
            result = workspace.send(args.name, args.lat, args.lon, uid=args.uid, ttl=args.ttl)
        elif args.command == "doctor":
            result = doctor()
        else:
            result = workspace.status()
            if args.command == "map":
                if not result["running"]:
                    raise RuntimeError("Workspace is stopped. Run tak up first.")
                if args.open and not webbrowser.open(result["map_url"]):
                    raise RuntimeError(f"Could not open a browser. Use {result['map_url']}.")
                if not args.json:
                    print(result["map_url"])
                    return 0
        if args.json:
            print(json.dumps(result))
        elif args.command == "doctor":
            for tool, location in result["tools"].items():
                print(f"{tool:8} {location or 'missing'}")
            if not result["python_supported"]:
                print("Python 3.11 or newer is required.")
            if result["ready"]:
                print("Ready. Run ./tak up --demo")
        elif args.command == "send":
            print(f"Sent {result['name']} ({result['uid']})")
        elif result["running"]:
            print(f"Rusty TAK is running at {result['cot_address']}\nMap: {result['map_url']}")
        else:
            print(f"Rusty TAK is stopped ({workspace.path})")
        return 1 if args.command == "doctor" and not result["ready"] else 0
    except (OSError, RuntimeError, ValueError, subprocess.CalledProcessError) as error:
        if args.json:
            print(json.dumps({"error": str(error)}))
        else:
            print(f"tak: {error}", file=sys.stderr)
        return 1
