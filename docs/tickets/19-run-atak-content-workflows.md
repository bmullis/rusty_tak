# RT-19 · Run ATAK content workflows

Exercise enrollment, authorized package retrieval, mission reconnect and profile delivery using the pinned Android build.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-06](06-verify-the-atak-map-on-rusty-tak.md), [RT-09](09-enroll-and-renew-a-client-certificate.md), [RT-11](11-upload-and-retrieve-a-data-package.md), [RT-13](13-synchronize-mission-changes-after-reconnect.md), [RT-14](14-deliver-assigned-device-profiles.md)  
**External prerequisite** QA Android device available.

## Acceptance

- [ ] Compare each workflow with OTS and capture versioned, sanitized client observations. Report failures per capability.
- [x] The parity tracker distinguishes visual evidence, downloaded data and server observations. Device unavailability leaves verification open. [RT-19 evidence](../evidence/rt-19/README.md)

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).

## Observation run

[Versioned RT-19 evidence](../evidence/rt-19/README.md) records native OTS
package retrieval, Rust's first package-browser route divergence, Rust profile
import and TAK v1 negotiation, plus enrollment and mission-client blockers.
Qualification remains open; the coordinator owns the backlog update.

The [follow-up evidence](../evidence/rt-19/followup/README.md) verifies RT-19a
native package retrieval, compares native profile import and captures a protobuf
marker update. Rust CSR trailing-newline parsing and native mission support
remain open; all original QA settings and permissions were restored.
