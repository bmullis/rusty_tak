# RT-21 · Verify iTAK workflows

Pin an obtainable iTAK build and compare supported streaming and content workflows using a provisioned iOS QA device.

**Owner label** `ready-for-agent`  
**Blocked by** [RT-05](05-compare-the-scripted-exchange.md), [RT-09](09-enroll-and-renew-a-client-certificate.md), [RT-11](11-upload-and-retrieve-a-data-package.md), [RT-13](13-synchronize-mission-changes-after-reconnect.md), [RT-14](14-deliver-assigned-device-profiles.md)  
**External prerequisite** iOS QA device and authorized iTAK build available.

## Acceptance

- [ ] Record build identity, credential import, displayed marker and reconnect outcome on both servers.
- [ ] Exercise available package, mission and profile flows. Attach evidence for each tested combination and list remaining gaps.

Record results against [the roadmap’s evidence rules](../roadmap.md#closing-a-ticket) and link them from the [backlog](../backlog.md).

## AFK qualification prerequisite

Xcode reported one connected iOS device, and its available app inventory did not include iTAK. The booted simulator also had no matching app. Live qualification awaits a provisioned QA device with the pinned iTAK build. The acceptance checks are still open.
