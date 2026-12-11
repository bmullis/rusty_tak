# RT-19 · Run ATAK content workflows

Exercise enrollment, authorized package retrieval, mission reconnect and profile delivery using the pinned Android build.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-06](06-verify-the-atak-map-on-rusty-tak.md), [RT-09](09-enroll-and-renew-a-client-certificate.md), [RT-11](11-upload-and-retrieve-a-data-package.md), [RT-13](13-synchronize-mission-changes-after-reconnect.md), [RT-14](14-deliver-assigned-device-profiles.md)  
**External prerequisite** QA Android device available.

## Acceptance

- [ ] Compare each workflow with OTS and capture versioned, sanitized client observations. Report failures per capability.
- [x] The parity tracker distinguishes visual evidence, downloaded data and server observations. Device unavailability leaves verification open. [RT-19 evidence](../evidence/rt-19/README.md)
- [x] Run the controlled 5.6.0.12/Data Sync 3.7.4 mission-marker map comparison, recording native download/rendering, reconnect membership and removed-marker persistence separately. [Map evidence and Rust download blocker](../evidence/rt-19/mission-marker/README.md): OTS renders after explicit downloads and retains the removed marker; Rust returned 404 in the baseline run. The [RT-19d rerun](../evidence/rt-19d/README.md) verified rendering after the fix.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).

## Observation run

[Versioned RT-19 evidence](../evidence/rt-19/README.md) records native OTS
package retrieval, Rust's first package-browser route divergence, Rust profile
import and TAK v1 negotiation, plus enrollment and mission-client blockers.
Qualification remains open; the coordinator owns the backlog update.

The [follow-up evidence](../evidence/rt-19/followup/README.md) verifies RT-19a
native package retrieval, compares native profile import and captures a protobuf
marker update. The [enrollment follow-up](../evidence/rt-19b-native/README.md) verifies native
enrollment and re-enrollment. The Pixel’s original settings were restored.

## Newer ATAK and Data Sync mission run

The [native reconnect comparison](../evidence/rt-19/mission-reconnect/README.md)
used ATAK-CIV 5.6.0.12 with Data Sync 3.7.4 on the QA emulator. Both servers
renewed the subscription automatically and delivered a current feed snapshot
after reconnect. OTS also refreshed the change history. Rusty TAK rejected the
native `secago` query in the baseline run. The
[RT-19c rerun](../evidence/rt-19c/README.md) verified that the fixed Rusty TAK
binary refreshed both the feed history and the Map Items list. The original
ATAK-CIV 5.5.1.8 client still lacks a verified Data Sync companion.

## Native marker download fix

The [RT-19d comparison](../evidence/rt-19d/README.md) fixes the per-item XML 404
and verifies native BEFORE/AFTER map rendering on both OTS 1.7.0 and Rust with
ATAK 5.6.0.12 / Data Sync 3.7.4. Reconnect recovers membership and history;
AFTER still requires explicit Download. Removed BEFORE persists locally on both
maps. Rust restricts future downloads to active mission items with current
certificate, subscription and channel authorization. The AVD was fully restored.
Other workflows, continuous reconnect and older builds remain open.
