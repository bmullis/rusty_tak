# RT-09 · Enroll and renew a client certificate

Implement the observed enrollment workflow with scoped enrollment credentials, certificate issuance and renewal. Capture the exact request, response and denial behavior on pinned OTS before implementing the Rust workflow.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-07](07-reproduce-authenticated-https-reference-requests.md), [RT-08](08-persist-operator-managed-device-access.md)  
**External prerequisite** None identified

## Acceptance

- [x] A client obtains a certificate via the reference-compatible exchange, reconnects with it and renews according to documented expiry policy.
- [x] An unauthorized enrollment fails. Verify disabled identities stay disabled after renewal and redact credentials from logs.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).

[Verification evidence](../evidence/rt-09-enrollment.md) · [Operator instructions](../enrollment.md)
