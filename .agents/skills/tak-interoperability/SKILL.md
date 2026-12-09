---
name: tak-interoperability
description: Compare TAK server behavior, define protocol fixtures and record version-specific client compatibility for Rusty TAK.
---

Start from the [parity tracker](../../../docs/parity.md). Identify whether the source describes a server release, a deployment or a planned feature. Pin a reference release and client build before treating an observation as reproducible.

Choose one user-visible exchange. Record transport, identity setup, sender and recipient permissions, synthetic input and what the client actually displays or retrieves. Compare the same exchange on a local reference instance and Rusty TAK. For a failed comparison, preserve the first observed divergence and the smallest shareable fixture. Mark a row verified only for the combinations exercised.
