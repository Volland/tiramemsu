## Why

`tiramemsu-signed-bundle/1` is Ed25519 only. Credenza signs with a composite ML-DSA-65 + Ed25519 key (RFC 10073) and must never accept a bundle from a composite signer that carries only a classical signature. Credenza's `m0-tiramemsu-contract` (prerequisite P2) needs tiramemsu to produce and verify a `/2` envelope while `/1` stays exactly as it is.

## What Changes

- Feature `signing-pq`: `SignedBundleV2`, `CompositeSigningKey`, `CompositePublicKey`, `CompositeTrustPolicy`, `Db::import_signed_bundle_v2` and `Db::preview_signed_bundle_v2`.
- The envelope `tiramemsu-signed-bundle/2` carries `alg: "Ed25519+ML-DSA-65"`; it verifies only when both halves verify.
- `/1` is unchanged: `SignedBundle` parses only `/1` and `SignedBundleV2` only `/2`.

## Impact

`crates/tiramemsu` (new module `signing_pq`, new feature), spec `signed-bundles`. No change to `tm-core` or to any existing API.
