# RT-28 · Inventory remaining server capabilities

Compare pinned OTS, TAK Product Center Server and a second community implementation using versioned upstream sources. Inventory beyond the initial parity rows.

**Owner label** `ready-for-agent`  
**Blocked by** None  
**External prerequisite** None identified

## Acceptance

- [x] Cover protocol negotiation and encodings, directory auth, administrative UI, plugin updates, media integrations and other documented workflows. Label documented, observed and planned features separately.
- [x] For each gap record target version, user-visible acceptance scenario and proposed priority. Add dependent local tickets for selected gaps before claiming broader parity.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).

## Result

Completed the [versioned capability inventory](../rt-28-capability-inventory.md) and [source retrieval ledger](../evidence/rt-28-source-ledger.md). Four selected dependent local tickets are [RT-28a](28a-negotiate-tak-encodings.md), [RT-28b](28b-qualify-directory-authentication.md), [RT-28c](28c-administer-local-users-in-a-browser.md) and [RT-28d](28d-qualify-atak-plugin-distribution.md). Runtime qualification and implementation remain open in those tickets; this inventory makes no broader parity claim.

Integration handoff: the coordinator must check RT-28 in the shared backlog, link the inventory result, and add unchecked entries for RT-28a–d with their dependencies. The worker intentionally did not edit the shared backlog.
