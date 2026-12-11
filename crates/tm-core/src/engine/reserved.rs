//! The reserved `sys:` / `tm:` namespaces for user-written predicates (design D-11).

use crate::error::{Error, Result};
use crate::id::Tag;
use crate::vocab;

/// Checks that a user write may use predicate `p_iri` with a subject of tag `s_tag`.
///
/// `sys:sensitive` is accepted in a build with the `sealing` feature; without it
/// the flag is rejected with `Unsupported` before the allow-list, so the caller
/// learns why.
// @lat: [[data-model#Vocabulary Mapping#Reserved Namespaces]]
pub fn check_predicate(p_iri: &str, s_tag: Tag) -> Result<()> {
    if cfg!(not(feature = "sealing")) && p_iri == vocab::SYS_SENSITIVE {
        return Err(Error::Unsupported {
            feature: vocab::SENSITIVE_FEATURE.to_string(),
        });
    }
    // engine-owned: only GRAPH blocks, WITH and `Tx::add_to_graph` write memberships,
    // and only `Tx::derive` writes support links
    if p_iri == vocab::SYS_IN_GRAPH || p_iri == vocab::SYS_DERIVED_FROM {
        return Err(Error::ReservedNamespace(p_iri.to_string()));
    }
    if p_iri.starts_with(vocab::TM) {
        return Err(Error::ReservedNamespace(p_iri.to_string()));
    }
    if let Some(local) = p_iri.strip_prefix(vocab::SYS) {
        if vocab::SYS_ALLOWED.contains(&local) {
            return Ok(());
        }
        if vocab::SYS_TX_METADATA.contains(&local) && s_tag == Tag::Tx {
            return Ok(());
        }
        return Err(Error::ReservedNamespace(p_iri.to_string()));
    }
    Ok(())
}

/// Rejects `sys:sensitive` on a backend that cannot seal values (the redb store and
/// the native runner): accepting the flag there would store plaintext under a name
/// users believe is protected.
// @tg: implements:: [[openspec:crypto-shredding#Sensitive predicates]]
pub fn check_backend_cannot_seal(p_iri: &str) -> Result<()> {
    if p_iri == vocab::SYS_SENSITIVE {
        return Err(Error::Unsupported {
            feature: "sys:sensitive on a backend without sealing (redb)".to_string(),
        });
    }
    Ok(())
}

/// Checks that a user write may use subject IRI `s_iri`.
///
/// Subjects under `urn:tiramemsu:fork:` are engine-owned (lineage and merge-back
/// source transactions), so user writes with such subjects fail with
/// `ReservedNamespace`.
// @tg: implements:: [[openspec:memory-merge-back#Provenance cannot be forged]]
pub fn check_subject(s_iri: &str) -> Result<()> {
    if s_iri.starts_with(vocab::FORK_IRI_PREFIX) {
        return Err(Error::ReservedNamespace(s_iri.to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allow_list() {
        assert!(check_predicate("urn:tiramemsu:sys:unique", Tag::Iri).is_ok());
        assert!(check_predicate("urn:tiramemsu:sys:subjectType", Tag::Iri).is_ok());
        assert!(check_predicate("urn:tiramemsu:sys:prefixIri", Tag::BNode).is_ok());
        assert!(check_predicate("urn:tiramemsu:sys:reason", Tag::Tx).is_ok());
        assert!(matches!(
            check_predicate("urn:tiramemsu:sys:reason", Tag::Iri),
            Err(Error::ReservedNamespace(_))
        ));
        assert!(matches!(
            check_predicate("urn:tiramemsu:sys:confirmedBy", Tag::Stmt),
            Err(Error::ReservedNamespace(_))
        ));
        assert!(matches!(
            check_predicate("urn:tiramemsu:tm:txAdded", Tag::Stmt),
            Err(Error::ReservedNamespace(_))
        ));
        assert_eq!(
            check_predicate("urn:tiramemsu:sys:sensitive", Tag::Iri).is_ok(),
            cfg!(feature = "sealing")
        );
        assert!(matches!(
            check_predicate("urn:tiramemsu:sys:inGraph", Tag::Stmt),
            Err(Error::ReservedNamespace(m)) if m == vocab::SYS_IN_GRAPH
        ));
        assert!(matches!(
            check_predicate("urn:tiramemsu:sys:derivedFrom", Tag::Stmt),
            Err(Error::ReservedNamespace(m)) if m == vocab::SYS_DERIVED_FROM
        ));
        assert!(check_predicate("urn:tiramemsu:v:name", Tag::Iri).is_ok());
        assert!(check_subject("urn:tiramemsu:v:alice").is_ok());
        assert!(matches!(
            check_subject("urn:tiramemsu:fork:x/tx/1"),
            Err(Error::ReservedNamespace(s)) if s == "urn:tiramemsu:fork:x/tx/1"
        ));
    }
}
