# RT-04 · Rebuild the reference environment

Turn the existing OTS setup notes into a local, repeatable reference fixture. Generate fresh private credentials in a disposable directory.

**Owner label** `ready-for-agent`  
**Blocked by** None  
**External prerequisite** None identified

## Acceptance

- [ ] From a clean copy, start pinned OTS, confirm a parser consumer, establish verified mutual TLS and observe a denied connection.
- [ ] Stop and recreate the stack. Repeat the test with fresh credentials. Keep generated secrets, APKs and personal device data outside Git.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).
