# Government requirements

The jurisdiction, sponsoring agency, contract, data classification and hosting model are open. U.S. federal publications below are candidate references. Applicability and assessment status are undetermined.

| Scoping question | Candidate source | Evidence to collect if selected |
| --- | --- | --- |
| Which security controls and enhancements does the sponsor select for this system boundary? | [NIST SP 800-53 Rev. 5](https://csrc.nist.gov/pubs/sp/800/53/r5/upd1/final) | Tailored control list with product, operator and inherited responsibilities |
| Will a nonfederal system process controlled unclassified information under an agreement? | [NIST SP 800-171 Rev. 3](https://csrc.nist.gov/pubs/sp/800/171/r3/final) | Agreement, required revision, data flows and assessment scope |
| Does the deployment require validated cryptography? | [NIST Cryptographic Module Validation Program](https://csrc.nist.gov/projects/cryptographic-module-validation-program) | Module certificate, version, approved mode, operational environment and build/configuration evidence |

For each confirmed obligation, record its source and revision, requirement ID, applicability rationale, responsible party, implementation, verification procedure, evidence location and remaining gaps. Keep deployment authorization decisions with the responsible authority.

## First candidate evidence record

| Candidate | Owner if selected | Proposed verification | Status |
| --- | --- | --- | --- |
| Management of device identities for the streaming listener | Server maintainer implements trust checks. Deployment operator provisions trust anchors. | Record the build and trust configuration. Observe one trusted client connect and one untrusted client denied before message delivery. | Proposed engineering test. Sponsor mapping and test results pending. |
