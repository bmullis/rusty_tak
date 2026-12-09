# RT-27a · Verify official federation wire compatibility

Exchange one synthetic CoT event with pinned official TAK Server 5.7 over its federation v2 wire protocol. Use the [two-peer reference run](../evidence/rt-26/official-5.7-continuation/README.md) and preserve the trust, direction, size and reconnect behavior of [RT-27](27-relay-between-authorized-federation-peers.md).

**Owner label** `ready-for-agent`

**Blocked by** [RT-27](27-relay-between-authorized-federation-peers.md)

## Acceptance

- [ ] An isolated Rusty TAK peer and the pinned official reference exchange a synthetic event with the expected UID, nonzero coordinates and unfamiliar detail.
- [ ] Observe denial for an untrusted peer and disallowed group, then restore the permitted configuration and demonstrate delivery after reconnect without offline replay in a stated observation window.

Record any protocol differences and the first observed divergence. Link build pins, sanitized configuration and test results.
