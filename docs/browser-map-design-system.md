# Rusty TAK browser design system

The first release of the workspace uses a low-light palette. Keep the canvas and operator data dominant, make state changes legible, and carry the same controls into future workspaces. The [workspace architecture decision](adr/0001-browser-map-workspace.md) defines where those controls belong.

## Tokens and visual roles

Use the semantic values in [tokens.css](../tools/browser-map/tokens.css) from the workspace styles.

| Role | Use |
| --- | --- |
| Base, surface, raised and hover | Near-black shell, zinc panels, elevated controls and interactive highlights. Use borders to separate panes and a slight surface change for hover. |
| Text, muted and accent | Zinc text for labels, a quieter gray for secondary information and neutral silver for the primary action, selected item and focus. |
| Brand | Muted copper for the mark. The working wordmark pairs a simple Rusty TAK name with a map registration mark around a central datum. It stays legible at the size of a toolbar control. |
| Status | Green for a live connection, amber for a stale report or warning, and coral for a dangerous action or denied access. Keep the text and shape cues alongside the color. |
| Map symbols | Preserve the TAK Spot Map colors. Use a diamond for a track and a pin for a point. A dashed pin indicates a draft. |

Use the native system sans serif for controls and reading text. Use tabular numerals for time, counts and coordinates, with monospace reserved for coordinates and compact counts. The type scale gives secondary labels 12 px, controls 13 px and inspector headings 16 px. Panels, controls, labels and map tools share a square-corner token. Reserve curves for symbols such as status lights, color swatches and pin silhouettes. Controls use a 44 px minimum target and a visible keyboard focus ring. Use the shared control, field, list row and inspector styles when adding a feature.

The reference text pairs measure 13.84:1 for primary text on a panel, 6.89:1 for secondary text on a raised surface and 10.76:1 for primary button text against its fill. These measurements cover the named token pairs. They describe contrast in the interface palette.

## Basemap

The authenticated preview uses a low-light rendering of USGS topographic raster tiles. The tile preparation step turns the pale map paper into charcoal and the linework and names into lighter gray. A small amount of source color remains to distinguish prominent roads and water. The browser requests the prepared tiles from Rusty TAK and shows the original source credit. A configured source keeps its own palette unless the operator chooses the dark preparation option. [USGS Topographic service](https://basemap.nationalmap.gov/arcgis/rest/services/USGSTopo/MapServer) · [Prepare a basemap](../tools/browser-map/README.md#offline-basemap)

## Interaction details

- Name the destination and expiry next to a share action. Keep the displayed time and the submitted timestamp connected.
- Make the selected row and marker agree. Keep the active command location and the position of controls predictable when moving between lists.
- Show an action-specific busy label and indicator as soon as a write starts. Block duplicate submission while it is pending. Keep a live progress message if the initiating control leaves the view, and respect reduced-motion preferences. Confirm completed actions in a five-second toast at the bottom. Show failures beside the action and keep reconnecting and denied states visible in the connection indicator. Put withdrawal behind an explicit confirmation in the inspector. Give activity history its own view when it ships.
- Keep controls and attribution in the same dark surfaces as the rest of the workspace. Preserve source credits and visible keyboard focus.

[Low-light preview and verification](evidence/browser-map-workspace/README.md#low-light-design)
