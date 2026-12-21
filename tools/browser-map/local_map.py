"""Disposable TLS listener, SSE proxy helper, and certificate setup shared by the demo and checks."""

import ssl
import subprocess
from threading import Thread


def stream_sse_response(handler, upstream):
    """Forward an upstream `text/event-stream` HTTPResponse incrementally without buffering."""
    handler.close_connection = True
    handler.send_response(upstream.status)
    for name in (
        "Content-Type",
        "Cache-Control",
        "X-Accel-Buffering",
        "Content-Security-Policy",
        "Referrer-Policy",
        "X-Content-Type-Options",
    ):
        value = upstream.getheader(name)
        if value:
            handler.send_header(name, value)
    handler.send_header("Connection", "close")
    handler.end_headers()
    try:
        while True:
            chunk = upstream.read1(4096) if hasattr(upstream, "read1") else upstream.read(1)
            if not chunk:
                break
            handler.wfile.write(chunk)
            handler.wfile.flush()
    except (BrokenPipeError, ConnectionResetError, TimeoutError, OSError):
        pass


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

    def start(self, tiles=None, *, basemap=None, mbtiles=None, map_host="127.0.0.1", points=None, cot_port=0,
              map_port=0, https_port=None, health_port=None, metrics_port=None,
              missions=False, packages=None, profiles=None,
              plugins=None, videos=None, history=None, history_retention_hours=None,
              emergencies=None, emergency_max_age_secs=None,
              geofences=None,
              udp_ingest=None, federation=None,
              server=("server.pem", "server.key"), client_ca="ca.pem"):
        """Start Rusty TAK. Optional stores are passed through when configured."""
        self.start_options = dict(tiles=tiles, basemap=basemap, mbtiles=mbtiles, map_host=map_host, points=points,
                                  cot_port=cot_port, map_port=map_port, https_port=https_port,
                                  health_port=health_port, metrics_port=metrics_port,
                                  missions=missions, packages=packages, profiles=profiles,
                                  plugins=plugins, videos=videos, history=history,
                                  history_retention_hours=history_retention_hours,
                                  emergencies=emergencies,
                                  emergency_max_age_secs=emergency_max_age_secs,
                                  geofences=geofences,
                                  udp_ingest=udp_ingest, federation=federation,
                                  server=server, client_ca=client_ca)
        map_bind = f"[{map_host}]:{map_port}" if ":" in map_host else f"{map_host}:{map_port}"
        args = [
            self.binary, "--bind", f"127.0.0.1:{cot_port}", "--map-bind", map_bind,
            "--map-assets", str(self.assets), "--cert", str(server[0]), "--key", str(server[1]),
            "--client-ca", str(client_ca), "--device-store", "devices.sqlite",
        ]
        if tiles:
            args.extend(("--map-tiles", tiles))
        if basemap:
            args.extend(("--map-basemap", str(basemap)))
        if mbtiles:
            args.extend(("--map-mbtiles", str(mbtiles)))
        if points:
            if not (self.dir / points).exists():
                self.command(self.binary, "point", "init", "--store", points)
            args.extend(("--point-store", points))
        if https_port is not None:
            args.extend(("--https-bind", f"127.0.0.1:{https_port}", "--enrollment-ca-key", "ca.key"))
        if health_port is not None:
            args.extend(("--health-bind", f"127.0.0.1:{health_port}"))
        if metrics_port is not None:
            args.extend(("--metrics-bind", f"127.0.0.1:{metrics_port}"))
        if missions:
            args.extend(("--missions", "enabled"))
        if packages:
            args.extend(("--package-store", str(packages), "--package-origin", "https://localhost:8443"))
        if profiles:
            args.extend(("--profile-store", str(profiles)))
        if plugins:
            args.extend(("--plugin-store", str(plugins)))
        if videos:
            args.extend(("--video-store", str(videos)))
        if history:
            args.extend(("--history-store", str(history)))
            if history_retention_hours is not None:
                args.extend(("--history-retention-hours", str(history_retention_hours)))
        if emergencies:
            args.extend(("--emergency-store", str(emergencies)))
            if emergency_max_age_secs is not None:
                args.extend(("--emergency-max-age-secs", str(emergency_max_age_secs)))
        if geofences:
            args.extend(("--geofence-store", str(geofences)))
        if udp_ingest is not None:
            udp_bind, udp_identity = udp_ingest
            args.extend(("--udp-ingest", str(udp_bind), "--udp-ingest-identity", str(udp_identity)))
        if federation is not None:
            args.extend((
                "--federation-bind", str(federation["bind"]),
                "--federation-cert", str(federation["cert"]),
                "--federation-key", str(federation["key"]),
                "--federation-ca", str(federation["ca"]),
                "--federation-peer", str(federation["peer"]),
                "--federation-channel", str(federation["channel"]),
                "--federation-hostname", str(federation.get("hostname", "localhost")),
            ))
            if federation.get("connect"):
                args.extend(("--federation-connect", str(federation["connect"])))
            if federation.get("transport"):
                args.extend(("--federation-transport", str(federation["transport"])))
        stderr = (self.dir / "server.log").open("a")
        self.server = subprocess.Popen(args, cwd=self.dir, stdout=subprocess.PIPE,
                                       stderr=stderr, text=True)
        stderr.close()
        expected = []
        if federation is not None:
            expected.append(("Federation transport configured on ", "federation_port"))
        expected.append(("Listening on ", "cot_port"))
        if udp_ingest is not None:
            expected.append(("UDP CoT ingest listening on ", "udp_port"))
        if https_port is not None:
            expected.append(("HTTPS listening on ", "https_port"))
        expected.append(("Browser map listening on ", "map_port"))
        if health_port is not None:
            expected.append(("Health probe listening on ", "health_port"))
        if metrics_port is not None:
            expected.append(("Metrics listening on ", "metrics_port"))
        for prefix, attr in expected:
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

    def restart(self, **changes):
        """Stop and start again with the same options, keeping every store."""
        self.stop()
        self.start(**{**self.start_options, **changes})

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
