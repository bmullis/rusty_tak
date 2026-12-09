# RT-13 · Synchronize mission changes after reconnect

Publish mission changes and associated package references. Resume a subscriber from its last observed state using the captured protocol.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-11](11-upload-and-retrieve-a-data-package.md), [RT-12](12-create-missions-and-manage-subscriptions.md)  
**External prerequisite** None identified

## Acceptance

- [ ] Disconnect a subscriber, add and remove content, then reconnect. Its final state and content digests match the reference scenario.
- [ ] Retry the same update without duplicating content. Removing a subscription or access prevents further protected reads.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).
