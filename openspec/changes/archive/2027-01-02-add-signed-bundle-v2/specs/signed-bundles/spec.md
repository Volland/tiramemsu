## ADDED Requirements

### Requirement: Composite envelope
A signed bundle MAY be a `tiramemsu-signed-bundle/2` envelope with `alg` `Ed25519+ML-DSA-65`, a composite public key and two signatures over the RFC 8785 canonical JSON of `{"alg", "bundle", "keyId", "signedAt"}` (RFC 10073 `id-MLDSA65-Ed25519-SHA512`, context `tiramemsu-signed-bundle/2`). It SHALL verify only when both halves verify, and a `/1` envelope SHALL keep parsing and verifying exactly as before.

#### Scenario: Either half fails the envelope
- **WHEN** the Ed25519 half or the ML-DSA-65 half of a `/2` signature is corrupted, or the halves of two different signatures are mixed
- **THEN** verification fails with `SignatureInvalid`

#### Scenario: Envelope versions stay apart
- **WHEN** a `/2` envelope is given to the `/1` parser, a `/1` envelope to the `/2` parser, or a `/2` envelope names another `alg`
- **THEN** parsing fails with `SignatureInvalid` before any verification

#### Scenario: Import under a trust policy
- **WHEN** a `/2` bundle is imported under a composite trust list that does not hold its key, and then under one that does
- **THEN** the first import fails with `UntrustedSigner` before the writer is taken, and the second records the signer's key id as the transaction's source

### Requirement: Composite key id
The `keyId` of a composite envelope SHALL be `urn:tiramemsu:key:ed25519-mldsa65:` followed by the lower-case hex of the SHA-256 of the Ed25519 public key followed by the ML-DSA-65 public key, and an envelope whose `keyId` does not belong to its public key SHALL be refused.

#### Scenario: Foreign key id
- **WHEN** a `/2` envelope names a `keyId` that is not the hash of its public keys
- **THEN** parsing fails with `SignatureInvalid`
