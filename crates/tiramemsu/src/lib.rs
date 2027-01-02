// The README is the crate documentation, and its tour runs as doctests against
// the full facade; a reduced build documents its features instead.
#![cfg_attr(all(feature = "sparql", feature = "cypher"), doc = include_str!("../README.md"))]
#![cfg_attr(
    not(all(feature = "sparql", feature = "cypher")),
    doc = "Tiramemsu: a bitemporal, never-forget triple store on SQLite, built with a \
           reduced feature set.\n\n\
           The cargo features of this crate are `exec` (the shared query engine: IR, \
           planner, paths, LFTJ), `sparql` and `cypher` (the query front ends, each \
           implying `exec`); the default enables both front ends; `n3` adds N3 \
           reasoning (`View::reason`), `datalog` adds Datalog (`View::datalog`) and \
           `redb` the redb backend. Without them the \
           core tier remains: [`Db`], [`View`] reads, transactions, fact bundles with \
           [`BundleFormat`], text recall, conflict review, bulk import and budgets. \
           See the README's *Cargo features* section for the full table."
)]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod backend;
mod budget;
mod bundle;
mod changeset;
mod checkpoint;
#[cfg(feature = "cypher")]
mod cypher;
#[cfg(feature = "datalog")]
mod datalog;
#[cfg(all(feature = "datalog", feature = "exec"))]
mod datalog_call;
#[cfg(feature = "datalog")]
mod datalog_enforce;
#[cfg(feature = "datalog")]
mod datalog_materialize;
mod db;
#[cfg(feature = "elpi")]
mod elpi;
#[cfg(all(feature = "elpi", feature = "exec"))]
mod elpi_call;
#[cfg(feature = "elpi")]
mod elpi_materialize;
mod fork;
mod import;
#[cfg(any(feature = "n3", feature = "datalog", feature = "elpi"))]
mod materialize;
mod merge_back;
#[cfg(feature = "n3")]
// @tg: implements:: [[openspec:optional-query-frontends#Optional N3 reasoning feature]] {since: "2026-10-28"}
mod n3;
#[cfg(feature = "n3")]
mod n3_materialize;
mod pool;
mod rebase;
mod review;
#[cfg(all(feature = "sparql", feature = "cypher"))]
mod saved;
mod sealing;
#[cfg(feature = "signing")]
mod signing;
#[cfg(feature = "signing-pq")]
mod signing_pq;
#[cfg(feature = "sparql")]
mod sparql;
mod sync;
mod view;

pub use backend::{Backend, Durability};
pub use budget::QueryBudget;
pub use bundle::{BundleFormat, BUNDLE_FORMAT};
pub use changeset::{ChangeSetFormat, CHANGESET_FORMAT};
pub use checkpoint::{DiffEntry, DiffReport, RevertPreview, TagInfo};
#[cfg(feature = "cypher")]
pub use cypher::TxCypher;
#[cfg(feature = "datalog")]
pub use datalog::TxDatalog;
#[cfg(all(feature = "datalog", feature = "exec"))]
#[doc(hidden)]
pub use datalog_call::{watch_datalog_calls, watched_datalog_calls};
#[cfg(feature = "datalog")]
pub use datalog_materialize::{MaterializeProgramOptions, MaterializeProgramReport};
pub use db::{Db, OpenOptions, Summary};
#[cfg(feature = "signing")]
pub use ed25519_dalek::{SigningKey, VerifyingKey};
#[cfg(feature = "elpi")]
pub use elpi::{ElpiProgram, TxElpi};
#[cfg(feature = "elpi")]
pub use elpi_materialize::{MaterializeElpiOptions, MaterializeElpiReport};
pub use fork::{
    check_label, CopyMethod, CopyMode, DiscardOptions, ForkEntry, ForkFile, ForkInfo, ForkOptions,
    ForkState, ForkStatus, Identity, ParentRecord,
};
pub use import::{BulkImport, ImportProgress, ImportSummary};
pub use merge_back::TxMergeBack;
#[cfg(feature = "n3")]
pub use n3::TxN3;
#[cfg(feature = "n3")]
pub use n3_materialize::{MaterializeOptions, MaterializeReport};
pub use rebase::{RebaseOptions, RebaseReport};
pub use review::{BundlePreview, PreviewScope};
#[cfg(all(feature = "sparql", feature = "cypher"))]
pub use saved::{
    AnswerStatus, CoverageReason, Invalidation, InvalidationCause, QueryLanguage, SavedAnswer,
    SavedQuery, SAVED_ANSWER_LAYOUT,
};
pub use sealing::SealKeyInfo;
#[cfg(feature = "signing")]
pub use signing::{SignedBundle, SignedImport, TrustPolicy, SIGNED_BUNDLE_FORMAT};
#[cfg(feature = "signing-pq")]
pub use signing_pq::{
    CompositePublicKey, CompositeSigningKey, CompositeTrustPolicy, SignedBundleV2, SignedImportV2,
    ALG_COMPOSITE, SIGNED_BUNDLE_FORMAT_V2,
};
#[cfg(feature = "sparql")]
pub use sparql::{SparqlOptions, SparqlResult};
pub use sync::{MergePreview, PeerAssignment, SyncPeer};
pub use tm_core::merge::{
    CTerm, CanonId, ChangeRetraction, ChangeSet, ChangeStatement, ExportFilter, ExportOptions,
    MergeOptions, MergeReport,
};
pub use tm_core::sync::{OriginRange, OriginRow};
pub use tm_core::{
    DerivedMode, MapKind, MergeBackOptions, MergeBackReport, MergeConflict, MergeConflictKind,
    MergeFilter, MergeMapRow, MergePolicy, MergeRequest, MergeSourceOp, MergeSourceRow,
    MergedStatement, OnConflict, RebaseMapRow, RetractedStatement, ReviewReason, ReviewReasonKind,
    SkippedBookkeeping, TagBefore, UndoMergeReport,
};
pub use tm_core::{DiffOptions, RevertOptions, RevertReport, TxRef};
pub use tm_core::{Lease, LeaseClaim};
pub use view::View;
#[cfg(feature = "exec")]
pub use view::{PathArgs, PathReport};

/// Lossless conversion between backends.
pub use backend::convert;
pub use tm_core::rdf::{RdfTerm, RdfTriple};
pub use tm_core::text;
/// Values accepted in statement positions of a [`Tx`]: ids or fresh values.
pub use tm_core::IntoObj as IntoObject;
pub use tm_core::Obj;
/// The write handle a transaction body receives, on every backend.
pub use tm_core::TxHandle as Tx;
pub use tm_core::{
    codec, conflict, rdf, read, value, vocab, AssertOpts, Asserted, CancelToken, Capabilities,
    Clock, Dialect, Eid, Error, Event, Executor, Host, HostOptions, Interrupt, ManualClock,
    ObjectId, OnExisting, Op, Patch, PatchField, Position, PredicateSchema, Result, ResultLimit,
    RetKind, Span, SqlError, SqlValue, SystemClock, Tag, TextEvidence, TextHit, TextMode,
    TextQuery, TimeRef, Triple, TxId, TxOptions, TxReport, TxSel, Valid, ValidSel, Value, ViewSpec,
};
pub use tm_core::{recall, vector};
pub use tm_core::{
    BTerm, Bundle, BundleExport, BundleStatement, IdUsage, ImportReport, ImportedStatement,
};
pub use tm_core::{Conflict, ConflictEvidence, ConflictQuery, ConflictValue};
pub use tm_core::{ConstraintBudget, ConstraintViolation};
pub use tm_core::{
    EmbeddingModel, Metric, RecallHit, RecallQuery, VectorEncoding, VectorHit, VectorQuery,
    VectorResult,
};
pub use tm_rusqlite::RusqliteHost;

#[cfg(feature = "cypher")]
pub use tm_cypher as cypher_frontend;
#[cfg(feature = "cypher")]
pub use tm_cypher::{CypherParams, CypherResult, CypherValue};
/// The Datalog crate (`tm-datalog`).
#[cfg(feature = "datalog")]
pub use tm_datalog as datalog_engine;
#[cfg(feature = "datalog")]
pub use tm_datalog::{
    AccessMode as DatalogAccess, CheckResult, Conclusion as DatalogConclusion, ConstraintReport,
    DatalogOptions, DatalogResult, Explain as DatalogExplain, Fact as DatalogFact, FragmentProof,
    Limit as DatalogLimit, Limits as DatalogLimits, Premise as DatalogPremise,
    Program as DatalogProgram, ProgramInfo, Proof as DatalogProof,
    ReasonResult as DatalogReasonResult, Row as DatalogRow, Scope as DatalogScope, Severity,
    Status as DatalogStatus, Term as DatalogTerm, TimeMode as DatalogTime, Violation,
};
/// The ELPI engine crate (`tm-elpi`).
#[cfg(feature = "elpi")]
pub use tm_elpi as elpi_engine;
#[cfg(feature = "elpi")]
pub use tm_elpi::{
    CheckResult as ElpiCheckResult, ConcludeResult as ElpiConcludeResult,
    Conclusion as ElpiConclusion, ElpiOptions, ElpiTerm, QueryResult as ElpiQueryResult,
    Row as ElpiRow, Severity as ElpiSeverity, Violation as ElpiViolation,
};
/// The ELPI persistence crate (`tm-elpi-store`).
#[cfg(feature = "elpi")]
pub use tm_elpi_store as elpi_store;
#[cfg(feature = "elpi")]
pub use tm_elpi_store::ProgramInfo as ElpiProgramInfo;
#[cfg(feature = "exec")]
pub use tm_exec::path::row::{Dir as PathDir, HopKind};
#[cfg(feature = "exec")]
pub use tm_exec::{
    ExecStats, Explain, Hop, LftjConfig, LftjOperator, NativeKind, NativeOperator, Path, PathRow,
    PlannerOptions, QueryResult, RegionInfo, RegionKind, ResultValue, RouteNote, TimeRespecting,
};
#[cfg(feature = "exec")]
pub use tm_ir as ir;
#[cfg(feature = "exec")]
pub use tm_ir::{IrQuery, Params, PathCompleteness, PathMode};
/// The N3 reasoning crate (`tm-n3`) and its reasoner (`n3_engine::eyeron`).
#[cfg(feature = "n3")]
pub use tm_n3 as n3_engine;
#[cfg(feature = "n3")]
pub use tm_n3::{
    Conclusion, Contradiction, Limit as ReasonLimit, Limits as ReasonLimits, Monotonicity, Premise,
    Proof, ReasonOptions, ReasonResult, RuleSetInfo, Rules, Scope as ReasonScope,
    Status as ReasonStatus, SupportKey, Term as N3Term, TimeMode,
};
#[cfg(feature = "sparql")]
pub use tm_sparql as sparql_frontend;
#[cfg(feature = "sparql")]
pub use tm_sparql::results::{ProvenanceGap, Solutions};
