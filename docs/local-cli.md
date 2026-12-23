# Rusty TAK CLI and MCP

The checkout includes `tak`, a Node 24 TypeScript CLI for a local development server and browser map. Install Rust via rustup, Node 24, pnpm 12, and OpenSSL 3, and run `pnpm --dir tools/ts install --frozen-lockfile --ignore-scripts` once to install the pinned TypeScript tooling dependencies. The launcher uses the repository’s pinned Rust and frontend dependencies. macOS arm64 and Ubuntu 24.04 Linux are the verified hosts.

## Start and use a workspace

```sh
./tak doctor
./tak up --demo --imagery
./tak map --open
./tak status
./tak send "CAMP ALPHA" --lat 35.003 --lon -109.992 --uid camp-alpha
./tak send "CAMP ALPHA" --lat 35.005 --lon -109.990 --uid camp-alpha
./tak down
```

`up` builds and starts the server and map, then returns the map link and CoT address. `map` prints the link and `--open` opens it. Use `--demo` for three moving synthetic markers and `--imagery` for USGS satellite tiles. With neither option, the workspace starts with an empty map and a plain background. Reuse a UID to update a marker. Set `--ttl` from 1 to 120 seconds to control how long the marker is visible. Use `./tak --json status` for scripts and `./tak COMMAND --help` for details.

The default workspace is `~/.local/share/rusty-tak/workspaces/default`. Set `RUSTY_TAK_WORKSPACE` or pass `--workspace PATH` before the command to use a separate instance. The workspace directory must be private to your account. Builds are cached in the checkout. The server runs in the background until stopped, and shutdown removes its generated credentials and data. Startup errors point to `launcher.log` inside the workspace.

The browser link grants a local read-only session. Keep it private. The CLI launcher is for local development on loopback. For an existing managed deployment, see [browser certificate setup](../tools/browser-map/README.md#run-it-with-your-own-devices).

## Connect an MCP client

Register the checkout’s executable as a local stdio MCP server. Use an absolute path and give the client the same development-tool PATH that `./tak doctor` checks.

```json
{
  "mcpServers": {
    "rusty-tak": {
      "command": "/absolute/path/to/rusty_tak/tak",
      "args": ["mcp"]
    }
  }
}
```

An agent can call `tak_doctor`, `tak_up`, `tak_status`, `tak_send`, and `tak_down`. To isolate the agent’s instance, set the arguments to `["--workspace", "/absolute/path/to/private/workspace", "mcp"]`. The tools act on that workspace. Use `tak_up` with `{"demo":true}`, then `tak_send` with `{"name":"CAMP ALPHA","lat":35.003,"lon":-109.992,"uid":"camp-alpha"}`. The first build may need a longer tool timeout while Cargo and pnpm download dependencies.

## Connect Orca agents

In Orca, open **Settings → MCP servers → Add a server → Custom server** and paste the stdio configuration above. To keep agent-run demos separate from your interactive CLI workspace, use these arguments:

```json
["--workspace", "/absolute/path/to/private/orca-workspace", "mcp"]
```

In the server's workspace settings, enable the Rusty TAK project. Use **Check connection**, then start a fresh Codex or Antigravity session in that project. Set the server’s PATH to include Cargo, Node 24, pnpm 12, and OpenSSL 3 if Orca starts without your shell environment. If a version-manager shim needs shell activation, give Orca the installed tool’s bin directory instead. On this macOS test host, Orca found the Node shim but the frontend build failed until the MCP PATH pointed directly at Node 24.21.0.

## Verification

```sh
pnpm --dir tools/ts install --frozen-lockfile --ignore-scripts
node tools/ts/check_cli.ts
```

On macOS arm64, the TypeScript stdio MCP client (`tools/ts/check_cli.ts`) connected to `./tak mcp` over stdio with zero Python dependencies, negotiated protocol version `2025-11-25`, listed five tools, and started a workspace. The CLI then discovered the same running server, returned the same map URL on a repeated `up`, and sent a marker. MCP updated that marker under the same UID and the map API returned the new position and callsign. Invalid coordinates were rejected. A browser request trying to stop the workspace without the separate control token returned HTTP 403. MCP stopped the server, removed the temporary credentials, and the CLI reported it stopped.

A fresh Codex worker launched by Orca exercised the registry-injected tools. It started an isolated server, sent `orca-mcp-check` at 35.003 / −109.992 and updated it to 35.005 / −109.990. The compiled server’s map API returned one marker for that UID at the updated coordinates. The worker stopped its workspace through MCP and verified it was stopped. Orca scoped the server to the Rusty TAK project.
