# RT-19c · Support native mission reconnect history

Data Sync 3.7.4 on ATAK-CIV 5.6.0.12 refreshes the feed snapshot after
reconnecting. Its retained history stays stale because Rusty TAK rejects
`GET /Marti/api/missions/{name}/changes?squashed=false&secago=25` with
HTTP 400. The identical request succeeds on OTS 1.7.0.
[Native comparison](../evidence/rt-19/mission-reconnect/README.md)

**Owner label** `ready-for-agent`
**Depends on** [RT-13](13-synchronize-mission-changes-after-reconnect.md)

## Acceptance

- [x] Compare the OTS 1.7.0 responses for valid and invalid `secago`
  values. Support the native request while preserving authenticated
  mission access and the durable `after` cursor.
- [x] Replay the captured request through the compiled Rusty TAK binary.
  Verify that a subscribed client sees the missed addition and removal
  and an unrelated device cannot retrieve mission history.
- [x] Repeat the pinned native reconnect with no manual resubscription.
  Verify both missed changes in Data Sync's feed history and that the
  current Map Items list contains only the replacement marker.

[Passing native rerun and reference evidence](../evidence/rt-19c/README.md).
