# RT-19a · Support native ATAK package discovery

Serve the package discovery route used by ATAK-CIV 5.5.1.8 and return the captured response fields and content links. Preserve the existing package access and upload policy.

**Owner label** `ready-for-agent`

**Blocked by** [RT-11](11-upload-and-retrieve-a-data-package.md) and the [RT-19 discovery capture](../evidence/rt-19/README.md).

## Acceptance

- [x] The compiled server answers the captured native search request with the permitted synthetic package and a usable download link. The downloaded digest matches. [Compiled-server evidence](../evidence/rt-19a-native-packages.md)
- [x] An unrelated authenticated identity and a request without a trusted identity cannot discover or download the package. Existing package routes still pass their tests. [Access checks](../evidence/rt-19a-native-packages.md)
- [x] The pinned ATAK app lists and downloads the package on the QA connection. Record cropped evidence and restore the original connection settings.

[Native listing and exact digest evidence](../evidence/rt-19/followup/README.md) includes restoration. The user field displayed as null.
