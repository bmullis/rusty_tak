# Use a map workspace with a command bar and resource inspector

Map operators need to keep their bearings while browsing tracks, sharing points and inspecting resources. Reserve an independent canvas, give map-wide commands a single toolbar, and route both list and marker selection to one inspector in the resource rail. This keeps the placement geometry independent of panel content and gives new capabilities a consistent place to appear.

### Where features belong

| Surface | Responsibility | How it can grow |
| --- | --- | --- |
| Application header | Identify the workspace and show the state of its connection. | Add navigation here when a second operator workspace ships. Give device and channel administration their own views and access checks. |
| Map toolbar | Commands that act on the current canvas or start map placement. | Use one disclosure for each related group. Add imagery and overlay visibility to **Layers**. Add other supported placement types beside Spot Map when their workflow is implemented. |
| Map items rail | Browse resources that appear on the map. | Reuse the list pattern for a new resource when it has a meaningful collection and an authorized map representation. Lists carry identity and state. The track search stays with Tracks. |
| Inspector | Read the selected resource and take actions on it. | Selecting a row or its marker opens the same details. Use the same heading, facts and action treatments across resource kinds. Keep destructive actions in the inspector and name their scope before confirmation. |
| Draft inspector | Refine a private change and review its effect before submission. | Show the position, destination and effect of the action. Keep the commit control beside its consequences. Preserve draft input during a temporary reconnect and recheck the current permission at submission. |

On wide screens the rail sits beside the map. On narrow screens it goes below the map, using the same controls and resource state. A draft uses the rail for editing and keeps the expiry and commit actions together at the bottom. The server remains authoritative for resource visibility and permissions.

[Map interaction design and walkthrough](../browser-map-plan.md#map-interaction-design)
