"""Disposable TLS listener and certificate setup shared by the demo and checks."""

import ssl
import subprocess
from threading import Thread


class LocalMap:
    def __init__(self, directory, binary, openssl, assets):
        self.dir = directory
        self.binary = binary
        self.openssl = openssl
        self.assets = assets
        self.identities = {}

    def command(self, program, *args):
        return subprocess.run(
            [program, *args], cwd=self.dir, check=True, text=True, capture_output=True
        ).stdout.strip()

    def operator(self, *args):
        return self.command(self.binary, args[0], args[1], "--store", "devices.sqlite", *args[2:])

    def issue(self, name, extensions):
        req = f"{name}.csr"
        self.command(self.openssl, "req", "-new", "-nodes", "-newkey", "ec",
                     "-pkeyopt", "ec_paramgen_curve:prime256v1", "-subj", f"/CN={name}",
                     "-keyout", f"{name}.key", "-out", req)
        ext = self.dir / f"{name}.ext"
        ext.write_text(extensions)
        self.command(self.openssl, "x509", "-req", "-in", req, "-CA", "ca.pem", "-CAkey",
                     "ca.key", "-CAcreateserial", "-days", "1", "-extfile", ext,
                     "-out", f"{name}.pem")

    def setup(self, server_names=("DNS:localhost",)):
        self.command(self.openssl, "req", "-x509", "-newkey", "ec", "-pkeyopt",
                     "ec_paramgen_curve:prime256v1", "-nodes", "-days", "1", "-subj",
                     "/CN=Browser Map Test CA", "-keyout", "ca.key", "-out", "ca.pem",
                     "-addext", "basicConstraints=critical,CA:TRUE",
                     "-addext", "keyUsage=critical,keyCertSign,cRLSign")
        self.issue("server", f"extendedKeyUsage=serverAuth\nsubjectAltName={','.join(server_names)}\n")
        self.operator("device", "init")
    def device(self, alias, *, registered=True):
        self.issue(alias, "extendedKeyUsage=clientAuth\n")
        if registered:
            self.identities[alias] = self.operator("device", "create", "--cert", f"{alias}.pem")

    def grant(self, alias, channel, mode):
        self.operator("channel", "set", "--name", channel, "--id",
                      self.identities[alias], "--mode", mode)

    def client(self, alias):
        context = ssl.create_default_context(cafile=self.dir / "ca.pem")
        if alias:
            context.load_cert_chain(self.dir / f"{alias}.pem", self.dir / f"{alias}.key")
        return context

    def start(self, tiles=None, *, basemap=None, map_host="127.0.0.1"):
        map_bind = f"[{map_host}]:0" if ":" in map_host else f"{map_host}:0"
        args = [
            self.binary, "--bind", "127.0.0.1:0", "--map-bind", map_bind,
            "--map-assets", str(self.assets), "--cert", "server.pem", "--key", "server.key",
            "--client-ca", "ca.pem", "--device-store", "devices.sqlite",
        ]
        if tiles:
            args.extend(("--map-tiles", tiles))
        if basemap:
            args.extend(("--map-basemap", str(basemap)))
        stderr = (self.dir / "server.log").open("a")
        self.server = subprocess.Popen(args, cwd=self.dir, stdout=subprocess.PIPE,
                                       stderr=stderr, text=True)
        stderr.close()
        for prefix, attr in (("Listening on ", "cot_port"), ("Browser map listening on ", "map_port")):
            line = self.server.stdout.readline().strip()
            if not line.startswith(prefix):
                self.stop()
                raise RuntimeError(f"Rusty TAK failed to start: {(self.dir / 'server.log').read_text()}")
            setattr(self, attr, int(line.rsplit(":", 1)[1]))
        self.reader = Thread(target=self.drain, args=(self.server.stdout,), daemon=True)
        self.reader.start()

    @staticmethod
    def drain(stdout):
        for _ in stdout:
            pass

    def stop(self):
        self.server.terminate()
        try:
            self.server.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.server.kill()
            self.server.wait(timeout=5)
        reader = getattr(self, "reader", None)
        if reader is not None:
            reader.join()
            self.reader = None
        self.server.stdout.close()
