# Authenticated map point placement, 2026-12-12

The Field atlas workflow was exercised on the compiled Rusty TAK server at base commit `d9f34cc` plus the changes in this worktree. Separate Chrome contexts presented enrolled client certificates directly to the loopback HTTPS listener. ASH, BIRCH and CEDAR were synthetic CoT tracks on `ops`. The coordinator could send on `ops` and `logistics`, and only receive on `intel`. The viewer received `ops`, and the outsider received `logistics`.

Google Chrome 158.0.8127.108, Playwright 1.58.0, macOS arm64, Rust 1.94.1, Node 24.21.0, pnpm 12.5.1, Python 3.14.7, and OpenSSL 3.6.4. The full lifecycle walkthrough used the plain map with internet requests blocked. The separate channel-isolation check exercised authenticated basemap tiles and imagery toggling.

## Placement and live window resize

The old CSS positioned marker roots relative to normal layout, so the draft offset depended on the markers placed before it. With three tracks present, the click at `(830, 390)` put the rendered pin tip at about `(830, 467.73)`. Restoring the old CSS rule in a copy of the new assets made the automated placement check fail on the same relative positioning. MapLibre now controls the absolute positioning of track and point markers. The pin tip aligns with the marker's bottom anchor inside its 44 × 44 CSS-pixel drag target.

The same authenticated draft was measured while resizing a visible native Chrome window. The draft kept its coordinates and all three track centers moved by the canvas center's displacement. The canvas and its drawing buffer resized together. [Window measurements](native-window.json)

| Action | Expected pixel | Measured tip in CSS pixels |
| --- | --- | --- |
| Click on the 1200 px wide desktop map | (830, 390) | (830, 389.97) |
| Resize the same window to 600 px with the draft and three tracks present | (530, 208) | (530, 207.97) |
| Drop a new pin after the resize | (390, 210) | (390, 209.97) |

The automated walkthrough also shrinks to 393 px, drops a pin at `(270, 225)`, and expands back to 1200 px. It checks marker and canvas geometry, drag displacement, the default name on the pin and in the inspector, and zero point creation after discarding. [Color choices](0-spot-map-choices.png) · [Draft after resizing](0-resized-draft.png) · [Renamed draft before sharing](1-share-draft.png)

The placement check also passed with 40 locally prepared USGS Topographic tiles at zooms 11–14. The user preview serves the same tiles through the authenticated map listener. [Resized topo preview](basemap-resized-draft.png) · [Basemap placement measurements](basemap-placement.json) · [USGS Topographic source](https://basemap.nationalmap.gov/arcgis/rest/services/USGSTopo/MapServer)

## Sharing lifecycle

- The coordinator shared yellow EXPIRE, blue RALLY and green WITHDRAW through `ops`. The channel picker offered `logistics` and `ops`. Each stored expiry matched the displayed UTC time. The viewer received the same names, positions, colors and stale times. The outsider saw zero points.
- The server refused a receive-only channel, multiple channels, a missing channel, an unsupported color, a short expiry, an unregistered certificate, a different origin and a non-JSON content type. It refused withdrawal by another sender, an outsider and the creator after loss of send access. Restoring send access allowed withdrawal and sent the viewer a forced delete.
- Authorized reconnect recovered active points. Reconnect after receive revocation returned zero points. Restart preserved the active points’ colors and original expiries. EXPIRE’s forced delete arrived 0.120 s after expiry and its browser row was gone by 0.141 s. The late join at 311.1 s recovered RALLY and both forced deletes. The final restart kept only RALLY active.
- A separate authenticated Chrome run shared all five colors with their default names and verified the HTTPS records and both CoT color fields after restart. The Rust migration test verified that opening a legacy store twice preserved the original expiry and withdrawal and supplied the red default.

The full run recorded zero console errors and zero HTTP 503s. It recorded aborted track polls during the run, including at restart. New colors were exercised through Chrome and raw CoT TLS sessions. Device rendering is covered for the earlier red marker in RT-28j. [Full walkthrough measurements](walkthrough.json) · [Prior ATAK device evidence](../rt-28j/README.md#atak-run)

## Run the checks

```sh
(cd tools/browser-map && pnpm install --frozen-lockfile --ignore-scripts && pnpm build)
cargo fmt --all --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/shared_points.py \
  target/debug/rusty-tak --openssl /opt/homebrew/opt/openssl@3/bin/openssl --evidence target/map-ux/run
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/check_isolation.py \
  target/debug/rusty-tak --openssl /opt/homebrew/opt/openssl@3/bin/openssl --browser-channel chrome
uv run --no-project --with 'mcp==1.26.0' python tools/browser-map/check_cli.py
```

Use `--placement-only` for the short resize and placement regression. The full walkthrough waits for a five-minute expiry and a late join.
