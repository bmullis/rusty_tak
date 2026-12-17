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

## WinTAK acquisition and run plan

On December 10, 2026, the public [TAK Product Center catalog](https://tak.gov/products)
listed WinTAK-CIV and its [product download page](https://tak.gov/products/wintak-civ)
redirected to TAK.gov sign-in. The local downloads and Rusty TAK QA artifact
directories contained no WinTAK installer. No Windows guest or supported VM
launcher was found on the Apple Silicon test host. An existing Windows QA
machine can supply the runtime. A local Arm VM is also possible using
[Microsoft's Windows 11 Arm64 ISO](https://learn.microsoft.com/en-us/windows/arm/iso),
with WinTAK installer and runtime compatibility to be verified in that guest.
The [publisher's sustainment notice](https://tak.gov/pages/wintak-lts)
describes 5.9 as the planned final feature release. That announcement does
not identify a build acquired for this ticket.

Use a publisher-provided WinTAK-CIV installer. On Windows, record the exact
product version, CPU architecture, `Get-FileHash -Algorithm SHA256` output
and `Get-AuthenticodeSignature` status and signer. Record the Windows build
and verify that WinTAK launches before setting up either server.

1. Provision isolated OpenTAKServer 1.7.0 and Rusty TAK instances. Use
   separate sender and WinTAK certificates and equivalent directional
   permissions. Configure a guest-reachable endpoint with a matching
   certificate name and use a separate test connection for each server.
2. Send the [TEST-001 fixture](../evidence/rt-05-scripted-exchange.md) to
   WinTAK on each server. Record the displayed callsign and position.
   Disconnect the client, send a distinct marker update, reconnect with
   the same certificate and send a fresh update. Record what the client
   displays after reconnect and retain the first differing request or response.
3. Exercise [package retrieval](../evidence/rt-11-data-packages.md),
   [mission catch-up](../evidence/rt-19c/README.md) and
   [assigned profiles](../evidence/rt-14-device-profiles.md) individually
   using synthetic data. Record observed results separately for each server
   and identify any required companion plugin by build.

The scripted baseline passed on Rusty TAK `16bf041` using
`sh tools/reference/compare_exchange.sh --output /tmp/rusty-tak-rt20-scripted-16bf041.json --ots-port 29689 --rust-port 29690`.
Both servers delivered ordered TEST-001 events and a fresh update after the
scripted receiver reconnected. Neither replayed the offline marker. The
fixture removed its disposable services and credentials. Native WinTAK
qualification still requires the installer and a Windows QA runtime.
