//! Engine IRIs: `sys:`, `tm:`, `xsd:`, `rdf:`, tag IRIs and skolem prefixes.

use crate::id::Tag;

/// `sys:` namespace (engine bookkeeping).
pub const SYS: &str = "urn:tiramemsu:sys:";
/// `tm:` namespace (time IRIs and virtual predicates; reserved for writes).
pub const TM: &str = "urn:tiramemsu:tm:";
/// Default user vocabulary.
pub const V: &str = "urn:tiramemsu:v:";
/// XML Schema datatypes.
pub const XSD: &str = "http://www.w3.org/2001/XMLSchema#";
/// RDF namespace.
pub const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

/// Skolem prefix for `NODE` ids.
pub const SKOLEM_NODE: &str = "urn:tiramemsu:node:";
/// Skolem prefix for `BNODE` ids.
pub const SKOLEM_BNODE: &str = "urn:tiramemsu:bnode:";
/// Skolem prefix for statement eids.
pub const SKOLEM_STMT: &str = "urn:tiramemsu:stmt:";
/// Skolem prefix for transactions.
pub const SKOLEM_TX: &str = "urn:tiramemsu:tx:";

/// `xsd:integer`.
pub const XSD_INTEGER: &str = "http://www.w3.org/2001/XMLSchema#integer";
/// `xsd:boolean`.
pub const XSD_BOOLEAN: &str = "http://www.w3.org/2001/XMLSchema#boolean";
/// `xsd:string`.
pub const XSD_STRING: &str = "http://www.w3.org/2001/XMLSchema#string";
/// `xsd:date`.
pub const XSD_DATE: &str = "http://www.w3.org/2001/XMLSchema#date";
/// `xsd:dateTime`.
pub const XSD_DATETIME: &str = "http://www.w3.org/2001/XMLSchema#dateTime";
/// `xsd:double`.
pub const XSD_DOUBLE: &str = "http://www.w3.org/2001/XMLSchema#double";
/// `xsd:decimal`.
pub const XSD_DECIMAL: &str = "http://www.w3.org/2001/XMLSchema#decimal";
/// `xsd:dayTimeDuration`.
pub const XSD_DAYTIME_DURATION: &str = "http://www.w3.org/2001/XMLSchema#dayTimeDuration";
/// `rdf:langString`.
pub const RDF_LANGSTRING: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString";

/// `sys:cardinality`.
pub const SYS_CARDINALITY: &str = "urn:tiramemsu:sys:cardinality";
/// `sys:unique`.
pub const SYS_UNIQUE: &str = "urn:tiramemsu:sys:unique";
/// `sys:valueType`.
pub const SYS_VALUE_TYPE: &str = "urn:tiramemsu:sys:valueType";
/// `sys:isEdge`.
pub const SYS_IS_EDGE: &str = "urn:tiramemsu:sys:isEdge";
/// `sys:subjectType`: the subject kinds a predicate accepts (any-of).
pub const SYS_SUBJECT_TYPE: &str = "urn:tiramemsu:sys:subjectType";
/// `sys:sensitive`: the predicate's literal objects are sealed per data subject.
pub const SYS_SENSITIVE: &str = "urn:tiramemsu:sys:sensitive";
/// Feature name reported for `sys:sensitive` where sealing is not available.
pub const SENSITIVE_FEATURE: &str = "sys:sensitive (sealing)";
/// The IRI a sealed value of an erased subject renders as.
pub const SYS_ERASED: &str = "urn:tiramemsu:sys:Erased";
/// `sys:one`.
pub const SYS_ONE: &str = "urn:tiramemsu:sys:one";
/// `sys:many`.
pub const SYS_MANY: &str = "urn:tiramemsu:sys:many";
/// `sys:confirmedBy` (engine-written).
pub const SYS_CONFIRMED_BY: &str = "urn:tiramemsu:sys:confirmedBy";
/// `sys:supersedes` (engine-written).
pub const SYS_SUPERSEDES: &str = "urn:tiramemsu:sys:supersedes";
/// `sys:author` (transaction metadata).
pub const SYS_AUTHOR: &str = "urn:tiramemsu:sys:author";
/// `sys:source` (transaction metadata).
pub const SYS_SOURCE: &str = "urn:tiramemsu:sys:source";
/// `sys:reason` (transaction metadata).
pub const SYS_REASON: &str = "urn:tiramemsu:sys:reason";
/// `sys:db` (the database node for vocabulary settings).
pub const SYS_DB: &str = "urn:tiramemsu:sys:db";
/// `sys:vocab`.
pub const SYS_VOCAB: &str = "urn:tiramemsu:sys:vocab";

/// `elpi:` namespace: stored ELPI programs, their labels and goal calls.
pub const ELPI: &str = "urn:tiramemsu:elpi:";
/// The SPARQL `SERVICE` IRI of an ELPI goal call (`lat.md/elpi#Own Calls`).
pub const ELPI_QUERY: &str = "urn:tiramemsu:elpi:query";
/// `elpi:goal`: in a goal call, the goal (a string literal).
pub const ELPI_GOAL: &str = "urn:tiramemsu:elpi:goal";
/// `elpi:program`: in a goal call, the stored program (an IRI).
pub const ELPI_PROGRAM: &str = "urn:tiramemsu:elpi:program";
/// `elpi:text`: in a goal call, program text (a string literal).
pub const ELPI_TEXT: &str = "urn:tiramemsu:elpi:text";
/// `elpi:validFrom`: in a goal call, binds the start of a row's interval.
pub const ELPI_VALID_FROM: &str = "urn:tiramemsu:elpi:validFrom";
/// `elpi:validTo`: in a goal call, binds the end of a row's interval.
pub const ELPI_VALID_TO: &str = "urn:tiramemsu:elpi:validTo";
/// ELPI program text: `(program elpi:source "<text>")` (facade feature `elpi`).
pub const ELPI_SOURCE: &str = "urn:tiramemsu:elpi:source";
/// `(program elpi:enforced true)` turns an ELPI program's constraints on at commit.
pub const ELPI_ENFORCED: &str = "urn:tiramemsu:elpi:enforced";
/// `(d elpi:derivedBy program)`: an ELPI program derived `d`.
pub const ELPI_DERIVED_BY: &str = "urn:tiramemsu:elpi:derivedBy";
/// The rule label of an ELPI derivation.
pub const ELPI_RULE: &str = "urn:tiramemsu:elpi:rule";
/// The skolem label of a node an ELPI run invented.
pub const ELPI_SKOLEM: &str = "urn:tiramemsu:elpi:skolem";
/// `(tx elpi:materialized program)`: the transaction materialized the program.
pub const ELPI_MATERIALIZED: &str = "urn:tiramemsu:elpi:materialized";
/// `(tx elpi:reconciled program)`: the transaction retracted conclusions no longer derived.
pub const ELPI_RECONCILED: &str = "urn:tiramemsu:elpi:reconciled";
/// The number of conclusions a materialization retracted.
pub const ELPI_RECONCILED_COUNT: &str = "urn:tiramemsu:elpi:reconciledCount";

/// `sys:inGraph`: the membership predicate `(eid sys:inGraph graph)` (engine-owned).
pub const SYS_IN_GRAPH: &str = "urn:tiramemsu:sys:inGraph";
/// `(tx sys:tag "name")`: names a committed transaction (engine-owned,
/// OpenSpec change `add-memory-checkpoints`).
pub const SYS_TAG: &str = "urn:tiramemsu:sys:tag";
/// `(restored sys:restoredFrom original)`: a statement a revert asserted again
/// (engine-owned lineage).
pub const SYS_RESTORED_FROM: &str = "urn:tiramemsu:sys:restoredFrom";
/// `(tx sys:revertedTo tx)`: the transaction a revert returned to (engine-owned).
pub const SYS_REVERTED_TO: &str = "urn:tiramemsu:sys:revertedTo";
/// `(tx sys:forkedTo fork)`: the transaction recorded a fork, named by its
/// `urn:tiramemsu:fork:<uuid>` IRI (engine-owned, OpenSpec change `add-memory-fork`).
pub const SYS_FORKED_TO: &str = "urn:tiramemsu:sys:forkedTo";
/// `(fork sys:forkLabel "label")`: the fork's label (engine-owned).
pub const SYS_FORK_LABEL: &str = "urn:tiramemsu:sys:forkLabel";
/// `(fork sys:forkExpires dateTime)`: when the fork expires (engine-owned).
pub const SYS_FORK_EXPIRES: &str = "urn:tiramemsu:sys:forkExpires";
/// `(fork sys:forkedAt tx)`: the checkpoint a fork started from (engine-owned).
pub const SYS_FORKED_AT: &str = "urn:tiramemsu:sys:forkedAt";
/// `(fork sys:mergedBack tx)`: a merge-back of the fork (engine-owned).
pub const SYS_MERGED_BACK: &str = "urn:tiramemsu:sys:mergedBack";
/// `(fork sys:discarded true)`: the fork was thrown away (engine-owned).
pub const SYS_DISCARDED: &str = "urn:tiramemsu:sys:discarded";
/// `(fork sys:mergeRequested "<digest>")`: a pending merge-back request (engine-owned).
pub const SYS_MERGE_REQUESTED: &str = "urn:tiramemsu:sys:mergeRequested";
/// `(fork sys:mergeDeclined "<reason>")`: a declined merge-back request (engine-owned).
pub const SYS_MERGE_DECLINED: &str = "urn:tiramemsu:sys:mergeDeclined";
/// `(fork sys:mergeUndone tx)`: an undone merge-back transaction (engine-owned).
pub const SYS_MERGE_UNDONE: &str = "urn:tiramemsu:sys:mergeUndone";
/// `(tx sys:mergeApproval "auto"|"reviewed")`: how a merge-back was approved (engine-owned).
pub const SYS_MERGE_APPROVAL: &str = "urn:tiramemsu:sys:mergeApproval";
/// `(new_fork sys:rebasedFrom old_fork)`: a rebase lineage link (engine-owned).
pub const SYS_REBASED_FROM: &str = "urn:tiramemsu:sys:rebasedFrom";
/// `(fork sys:peerOrigin n)`: the origin number given to a peer (engine-owned,
/// OpenSpec change `add-memory-merge`).
pub const SYS_PEER_ORIGIN: &str = "urn:tiramemsu:sys:peerOrigin";
/// Every lineage predicate. Statements with one of these are bookkeeping: a
/// revert neither retracts nor restores them and a diff leaves them out.
pub const SYS_LINEAGE: [&str; 12] = [
    SYS_FORKED_TO,
    SYS_FORK_LABEL,
    SYS_FORK_EXPIRES,
    SYS_FORKED_AT,
    SYS_MERGED_BACK,
    SYS_DISCARDED,
    SYS_MERGE_REQUESTED,
    SYS_MERGE_DECLINED,
    SYS_MERGE_UNDONE,
    SYS_MERGE_APPROVAL,
    SYS_REBASED_FROM,
    SYS_PEER_ORIGIN,
];
/// The IRI prefix of a fork: `urn:tiramemsu:fork:<uuid>`.
pub const FORK_IRI_PREFIX: &str = "urn:tiramemsu:fork:";
/// `tm:mergedFrom`: virtual predicate relating a merged statement to its source
/// transaction IRI `<urn:tiramemsu:fork:UUID/tx/N>`.
pub const TM_MERGED_FROM: &str = "urn:tiramemsu:tm:mergedFrom";
/// `sys:derivedFrom`: the support link `(D sys:derivedFrom e)` of a derived belief
/// `D` (engine-owned; written only by `Tx::derive`).
pub const SYS_DERIVED_FROM: &str = "urn:tiramemsu:sys:derivedFrom";
/// `sys:Graph`: the class of a declared named graph (`CREATE GRAPH`).
pub const SYS_GRAPH: &str = "urn:tiramemsu:sys:Graph";
/// Embedding model: the number of dimensions of its vectors (an integer).
pub const SYS_DIMENSIONS: &str = "urn:tiramemsu:sys:dimensions";
/// Embedding model: its similarity metric (`"cosine"`, `"dot"` or `"l2"`).
pub const SYS_METRIC: &str = "urn:tiramemsu:sys:metric";
/// Embedding model: how its vectors are stored (`"f32"` or `"f16"`).
pub const SYS_VECTOR_ENCODING: &str = "urn:tiramemsu:sys:vectorEncoding";
/// `dl:` namespace: stored Datalog programs and the labels of their conclusions.
pub const DL: &str = "urn:tiramemsu:dl:";
/// `dl:source`: `(program dl:source "<text>")`, the one live statement of a
/// stored Datalog program.
pub const DL_SOURCE: &str = "urn:tiramemsu:dl:source";
/// `dl:enforced`: `(program dl:enforced true)` turns a stored program's `error`
/// constraints on at commit.
pub const DL_ENFORCED: &str = "urn:tiramemsu:dl:enforced";
/// `dl:derivedBy`: `(D dl:derivedBy program)`, the program that concluded a
/// materialized statement (a label, not support).
pub const DL_DERIVED_BY: &str = "urn:tiramemsu:dl:derivedBy";
/// `dl:rule`: `(D dl:rule i)`, the index of the rule that concluded it.
pub const DL_RULE: &str = "urn:tiramemsu:dl:rule";
/// `dl:skolem`: the unique key of a node invented by an `exists` head.
pub const DL_SKOLEM: &str = "urn:tiramemsu:dl:skolem";
/// `dl:materialized`: `(tx dl:materialized program)`, a transaction that
/// materialized the program.
pub const DL_MATERIALIZED: &str = "urn:tiramemsu:dl:materialized";
/// `dl:reconciled`: `(tx dl:reconciled program)`, a materialization that
/// retracted conclusions the run no longer derived.
pub const DL_RECONCILED: &str = "urn:tiramemsu:dl:reconciled";
/// `dl:reconciledCount`: `(tx dl:reconciledCount n)`, how many it retracted.
pub const DL_RECONCILED_COUNT: &str = "urn:tiramemsu:dl:reconciledCount";
/// `dl:inf`: the constant a Datalog rule sees for an unbounded valid-time end.
pub const DL_INF: &str = "urn:tiramemsu:dl:inf";
/// `dl:query`: the SPARQL `SERVICE` IRI of a Datalog goal call
/// (`lat.md/query#Datalog Calls`). Not a stored or virtual predicate.
pub const DL_QUERY: &str = "urn:tiramemsu:dl:query";
/// `dl:goal`: in a goal call, the goal body (a string literal).
pub const DL_GOAL: &str = "urn:tiramemsu:dl:goal";
/// `dl:program`: in a goal call, the IRI of a stored program.
pub const DL_PROGRAM: &str = "urn:tiramemsu:dl:program";
/// `dl:text`: in a goal call, the program text (a string literal).
pub const DL_TEXT: &str = "urn:tiramemsu:dl:text";
/// `dl:validFrom`: in a goal call, binds the start of each valid interval.
pub const DL_VALID_FROM: &str = "urn:tiramemsu:dl:validFrom";
/// `dl:validTo`: in a goal call, binds the end of each valid interval.
pub const DL_VALID_TO: &str = "urn:tiramemsu:dl:validTo";
/// `n3:source`: the statement of a stored N3 rule set (the rule-language
/// conflict check reads it without the `n3` feature).
pub const N3_SOURCE: &str = "urn:tiramemsu:n3:source";
/// `tm:Interval`: the datatype of interval values (`"<from>/<to>"` in epoch
/// milliseconds, `..` for an open end).
pub const TM_INTERVAL: &str = "urn:tiramemsu:tm:Interval";
/// `rdf:type`.
pub const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
/// `rdf:reifies` (RDF 1.2): a reifier and the triple term it reifies.
pub const RDF_REIFIES: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#reifies";
/// `tm:validFromMs`: the start of a statement's valid interval as `xsd:integer` epoch
/// ms, in the statement-graph export (`tm export --format sg-nt12`). Not a virtual
/// predicate: `tm:validFrom` is the `xsd:dateTime` one queries use.
pub const TM_VALID_FROM_MS: &str = "urn:tiramemsu:tm:validFromMs";
/// `tm:validToMs`: the end of the valid interval, epoch ms, in the statement-graph export.
pub const TM_VALID_TO_MS: &str = "urn:tiramemsu:tm:validToMs";

/// The schema-flag predicates.
pub const SCHEMA_FLAGS: [&str; 5] = [
    SYS_CARDINALITY,
    SYS_UNIQUE,
    SYS_VALUE_TYPE,
    SYS_SUBJECT_TYPE,
    SYS_IS_EDGE,
];

/// `sys:` local names users may write as predicates with any subject.
pub const SYS_ALLOWED: [&str; 10] = [
    "cardinality",
    "unique",
    "sensitive",
    "valueType",
    "subjectType",
    "isEdge",
    "vocab",
    "prefix",
    "prefixName",
    "prefixIri",
];

/// `sys:` local names users may write only with a transaction subject.
pub const SYS_TX_METADATA: [&str; 3] = ["author", "source", "reason"];

/// The tag IRI (`sys:<TAG>`) used as a `sys:valueType` or `sys:subjectType` object.
pub fn tag_iri(tag: Tag) -> String {
    format!("{SYS}{}", tag.name())
}

/// The tag named by a tag IRI, if the IRI is one.
pub fn tag_from_iri(iri: &str) -> Option<Tag> {
    iri.strip_prefix(SYS).and_then(Tag::from_name)
}

/// An IRI in the default user vocabulary.
pub fn v(local: &str) -> String {
    format!("{V}{local}")
}
