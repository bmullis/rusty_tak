"""Local MCP stdio adapter for the Rusty TAK workspace commands."""

import json
import subprocess
import sys

from tak_cli import doctor

VERSIONS = ("2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05")
EMPTY = {"type": "object", "properties": {}, "additionalProperties": False}


def description(name, help_text, schema=EMPTY, readonly=False):
    return {"name": name, "description": help_text, "inputSchema": schema,
            "annotations": {"readOnlyHint": readonly, "openWorldHint": False}}


TOOLS = [
    description("tak_doctor", "Check prerequisites for a local Rusty TAK workspace.", readonly=True),
    description("tak_up", "Build and start the local Rusty TAK server and browser map.", {
        "type": "object", "additionalProperties": False,
        "properties": {"demo": {"type": "boolean"}, "imagery": {"type": "boolean"}},
    }),
    description("tak_status", "Get running status and the private browser map URL.", readonly=True),
    description("tak_send", "Send or move a test marker in this local workspace.", {
        "type": "object", "additionalProperties": False, "required": ["name", "lat", "lon"],
        "properties": {
            "name": {"type": "string", "minLength": 1, "maxLength": 80},
            "lat": {"type": "number", "minimum": -90, "maximum": 90},
            "lon": {"type": "number", "minimum": -180, "maximum": 180},
            "uid": {"type": "string", "pattern": "^[A-Za-z0-9_.:-]{1,96}$"},
            "ttl": {"type": "integer", "minimum": 1, "maximum": 120},
        },
    }),
    description("tak_down", "Stop the local server and remove its ephemeral credentials."),
]


def serve(workspace):
    actions = {"tak_doctor": doctor, "tak_up": workspace.up, "tak_status": workspace.status,
               "tak_send": workspace.send, "tak_down": workspace.down}
    version = VERSIONS[0]
    ready = False
    for line in sys.stdin:
        reply = {"jsonrpc": "2.0", "id": None}
        try:
            message = json.loads(line)
        except ValueError:
            reply["error"] = {"code": -32700, "message": "Parse error"}
        else:
            if not isinstance(message, dict) or message.get("jsonrpc") != "2.0" or not isinstance(message.get("method"), str):
                reply["error"] = {"code": -32600, "message": "Invalid request"}
            else:
                method = message["method"]
                if "id" not in message:
                    if method == "notifications/initialized":
                        ready = True
                    continue
                reply["id"] = message["id"]
                params = message.get("params", {})
                if not isinstance(params, dict):
                    reply["error"] = {"code": -32602, "message": "Invalid parameters"}
                elif method == "initialize":
                    requested = params.get("protocolVersion")
                    version = requested if requested in VERSIONS else VERSIONS[0]
                    reply["result"] = {
                        "protocolVersion": version, "capabilities": {"tools": {}},
                        "serverInfo": {"name": "rusty-tak", "version": "0.1.0"},
                    }
                elif method == "ping":
                    reply["result"] = {}
                elif not ready:
                    reply["error"] = {"code": -32002, "message": "Server is not initialized"}
                elif method == "tools/list":
                    reply["result"] = {"tools": TOOLS}
                elif method == "tools/call":
                    reply["result"] = call(actions, params, version)
                else:
                    reply["error"] = {"code": -32601, "message": "Method not found"}
        print(json.dumps(reply), flush=True)


def call(actions, params, version):
    name = params.get("name")
    arguments = params.get("arguments", {})
    try:
        if not isinstance(name, str) or name not in actions or not isinstance(arguments, dict):
            raise ValueError("Unknown tool or invalid arguments")
        if name == "tak_up" and any(type(value) is not bool for value in arguments.values()):
            raise ValueError("demo and imagery must be booleans")
        data = actions[name](**arguments)
    except (OSError, RuntimeError, TypeError, ValueError, subprocess.CalledProcessError) as error:
        return {"isError": True, "content": [{"type": "text", "text": str(error)}]}
    result = {"content": [{"type": "text", "text": json.dumps(data)}]}
    if version >= "2025-06-18":
        result["structuredContent"] = data
    return result
