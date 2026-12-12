# Rusty TAK browser workspace, 2026-12-12

The [workspace design](../../browser-map-plan.md#map-interaction-design) was exercised in Chrome 158.0.8127.108 with Playwright 1.58.0 on macOS arm64. Chrome connected directly to Rusty TAK's loopback HTTPS listener using enrolled synthetic certificates. ASH, BIRCH and CEDAR were synthetic tracks. The map used 40 locally prepared USGS Topographic tiles at zooms 11–14.

| Check | Observed |
| --- | --- |
| Map tools and Layers | The same toolbar stays with the canvas through resize. Layers exposes the configured USGS basemap. The imagery isolation check also exercised visibility toggling and Escape. [Desktop layers](map-layers.png) |
| Track inspection and timestamps | The team walkthrough identified BIRCH’s last report, opened its inspector and found CEDAR by search. BIRCH’s report showed a calendar date, seconds, local zone and UTC. The inspector’s machine timestamp matched the report. Viewer and publisher revocation removed the corresponding track. All 15 tile requests returned 200, with zero external requests and zero console errors. [Track walkthrough](track-overview.json) |
| Shared-point inspection | A row or its map marker opens details for the same point. The narrow check used a 56-character point name at 393 × 650. The name wraps at word boundaries and Withdraw remains a single line with a 44 px target. The expiry shows calendar dates with local time and UTC. [Narrow inspector](shared-point-narrow.png) |
| Draft inspection | The draft’s expiry, Share and Discard were in view at 393 × 650. After native layout changed, the draft tip followed the resized canvas with all three tracks. A fresh click and a drag landed within one CSS pixel of their expected positions. [Narrow draft](draft-narrow.png) · [Placement measurements](placement.json) · [Narrow measurements](narrow-layout.json) |

The full shared-point walkthrough passed channel authorization, withdrawal (including canceling confirmation), reconnect, restart, expiry and late join. The displayed expiry's timestamp matched the stored value. The forced delete arrived 0.115 s after expiry, and the late join received only the still-active point at 311.1 s. The full run recorded zero console errors and zero HTTP 503s. Its 20 aborted track polls include restart intervals. [Shared-point lifecycle](shared-point-lifecycle.json)

Rust formatting, locked tests and strict Clippy passed. The frontend built from the frozen lockfile.

Merge review also checked a 64-character channel at 1200 × 760 and 393 × 650. The full share label wraps inside the rail and Discard stays in view. Chrome measured 44 × 44 px targets for zoom and compact attribution. Renamed points retain a text color label in the draft, list and inspector. The browser uses the source tile palette, with low-light rendering applied by the optional tile preparation step.

The placement walkthrough selected a Spot Map color with Enter, verified focus moved to the canvas, placed the pin at its center with Enter and moved the focused draft eight CSS pixels with Arrow Right.

## Reproduce

Run these with the compiled frontend and server. The paths are relative to the repository root.

```sh
(cd tools/browser-map && pnpm build)
cargo build --locked
python3 tools/browser-map/prepare_basemap.py --name 'USGS Topographic' \
  --bounds=-110.035,34.975,-109.95,35.03 --min-zoom 11 --max-zoom 14 \
  --out target/workspace-basemap
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/shared_points.py \
  target/debug/rusty-tak --basemap target/workspace-basemap --placement-only --evidence target/workspace-placement
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/team_overview.py \
  target/debug/rusty-tak --basemap target/workspace-basemap --host 127.0.0.1 --evidence target/workspace-tracks
uv run --no-project --with 'playwright==1.58.0' python tools/browser-map/check_isolation.py \
  target/debug/rusty-tak --browser-channel chrome
```

Omit `--placement-only` to run the full shared-point lifecycle. It waits for the five-minute expiry and late join. Pass `--openssl /opt/homebrew/opt/openssl@3/bin/openssl` on macOS if the system OpenSSL command is LibreSSL.

## Low-light design

The map uses zinc and near-black UI tokens, a copper Rusty TAK mark, and a prepared low-light USGS topo layer with the original credit. In authenticated Chrome, road and terrain labels remained readable, the gray track diamonds separated from the raster and colored Spot Map pins, and the draft stayed on its geographic anchor as the viewport resized. The same-origin tile and channel-isolation checks passed. The tile preparation converted all 40 tiles. A synthetic JPEG and PNG check confirmed that dark ink became light, pale paper became dark, and PNG alpha was retained.

[Desktop with the Spot Map picker](low-light-desktop.png) · [Narrow draft on the dark basemap](low-light-draft.png) · [Placement measurements](low-light-placement.json) · [Design system](../../browser-map-design-system.md)

### Square corners

Authenticated Chrome reported a zero-pixel radius for the toolbar, menus, fields, list rows, inspector, labels and MapLibre controls. The Layers checkbox still toggled the basemap, and Discard remained fully on screen at 393 × 650. The pin silhouette and status light retained their shapes. [Desktop](square-corners-desktop.png) · [Handheld draft](square-corners-handheld.png)

### Temporary confirmations

An authenticated coordinator shared a point on logistics and switched to Tracks. The confirmation stayed at the bottom while the rail showed its normal content. The coordinator then withdrew the point at 393 × 650. The withdrawal toast replaced the share toast, remained after the first timer would have elapsed, and was gone by 5.59 s after withdrawal. [Desktop share confirmation](workspace-toast.png)

### Pending actions

The browser check held point-write responses to observe the pending UI. Share and Withdraw immediately showed busy text and an indicator, blocked repeat submission, and announced progress. Reduced-motion mode kept the indicator static. A simulated 503 cleared the pending state and enabled a retry. On retry, the write went to Rusty TAK. A tracks poll removed the withdrawn point before the held write response arrived, and an in-progress notice stayed visible until the success toast replaced it. [Withdrawal pending](workspace-withdrawing.png)

After a successful withdrawal, the client removes the row, inspector, and map marker in the same update as the confirmation. A Chrome regression check held a map snapshot taken before the write and delivered it after the success toast. The previous build still showed the row when the toast appeared. The corrected build removed it immediately and kept it gone after the held snapshot arrived.
