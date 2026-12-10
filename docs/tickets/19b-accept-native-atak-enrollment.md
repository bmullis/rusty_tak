# RT-19b · Accept native ATAK enrollment requests

Accept the trailing XML whitespace in the native ATAK certificate signing request captured during RT-19. Preserve strict CSR parsing, signature verification, and enrollment scope checks.

**Owner label** `ready-for-agent`

**Blocked by** [RT-09](09-enroll-and-renew-a-client-certificate.md) and the [RT-19 native capture](../evidence/rt-19/followup/README.md).

## Acceptance

- [x] The compiled HTTPS listener signs a fresh, valid CSR with native ATAK line endings. Malformed input, invalid signatures, and disallowed scopes are denied. [Compiled-server evidence](../evidence/rt-19b-native-enrollment.md).
- [x] The pinned app enrolls through an app-scoped QA trust bundle and reconnects with the issued identity. Record native renewal if the app can initiate it on the QA build. Restore the original QA client settings. [Native API enrollment, reconnect, re-enrollment and restoration evidence](../evidence/rt-19b-native/README.md). Manual UI and expiry-triggered renewal are untested; this app's native enrollment path reports hostname verification off.
