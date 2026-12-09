# RT-17 · Restore durable server state

Document and exercise a consistent backup and restore of identity, membership, package, mission and profile state.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-11](11-upload-and-retrieve-a-data-package.md), [RT-13](13-synchronize-mission-changes-after-reconnect.md), [RT-14](14-deliver-assigned-device-profiles.md)  
**External prerequisite** None identified

## Acceptance

- [ ] Restore a populated instance into a clean local directory and compare package digests, subscriptions, profiles and disabled-device behavior.
- [ ] Interrupt a restore and verify the previous working dataset remains recoverable. Document operator handling of keys separately.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).
