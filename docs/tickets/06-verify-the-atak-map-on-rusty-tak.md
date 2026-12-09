# RT-06 · Verify the ATAK map on Rusty TAK

Use the pinned Android build and distinct QA identity to repeat the reference display check over the USB tunnel. Requires the QA phone or equivalent pinned client.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-05](05-compare-the-scripted-exchange.md)  
**External prerequisite** QA Android device or equivalent pinned client available.

## Acceptance

- [x] Demonstrate a fresh delivery by changing a synthetic event timestamp or location and checking the corresponding visible update.
- [x] Capture cropped marker and coordinate evidence, with UID evidence identified by source. Restore the prior connection settings after testing.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).

[Observed result and cropped evidence](../evidence/rt-06-atak-map.md): both display
criteria observed; original USB mapping restored. Recurring stream closure remains
an explicit interoperability gap. The coordinator owns final checkbox updates.

[RT-06a](06a-preserve-idle-atak-sessions.md) tracks the disconnects observed during the map check.
