# RT-06a · Preserve idle ATAK sessions

Keep an authenticated client connected during ordinary idle periods while enforcing a time limit on an incomplete event. Confirm the relationship between the current idle disconnects and the frame deadline using local scripted clients first.

**Owner label** `ready-for-agent`

**Blocked by** [RT-03](03-bound-concurrent-sessions.md), [RT-06](06-verify-the-atak-map-on-rusty-tak.md)

**External prerequisite** The pinned QA Pixel is needed for the map check.

## Acceptance

- [x] An authenticated recipient remains connected without sending an event for longer than the configured frame timeout and receives a subsequent fresh event. An incomplete or trickled frame still expires, and the connection slot becomes available.
- [x] The pinned ATAK client stays on the same Rusty TAK connection for at least 45 seconds and displays a fresh update afterward. Record the connection and map evidence, then restore the original USB mapping and client configuration.

[RT-06 evidence](../evidence/rt-06-atak-map.md)

[RT-06a result](../evidence/rt-06a-idle-atak.md): absolute partial-frame deadlines,
session-local heartbeat replies matching OTS 1.7.0, and a fresh map update after
103 seconds on the same pinned ATAK session. Original QA mapping restored.
