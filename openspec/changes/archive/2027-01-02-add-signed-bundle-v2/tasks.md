## 1. Envelope and crypto

- [x] 1.1 Feature `signing-pq` (`ml-dsa =0.1.3`, `sha2 =0.11.3`, `rand_core 0.10`); RFC 10073 representative over the RFC 8785 canonical signed object, context `tiramemsu-signed-bundle/2`.
- [x] 1.2 `SignedBundleV2::{sign, verify, check, to_json, from_json}`, key id `urn:tiramemsu:key:ed25519-mldsa65:<sha256 hex>`.

## 2. Import

- [x] 2.1 `CompositeTrustPolicy`, `Tx::import_signed_bundle_v2`, `Db::import_signed_bundle_v2` and `Db::preview_signed_bundle_v2`: verify before the writer; the signer recorded as `sys:source`.

## 3. Tests

- [x] 3.1 `crates/tiramemsu/tests/signed_bundle_v2.rs`: round trip; each half corrupted, mixed halves and a changed signing time fail; the versions are not mistaken for each other; trust policy and signer recorded.
