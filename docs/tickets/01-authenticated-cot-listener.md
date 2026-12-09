# RT-01 · Authenticated CoT listener

Expose a loopback listener using an explicit bind address, server certificate, private key and client trust bundle. Feed authenticated sessions to the existing 1 MiB reader.

**Owner label** `ready-for-agent`  
**Blocked by** None  
**External prerequisite** None identified

## Acceptance

- [ ] Two generated test identities can connect and submit a complete event. Missing, expired and foreign-CA client certificates fail before event handling.
- [ ] Invalid configuration exits with an actionable error. A bad client does not interrupt a subsequent trusted connection.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).
