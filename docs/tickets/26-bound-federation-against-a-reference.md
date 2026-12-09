# RT-26 · Bound federation against a reference

Select a public reference implementation and release documenting federation, then exercise a local two-server synthetic exchange.

**Owner label** `ready-for-agent`  
**Blocked by** None  
**External prerequisite** None identified

## Acceptance

- [x] Record peer identity, permitted direction, a successful event, and a denied case. Record first divergence or unavailable prerequisites.
- [x] Specify loop handling, reconnect and trust expectations from evidence before implementation.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).

## Reference study result

[FreeTAKServer 2.2.1 evidence and reproduction](../evidence/rt-26/README.md) records the pinned build, two isolated startup attempts, synthetic client fixtures and the first client-visible divergence: both CoT listeners refused connections after worker startup failures. The [official TAK Server 5.7 continuation](../evidence/rt-26/official-5.7-continuation/README.md) subsequently demonstrated authenticated v2 federation, directional group denial and restoration, reciprocal link rejection, and reconnect without offline replay in the observed window. RT-26 accepts the two-peer reference baseline. Three-peer cycle and unknown presented-certificate verification remain open for follow-up.
