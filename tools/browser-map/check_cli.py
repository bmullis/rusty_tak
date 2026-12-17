"""Integration check for the CLI and stdio MCP tools against a live server."""

import asyncio
from datetime import datetime
from http.cookiejar import CookieJar
import json
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import HTTPCookieProcessor, Request, build_opener, urlopen
import xml.etree.ElementTree as ET

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client

from demo import marker

TAK = Path(__file__).resolve().parents[2] / "tak"
COT_Z_TIMESTAMP = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z\Z")


async def verify(directory):
    args = ["--workspace", directory, "--json"]

    def cli(*command):
        result = subprocess.run([TAK, *args, *command], check=True, capture_output=True, text=True)
        return json.loads(result.stdout)

    assert cli("doctor")["ready"]
    assert not cli("status")["running"]
    try:
        settings = StdioServerParameters(command=str(TAK), args=[*args, "mcp"])
        async with stdio_client(settings) as (read, write):
            async with ClientSession(read, write) as client:
                assert (await client.initialize()).serverInfo.name == "rusty-tak"
                tools = {tool.name for tool in (await client.list_tools()).tools}
                assert tools == {"tak_doctor", "tak_up", "tak_status", "tak_send", "tak_down"}
                rejected = await client.call_tool("tak_send", {"name": "invalid", "lat": 1000, "lon": 0})
                assert rejected.isError
                started = await client.call_tool("tak_up", {"demo": True})
                assert not started.isError, started
                status = cli("status")
                assert status["running"] and status["demo"]
                assert cli("up")["map_url"] == status["map_url"] == cli("map")["map_url"]
                sent = cli("send", "A & B", "--lat", "35.2", "--lon", "-109.9", "--uid", "fixture")
                assert sent["uid"] == "fixture"
                updated = await client.call_tool(
                    "tak_send", {"name": "MCP & CLI", "lat": 35.3, "lon": -109.9, "uid": "fixture"}
                )
                assert not updated.isError, updated
                browser = build_opener(HTTPCookieProcessor(CookieJar()))
                with browser.open(status["map_url"], timeout=3) as page:
                    assert page.status == 200
                    origin = page.url.removesuffix("/map/")
                with browser.open(origin + "/map/api/tracks", timeout=3) as response:
                    snapshot = json.load(response)
                    assert snapshot["isAdmin"] is True, snapshot
                    tracks = snapshot["tracks"]
                with browser.open(origin + "/map/api/admin/status", timeout=3) as response:
                    admin_status = json.load(response)
                    assert admin_status["ready"] is True, admin_status
                matches = [track for track in tracks if track["uid"] == "fixture"]
                assert len(matches) == 1, tracks
                assert matches[0]["label"] == "MCP & CLI" and matches[0]["latitude"] == 35.3
                assert_shutdown_denied(origin)
                assert cli("status")["running"]
                assert not (await client.call_tool("tak_down")).isError
                assert not cli("status")["running"]
                assert not list(Path(directory).glob("run-*"))
    finally:
        assert not cli("down")["running"]


def assert_shutdown_denied(origin):
    try:
        urlopen(Request(origin + "/__tak/down", method="POST"), timeout=3).close()
    except HTTPError as error:
        assert error.code == 403
    else:
        raise AssertionError("unauthorized shutdown succeeded")


def assert_cot_z_timestamps():
    xml = marker("fixture", "A & B", 35.2, -109.9, ttl=90)
    assert "+00:00" not in xml, xml
    event = ET.fromstring(xml)
    for attr in ("time", "start", "stale"):
        value = event.attrib[attr]
        assert COT_Z_TIMESTAMP.fullmatch(value), (attr, value)
    assert event.attrib["time"] == event.attrib["start"]
    time_dt = datetime.fromisoformat(event.attrib["time"].replace("Z", "+00:00"))
    stale_dt = datetime.fromisoformat(event.attrib["stale"].replace("Z", "+00:00"))
    assert int((stale_dt - time_dt).total_seconds()) == 90


if __name__ == "__main__":
    assert_cot_z_timestamps()
    with TemporaryDirectory(prefix="tak-cli-check-") as path:
        asyncio.run(verify(path))
    print("CLI and MCP start, status, marker update, shutdown denial and cleanup passed.")
