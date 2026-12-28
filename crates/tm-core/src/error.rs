//! The error type shared by every Tiramemsu crate.

use std::path::PathBuf;
use std::time::Duration;

use crate::budget::ResultLimit;
use crate::exec::SqlError;
use crate::id::{Eid, ObjectId, Tag};

/// Result alias using [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// The position of a value in a write or lookup.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Position {
    /// Subject position.
    Subject,
    /// Predicate position.
    Predicate,
    /// Object position.
    Object,
    /// Volatile key.
    Key,
    /// A value outside a statement position (decoding, volatile value).
    Value,
}

/// The query language a [`Error::Parse`] failure belongs to.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Dialect {
    /// SPARQL 1.1 / 1.2 query or update text.
    Sparql,
    /// Cypher text.
    Cypher,
    /// A `tm_path` path expression.
    Path,
}

/// Where parsing failed: 1-based line and column, and the byte offset.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Span {
    /// 1-based line.
    pub line: usize,
    /// 1-based column.
    pub column: usize,
    /// Byte offset into the text.
    pub offset: usize,
}

/// Every failure of the store. A failed transaction leaves no trace.
///
/// The enum is `#[non_exhaustive]`, so match with a wildcard arm. Host failures
/// arrive as [`Error::Sqlite`] with a [`SqlError`] carrying the SQLite result code
/// (see [`Error::sql`]); your own failures inside a transaction body can be wrapped
/// with [`Error::custom`]. Some variants (`Parse`, `PathLimitExceeded`,
/// `MissingCapability`, ...) are produced only by the query crates above `tm-core`.
///
/// ```
/// use tm_core::Error;
///
/// let e = Error::custom("stop");
/// match e {
///     Error::Custom(_) => {}
///     _ => unreachable!(),
/// }
/// assert_eq!(Error::unsupported("SEALED").to_string(), "unsupported: SEALED");
/// ```
#[non_exhaustive]
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A second live subject for a `sys:unique` predicate.
    #[error("unique violation on {p}: value {o} is already held by {existing}")]
    UniqueViolation {
        /// The unique predicate.
        p: ObjectId,
        /// The object value.
        o: ObjectId,
        /// The subject that already holds it.
        existing: ObjectId,
    },
    /// The object violates `sys:valueType` (or a flag's built-in value type).
    #[error("value type mismatch on {p}: expected {expected}, got {}", got.name())]
    ValueTypeMismatch {
        /// The predicate whose value type was violated.
        p: ObjectId,
        /// The expected type IRI.
        expected: ObjectId,
        /// The kind of the rejected object.
        got: Tag,
    },
    /// The subject's kind is not one of the predicate's `sys:subjectType` values.
    #[error("subject type mismatch on {p}: expected one of {expected:?}, got {}", got.name())]
    SubjectTypeMismatch {
        /// The predicate whose subject type was violated.
        p: ObjectId,
        /// The allowed tag IRIs, in eid order of their flag statements.
        expected: Vec<ObjectId>,
        /// The kind of the rejected subject.
        got: Tag,
    },
    /// A cascade set is larger than `max_cascade`.
    #[error("cascade from {root} exceeds the limit of {limit} statements")]
    CascadeLimitExceeded {
        /// The root retraction.
        root: Eid,
        /// The configured limit.
        limit: usize,
    },
    /// A path evaluation needed more search states than `path_max_states`.
    #[error("path search exceeds the limit of {limit} search states")]
    PathLimitExceeded {
        /// The configured limit.
        limit: usize,
    },
    /// The operation was cancelled through its [`CancelToken`](crate::budget::CancelToken).
    /// Read resources are released and a write is rolled back.
    #[error("operation cancelled")]
    Cancelled,
    /// The operation ran past the deadline of its budget. Read resources are
    /// released and a write is rolled back.
    #[error("operation exceeded its timeout of {} ms", timeout.as_millis())]
    DeadlineExceeded {
        /// The configured timeout.
        timeout: Duration,
    },
    /// No read connection became free within the reader acquisition timeout.
    #[error("no reader became available within {} ms", timeout.as_millis())]
    PoolTimeout {
        /// The configured reader timeout.
        timeout: Duration,
    },
    /// An operation produced more rows or decoded bytes than its budget allows. No
    /// partial result is returned.
    #[error("result exceeds the limit of {limit}")]
    ResultLimitExceeded {
        /// The budget that was exceeded.
        limit: ResultLimit,
    },
    /// `set_embedding` with a vector that differs from the one already stored for
    /// the same model and statement. Embeddings are append-only: re-embed under a
    /// new model instead.
    #[error("statement {eid} already has a different embedding for model {model}")]
    EmbeddingConflict {
        /// The statement.
        eid: Eid,
        /// The model IRI.
        model: String,
    },
    /// `supersede` or `confirm` on a retracted or unknown eid.
    #[error("statement {0} is not live")]
    NotLive(Eid),
    /// A supersede patch is invalid (names `s`/`p`, empty interval, or no change).
    #[error("invalid patch: {0}")]
    InvalidPatch(String),
    /// A statement would use its own eid as subject or object.
    #[error("statement {0} would reference itself")]
    SelfReference(Eid),
    /// A user write uses a reserved `sys:` or `tm:` predicate.
    #[error("reserved namespace: {0}")]
    ReservedNamespace(String),
    /// A graph name that is not an IRI, a `NODE` or a `BNODE`.
    #[error("invalid graph name: {term}")]
    InvalidGraphName {
        /// The rejected term, rendered.
        term: String,
    },
    /// `CLEAR GRAPH` or `DROP GRAPH` on a graph with no membership and no declaration.
    #[error("graph not found: {graph}")]
    GraphNotFound {
        /// The graph, rendered.
        graph: String,
    },
    /// `CREATE GRAPH` on a graph that is already declared.
    #[error("graph already exists: {graph}")]
    GraphExists {
        /// The graph, rendered.
        graph: String,
    },
    /// A schema change is violated by live data.
    #[error("schema change conflicts with live statements {violating:?}")]
    SchemaConflict {
        /// The violating eids, ascending.
        violating: Vec<Eid>,
    },
    /// The file was written by a newer format.
    #[error("format version {found} is newer than the supported version {supported}")]
    FormatVersion {
        /// Version found in the file.
        found: i64,
        /// Highest version this build supports.
        supported: i64,
    },
    /// Query text that is not valid in its dialect (`lat.md/api#Errors`).
    #[error("{dialect:?} parse error{}: {msg}", span.map(|s| format!(" at {}:{}", s.line, s.column)).unwrap_or_default())]
    Parse {
        /// The language of the text.
        dialect: Dialect,
        /// Where it failed, when known.
        span: Option<Span>,
        /// What was wrong.
        msg: String,
    },
    /// A feature reserved for a later milestone.
    #[error("unsupported: {feature}")]
    Unsupported {
        /// The feature name, including its milestone.
        feature: String,
    },
    /// A runtime expression error: a type error, a division by zero, an unstorable value.
    #[error("{dialect:?} evaluation error: {msg}")]
    Eval {
        /// The query language.
        dialect: Dialect,
        /// What went wrong.
        msg: String,
    },
    /// `DELETE` of a node that still has live relationships (Cypher).
    #[error("cannot delete node {node}: it still has {} relationship(s)", relationships.len())]
    DeleteConnectedNode {
        /// The node.
        node: ObjectId,
        /// The live relationship statements that mention it.
        relationships: Vec<Eid>,
    },
    /// A structurally invalid query IR or plan, or a missing parameter.
    #[error("invalid query: {msg}")]
    InvalidQuery {
        /// What is wrong.
        msg: String,
    },
    /// The host lacks a capability the query engine requires (`functions`, `vtab`).
    #[error("the host lacks the `{capability}` capability required by the query engine")]
    MissingCapability {
        /// The missing capability name.
        capability: String,
    },
    /// A sealed value's key could not be obtained: a wrapped key without its
    /// key-encryption key, an external key provider that is down, or a build
    /// without the `sealing` feature. Other values stay readable.
    #[error("sealing key unavailable: {reason}")]
    KeyUnavailable {
        /// Why the key could not be obtained.
        reason: String,
    },
    /// An embedding was supplied for a statement whose object is sealed.
    #[error("statement {eid} has a sealed object and cannot be embedded")]
    SealedValue {
        /// The sealed statement.
        eid: Eid,
    },
    /// A signed bundle's signature does not verify: the bundle, the key id or the
    /// signing time changed after signing, or the envelope is malformed.
    #[error("signature invalid: {reason}")]
    SignatureInvalid {
        /// Why verification failed.
        reason: String,
    },
    /// A signed bundle's key is not in the trust list.
    #[error("signer {key_id} is not trusted")]
    UntrustedSigner {
        /// The signer's key id.
        key_id: String,
    },
    /// The policy requires a signed bundle and this one is not signed.
    #[error("a signed bundle is required")]
    SignatureRequired,
    /// A saved query compares a sensitive predicate with a literal constant.
    #[error("a saved query compares sensitive predicate {predicate} with a constant")]
    SensitiveConstant {
        /// The sensitive predicate.
        predicate: String,
    },
    /// A value of the wrong kind in a position, or an unknown term id.
    #[error("invalid term in {position:?} position: {reason}")]
    InvalidTerm {
        /// Where the value was used.
        position: Position,
        /// Why it was rejected.
        reason: String,
    },
    /// `assert`/`create` with an empty valid interval (`v_from >= v_to`).
    #[error("invalid valid-time interval [{v_from}, {v_to})")]
    InvalidInterval {
        /// Requested start.
        v_from: i64,
        /// Requested end.
        v_to: i64,
    },
    /// A lease claimed with an expiry not after its claim instant (`until <= at`).
    #[error("invalid lease: expires at {until}, not after its claim at {at}")]
    InvalidLease {
        /// The claim's instant.
        at: i64,
        /// The requested expiry.
        until: i64,
    },
    /// A required lease claim found another holder's lease live at the claim's
    /// instant; the transaction is aborted. Raised by surfaces that offer a required
    /// claim (the JSON bridge's `claimLease` with `require`, `tm lease claim
    /// --require`), never by `Tx::claim_lease`, which returns `LeaseClaim::Held`.
    #[error("lease held by {holder} until {expires_at}")]
    LeaseHeld {
        /// The live holder.
        holder: crate::Value,
        /// The caller instant of the live lease's latest claim or renewal.
        claimed_at: i64,
        /// The caller instant the live lease expires at.
        expires_at: i64,
    },
    /// `upsert` on a predicate without `sys:unique true`.
    #[error("predicate {0} is not unique")]
    NotUniquePredicate(ObjectId),
    /// An id counter is used up: the next `NODE`, `BNODE`, `STMT` or `TX` number
    /// would pass 2⁴⁸ − 1 and spill into the origin bits. The transaction fails.
    #[error("id space exhausted for {}: counters stop at 2^48 - 1", kind.name())]
    IdSpaceExhausted {
        /// The kind whose counter is used up.
        kind: Tag,
    },
    /// A write was started from inside a running write on the same database.
    #[error("re-entrant write on the same database")]
    Reentrant,
    /// A write, or a second import session, was started while a bulk import
    /// session holds the database's write lease. Reads are unaffected; writes
    /// resume once the session finishes, is cancelled or is dropped.
    #[error("a bulk import session holds the write lease")]
    ImportInProgress,
    /// Text recall on a database whose derived text index cannot answer: it was
    /// never built (`OpenOptions::text_index` or `Db::rebuild_text_index`), or a
    /// host without FTS5 wrote string statements since it was last brought up to
    /// date. Graph history is unaffected; rebuilding the index fixes it.
    #[error("text index unavailable: {reason}")]
    TextIndexUnavailable {
        /// Why the index cannot answer.
        reason: String,
    },
    /// A saved-answer operation named an answer that was never saved, or was
    /// deleted.
    #[error("saved answer not found: {name}")]
    SavedAnswerNotFound {
        /// The name that was looked up.
        name: String,
    },
    /// N3 rule text that does not parse (facade feature `n3`).
    #[error("N3 parse error at line {line}: {message}")]
    N3Parse {
        /// The 1-based line of the error (0 when the parser gave no position).
        line: usize,
        /// What was wrong.
        message: String,
    },
    /// `Rules::Stored` names a rule set without a live `n3:source` statement in
    /// the reasoning view (facade feature `n3`).
    #[error("unknown rule set: {rule_set}")]
    UnknownRuleSet {
        /// The rule set, rendered.
        rule_set: String,
    },
    /// Materialization of a rule set that uses a non-monotonic builtin, a
    /// clock-reading builtin or `list:map` (untraced premises) (facade feature `n3`).
    #[error("rule set cannot be materialized: rule {rule} uses {builtin}")]
    N3NotMaterializable {
        /// The index of the first offending rule in its rule set.
        rule: usize,
        /// The builtin it uses, as a prefixed name (`log:notIncludes`,
        /// `time:localTime`, `list:map`).
        builtin: String,
    },
    /// An inference fuse (`{ … } => false`) fired during materialization;
    /// nothing was written (facade feature `n3`).
    #[error("inference fuse fired: rule {rule}")]
    N3Contradiction {
        /// The index of the fuse rule in its rule set.
        rule: usize,
    },
    /// Materialization with `require_complete` of a run that was incomplete (a
    /// limit was reached or a builtin failed); nothing was written (facade
    /// feature `n3`).
    #[error("materialization incomplete: limits {limits:?}, builtin errors {errors:?}")]
    N3Incomplete {
        /// The limits reached (`Segments`, `Iterations`, ...), ascending.
        limits: Vec<String>,
        /// The builtin failures the reasoner reported.
        errors: Vec<String>,
    },
    /// Datalog program text that does not parse (facade feature `datalog`).
    #[error("Datalog parse error at line {line}, column {column}: {message}")]
    DatalogParse {
        /// The 1-based line.
        line: usize,
        /// The 1-based column.
        column: usize,
        /// What was wrong.
        message: String,
    },
    /// A Datalog rule with a variable that no positive atom binds.
    #[error("unsafe Datalog rule {rule}: {message}")]
    DatalogUnsafe {
        /// The index of the rule (goals and constraints follow the rules).
        rule: usize,
        /// The variable and where it occurs.
        message: String,
    },
    /// A Datalog program with recursion through negation or aggregation.
    #[error("Datalog program cannot be stratified: {message}")]
    DatalogUnstratifiable {
        /// The relations of one cycle.
        message: String,
    },
    /// A reserved Datalog atom (`triple`, `valid`, ...) used as a rule head.
    #[error("reserved Datalog name in a head: {name}")]
    DatalogReserved {
        /// The reserved name.
        name: String,
    },
    /// A sometime operator (`past`, `future`) in a rule head.
    #[error("not a Horn rule: {message}")]
    DatalogNotHorn {
        /// The offending head.
        message: String,
    },
    /// A program that recurses through a metric temporal operator, run without
    /// a window.
    #[error("Datalog recursion through a temporal operator needs a window: {relation}")]
    DatalogUnboundedRecursion {
        /// A relation on the cycle.
        relation: String,
    },
    /// A program that recurses through value invention, run without
    /// `limits.max_new_values`.
    #[error("Datalog recursion through value invention needs max_new_values: {relation}")]
    DatalogUnboundedInvention {
        /// A relation on the cycle.
        relation: String,
    },
    /// A temporal operator in a program run with `TimeMode::Atemporal`.
    #[error("temporal operator in an atemporal Datalog run: {operator}")]
    DatalogTemporalOperatorInAtemporal {
        /// The operator.
        operator: String,
    },
    /// Two constraints of one program with the same name.
    #[error("duplicate Datalog constraint: {name}")]
    DatalogDuplicateConstraint {
        /// The name.
        name: String,
    },
    /// A Datalog run with `require_complete` that reached a limit.
    #[error("Datalog run incomplete: limits {limits:?}")]
    DatalogIncomplete {
        /// The limits reached (`Iterations`, `Facts`, ...), ascending.
        limits: Vec<String>,
    },
    /// `Program::Stored` names a program without a live `dl:source` statement in
    /// the view (facade feature `datalog`).
    #[error("unknown Datalog program: {program}")]
    UnknownProgram {
        /// The program, rendered.
        program: String,
    },
    /// A transaction would violate an enforced Datalog constraint; nothing was
    /// written.
    #[error("constraint {constraint} of {program} violated: {} violation(s)", violations.len())]
    ConstraintViolated {
        /// The program, rendered.
        program: String,
        /// The constraint.
        constraint: String,
        /// The violations.
        violations: Vec<crate::ConstraintViolation>,
    },
    /// Enforcement of a program with an `error` constraint the commit-time check
    /// cannot evaluate from a transaction's changes.
    #[error("constraint {constraint} of {program} cannot be enforced: {reason}")]
    ConstraintNotEnforceable {
        /// The program, rendered.
        program: String,
        /// The constraint.
        constraint: String,
        /// Why.
        reason: String,
    },
    /// The constraint checks of a commit exceeded their budget; nothing was written.
    #[error("constraint checks of {program} exceeded their budget at {constraint}")]
    ConstraintBudgetExceeded {
        /// The program, rendered.
        program: String,
        /// The constraint being checked.
        constraint: String,
    },
    /// A Datalog goal call inside a SPARQL or Cypher query with a shape the call
    /// does not accept: a goal or program that is not a constant, both a program
    /// IRI and program text, or a requested variable the goal does not have.
    #[error("Datalog call: {message}")]
    DatalogCallShape {
        /// What is wrong.
        message: String,
    },
    /// Storing rules of one language on a node that holds live rules of the other.
    #[error("{node} already holds {existing} rules")]
    RuleLanguageConflict {
        /// The node, rendered.
        node: String,
        /// The language it already holds (`"N3"`, `"Datalog"` or `"ELPI"`).
        existing: String,
    },
    /// ELPI program text that does not parse, typecheck or load (facade
    /// feature `elpi`).
    #[error("ELPI program: {message}")]
    ElpiProgram {
        /// The engine's message.
        message: String,
    },
    /// An ELPI run that failed: a runtime error, a host builtin error, or
    /// support that the run did not read.
    #[error("ELPI run: {message}")]
    ElpiRun {
        /// The engine's message.
        message: String,
    },
    /// An ELPI run that used up its fuel or its row budget.
    #[error("ELPI run exceeded its budget: {message}")]
    ElpiOutOfFuel {
        /// Which budget ran out.
        message: String,
    },
    /// Stored ELPI programs that include each other in a cycle.
    #[error("ELPI program {program} includes itself: {}", chain.join(" -> "))]
    ProgramCycle {
        /// The program, rendered.
        program: String,
        /// The include chain, ending where it started.
        chain: Vec<String>,
    },
    /// Two files that combine (merge-back, rebase, sync) have the same identity,
    /// as after a plain file copy (OpenSpec change `add-memory-fork`).
    #[error("both files have the identity {uuid}: a copy is not a fork")]
    SameIdentity {
        /// The shared UUID.
        uuid: String,
    },
    /// Origin number `origin` is already taken by another file, or this file
    /// already has another number (OpenSpec change `add-memory-merge`).
    #[error("origin {origin} conflicts: {reason}")]
    OriginConflict {
        /// The origin number.
        origin: u16,
        /// What clashes.
        reason: String,
    },
    /// The operation needs this file to have an origin number first.
    #[error("this file has no origin number: make it a peer of its parent or call set_origin")]
    OriginUnset,
    /// The parent has handed out all 4 095 origin numbers.
    #[error("all 4095 origin numbers are taken")]
    OriginsExhausted,
    /// A change set holds a statement whose id is known with other content.
    #[error("merge conflict on {id}: {reason}")]
    MergeConflict {
        /// The canonical id.
        id: String,
        /// How the content differs.
        reason: String,
    },
    /// A merge carries more retractions of local statements than allowed.
    #[error("merge refused: it retracts {retracts_local} local statements (allowed {max})")]
    MergeRefused {
        /// Retractions of statements this file originated.
        retracts_local: usize,
        /// `MergeOptions::max_retracts_local`.
        max: usize,
    },
    /// A fork could not be made; nothing was left behind.
    #[error("fork failed: {reason}")]
    ForkFailed {
        /// Why.
        reason: String,
    },
    /// A file or reference that is not a live fork of this database.
    #[error("not a fork of this database: {what}")]
    UnknownFork {
        /// The label, UUID or path that was offered.
        what: String,
    },
    /// A fork label that a fork of this database already holds.
    #[error("fork label {label} is in use")]
    LabelInUse {
        /// The label.
        label: String,
    },
    /// An argument that is not allowed, such as a fork label with a path in it.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    /// Deleting a fork that has transactions nobody merged back.
    #[error("fork {uuid} has {ahead} unmerged transactions (pass force to delete it)")]
    ForkHasUnmergedWork {
        /// The fork's UUID.
        uuid: String,
        /// Transactions after the base or the last merge-back.
        ahead: u64,
    },
    /// Merging back an expired fork without `allow_expired` (OpenSpec change
    /// `add-memory-merge-back`).
    #[error("fork {uuid} expired at {expired_at} (pass allow_expired to merge it)")]
    ForkExpired {
        /// The fork's UUID.
        uuid: String,
        /// Expiry timestamp (epoch milliseconds).
        expired_at: i64,
    },
    /// A `sys:unique` clash during merge-back under `KeepBoth` (OpenSpec change
    /// `add-memory-merge-back`).
    #[error("unresolved merge conflict on {predicate} for value {value}: parent {parent_eid} clashes with child {child_eid}")]
    MergeConflictUnresolved {
        /// The unique predicate.
        predicate: ObjectId,
        /// The clashing value.
        value: ObjectId,
        /// The live parent statement holding the value.
        parent_eid: Eid,
        /// The child statement claiming the same value for another subject.
        child_eid: Eid,
    },
    /// Applying a merge-back with `expect` whose digest no longer matches the
    /// current effects (OpenSpec change `add-memory-merge-back`).
    #[error("preview is stale: expected digest {expected}, actual {actual}")]
    PreviewStale {
        /// The digest the caller approved.
        expected: String,
        /// The digest computed at apply time.
        actual: String,
    },
    /// A fork that was already rebased into a newer fork (OpenSpec change `add-memory-rebase`).
    #[error("fork {uuid} has already been rebased into {into}")]
    ForkRebased {
        /// The old fork UUID.
        uuid: String,
        /// The newer fork UUID it was rebased into.
        into: String,
    },
    /// A fork with active forks of its own cannot be rebased (OpenSpec change `add-memory-rebase`).
    #[error("fork {uuid} has unmerged child forks: {children:?}")]
    ForkHasForks {
        /// The fork being rebased.
        uuid: String,
        /// UUIDs (or labels) of the child forks blocking rebase.
        children: Vec<String>,
    },
    /// A tag name that is already live (OpenSpec change `add-memory-checkpoints`).
    #[error("tag {name} already exists")]
    TagExists {
        /// The name.
        name: String,
    },
    /// A reference names no live tag.
    #[error("tag not found: {name}")]
    TagNotFound {
        /// The name.
        name: String,
    },
    /// A tag name that is empty, too long, holds a control character, or reads
    /// as a transaction number or `now`.
    #[error("invalid tag name {name:?}: {reason}")]
    InvalidTag {
        /// The name.
        name: String,
        /// Why it was refused.
        reason: String,
    },
    /// A transaction number that is not committed (or 0).
    #[error("transaction {t} is not committed (last committed: {last})")]
    InvalidTx {
        /// The number asked for.
        t: u64,
        /// The last committed transaction.
        last: u64,
    },
    /// A file that is neither a SQLite nor a redb database.
    #[error("{path} is not a database file this build can open (neither SQLite nor redb)")]
    UnknownFormat {
        /// The file.
        path: PathBuf,
    },
    /// An explicit backend choice that disagrees with the existing file.
    #[error("{path} is a {found} database, but the {expected} backend was requested")]
    BackendMismatch {
        /// The file.
        path: PathBuf,
        /// The requested backend.
        expected: String,
        /// The backend of the file.
        found: String,
    },
    /// `create` on a path that exists.
    #[error("{0} already exists")]
    AlreadyExists(PathBuf),
    /// A backend this build was compiled without.
    #[error("this build has no {backend} backend (enable the `{backend}` cargo feature)")]
    BackendNotCompiled {
        /// The backend.
        backend: String,
    },
    /// A SQLite file with user tables but no tiramemsu `meta` table.
    #[error("{0} is not a tiramemsu database")]
    ForeignFile(PathBuf),
    /// An error reported by the SQLite host.
    #[error("sqlite: {0}")]
    Sqlite(SqlError),
    /// An error reported by a storage backend on the storage trait (redb, the
    /// in-memory reference store): I/O, a damaged file, or a refused write such
    /// as a duplicate key.
    #[error("storage: {message}")]
    Storage {
        /// What failed.
        message: String,
    },
    /// The caller aborted the transaction body.
    #[error("{0}")]
    Custom(Box<dyn std::error::Error + Send + Sync>),
}

impl Error {
    /// Wraps a caller error as [`Error::Custom`].
    pub fn custom(e: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Error {
        Error::Custom(e.into())
    }

    /// An [`Error::Parse`] of `dialect`.
    pub fn parse(dialect: Dialect, span: Option<Span>, msg: impl Into<String>) -> Error {
        Error::Parse {
            dialect,
            span,
            msg: msg.into(),
        }
    }

    /// An [`Error::Storage`] with `message`.
    pub fn storage(message: impl Into<String>) -> Error {
        Error::Storage {
            message: message.into(),
        }
    }

    /// An [`Error::InvalidQuery`] with `msg`.
    pub fn invalid_query(msg: impl Into<String>) -> Error {
        Error::InvalidQuery { msg: msg.into() }
    }

    /// An [`Error::Unsupported`] naming `feature`.
    pub fn unsupported(feature: impl Into<String>) -> Error {
        Error::Unsupported {
            feature: feature.into(),
        }
    }

    /// The host error, if this is one.
    pub fn sql(&self) -> Option<&SqlError> {
        match self {
            Error::Sqlite(e) => Some(e),
            _ => None,
        }
    }
}

impl From<SqlError> for Error {
    fn from(e: SqlError) -> Error {
        Error::Sqlite(e)
    }
}
