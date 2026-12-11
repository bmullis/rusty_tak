# RT-28e browser map isolation

The prototype displayed three moving sandbox tracks in Orca. The authenticated implementation moved the browser bundle to `tools/browser-map` and serves it from the Rusty TAK binary on an opt-in TLS listener.

Tested on macOS arm64 using Rust 1.94.1, Node 24.21.0 and pnpm 12.5.1. The [reproduction commands](../../tools/browser-map/README.md#verify-channel-isolation) exercise the compiled server and browser bundle on ephemeral ports with a disposable device store and generated TLS identities.

| Check | Observed result |
| --- | --- |
| Atlas and Birch viewers, one receive grant each | Each viewer saw exactly one track from its own channel, even with both publishers using the same CoT UID. |
| Missing or unregistered certificate, forwarded certificate header, forged channel hint | Missing certificate received 401, the CA-signed unregistered certificate received 403, and neither header nor query changed the authenticated view. |
| No receive grant, receive-only publisher, stale event | Observer and send-only viewer saw an empty map. The receive-only publication and stale event appeared in neither authorized view. |
| Remove Atlas receive permission, reload, restore permission | Atlas cleared its map on the next poll and after reload. Birch continued to show its track. Atlas received a fresh publication after permission was restored. |
| Move publisher to another channel | The old Atlas position appeared in neither channel. A new publication appeared only in Birch. |
| Disable publisher or viewer | The publisher’s track disappeared. The disabled viewer received 403 and Chrome cleared its markers. |
| No basemap, configured tiles, restart | Chrome displayed authorized tracks without imagery, requested a synthetic raster tile with a configured source, and toggled the layer. A restarted Rust server returned an empty projection. |

The Chrome scenario used Playwright 1.58.0 and the generated test CA. The direct HTTPS scenario verified the server CA and hostname through Python's SSL context. Browser certificate installation on a user's workstation and production-scale load are outside this run.

## One-command demo

Verified `python3 tools/browser-map/demo.py` from a temporary checkout with no built frontend or local credentials, using the existing toolchain caches on macOS arm64. The launcher built both components, created the isolated store and printed a local browser link. A fresh Chrome profile opened the link, loaded the bundled MapLibre worker, and displayed three markers. Two snapshots 2.25 seconds apart had the same three UIDs and different coordinates for every track.

Direct access without the local session returned 401 and a foreign Host returned 403. SIGTERM stopped the demo and deleted the generated credentials. The regular Rusty TAK map remains available for browsers using their own client certificates.
