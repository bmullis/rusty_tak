"""Shared test harness, disposable TLS/PKI setup, mTLS HTTP/CoT helpers, and Playwright manager."""

from __future__ import annotations

import argparse
from contextlib import contextmanager
from dataclasses import dataclass
from datetime import datetime, timedelta, timezone
from http.client import HTTPSConnection
import json
import os
from pathlib import Path
import socket
import ssl
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread
import time
from typing import Any, Iterator, Sequence
from xml.sax.saxutils import escape

HERE = Path(__file__).resolve().parent
DEFAULT_ASSETS = HERE / "dist"
DESKTOP_VIEWPORT: dict[str, int] = {"width": 1280, "height": 800}
HANDHELD_VIEWPORT: dict[str, int] = {"width": 390, "height": 844}


def cot_timestamp(when: datetime) -> str:
    """Format a UTC timestamp with a trailing `Z` as required by ATAK CoT parsers."""
    return when.astimezone(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")


def stream_sse_response(handler: Any, upstream: Any) -> None:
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


def assert_no_overflow(page: Any, label: str) -> None:
    """Assert the document does not horizontally overflow the current viewport."""
    overflow = page.evaluate("document.documentElement.scrollWidth - window.innerWidth")
    assert overflow <= 1, f"Horizontal overflow on {label}: {overflow}px"


def assert_min_target_height(locator: Any, label: str, *, min_height: float = 44.0) -> None:
    """Assert an interactive control meets the minimum touch-target height."""
    box = locator.bounding_box()
    assert box is not None and box["height"] >= min_height, (
        f"{label} height below {min_height:g}px: {box}"
    )


def wait_for_markers_settled(page: Any, *, timeout_ms: int = 3000) -> None:
    """Wait until MapLibre marker transforms stop changing (e.g. after fitBounds or zoom)."""
    deadline = time.monotonic() + timeout_ms / 1000.0
    prev: list[str] | None = None
    while True:
        current: list[str] = page.evaluate(
            "() => Array.from(document.querySelectorAll('.maplibregl-marker'))"
            ".map(el => el.style.transform || '')"
        )
        if prev is not None and current == prev and current:
            return
        if time.monotonic() >= deadline:
            return
        prev = current
        page.wait_for_timeout(120)


def assert_markers_positioned_absolutely(page: Any, label: str, *, min_count: int = 1) -> None:
    """Assert every `.maplibregl-marker` keeps `position: absolute` with zero normal-flow offset
    and matches MapLibre's computed `translate(x, y)` projection within 2px."""
    wait_for_markers_settled(page)
    markers: list[dict[str, Any]] = page.evaluate(
        """() => {
            const mapEl = document.getElementById("map");
            if (!mapEl) throw new Error("#map element not found");
            const mapRect = mapEl.getBoundingClientRect();
            return Array.from(document.querySelectorAll(".maplibregl-marker")).map((el) => {
                const style = getComputedStyle(el);
                const rect = el.getBoundingClientRect();
                const transform = el.style.transform || "";
                const anchorMatch = transform.match(/translate\\((-?\\d+(?:\\.\\d+)?)%,\\s*(-?\\d+(?:\\.\\d+)?)%\\)/);
                const pxMatch = transform.match(/translate\\((-?\\d+(?:\\.\\d+)?)px,\\s*(-?\\d+(?:\\.\\d+)?)px\\)/);
                return {
                    className: el.className,
                    ariaLabel: el.getAttribute("aria-label") || "",
                    position: style.position,
                    offsetTop: el.offsetTop,
                    offsetLeft: el.offsetLeft,
                    relLeft: rect.left - mapRect.left,
                    relTop: rect.top - mapRect.top,
                    width: rect.width,
                    height: rect.height,
                    anchorPctX: anchorMatch ? Number(anchorMatch[1]) : 0,
                    anchorPctY: anchorMatch ? Number(anchorMatch[2]) : 0,
                    tx: pxMatch ? Number(pxMatch[1]) : null,
                    ty: pxMatch ? Number(pxMatch[2]) : null,
                };
            });
        }"""
    )
    assert len(markers) >= min_count, (
        f"Expected at least {min_count} .maplibregl-marker elements on {label}, found {len(markers)}"
    )
    for m in markers:
        assert m["position"] == "absolute", (
            f"Marker on {label} overrode MapLibre position: absolute: {m}"
        )
        assert m["offsetTop"] == 0 and m["offsetLeft"] == 0, (
            f"Marker on {label} accumulated non-zero flow offset (offsetTop/offsetLeft): {m}"
        )
        assert m["tx"] is not None and m["ty"] is not None, (
            f"Marker on {label} missing MapLibre translate(x, y) transform: {m}"
        )
        if m["width"] > 0 and m["height"] > 0:
            actual_x = m["relLeft"] + (-m["anchorPctX"] / 100.0) * m["width"]
            actual_y = m["relTop"] + (-m["anchorPctY"] / 100.0) * m["height"]
            assert abs(actual_x - m["tx"]) <= 2.0 and abs(actual_y - m["ty"]) <= 2.0, (
                f"Marker bounding box drifted from MapLibre transform on {label}: "
                f"actual=({actual_x:.2f}, {actual_y:.2f}) expected=({m['tx']:.2f}, {m['ty']:.2f}) marker={m}"
            )


def parse_scenario_args(
    description: str | None,
    *,
    browser_flag: bool = False,
) -> tuple[argparse.Namespace, Path]:
    """Parse common CLI flags for `check_*.py` scenarios and validate build outputs."""
    parser = argparse.ArgumentParser(description=description)
    parser.add_argument("binary", type=lambda path: Path(path).resolve())
    parser.add_argument("--openssl", default="openssl")
    parser.add_argument(
        "--browser-channel",
        default=None,
        help="Optional Playwright Chromium channel (e.g. chrome); omit to use bundled headless Chromium",
    )
    if browser_flag:
        parser.add_argument(
            "--browser",
            action="store_true",
            help="Also run Playwright browser checks (uses bundled Chromium unless --browser-channel is set)",
        )
    args = parser.parse_args()
    assets = DEFAULT_ASSETS
    if not (assets / "index.html").is_file():
        parser.error("build the browser map first with pnpm build")
    if not args.binary.is_file():
        parser.error("build the server first with cargo build --locked")
    return args, assets


@dataclass(frozen=True)
class HttpResult:
    """Result of an authenticated mTLS HTTP request."""

    status: int
    headers: dict[str, str]
    body: bytes

    def json(self) -> Any:
        return json.loads(self.body.decode("utf-8"))

    def text(self) -> str:
        return self.body.decode("utf-8")


class BrowserSession:
    """Managed Playwright Chromium session with mTLS contexts and console/pageerror assertions."""

    def __init__(self, harness: MapHarness, browser: Any, origin: str) -> None:
        self.harness = harness
        self.browser = browser
        self.origin = origin
        self.url = origin + "/map/"
        self.console_errors: list[str] = []
        self.page_errors: list[str] = []
        self._contexts: list[Any] = []

    def open_page(
        self,
        alias: str | None,
        *,
        viewport: dict[str, int] | None = DESKTOP_VIEWPORT,
        accept_downloads: bool = False,
        permissions: list[str] | None = None,
        offline_only: bool = False,
        goto: bool = True,
        tag: str | None = None,
    ) -> Any:
        """Open a fresh mTLS browser context and page with error listeners attached."""
        kwargs: dict[str, Any] = {}
        if viewport is not None:
            kwargs["viewport"] = dict(viewport)
        if accept_downloads:
            kwargs["accept_downloads"] = True
        if permissions is not None:
            kwargs["permissions"] = list(permissions)
        if alias is not None:
            kwargs["client_certificates"] = [
                {
                    "origin": self.origin,
                    "certPath": str(self.harness.dir / f"{alias}.pem"),
                    "keyPath": str(self.harness.dir / f"{alias}.key"),
                }
            ]
        context = self.browser.new_context(**kwargs)
        self._contexts.append(context)
        if offline_only:
            origin = self.origin
            context.route(
                "**/*",
                lambda route: (
                    route.continue_()
                    if route.request.url.startswith(origin)
                    or route.request.url.startswith("data:")
                    or route.request.url.startswith("blob:")
                    else route.abort("blockedbyclient")
                ),
            )
        page = context.new_page()
        label = tag or alias or "anon"
        page.on(
            "console",
            lambda msg: (
                self.console_errors.append(f"[{label}] {msg.text}")
                if msg.type == "error"
                else None
            ),
        )
        page.on("pageerror", lambda err: self.page_errors.append(f"[{label}] {err}"))
        if goto:
            response = page.goto(self.url)
            assert response is not None and response.status == 200, (
                f"GET {self.url} failed for {label}: {response.status if response else None}"
            )
        return page

    def close_page(self, page: Any) -> None:
        """Close a page's owning context early (e.g. before scraping active-client metrics)."""
        context = page.context
        if context in self._contexts:
            self._contexts.remove(context)
        context.close()

    def close_all(self) -> None:
        """Close all tracked contexts and the browser instance."""
        while self._contexts:
            context = self._contexts.pop()
            try:
                context.close()
            except Exception:
                pass
        try:
            self.browser.close()
        except Exception:
            pass


class MapHarness:
    """Shared harness owning ephemeral OpenSSL PKI, `rusty-tak` lifecycle, mTLS HTTP/CoT, and Playwright."""

    def __init__(
        self,
        directory: Path | str,
        binary: Path | str | None = None,
        openssl: str | None = "openssl",
        assets: Path | str | None = None,
    ) -> None:
        self.dir = Path(directory)
        self.binary: Path | None = Path(binary) if binary is not None else None
        self.openssl: str = openssl or "openssl"
        self.assets: Path | None = Path(assets) if assets is not None else None
        self.identities: dict[str, str] = {}
        self.start_options: dict[str, Any] = {}
        self.server: subprocess.Popen[str] | None = None
        self.reader: Thread | None = None
        self.cot_port: int = 0
        self.map_port: int = 0
        self.https_port: int = 0
        self.health_port: int = 0
        self.metrics_port: int = 0
        self.udp_port: int = 0
        self.federation_port: int = 0

    @classmethod
    @contextmanager
    def workspace(
        cls,
        binary: Path | str,
        *,
        openssl: str = "openssl",
        assets: Path | str = DEFAULT_ASSETS,
        prefix: str = "rusty-tak-map-",
    ) -> Iterator[MapHarness]:
        """Create a disposable temporary directory backed by a `MapHarness`."""
        with TemporaryDirectory(prefix=prefix) as path:
            harness = cls(Path(path), binary, openssl, assets)
            try:
                yield harness
            finally:
                if harness.server is not None:
                    harness.stop()

    def command(self, program: Path | str | None, *args: str) -> str:
        assert program is not None, "program path is required"
        return subprocess.run(
            [str(program), *args], cwd=self.dir, check=True, text=True, capture_output=True
        ).stdout.strip()

    def cli(self, *args: str) -> str:
        """Run a `rusty-tak` CLI subcommand inside this harness workspace."""
        return self.command(self.binary, *args)

    def operator(self, *args: str) -> str:
        return self.cli(args[0], args[1], "--store", "devices.sqlite", *args[2:])

    def issue(self, name: str, extensions: str) -> None:
        req = f"{name}.csr"
        self.command(
            self.openssl,
            "req",
            "-new",
            "-nodes",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:prime256v1",
            "-subj",
            f"/CN={name}",
            "-keyout",
            f"{name}.key",
            "-out",
            req,
        )
        ext = self.dir / f"{name}.ext"
        ext.write_text(extensions)
        self.command(
            self.openssl,
            "x509",
            "-req",
            "-in",
            req,
            "-CA",
            "ca.pem",
            "-CAkey",
            "ca.key",
            "-CAcreateserial",
            "-days",
            "1",
            "-extfile",
            str(ext),
            "-out",
            f"{name}.pem",
        )

    def setup(self, server_names: Sequence[str] = ("DNS:localhost",)) -> None:
        self.command(
            self.openssl,
            "req",
            "-x509",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:prime256v1",
            "-nodes",
            "-days",
            "1",
            "-subj",
            "/CN=Browser Map Test CA",
            "-keyout",
            "ca.key",
            "-out",
            "ca.pem",
            "-addext",
            "basicConstraints=critical,CA:TRUE",
            "-addext",
            "keyUsage=critical,keyCertSign,cRLSign",
        )
        self.issue(
            "server",
            f"extendedKeyUsage=serverAuth\nsubjectAltName={','.join(server_names)}\n",
        )
        self.operator("device", "init")

    def create_channels(self, *names: str) -> None:
        """Create one or more channels in `devices.sqlite`."""
        for name in names:
            self.operator("channel", "create", "--name", name)

    def device(self, alias: str, *, registered: bool = True, admin: bool = False) -> str | None:
        """Issue an mTLS client certificate, optionally registering it and granting admin role."""
        self.issue(alias, "extendedKeyUsage=clientAuth\n")
        if registered:
            identity = self.operator("device", "create", "--cert", f"{alias}.pem")
            self.identities[alias] = identity
            if admin:
                self.set_admin(alias, enabled=True)
            return identity
        return None

    def set_admin(self, alias: str, *, enabled: bool = True) -> None:
        self.operator(
            "device",
            "set-admin",
            "--id",
            self.identities[alias],
            "--enabled",
            "true" if enabled else "false",
        )

    def disable_device(self, alias: str) -> None:
        self.operator("device", "disable", "--id", self.identities[alias])

    def grant(self, alias: str, channel: str, mode: str) -> None:
        self.operator(
            "channel",
            "set",
            "--name",
            channel,
            "--id",
            self.identities[alias],
            "--mode",
            mode,
        )

    def client(self, alias: str | None) -> ssl.SSLContext:
        context = ssl.create_default_context(cafile=str(self.dir / "ca.pem"))
        if alias:
            context.load_cert_chain(str(self.dir / f"{alias}.pem"), str(self.dir / f"{alias}.key"))
        return context

    def start(
        self,
        tiles: str | None = None,
        *,
        basemap: Path | str | None = None,
        mbtiles: Path | str | None = None,
        map_host: str = "127.0.0.1",
        points: str | None = None,
        cot_port: int = 0,
        map_port: int = 0,
        https_port: int | None = None,
        health_port: int | None = None,
        metrics_port: int | None = None,
        missions: bool = False,
        packages: Path | str | None = None,
        profiles: Path | str | None = None,
        plugins: Path | str | None = None,
        videos: Path | str | None = None,
        history: Path | str | None = None,
        history_retention_hours: int | None = None,
        emergencies: Path | str | None = None,
        emergency_max_age_secs: int | None = None,
        geofences: Path | str | None = None,
        udp_ingest: tuple[str, str] | None = None,
        federation: dict[str, Any] | None = None,
        server: tuple[Path | str, Path | str] = ("server.pem", "server.key"),
        client_ca: Path | str = "ca.pem",
    ) -> None:
        """Start Rusty TAK. Optional stores are passed through when configured."""
        self.start_options = dict(
            tiles=tiles,
            basemap=basemap,
            mbtiles=mbtiles,
            map_host=map_host,
            points=points,
            cot_port=cot_port,
            map_port=map_port,
            https_port=https_port,
            health_port=health_port,
            metrics_port=metrics_port,
            missions=missions,
            packages=packages,
            profiles=profiles,
            plugins=plugins,
            videos=videos,
            history=history,
            history_retention_hours=history_retention_hours,
            emergencies=emergencies,
            emergency_max_age_secs=emergency_max_age_secs,
            geofences=geofences,
            udp_ingest=udp_ingest,
            federation=federation,
            server=server,
            client_ca=client_ca,
        )
        assert self.binary is not None, "MapHarness.binary is required to start rusty-tak"
        assert self.assets is not None, "MapHarness.assets is required to start rusty-tak"
        map_bind = f"[{map_host}]:{map_port}" if ":" in map_host else f"{map_host}:{map_port}"
        args = [
            str(self.binary),
            "--bind",
            f"127.0.0.1:{cot_port}",
            "--map-bind",
            map_bind,
            "--map-assets",
            str(self.assets),
            "--cert",
            str(server[0]),
            "--key",
            str(server[1]),
            "--client-ca",
            str(client_ca),
            "--device-store",
            "devices.sqlite",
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
            args.extend(
                (
                    "--federation-bind",
                    str(federation["bind"]),
                    "--federation-cert",
                    str(federation["cert"]),
                    "--federation-key",
                    str(federation["key"]),
                    "--federation-ca",
                    str(federation["ca"]),
                    "--federation-peer",
                    str(federation["peer"]),
                    "--federation-channel",
                    str(federation["channel"]),
                    "--federation-hostname",
                    str(federation.get("hostname", "localhost")),
                )
            )
            if federation.get("connect"):
                args.extend(("--federation-connect", str(federation["connect"])))
            if federation.get("transport"):
                args.extend(("--federation-transport", str(federation["transport"])))
        stderr = (self.dir / "server.log").open("a")
        self.server = subprocess.Popen(
            args, cwd=self.dir, stdout=subprocess.PIPE, stderr=stderr, text=True
        )
        stderr.close()
        assert self.server.stdout is not None
        expected: list[tuple[str, str]] = []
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
                raise RuntimeError(
                    f"Rusty TAK failed to start: {(self.dir / 'server.log').read_text()}"
                )
            setattr(self, attr, int(line.rsplit(":", 1)[1]))
        self.reader = Thread(target=self.drain, args=(self.server.stdout,), daemon=True)
        self.reader.start()

    @contextmanager
    def running(self, tiles: str | None = None, **kwargs: Any) -> Iterator[MapHarness]:
        """Start Rusty TAK for the duration of a `with` block and always stop cleanly."""
        self.start(tiles, **kwargs)
        try:
            yield self
        finally:
            self.stop()

    @staticmethod
    def drain(stdout: Any) -> None:
        for _ in stdout:
            pass

    def restart(self, **changes: Any) -> None:
        """Stop and start again with the same options, keeping every store."""
        self.stop()
        self.start(**{**self.start_options, **changes})

    def stop(self) -> None:
        server = self.server
        if server is None:
            return
        self.server = None
        server.terminate()
        try:
            server.wait(timeout=5)
        except subprocess.TimeoutExpired:
            server.kill()
            server.wait(timeout=5)
        if self.reader is not None:
            self.reader.join()
            self.reader = None
        if server.stdout is not None:
            server.stdout.close()

    @property
    def map_origin(self) -> str:
        return f"https://localhost:{self.map_port}"

    def request(
        self,
        alias: str | None,
        method: str,
        path: str,
        *,
        json_body: Any = None,
        body: bytes | None = None,
        headers: dict[str, str] | None = None,
        port: int | None = None,
        timeout: float = 5.0,
    ) -> HttpResult:
        """Send an authenticated mTLS HTTPS request (defaulting to the browser map listener)."""
        target_port = self.map_port if port is None else port
        req_headers = {"Host": f"localhost:{target_port}"}
        payload: bytes | None = body
        if json_body is not None:
            payload = json.dumps(json_body).encode("utf-8")
            req_headers["Content-Type"] = "application/json"
            if port is None:
                req_headers["Origin"] = f"https://localhost:{target_port}"
        elif method != "GET" and port is None:
            req_headers["Origin"] = f"https://localhost:{target_port}"
        if headers:
            req_headers.update(headers)
        connection = HTTPSConnection(
            "localhost", target_port, context=self.client(alias), timeout=timeout
        )
        try:
            connection.request(method, path, body=payload, headers=req_headers)
            response = connection.getresponse()
            data = response.read()
            resp_headers = {k.lower(): v for k, v in response.getheaders()}
            return HttpResult(status=response.status, headers=resp_headers, body=data)
        finally:
            connection.close()

    def get(
        self,
        alias: str | None,
        path: str,
        *,
        headers: dict[str, str] | None = None,
        port: int | None = None,
        timeout: float = 5.0,
    ) -> HttpResult:
        return self.request(alias, "GET", path, headers=headers, port=port, timeout=timeout)

    def post(
        self,
        alias: str | None,
        path: str,
        json_body: Any = None,
        *,
        body: bytes | None = None,
        headers: dict[str, str] | None = None,
        port: int | None = None,
        timeout: float = 5.0,
    ) -> HttpResult:
        return self.request(
            alias, "POST", path, json_body=json_body, body=body, headers=headers, port=port, timeout=timeout
        )

    def put(
        self,
        alias: str | None,
        path: str,
        json_body: Any = None,
        *,
        body: bytes | None = None,
        headers: dict[str, str] | None = None,
        port: int | None = None,
        timeout: float = 5.0,
    ) -> HttpResult:
        return self.request(
            alias, "PUT", path, json_body=json_body, body=body, headers=headers, port=port, timeout=timeout
        )

    def delete(
        self,
        alias: str | None,
        path: str,
        json_body: Any = None,
        *,
        body: bytes | None = None,
        headers: dict[str, str] | None = None,
        port: int | None = None,
        timeout: float = 5.0,
    ) -> HttpResult:
        return self.request(
            alias, "DELETE", path, json_body=json_body, body=body, headers=headers, port=port, timeout=timeout
        )

    def connect_cot(self, alias: str, *, timeout: float = 5.0) -> ssl.SSLSocket:
        """Open a live mTLS CoT connection to the server."""
        raw = socket.create_connection(("127.0.0.1", self.cot_port), timeout=timeout)
        tls = self.client(alias).wrap_socket(raw, server_hostname="localhost")
        tls.settimeout(timeout)
        return tls

    @staticmethod
    def heartbeat_ping(uid: str = "harness-ping") -> bytes:
        now = datetime.now(timezone.utc)
        stale = now + timedelta(seconds=60)
        now_z = cot_timestamp(now)
        stale_z = cot_timestamp(stale)
        uid_esc = escape(uid, {'"': "&quot;"})
        return (
            f'<event version="2.0" uid="{uid_esc}" type="t-x-c-t" how="m-g" '
            f'time="{now_z}" start="{now_z}" stale="{stale_z}">'
            f'<point lat="0" lon="0" hae="0" ce="0" le="0"/><detail/></event>'
        ).encode("utf-8")

    def heartbeat_drain(self, tls: ssl.SSLSocket, *, ping_uid: str = "harness-ping") -> str:
        """Send a session-local heartbeat ping on an open CoT socket and read until echoed."""
        ping = self.heartbeat_ping(ping_uid)
        tls.sendall(ping)
        buf = bytearray()
        while ping not in buf:
            part = tls.recv(8192)
            assert part, "disconnected before heartbeat echo"
            buf.extend(part)
        return buf.decode("utf-8", errors="replace")

    def publish_cot(
        self,
        alias: str,
        event_xml: str,
        *,
        ping_uid: str = "harness-ping",
        timeout: float = 5.0,
    ) -> None:
        """Publish raw CoT XML and wait for a session-local heartbeat echo to synchronize ordering."""
        ping = self.heartbeat_ping(ping_uid)
        with socket.create_connection(("127.0.0.1", self.cot_port), timeout=timeout) as raw:
            with self.client(alias).wrap_socket(raw, server_hostname="localhost") as tls:
                tls.sendall(event_xml.encode("utf-8") + ping)
                echo = bytearray()
                while ping not in echo:
                    part = tls.recv(8192)
                    assert part, "disconnected before heartbeat echo"
                    echo.extend(part)

    def publish_track(
        self,
        alias: str,
        callsign: str,
        *,
        uid: str,
        cot_type: str = "a-f-G",
        lat: float = 35.002,
        lon: float = -109.994,
        hae: float = 0,
        ce: float = 10,
        le: float = 10,
        stale_seconds: float = 120,
        speed: str | float | None = None,
        course: str | float | None = None,
        battery: str | int | None = None,
        extra_detail: str = "",
    ) -> None:
        """Publish a synthetic CoT track event with optional telemetry and wait for heartbeat echo."""
        now = datetime.now(timezone.utc)
        stale = now + timedelta(seconds=stale_seconds)
        now_z = cot_timestamp(now)
        stale_z = cot_timestamp(stale)
        detail_parts = [f'<contact callsign="{callsign}"/>']
        if speed is not None or course is not None:
            attrs = []
            if speed is not None:
                attrs.append(f'speed="{speed}"')
            if course is not None:
                attrs.append(f'course="{course}"')
            detail_parts.append(f'<track {" ".join(attrs)}/>')
        if battery is not None:
            detail_parts.append(f'<status battery="{battery}"/>')
        if extra_detail:
            detail_parts.append(extra_detail)
        xml = (
            f'<event version="2.0" uid="{uid}" type="{cot_type}" time="{now_z}" '
            f'start="{now_z}" stale="{stale_z}" how="m-g">'
            f'<point lat="{lat}" lon="{lon}" hae="{hae}" ce="{ce}" le="{le}"/>'
            f'<detail>{"".join(detail_parts)}</detail></event>'
        )
        self.publish_cot(alias, xml, ping_uid=f"{uid}-ping")

    def publish_emergency(
        self,
        alias: str,
        uid: str,
        *,
        callsign: str = "ALPHA &lt;911&gt;",
        emergency_type: str = "911 Alert",
        lat: float = 35.015,
        lon: float = -109.985,
        stale_seconds: float = 600,
        cancel: bool = False,
    ) -> None:
        """Publish an active emergency or emergency cancellation CoT event and synchronize via heartbeat."""
        now = datetime.now(timezone.utc)
        stale = now + timedelta(seconds=stale_seconds)
        now_z = cot_timestamp(now)
        stale_z = cot_timestamp(stale)
        if cancel:
            cot_type = "b-a-o-can"
            detail = f'<contact callsign="{callsign}"/><emergency cancel="true"/>'
        else:
            cot_type = "b-a-o-tbl"
            detail = (
                f'<contact callsign="{callsign}"/>'
                f'<emergency type="{emergency_type}">{callsign}</emergency>'
            )
        xml = (
            f'<event version="2.0" uid="{uid}" type="{cot_type}" time="{now_z}" '
            f'start="{now_z}" stale="{stale_z}" how="m-g">'
            f'<point lat="{lat}" lon="{lon}" hae="0" ce="10" le="10"/>'
            f'<detail>{detail}</detail></event>'
        )
        self.publish_cot(alias, xml, ping_uid=f"{uid}-ping")

    @contextmanager
    def browser_session(
        self,
        *,
        channel: str | None = None,
        ignore_console_errors: Sequence[str] = (),
    ) -> Iterator[BrowserSession]:
        """Launch Playwright Chromium, manage mTLS contexts, and assert 0 console/page errors on exit."""
        from playwright.sync_api import sync_playwright

        previous_ca = os.environ.get("NODE_EXTRA_CA_CERTS")
        os.environ["NODE_EXTRA_CA_CERTS"] = str(self.dir / "ca.pem")
        try:
            with sync_playwright() as playwright:
                launch_kwargs: dict[str, Any] = {}
                if channel:
                    launch_kwargs["channel"] = channel
                elif sys.platform.startswith("linux"):
                    # Headless Linux runners lack a hardware GPU; enable SwiftShader for MapLibre GL WebGL.
                    launch_kwargs["args"] = [
                        "--use-gl=angle",
                        "--use-angle=swiftshader",
                        "--enable-unsafe-swiftshader",
                    ]
                browser = playwright.chromium.launch(**launch_kwargs)
                session = BrowserSession(self, browser, self.map_origin)
                failed = False
                try:
                    yield session
                except BaseException:
                    failed = True
                    raise
                finally:
                    session.close_all()
                if not failed:
                    unexpected_console = [
                        err
                        for err in session.console_errors
                        if not any(ignored in err for ignored in ignore_console_errors)
                    ]
                    assert not unexpected_console, f"Browser console errors: {unexpected_console}"
                    assert not session.page_errors, f"Browser page errors: {session.page_errors}"
        finally:
            if previous_ca is None:
                os.environ.pop("NODE_EXTRA_CA_CERTS", None)
            else:
                os.environ["NODE_EXTRA_CA_CERTS"] = previous_ca


# Backwards-compatible alias for `demo.py`, `tak_cli.py`, `shared_points.py`, and `team_overview.py`.
LocalMap = MapHarness
