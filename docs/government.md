# Government requirements

## Scoping status (deferred)

Maintainer decision (2026-12-17): Rusty TAK currently has **no active government sponsor** and is scoped as a self-hosted / open-source community release. Government baseline selection (NIST SP 800-53 / 800-171) and validated-cryptography (FIPS 140-3 / CMVP) determinations are explicitly deferred until a sponsoring authority exists. [RT-23](tickets/23-scope-the-government-deployment.md) and [RT-25](tickets/25-map-the-sponsor-baseline-and-ticket-gaps.md) remain open and deferred pending a sponsoring authority.

The jurisdiction, sponsoring agency, contract, data classification and hosting model remain open until a sponsor is identified. U.S. federal publications below are candidate references. Applicability and assessment status are undetermined.

| Scoping question | Candidate source | Evidence to collect if selected |
| --- | --- | --- |
| Which security controls and enhancements does the sponsor select for this system boundary? | [NIST SP 800-53 Rev. 5](https://csrc.nist.gov/pubs/sp/800/53/r5/upd1/final) | Tailored control list with product, operator and inherited responsibilities |
| Will a nonfederal system process controlled unclassified information under an agreement? | [NIST SP 800-171 Rev. 3](https://csrc.nist.gov/pubs/sp/800/171/r3/final) | Agreement, required revision, data flows and assessment scope |
| Does the deployment require validated cryptography? | [NIST Cryptographic Module Validation Program](https://csrc.nist.gov/projects/cryptographic-module-validation-program) | Module certificate, version, approved mode, operational environment and build/configuration evidence |

For each confirmed obligation, record its source and revision, requirement ID, applicability rationale, responsible party, implementation, verification procedure, evidence location and remaining gaps. Keep deployment authorization decisions with the responsible authority.

## First candidate evidence record

| Candidate | Owner if selected | Proposed verification | Status |
| --- | --- | --- | --- |
| Management of device identities for the streaming listener | Server maintainer implements trust checks. Deployment operator provisions trust anchors. | Record the build and trust configuration. Observe one trusted client connect and one untrusted client denied before message delivery. | Local synthetic positive/negative checks passed; see the [RT-24 engineering index](evidence/rt-24-engineering-index.md) for exact build, commands, configuration and responsibility boundaries. Sponsor applicability and control mapping remain pending. |

## Engineering evidence inventory

The [RT-24 index](evidence/rt-24-engineering-index.md) records implemented
transport, identity, channel authorization and audit behavior separately from
operator duties and inherited dependencies. It distinguishes current-build
verification, historical pinned-reference captures and absent evidence,
including production profile HTTPS integration and cryptographic module
validation. Functional test results do not establish a selected baseline's
compliance or deployment authorization.
