# RT-20 · Verify WinTAK workflows

Pin an obtainable WinTAK build and use a Windows QA environment to compare the selected streaming and content workflows.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-05](05-compare-the-scripted-exchange.md), [RT-09](09-enroll-and-renew-a-client-certificate.md), [RT-11](11-upload-and-retrieve-a-data-package.md), [RT-13](13-synchronize-mission-changes-after-reconnect.md), [RT-14](14-deliver-assigned-device-profiles.md)  
**External prerequisite** Windows QA runtime and authorized WinTAK build available.

## Acceptance

- [ ] Record installer/build identity, configuration, received marker and reconnect result against both servers.
- [ ] Record package, mission and profile outcomes individually, including unsupported or unavailable cases with evidence.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).

## AFK qualification prerequisite

The local macOS coordinator did not find a Windows VM runtime in its standard app locations or on its command path. Live qualification awaits an available Windows QA environment with the selected WinTAK installer. The acceptance checks are still open.
