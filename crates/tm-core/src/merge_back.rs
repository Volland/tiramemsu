//! Squash merge-back and shared fork replay (OpenSpec changes
//! `add-memory-merge-back` and `add-memory-rebase`).
//!
//! Written once over `&dyn ReadStore` (the child snapshot) and `&mut TxHandle`
//! (the target write transaction), so SQLite and redb share one implementation.

// @lat: [[branching#Squash Keeps Inherited Ids And Maps New Ones]]

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::checkpoint::{self, CheckpointIds, DiffOptions};
use crate::codec;
use crate::error::{Error, Position, Result};
use crate::handle::TxHandle;
use crate::id::{Eid, ObjectId, Tag, TxId};
use crate::lineage::{
    fork_iri, parse_source_tx_iri, source_tx_iri, LineageRow, MapKind, MergeMapRow, MergeSourceOp,
    MergeSourceRow, RebaseMapRow, Role,
};
use crate::report::{Asserted, RetKind, Valid};
use crate::sha256::Sha256;
use crate::store::{EmbeddingRow, Pattern, ReadStore, Scope, StmtRow};
use crate::value::Value;
use crate::vector;
use crate::vocab;

/// How a merge-back or rebase settles `sys:one` and `sys:unique` conflicts (D67).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum OnConflict {
    /// Keep both values live for `sys:one` and report a conflict; fail on `sys:unique`.
    #[default]
    KeepBoth,
    /// Keep the parent's value live; insert and immediately retract the child's
    /// conflicting value with kind `Cardinality`.
    PreferParent,
    /// Retract the parent's overlapping value(s) with kind `Cardinality` and
    /// insert the child's value live.
    PreferChild,
}

impl OnConflict {
    /// Stable wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            OnConflict::KeepBoth => "keep_both",
            OnConflict::PreferParent => "prefer_parent",
            OnConflict::PreferChild => "prefer_child",
        }
    }

    /// Parses a wire name (`"keep_both"`, `"prefer_parent"`, `"prefer_child"`,
    /// or CLI shorthand `"parent"`, `"child"`).
    pub fn parse(s: &str) -> Option<OnConflict> {
        match s {
            "keep_both" | "keepBoth" => Some(OnConflict::KeepBoth),
            "prefer_parent" | "preferParent" | "parent" => Some(OnConflict::PreferParent),
            "prefer_child" | "preferChild" | "child" => Some(OnConflict::PreferChild),
            _ => None,
        }
    }
}

/// How merge-back handles child statements with `sys:derivedFrom` supports (D70).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum DerivedMode {
    /// Replay derived statements through `derive` with remapped supports.
    #[default]
    Carry,
    /// Skip derived statements, their support links, and their dependents.
    Skip,
}

impl DerivedMode {
    /// Stable wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            DerivedMode::Carry => "carry",
            DerivedMode::Skip => "skip",
        }
    }

    /// Parses a wire name.
    pub fn parse(s: &str) -> Option<DerivedMode> {
        match s {
            "carry" => Some(DerivedMode::Carry),
            "skip" => Some(DerivedMode::Skip),
            _ => None,
        }
    }
}

/// Automatic tag behaviour before a merge-back (D72).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum TagBefore {
    /// Automatically tag the parent's previous transaction `merge-back/<label>/<t>`.
    #[default]
    Auto,
    /// Tag with an explicit caller-provided name.
    Named(String),
    /// Do not write a tag before merging.
    None,
}

/// Partial merge-back filter (D86): selects whole referential closures matching
/// the given graphs and/or predicates and leaves `merge_cursor` unchanged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergeFilter {
    /// Graph IRIs to include (empty = any graph).
    pub graphs: Vec<String>,
    /// Predicate IRIs to include (empty = any predicate).
    pub predicates: Vec<String>,
}

impl MergeFilter {
    /// True when neither graphs nor predicates restrict the merge.
    pub fn is_empty(&self) -> bool {
        self.graphs.is_empty() && self.predicates.is_empty()
    }
}

/// Parent-owned policy that decides whether a merge-back is clean and may
/// apply without human review (D79).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergePolicy {
    /// Whether `merge_back_if_clean` is allowed to apply automatically when clean.
    pub auto_apply: bool,
    /// Allowed graph IRIs (empty = unrestricted).
    pub scope_graphs: Vec<String>,
    /// Allowed predicate IRIs (empty = unrestricted).
    pub scope_predicates: Vec<String>,
    /// Maximum insertions + retractions + cascades allowed without review.
    pub max_changes: usize,
    /// Maximum parent transactions since the fork (`None` = no limit).
    pub max_behind: Option<u64>,
    /// Maximum corrections (supersede/cardinality retractions whose replacement
    /// arrives in the same merge) allowed without review.
    pub max_corrections: usize,
}

impl Default for MergePolicy {
    fn default() -> Self {
        MergePolicy {
            auto_apply: true,
            scope_graphs: Vec::new(),
            scope_predicates: Vec::new(),
            max_changes: 10_000,
            max_behind: None,
            max_corrections: 0,
        }
    }
}

impl MergePolicy {
    /// A policy with `auto_apply = true` and otherwise default thresholds.
    pub fn allow_clean() -> Self {
        MergePolicy {
            auto_apply: true,
            ..Self::default()
        }
    }
}

/// Options of [`TxHandle::merge_back`] and preview.
#[derive(Clone, Debug, Default)]
pub struct MergeBackOptions {
    /// Conflict handling for `sys:one` and `sys:unique`.
    pub on_conflict: OnConflict,
    /// Handling of derived statements.
    pub derived: DerivedMode,
    /// Tag to create on the parent's previous transaction before applying.
    pub tag_before: TagBefore,
    /// Read the child only up to this transaction (default: child's last committed).
    pub through: Option<u64>,
    /// Expected SHA-256 digest from a prior preview; fails with `PreviewStale` if different.
    pub expect: Option<String>,
    /// Partial merge-back filter; leaves cursor in place when non-empty.
    pub filter: Option<MergeFilter>,
    /// Allow merging an expired fork.
    pub allow_expired: bool,
    /// Policy used to evaluate `review_reasons` and `clean`.
    pub policy: Option<MergePolicy>,
    /// Label recorded for `sys:mergeApproval` (`"auto"` vs `"reviewed"`).
    pub approval: Option<String>,
    /// Erase in the parent every data subject the child erased since the fork
    /// (destroy its key there too). Off by default: the merge only reports them.
    pub propagate_erasure: bool,
    /// Whether this call is running as a dry-run preview (captures check failures
    /// and unique clashes into the report instead of aborting early).
    #[doc(hidden)]
    pub preview: bool,
}

/// Why a preview is not clean under the active [`MergePolicy`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ReviewReasonKind {
    /// One or more conflicts (`CardinalityOne`, `Unique`, `DivergentCorrection`).
    Conflict,
    /// One or more commit-time schema/Datalog/ELPI check failures.
    CheckFailure,
    /// Retracts a parent statement (or exceeds `max_corrections`).
    RetractsParent,
    /// Cascades into a parent statement.
    CascadesIntoParent,
    /// Parent layers asserted after the fork were lost to a child retraction.
    LayersLost,
    /// One or more changes fell outside `policy.scope_*`.
    OutOfScope,
    /// Total changes exceeded `policy.max_changes`.
    TooLarge,
    /// Parent moved further ahead than `policy.max_behind`.
    Stale,
    /// Fork is expired.
    Expired,
}

impl ReviewReasonKind {
    /// Stable wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            ReviewReasonKind::Conflict => "Conflict",
            ReviewReasonKind::CheckFailure => "CheckFailure",
            ReviewReasonKind::RetractsParent => "RetractsParent",
            ReviewReasonKind::CascadesIntoParent => "CascadesIntoParent",
            ReviewReasonKind::LayersLost => "LayersLost",
            ReviewReasonKind::OutOfScope => "OutOfScope",
            ReviewReasonKind::TooLarge => "TooLarge",
            ReviewReasonKind::Stale => "Stale",
            ReviewReasonKind::Expired => "Expired",
        }
    }

    /// Parses a wire name.
    pub fn parse(s: &str) -> Option<ReviewReasonKind> {
        match s {
            "Conflict" => Some(ReviewReasonKind::Conflict),
            "CheckFailure" => Some(ReviewReasonKind::CheckFailure),
            "RetractsParent" => Some(ReviewReasonKind::RetractsParent),
            "CascadesIntoParent" => Some(ReviewReasonKind::CascadesIntoParent),
            "LayersLost" => Some(ReviewReasonKind::LayersLost),
            "OutOfScope" => Some(ReviewReasonKind::OutOfScope),
            "TooLarge" => Some(ReviewReasonKind::TooLarge),
            "Stale" => Some(ReviewReasonKind::Stale),
            "Expired" => Some(ReviewReasonKind::Expired),
            _ => None,
        }
    }
}

/// A review reason with its count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewReason {
    /// Which rule triggered review.
    pub kind: ReviewReasonKind,
    /// How many items triggered it.
    pub count: usize,
}

/// Kind of merge conflict reported in [`MergeBackReport::conflicts`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MergeConflictKind {
    /// Two overlapping live values for a `sys:one` predicate on the same subject.
    CardinalityOne,
    /// Two different subjects claiming the same object for a `sys:unique` predicate.
    Unique,
    /// Child superseded an inherited statement that the parent also retracted after the fork.
    DivergentCorrection,
}

impl MergeConflictKind {
    /// Stable wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            MergeConflictKind::CardinalityOne => "CardinalityOne",
            MergeConflictKind::Unique => "Unique",
            MergeConflictKind::DivergentCorrection => "DivergentCorrection",
        }
    }
}

/// One conflict found during merge-back or rebase.
#[derive(Clone, Debug, PartialEq)]
pub struct MergeConflict {
    /// Conflict kind.
    pub kind: MergeConflictKind,
    /// Predicate IRI.
    pub predicate: String,
    /// Subject value, when applicable.
    pub subject: Option<Value>,
    /// Conflicting live parent statement(s) (or parent's replacement for `DivergentCorrection`).
    pub parent_eids: Vec<Eid>,
    /// Child statement eid (the child's replacement for `DivergentCorrection`).
    pub child_eid: Eid,
    /// Mapped parent eid of `child_eid`, if inserted.
    pub mapped_eid: Option<Eid>,
    /// Inherited statement both sides changed (`DivergentCorrection` only).
    pub inherited_eid: Option<Eid>,
    /// Whether `PreferParent` or `PreferChild` resolved the conflict.
    pub resolved: bool,
}

/// A statement inserted or matched as existing during merge-back.
#[derive(Clone, Debug, PartialEq)]
pub struct MergedStatement {
    /// Statement eid in the child.
    pub child_eid: Eid,
    /// Statement eid in the parent (newly minted or existing).
    pub parent_eid: Eid,
    /// Decoded subject.
    pub s: Value,
    /// Predicate IRI.
    pub p: String,
    /// Decoded object.
    pub o: Value,
    /// Valid interval.
    pub valid: Valid,
}

/// A statement retracted during merge-back.
#[derive(Clone, Debug, PartialEq)]
pub struct RetractedStatement {
    /// Retracted statement eid in the parent.
    pub eid: Eid,
    /// Retraction kind carried from the child.
    pub kind: RetKind,
    /// Decoded subject.
    pub s: Value,
    /// Predicate IRI.
    pub p: String,
    /// Decoded object.
    pub o: Value,
}

/// Counts of child bookkeeping skipped during merge-back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SkippedBookkeeping {
    /// Child tags skipped.
    pub tags: usize,
    /// Child transaction metadata statements skipped from the statement diff
    /// (contributing transaction metadata is preserved on source transaction IRIs).
    pub tx_metadata: usize,
    /// Child derivations skipped under `DerivedMode::Skip`.
    pub derivations: usize,
    /// Child lineage statements skipped.
    pub lineage: usize,
}

/// Full result of [`Db::preview_merge_back`], [`TxHandle::merge_back`], or
/// [`Db::merge_back_if_clean`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MergeBackReport {
    /// Fork UUID.
    pub fork: String,
    /// Start child transaction (`c0`, exclusive).
    pub from: u64,
    /// Last child transaction read (`c1`, inclusive).
    pub through: u64,
    /// Parent merge transaction number when applied, `None` on preview or no-op.
    pub merge_t: Option<u64>,
    /// Automatic or explicit tag written on the parent before merge, if any.
    pub tag: Option<String>,
    /// Child-new statements inserted into the parent (includes late arrivals).
    pub inserted: Vec<MergedStatement>,
    /// Child-new statements whose content was already live in the parent and mapped.
    pub existing: Vec<MergedStatement>,
    /// Inherited or earlier-merged statements retracted in the parent.
    pub retracted: Vec<RetractedStatement>,
    /// Inherited or earlier-merged statements already retracted in the parent.
    pub already_retracted: Vec<Eid>,
    /// Parent dependents and late arrivals retracted with kind `Cascade`.
    pub cascaded: Vec<Eid>,
    /// Parent statements asserted after the fork that cascaded from a child retraction.
    pub layers_lost: Vec<Eid>,
    /// Child-new statements inserted and immediately retracted as `Cascade` (late arrivals).
    pub late_arrivals: Vec<MergedStatement>,
    /// Conflicts found (`sys:one`, `sys:unique`, `DivergentCorrection`).
    pub conflicts: Vec<MergeConflict>,
    /// Commit-time schema/Datalog/ELPI check failures (populated on preview).
    pub failures: Vec<String>,
    /// Skipped child bookkeeping counts.
    pub skipped: SkippedBookkeeping,
    /// Embeddings of merged statements whose model does not exist in the parent.
    pub unembedded: Vec<(Eid, String)>,
    /// SHA-256 hex digest of the child range, options, and effects (never minted parent ids).
    pub digest: String,
    /// Reasons why the preview is not clean under the active policy.
    pub review_reasons: Vec<ReviewReason>,
    /// True when `review_reasons` is empty.
    pub clean: bool,
    /// True when the merge was committed (false on preview, no-op, or `needs_review`).
    pub applied: bool,
    /// True when `merge_back_if_clean` declined to apply and review is needed.
    pub needs_review: bool,
    /// `"auto"` or `"reviewed"` when applied.
    pub approval: Option<String>,
    /// Change counts grouped by predicate IRI (for bounded agent reports, B13).
    pub by_predicate: BTreeMap<String, usize>,
    /// Change counts grouped by graph IRI (for bounded agent reports, B13).
    pub by_graph: BTreeMap<String, usize>,
    /// Child-new statements left out because their sealed value was already erased in
    /// the child, so there is no plaintext to re-seal.
    pub erased_skipped: usize,
    /// Data subjects the child erased since the fork whose key is still live in the
    /// parent (B9). With `propagate_erasure` they are erased in the parent too.
    pub erased_in_child: Vec<Value>,
    /// The subjects of `erased_in_child` this merge erased in the parent.
    pub erasures_propagated: Vec<Value>,
}

/// A pending merge-back request recorded in the parent's lineage (D80).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeRequest {
    /// Fork UUID.
    pub fork: String,
    /// Fork label, if any.
    pub label: Option<String>,
    /// Preview digest recorded in the request.
    pub digest: String,
    /// Child transaction `through` recorded in the request.
    pub through: u64,
    /// Optional note left by the requester.
    pub note: Option<String>,
    /// Review reasons captured when requested.
    pub review_reasons: Vec<ReviewReason>,
    /// Parent transaction that recorded the request.
    pub requested_in: u64,
    /// Epoch milliseconds when requested.
    pub requested_at: i64,
    /// True when a fresh preview digest differs from `digest` (if checked).
    pub stale: bool,
}

/// Result of [`TxHandle::undo_merge_back`] or preview (D85).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UndoMergeReport {
    /// Fork UUID.
    pub fork: String,
    /// Merge transaction being undone.
    pub merge_t: u64,
    /// Parent undo transaction number (`None` on preview).
    pub undo_t: Option<u64>,
    /// Statements inserted by `merge_t` that were retracted by this undo.
    pub retracted: Vec<Eid>,
    /// Later dependents that cascaded when retracting `retracted`.
    pub cascaded: Vec<Eid>,
    /// `(original_eid, restored_eid)` pairs restored by this undo.
    pub restored: Vec<(Eid, Eid)>,
    /// `(original_eid, reason)` pairs that could not be restored.
    pub not_restored: Vec<(Eid, String)>,
}

/// Context passed by the facade when running merge-back or replay.
#[derive(Clone, Debug)]
pub struct ForkContext {
    /// Fork UUID (child's `self` UUID).
    pub fork_uuid: String,
    /// Fork label in parent, if any.
    pub label: Option<String>,
    /// Parent's `fork_t` when this fork was created.
    pub fork_t: u64,
    /// Child's `base_t` (after checkpoint rewind if any).
    pub base_t: u64,
    /// High-water marks at the fork: `[hw_stmt, hw_node, hw_bnode]`.
    pub hw: [u64; 3],
    /// Whether this fork is expired as of now.
    pub expired_at: Option<i64>,
    /// How many non-lineage parent transactions committed since `fork_t`.
    pub parent_behind: u64,
}

/// Whether `replay_into_target` is running a merge-back (into parent, writing
/// `merge_map` / `merge_cursor`) or a rebase (into a new fork, writing `rebase_map`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ReplayTarget {
    /// Squash merge-back into the parent database.
    MergeBack,
    /// Rebase replay into a freshly forked child database.
    Rebase {
        /// New fork UUID (the target).
        new_fork_t: u64,
    },
}

/// Decodes any `ObjectId` from a `&dyn ReadStore`.
pub fn decode_store_value(store: &dyn ReadStore, id: ObjectId) -> Result<Value> {
    if let Some(v) = codec::decode_inline(id)? {
        return Ok(v);
    }
    let tag = id.tag()?;
    let term_id = id.unsigned_payload() as i64;
    let row = store.term(term_id)?.ok_or_else(|| Error::InvalidTerm {
        position: Position::Value,
        reason: format!("unknown term id {term_id}"),
    })?;
    if tag == Tag::Sealed {
        // the child's plaintext, opened with the child's key
        return store.unseal(&row.lex);
    }
    let dt = match row.dt {
        Some(dt_raw) => match decode_store_value(store, ObjectId::from_raw(dt_raw))? {
            Value::Iri(s) => Some(s),
            _ => None,
        },
        None => None,
    };
    codec::value_from_term(tag, row.lex, dt, row.lang)
}

fn store_term_iri(store: &dyn ReadStore, raw: i64) -> Result<Option<String>> {
    let oid = ObjectId::from_raw(raw);
    if oid.tag().ok() != Some(Tag::Iri) {
        return Ok(None);
    }
    let term_id = oid.unsigned_payload() as i64;
    Ok(store.term(term_id)?.map(|t| t.lex))
}

fn lookup_iri_raw(store: &dyn ReadStore, iri: &str) -> Result<Option<i64>> {
    let key = crate::term::TermKey {
        tag: Tag::Iri as u8,
        lex: iri.to_string(),
        dt: None,
        lang: None,
    };
    Ok(store
        .term_id(&key)?
        .map(|tid| ObjectId::from_unsigned(Tag::Iri, tid as u64).raw()))
}

fn checkpoint_ids_of(store: &dyn ReadStore) -> Result<CheckpointIds> {
    let mut lineage = [None; vocab::SYS_LINEAGE.len()];
    for (slot, iri) in lineage.iter_mut().zip(vocab::SYS_LINEAGE) {
        *slot = lookup_iri_raw(store, iri)?;
    }
    Ok(CheckpointIds {
        tag: lookup_iri_raw(store, vocab::SYS_TAG)?,
        restored_from: lookup_iri_raw(store, vocab::SYS_RESTORED_FROM)?,
        supersedes: lookup_iri_raw(store, vocab::SYS_SUPERSEDES)?,
        lineage,
    })
}

fn eid_of(raw: i64) -> Eid {
    Eid::from_oid(ObjectId::from_raw(raw)).unwrap_or(Eid::new(0))
}

fn restored_map_of(store: &dyn ReadStore, rf: Option<i64>) -> Result<HashMap<i64, i64>> {
    let mut map = HashMap::new();
    if let Some(rf) = rf {
        for r in store.scan(Pattern::new(None, Some(rf), None), Scope::All)? {
            let r = r?;
            map.insert(r.s, r.o);
        }
    }
    Ok(map)
}

fn follow_canon(map: &HashMap<i64, i64>, mut id: i64) -> i64 {
    let mut steps = 0;
    while let Some(&o) = map.get(&id) {
        id = o;
        steps += 1;
        if steps > map.len() {
            break;
        }
    }
    id
}

fn is_live_at(row: &StmtRow, t: i64) -> bool {
    row.t_add <= t && row.t_ret.is_none_or(|ret| ret > t)
}

/// B9: reports the data subjects the child erased since the fork whose key the
/// parent still holds, and erases them in the parent when `propagate_erasure` is on.
#[allow(clippy::too_many_arguments)]
fn erasure_step(
    tx: &mut TxHandle<'_>,
    child: &dyn ReadStore,
    ctx: &ForkContext,
    opts: &MergeBackOptions,
    target: ReplayTarget,
    node_map: &HashMap<i64, i64>,
    bnode_map: &HashMap<i64, i64>,
    report: &mut MergeBackReport,
    digest_effects: &mut Vec<DigestEffect>,
) -> Result<()> {
    if target != ReplayTarget::MergeBack {
        return Ok(());
    }
    let parent_erased: HashSet<i64> = with_tx_reader(tx, |r| r.erased_subjects_since(0))?
        .into_iter()
        .collect();
    for raw in child.erased_subjects_since(ctx.base_t as i64)? {
        let id = ObjectId::from_raw(raw);
        let subject = decode_store_value(child, id).ok();
        let in_parent = match id.tag()? {
            Tag::Iri => match &subject {
                Some(v) => tx.lookup(v)?,
                None => None,
            },
            Tag::Node => (id.counter().unwrap_or(0) <= ctx.hw[1])
                .then_some(id)
                .or_else(|| node_map.get(&raw).map(|r| ObjectId::from_raw(*r))),
            Tag::BNode => (id.counter().unwrap_or(0) <= ctx.hw[2])
                .then_some(id)
                .or_else(|| bnode_map.get(&raw).map(|r| ObjectId::from_raw(*r))),
            _ => None,
        };
        let Some(parent_id) = in_parent else { continue };
        if parent_erased.contains(&parent_id.raw()) {
            continue;
        }
        let name = subject.unwrap_or(Value::Node(id.counter().unwrap_or(0)));
        if opts.propagate_erasure {
            if tx.erase_subject(parent_id)? {
                digest_effects.push(DigestEffect::Erase(format!("{name:?}"), true));
                report.erasures_propagated.push(name.clone());
                report.erased_in_child.push(name);
            }
        } else {
            digest_effects.push(DigestEffect::Erase(format!("{name:?}"), false));
            report.erased_in_child.push(name);
        }
    }
    Ok(())
}

/// Core shared replay used by both `merge_back` (target = parent) and `rebase`
/// (target = new fork).
///
/// Runs inside `tx` (the target's write transaction, which may be a dry-run
/// transaction for preview). Reads `child` from a single `ReadStore` snapshot.
// @tg: implements:: [[openspec:memory-merge-back#Merge-back applies the child's net change]]
// @tg: implements:: [[openspec:memory-merge-back#Merge-back reads one snapshot of the child]]
// @tg: implements:: [[openspec:memory-merge-back#A fork's own lineage is not merged]]
// @tg: implements:: [[openspec:memory-merge-back#Inherited ids are kept and new ids are mapped]]
// @tg: implements:: [[openspec:memory-merge-back#Content the parent already holds is not duplicated]]
// @tg: implements:: [[openspec:memory-merge-back#Late arrivals are kept but not live]]
// @tg: implements:: [[openspec:memory-merge-back#Parent layers lost to a child retraction are reported]]
// @tg: implements:: [[openspec:memory-merge-back#Corrections on both sides are reported]]
// @tg: implements:: [[openspec:memory-merge-back#A preference resolves conflicts explicitly]]
// @tg: implements:: [[openspec:memory-merge-back#Bookkeeping stays and provenance is recorded]]
// @tg: implements:: [[openspec:memory-merge-back#Merge-back is undoable]]
// @tg: implements:: [[openspec:memory-merge-back#Partial merge-back]]
// @tg: implements:: [[openspec:memory-merge-back#Approval is bound to what was reviewed]]
// @tg: implements:: [[openspec:memory-merge-back#Only a clean preview applies without review]]
// @tg: implements:: [[openspec:memory-merge-back#The policy defines clean]]
// @tg: implements:: [[openspec:memory-merge-back#Corrections are bounded and deletions are reviewed]]
pub fn replay_into_target(
    tx: &mut TxHandle<'_>,
    child: &dyn ReadStore,
    ctx: &ForkContext,
    opts: &MergeBackOptions,
    target: ReplayTarget,
    parent_existing_merge_map: Option<&[MergeMapRow]>,
) -> Result<MergeBackReport> {
    // Expiry check on apply (preview still runs and reports ReviewReasonKind::Expired).
    if let Some(exp) = ctx.expired_at {
        if !opts.allow_expired && !opts.preview && target == ReplayTarget::MergeBack {
            return Err(Error::ForkExpired {
                uuid: ctx.fork_uuid.clone(),
                expired_at: exp,
            });
        }
    }

    let child_last_t = child.meta("last_t")?.unwrap_or(0);
    let existing_cursor = match target {
        ReplayTarget::MergeBack => with_tx_reader(tx, |r| r.merge_cursor(&ctx.fork_uuid))?,
        ReplayTarget::Rebase { .. } => None,
    };
    let c0 = existing_cursor.unwrap_or(ctx.base_t as i64);
    let c1 = match opts.through {
        Some(t) => {
            let ti = t as i64;
            if ti > child_last_t {
                return Err(Error::InvalidTx {
                    t,
                    last: child_last_t.max(0) as u64,
                });
            }
            ti
        }
        None => child_last_t,
    };

    let mut report = MergeBackReport {
        fork: ctx.fork_uuid.clone(),
        from: c0.max(0) as u64,
        through: c1.max(0) as u64,
        ..Default::default()
    };

    // Load pre-existing merge_map rows for this fork (or parent's merge_map during rebase).
    let pre_map_rows: Vec<MergeMapRow> = match parent_existing_merge_map {
        Some(rows) => rows.to_vec(),
        None => with_tx_reader(tx, |r| r.merge_map_for_fork(&ctx.fork_uuid))?,
    };
    let mut stmt_map: HashMap<i64, i64> = HashMap::new();
    let mut node_map: HashMap<i64, i64> = HashMap::new();
    let mut bnode_map: HashMap<i64, i64> = HashMap::new();
    let mut prev_merged_parent_eids: HashSet<i64> = HashSet::new();
    for m in &pre_map_rows {
        match m.kind {
            MapKind::Stmt => {
                stmt_map.insert(m.child_id, m.parent_id);
                prev_merged_parent_eids.insert(m.parent_id);
            }
            MapKind::Node => {
                node_map.insert(m.child_id, m.parent_id);
            }
            MapKind::BNode => {
                bnode_map.insert(m.child_id, m.parent_id);
            }
        }
    }

    // Load child's rebase_map (if child is itself a rebased fork) so we can compose
    // mappings back to earlier forks in merge_map / rebase_map.
    let child_rebase_rows: Vec<RebaseMapRow> = child.rebase_map_all()?;
    let mut reverse_rebase: HashMap<(MapKind, i64), Vec<(String, i64)>> = HashMap::new();
    for r in &child_rebase_rows {
        reverse_rebase
            .entry((r.kind, r.new_id))
            .or_default()
            .push((r.fork.clone(), r.old_id));
    }

    // Load child's merge_source rows (present on rebased forks) so provenance names
    // the original writer.
    let child_sources_all = child.merge_source_all()?;
    let mut child_origin_source: HashMap<i64, Vec<MergeSourceRow>> = HashMap::new();
    for s in child_sources_all {
        if s.op == MergeSourceOp::Insert || s.op == MergeSourceOp::Existing {
            child_origin_source.entry(s.eid).or_default().push(s);
        }
    }

    // Count skipped bookkeeping in child range (c0, c1].
    let child_ids = checkpoint_ids_of(child)?;
    let child_derived_from = lookup_iri_raw(child, vocab::SYS_DERIVED_FROM)?;
    let child_in_graph = lookup_iri_raw(child, vocab::SYS_IN_GRAPH)?;
    let child_supersedes = child_ids.supersedes;

    if c1 > c0 {
        for r in child.added_since(c0)? {
            let r = r?;
            if r.t_add > c1 {
                continue;
            }
            if Some(r.p) == child_ids.tag {
                report.skipped.tags += 1;
            } else if child_ids.is_lineage(r.p) {
                report.skipped.lineage += 1;
            } else if ObjectId::from_raw(r.s).tag().ok() == Some(Tag::Tx)
                && Some(r.p) != child_ids.tag
                && !child_ids.is_lineage(r.p)
            {
                report.skipped.tx_metadata += 1;
            }
        }
    }

    // If child did not advance past c0, compute empty digest and return cleanly.
    if c1 <= c0 {
        report.digest = compute_digest(&report, opts, &[]);
        evaluate_policy(&mut report, ctx, opts, 0, 0, 0, &HashSet::new());
        return Ok(report);
    }

    // B1: Diff child from c0 to c1 (statement mode, excluding bookkeeping & transient).
    let diff = checkpoint::diff(
        child,
        c0 as u64,
        c1 as u64,
        &child_ids,
        &DiffOptions {
            by_content: false,
            include_transient: false,
            include_bookkeeping: false,
            limit: None,
        },
    )?;

    // Build sys:restoredFrom chain map in child.
    let restored_map = restored_map_of(child, child_ids.restored_from)?;

    // Statements restored at or before base_t (checkpoint fork's initial rewind) stand
    // for their inherited original wherever a later child statement refers to them.
    let mut base_canon: HashMap<i64, i64> = HashMap::new();
    for &restored_id in restored_map.keys() {
        if let Some(row) = child.statement(restored_id)? {
            if row.t_add <= ctx.base_t as i64 {
                let orig = follow_canon(&restored_map, restored_id);
                if ObjectId::from_raw(orig).counter().unwrap_or(u64::MAX) <= ctx.hw[0] {
                    base_canon.insert(restored_id, orig);
                }
            }
        }
    }

    let hw_stmt = ctx.hw[0];
    let hw_node = ctx.hw[1];
    let hw_bnode = ctx.hw[2];

    let is_inherited_or_mapped = |raw_eid: i64| -> bool {
        let eff = base_canon.get(&raw_eid).copied().unwrap_or(raw_eid);
        ObjectId::from_raw(eff).counter().unwrap_or(u64::MAX) <= hw_stmt
            || stmt_map.contains_key(&raw_eid)
            || stmt_map.contains_key(&eff)
    };

    // Content-mode cancellation for child restores (B1 / D66):
    // A child-new statement restored from an inherited/mapped statement that is also
    // in `diff.removed` with equal canonical content cancels both!
    let mut removed: Vec<StmtRow> = diff
        .removed
        .into_iter()
        .filter(|r| is_inherited_or_mapped(r.eid))
        .collect();
    let mut added: Vec<StmtRow> = diff
        .added
        .into_iter()
        .filter(|r| !is_inherited_or_mapped(r.eid))
        .collect();

    {
        let content_key = |r: &StmtRow| {
            (
                follow_canon(&restored_map, r.s),
                r.p,
                follow_canon(&restored_map, r.o),
                r.v_from,
                r.v_to,
            )
        };
        type ContentKey = (i64, i64, i64, Option<i64>, Option<i64>);
        let mut rem_by_canon: HashMap<(i64, ContentKey), Vec<usize>> = HashMap::new();
        for (idx, r) in removed.iter().enumerate() {
            let c_eid = follow_canon(&restored_map, r.eid);
            rem_by_canon
                .entry((c_eid, content_key(r)))
                .or_default()
                .push(idx);
        }
        let mut drop_removed: HashSet<usize> = HashSet::new();
        let mut cancelled_added: HashSet<i64> = HashSet::new();
        added.retain(|r| {
            let c_eid = follow_canon(&restored_map, r.eid);
            if c_eid != r.eid {
                if let Some(indices) = rem_by_canon.get_mut(&(c_eid, content_key(r))) {
                    if let Some(idx) = indices.pop() {
                        drop_removed.insert(idx);
                        cancelled_added.insert(r.eid);
                        return false;
                    }
                }
            }
            true
        });
        let mut i = 0;
        removed.retain(|_| {
            let keep = !drop_removed.contains(&i);
            i += 1;
            keep
        });
        // Also cancel any added statement whose s/o referenced a cancelled statement.
        if !cancelled_added.is_empty() {
            let mut changed = true;
            while changed {
                changed = false;
                added.retain(|r| {
                    if cancelled_added.contains(&r.s) || cancelled_added.contains(&r.o) {
                        cancelled_added.insert(r.eid);
                        changed = true;
                        false
                    } else {
                        true
                    }
                });
            }
        }
    }

    // Collapse `sys:supersedes` / `sys:restoredFrom` links whose target is a
    // transient child-created statement (asserted and retracted inside `(c0, c1]`)
    // to the first inherited/mapped/inserted ancestor, or drop them if none exists.
    // Also drop any `added` statement that still refers to a transient child statement.
    {
        let mut child_chain: HashMap<i64, i64> = HashMap::new();
        for pred in [child_supersedes, child_ids.restored_from]
            .into_iter()
            .flatten()
        {
            for r in child.scan(Pattern::new(None, Some(pred), None), Scope::All)? {
                let r = r?;
                if r.t_add <= c1 {
                    child_chain.entry(r.s).or_insert(r.o);
                }
            }
        }
        let added_ids: HashSet<i64> = added.iter().map(|r| r.eid).collect();
        let resolvable = |raw: i64, live_added: &HashSet<i64>| -> bool {
            let oid = ObjectId::from_raw(raw);
            if oid.tag().ok() != Some(Tag::Stmt) {
                return true;
            }
            let eff = base_canon.get(&raw).copied().unwrap_or(raw);
            ObjectId::from_raw(eff).counter().unwrap_or(u64::MAX) <= hw_stmt
                || stmt_map.contains_key(&raw)
                || stmt_map.contains_key(&eff)
                || live_added.contains(&raw)
        };
        let mut rewritten = Vec::with_capacity(added.len());
        for mut r in added {
            if (Some(r.p) == child_supersedes || Some(r.p) == child_ids.restored_from)
                && !resolvable(r.o, &added_ids)
            {
                let mut cur = r.o;
                let mut seen = HashSet::new();
                let mut found = None;
                while seen.insert(cur) {
                    if let Some(&prev) = child_chain.get(&cur) {
                        if resolvable(prev, &added_ids) {
                            found = Some(prev);
                            break;
                        }
                        cur = prev;
                    } else {
                        break;
                    }
                }
                if let Some(anc) = found {
                    r.o = anc;
                } else {
                    continue;
                }
            }
            rewritten.push(r);
        }
        added = rewritten;
        // Fixed-point drop of any added row whose s or o still points at a transient stmt.
        loop {
            let live_ids: HashSet<i64> = added.iter().map(|r| r.eid).collect();
            let before = added.len();
            added.retain(|r| resolvable(r.s, &live_ids) && resolvable(r.o, &live_ids));
            if added.len() == before {
                break;
            }
        }
    }

    // Identify child-new derived statements and their support links (B5).
    let mut supports_by_stmt: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut support_link_eids: HashSet<i64> = HashSet::new();
    if let Some(df) = child_derived_from {
        for r in &added {
            if r.p == df {
                support_link_eids.insert(r.eid);
                supports_by_stmt.entry(r.s).or_default().push(r.o);
            }
        }
    }
    // Remove raw sys:derivedFrom link rows from `added` (derive_merged writes them).
    added.retain(|r| !support_link_eids.contains(&r.eid));

    if opts.derived == DerivedMode::Skip && !supports_by_stmt.is_empty() {
        let mut skipped_set: HashSet<i64> = supports_by_stmt.keys().copied().collect();
        report.skipped.derivations = skipped_set.len();
        let mut changed = true;
        while changed {
            changed = false;
            for r in &added {
                if !skipped_set.contains(&r.eid)
                    && (skipped_set.contains(&r.s) || skipped_set.contains(&r.o))
                {
                    skipped_set.insert(r.eid);
                    changed = true;
                }
            }
        }
        added.retain(|r| !skipped_set.contains(&r.eid));
        supports_by_stmt.clear();
    }

    // Build child graph membership maps (at c1 for added, at c0 for removed) for
    // partial filtering (B12), scope checking (B7), and by_graph summary (B13).
    let mut child_graphs_at_c1: HashMap<i64, Vec<String>> = HashMap::new();
    let mut child_graphs_at_c0: HashMap<i64, Vec<String>> = HashMap::new();
    if let Some(ig) = child_in_graph {
        for r in child.scan(Pattern::new(None, Some(ig), None), Scope::All)? {
            let r = r?;
            if let Some(g_iri) = store_term_iri(child, r.o)? {
                if is_live_at(&r, c1) {
                    child_graphs_at_c1
                        .entry(r.s)
                        .or_default()
                        .push(g_iri.clone());
                }
                if is_live_at(&r, c0) {
                    child_graphs_at_c0.entry(r.s).or_default().push(g_iri);
                }
            }
        }
    }

    // B12: Apply partial filter with referential closure.
    let is_filtered = opts.filter.as_ref().is_some_and(|f| !f.is_empty());
    if let Some(filter) = opts.filter.as_ref().filter(|f| !f.is_empty()) {
        let g_set: HashSet<&str> = filter.graphs.iter().map(String::as_str).collect();
        let p_set: HashSet<&str> = filter.predicates.iter().map(String::as_str).collect();

        let mut selected_added: HashSet<i64> = HashSet::new();
        for r in &added {
            let p_iri = store_term_iri(child, r.p)?.unwrap_or_default();
            // A `sys:inGraph` statement for a selected graph is selected if its
            // target graph is in g_set (and p_set is empty or includes sys:inGraph).
            let is_graph_link = Some(r.p) == child_in_graph;
            let graph_ok = if g_set.is_empty() {
                true
            } else if is_graph_link {
                store_term_iri(child, r.o)?.is_some_and(|g| g_set.contains(g.as_str()))
            } else {
                child_graphs_at_c1
                    .get(&r.eid)
                    .is_some_and(|gs| gs.iter().any(|g| g_set.contains(g.as_str())))
            };
            let pred_ok = if p_set.is_empty() {
                true
            } else if is_graph_link {
                // Keep graph memberships of selected statements below in closure.
                false
            } else {
                p_set.contains(p_iri.as_str())
            };
            if graph_ok && pred_ok {
                selected_added.insert(r.eid);
            }
        }
        // Referential closure: include every child-new statement referenced by a
        // selected statement (via s, o, or supports), plus matching graph links.
        let added_by_eid: HashMap<i64, &StmtRow> = added.iter().map(|r| (r.eid, r)).collect();
        let mut queue: Vec<i64> = selected_added.iter().copied().collect();
        while let Some(eid) = queue.pop() {
            if let Some(row) = added_by_eid.get(&eid) {
                for dep in [row.s, row.o] {
                    if added_by_eid.contains_key(&dep) && selected_added.insert(dep) {
                        queue.push(dep);
                    }
                }
                if let Some(sups) = supports_by_stmt.get(&eid) {
                    for &sup in sups {
                        if added_by_eid.contains_key(&sup) && selected_added.insert(sup) {
                            queue.push(sup);
                        }
                    }
                }
            }
        }
        // Include sys:inGraph memberships for selected statements when compatible with g_set.
        if let Some(ig) = child_in_graph {
            for r in &added {
                if r.p == ig && selected_added.contains(&r.s) {
                    let g_ok = g_set.is_empty()
                        || store_term_iri(child, r.o)?.is_some_and(|g| g_set.contains(g.as_str()));
                    if g_ok {
                        selected_added.insert(r.eid);
                    }
                }
            }
        }
        added.retain(|r| selected_added.contains(&r.eid));

        // Filter inherited retractions by graph (at c0) and predicate.
        let mut keep_rem = Vec::with_capacity(removed.len());
        for r in removed {
            let p_iri = store_term_iri(child, r.p)?.unwrap_or_default();
            let graph_ok = g_set.is_empty()
                || child_graphs_at_c0
                    .get(&r.eid)
                    .is_some_and(|gs| gs.iter().any(|g| g_set.contains(g.as_str())));
            let pred_ok = p_set.is_empty() || p_set.contains(p_iri.as_str());
            if graph_ok && pred_ok {
                keep_rem.push(r);
            }
        }
        removed = keep_rem;
    }

    // Track supersedes pairs from child diff: inherited_old_raw -> child_new_raw
    let mut child_supersedes_old_to_new: HashMap<i64, i64> = HashMap::new();
    let mut child_supersedes_link_for_new: HashMap<i64, i64> = HashMap::new();
    if let Some(sp) = child_supersedes {
        for r in &added {
            if r.p == sp {
                let target_old = base_canon.get(&r.o).copied().unwrap_or(r.o);
                child_supersedes_old_to_new.insert(target_old, r.s);
                child_supersedes_link_for_new.insert(r.s, target_old);
            }
        }
    }

    // Also detect Cardinality corrections in child: an inherited statement retracted
    // with RetKind::Cardinality whose (s, p) gets a replacement in `added`.
    let mut added_sp_set: HashSet<(i64, i64)> = HashSet::new();
    for r in &added {
        added_sp_set.insert((follow_canon(&restored_map, r.s), r.p));
    }

    // If nothing remains to insert or retract, no-op (still advance cursor if unfiltered
    // and not preview? Wait: if child had only transient or reverted work, advancing
    // cursor avoids re-scanning on next merge; if no-op and not preview, commit nothing
    // unless cursor needs advancing — wait: spec says "merge-back twice with no child
    // change in between changes nothing", and "Child revert merges as nothing").
    if added.is_empty() && removed.is_empty() {
        // a child that only erased still has erasures to report or carry over
        let mut effects = Vec::new();
        erasure_step(
            tx,
            child,
            ctx,
            opts,
            target,
            &node_map,
            &bnode_map,
            &mut report,
            &mut effects,
        )?;
        report.digest = compute_digest(&report, opts, &effects);
        if let Some(expected) = opts.expect.as_deref() {
            if expected != report.digest {
                return Err(Error::PreviewStale {
                    expected: expected.to_string(),
                    actual: report.digest,
                });
            }
        }
        evaluate_policy(&mut report, ctx, opts, 0, 0, 0, &HashSet::new());
        return Ok(report);
    }

    // Tag before merge (B8) — only for MergeBack and when parent has committed txs.
    if target == ReplayTarget::MergeBack {
        let prev_t = tx.last_committed();
        if prev_t.0 >= 1 {
            let tag_name = match &opts.tag_before {
                TagBefore::Auto => {
                    let lbl = ctx
                        .label
                        .as_deref()
                        .unwrap_or_else(|| &ctx.fork_uuid[..ctx.fork_uuid.len().min(8)]);
                    Some(format!("merge-back/{lbl}/{}", tx.t().0))
                }
                TagBefore::Named(name) => Some(name.clone()),
                TagBefore::None => None,
            };
            if let Some(name) = tag_name {
                tx.tag(&name, &crate::checkpoint::TxRef::Tx(prev_t.0))?;
                report.tag = Some(name);
            }
        }
    }

    // Track contributing child transactions for source transaction metadata (B6):
    // set of (origin_fork_uuid, origin_child_t).
    let mut contributing_txs: BTreeSet<(String, i64)> = BTreeSet::new();
    let mut digest_effects: Vec<DigestEffect> = Vec::new();
    let mut parent_retracted_count: usize = 0;
    let mut corrections_count: usize = 0;
    let mut parent_cascades_count: usize = 0;
    let mut out_of_scope_eids: HashSet<i64> = HashSet::new();
    let mut divergent_parent_old: HashMap<i64, Vec<Eid>> = HashMap::new();

    // Index child embeddings by child eid for Task 2.12.
    let mut child_embeddings: HashMap<i64, Vec<EmbeddingRow>> = HashMap::new();
    for emb in child.embeddings_all()? {
        child_embeddings.entry(emb.eid).or_default().push(emb);
    }

    let parent_supersedes = tx.lookup(&Value::iri(vocab::SYS_SUPERSEDES))?;
    let merge_t = tx.t().0 as i64;
    let parent_fork_t = match target {
        ReplayTarget::MergeBack => ctx.fork_t as i64,
        ReplayTarget::Rebase { new_fork_t } => new_fork_t as i64,
    };

    // Helper: check policy scope for a statement.
    let policy_ref = opts.policy.as_ref();
    let check_scope = |p_iri: &str, graphs: &[String]| -> bool {
        let Some(pol) = policy_ref else {
            return true;
        };
        let p_ok =
            pol.scope_predicates.is_empty() || pol.scope_predicates.iter().any(|x| x == p_iri);
        let g_ok = pol.scope_graphs.is_empty()
            || graphs
                .iter()
                .any(|g| pol.scope_graphs.iter().any(|sg| sg == g));
        p_ok && g_ok
    };

    // Step 1: Apply retractions of inherited and earlier-merged statements (B3).
    let mut retracted_parent_set: HashSet<i64> = HashSet::new();
    for rem in &removed {
        let eff_child = base_canon.get(&rem.eid).copied().unwrap_or(rem.eid);
        let parent_raw = if ObjectId::from_raw(eff_child).counter().unwrap_or(u64::MAX) <= hw_stmt {
            eff_child
        } else if let Some(&mapped) = stmt_map.get(&rem.eid).or_else(|| stmt_map.get(&eff_child)) {
            mapped
        } else {
            continue;
        };
        let parent_eid = eid_of(parent_raw);
        let kind = rem.kind().unwrap_or(RetKind::Explicit);
        let child_ret_t = rem.t_ret.unwrap_or(c1);
        let child_ret_inst = child.tx_instant(child_ret_t)?.unwrap_or(0);
        let p_iri = store_term_iri(child, rem.p)?.unwrap_or_default();
        let rem_graphs = child_graphs_at_c0
            .get(&rem.eid)
            .cloned()
            .unwrap_or_default();

        if !check_scope(&p_iri, &rem_graphs) && p_iri != vocab::SYS_IN_GRAPH {
            out_of_scope_eids.insert(rem.eid);
        }

        let Some(parent_row) = tx.statement(parent_eid)? else {
            continue;
        };

        if !parent_row.live() {
            report.already_retracted.push(parent_eid);
            digest_effects.push(DigestEffect::AlreadyRetracted(parent_eid));
            // B3: DivergentCorrection if child superseded an inherited stmt that parent
            // retracted after fork_t!
            if child_supersedes_old_to_new.contains_key(&eff_child)
                && parent_row.t_ret.is_some_and(|t| t > parent_fork_t)
            {
                let mut parent_replacements = Vec::new();
                if let Some(sp) = parent_supersedes {
                    for r in tx.live_rows(None, Some(sp), Some(parent_eid.oid()))? {
                        parent_replacements.push(eid_of(r.s));
                    }
                }
                divergent_parent_old.insert(eff_child, parent_replacements);
            }
            continue;
        }

        let s_val = tx.decode(ObjectId::from_raw(parent_row.s))?;
        let o_val = tx.decode(ObjectId::from_raw(parent_row.o))?;
        let set = tx.retract_merged(parent_eid, kind)?;
        if set.is_empty() {
            continue;
        }
        retracted_parent_set.insert(parent_raw);

        // Classify retraction for MergePolicy (D79):
        // Retracting a statement brought by an earlier merge-back of THIS SAME fork
        // does not count as retracting a parent statement.
        let is_own_earlier = prev_merged_parent_eids.contains(&parent_raw);
        if !is_own_earlier {
            let is_correction = match kind {
                RetKind::Supersede => child_supersedes_old_to_new.contains_key(&eff_child),
                RetKind::Cardinality => {
                    added_sp_set.contains(&(follow_canon(&restored_map, rem.s), rem.p))
                }
                _ => false,
            };
            if is_correction {
                corrections_count += 1;
            } else {
                parent_retracted_count += 1;
            }
        }

        report.retracted.push(RetractedStatement {
            eid: parent_eid,
            kind,
            s: s_val,
            p: p_iri.clone(),
            o: o_val,
        });
        *report.by_predicate.entry(p_iri).or_default() += 1;
        for g in &rem_graphs {
            *report.by_graph.entry(g.clone()).or_default() += 1;
        }
        digest_effects.push(DigestEffect::Retract(parent_eid, kind));

        // Classify cascaded dependents: parent statements with t_add > fork_t are
        // `layers_lost`, others are `cascaded`.
        for &dep in &set[1..] {
            retracted_parent_set.insert(dep.oid().raw());
            let dep_row = tx.statement(dep)?;
            let dep_t_add = dep_row.map_or(0, |r| r.t_add);
            let dep_is_own = prev_merged_parent_eids.contains(&dep.oid().raw());
            if dep_t_add > parent_fork_t && !dep_is_own {
                report.layers_lost.push(dep);
                digest_effects.push(DigestEffect::LayerLost(dep));
            } else {
                report.cascaded.push(dep);
                digest_effects.push(DigestEffect::Cascade(dep));
                if !dep_is_own {
                    // Check if child also retracted this dependent (if not, it's a
                    // parent cascade).
                    let child_also = removed.iter().any(|r| {
                        let e = base_canon.get(&r.eid).copied().unwrap_or(r.eid);
                        e == dep.oid().raw()
                    });
                    if !child_also {
                        parent_cascades_count += 1;
                    }
                }
            }
        }

        // Record merge_source for this retraction (MergeBack only).
        if target == ReplayTarget::MergeBack {
            tx.put_merge_source(&MergeSourceRow {
                eid: parent_raw,
                merge_t,
                op: MergeSourceOp::Retract,
                fork: ctx.fork_uuid.clone(),
                child_eid: rem.eid,
                child_t: child_ret_t,
                child_instant: child_ret_inst,
            })?;
            contributing_txs.insert((ctx.fork_uuid.clone(), child_ret_t));
        }
    }

    // Helper: record a mapping (child_id -> target_id) into merge_map or rebase_map,
    // plus composed rows for earlier forks in child's rebase_map!
    let record_mapping =
        |tx: &mut TxHandle<'_>, kind: MapKind, child_id: i64, target_id: i64| -> Result<()> {
            match target {
                ReplayTarget::MergeBack => {
                    tx.put_merge_map(&MergeMapRow {
                        fork: ctx.fork_uuid.clone(),
                        kind,
                        child_id,
                        parent_id: target_id,
                    })?;
                    if let Some(earlier) = reverse_rebase.get(&(kind, child_id)) {
                        for (old_fork, old_id) in earlier {
                            // Ignore duplicate if already mapped from an earlier merge-back.
                            if with_tx_reader(tx, |r| r.merge_map_get(old_fork, kind, *old_id))?
                                .is_none()
                            {
                                tx.put_merge_map(&MergeMapRow {
                                    fork: old_fork.clone(),
                                    kind,
                                    child_id: *old_id,
                                    parent_id: target_id,
                                })?;
                            }
                        }
                    }
                }
                ReplayTarget::Rebase { .. } => {
                    tx.put_rebase_map(&RebaseMapRow {
                        fork: ctx.fork_uuid.clone(),
                        kind,
                        old_id: child_id,
                        new_id: target_id,
                    })?;
                    if let Some(earlier) = reverse_rebase.get(&(kind, child_id)) {
                        for (old_fork, old_id) in earlier {
                            if with_tx_reader(tx, |r| r.rebase_map_get(old_fork, kind, *old_id))?
                                .is_none()
                            {
                                tx.put_rebase_map(&RebaseMapRow {
                                    fork: old_fork.clone(),
                                    kind,
                                    old_id: *old_id,
                                    new_id: target_id,
                                })?;
                            }
                        }
                    }
                }
            }
            Ok(())
        };

    // Helper: map a child ObjectId to a parent ObjectId (allocating new nodes/bnodes on demand).
    let map_term = |tx: &mut TxHandle<'_>,
                    raw: i64,
                    stmt_map: &HashMap<i64, i64>,
                    node_map: &mut HashMap<i64, i64>,
                    bnode_map: &mut HashMap<i64, i64>|
     -> Result<ObjectId> {
        let oid = ObjectId::from_raw(raw);
        match oid.tag()? {
            Tag::Stmt => {
                let eff = base_canon.get(&raw).copied().unwrap_or(raw);
                if ObjectId::from_raw(eff).counter().unwrap_or(u64::MAX) <= hw_stmt {
                    Ok(ObjectId::from_raw(eff))
                } else if let Some(&p) = stmt_map.get(&raw).or_else(|| stmt_map.get(&eff)) {
                    Ok(ObjectId::from_raw(p))
                } else {
                    Err(Error::NotLive(eid_of(raw)))
                }
            }
            Tag::Node => {
                if oid.counter().unwrap_or(u64::MAX) <= hw_node {
                    Ok(oid)
                } else if let Some(&p) = node_map.get(&raw) {
                    Ok(ObjectId::from_raw(p))
                } else {
                    let n = tx.new_node()?;
                    node_map.insert(raw, n.raw());
                    record_mapping(tx, MapKind::Node, raw, n.raw())?;
                    Ok(n)
                }
            }
            Tag::BNode => {
                if oid.counter().unwrap_or(u64::MAX) <= hw_bnode {
                    Ok(oid)
                } else if let Some(&p) = bnode_map.get(&raw) {
                    Ok(ObjectId::from_raw(p))
                } else {
                    let b = tx.new_bnode()?;
                    bnode_map.insert(raw, b.raw());
                    record_mapping(tx, MapKind::BNode, raw, b.raw())?;
                    Ok(b)
                }
            }
            Tag::Tx => {
                let c = oid.counter().unwrap_or(0);
                if c <= ctx.fork_t {
                    Ok(oid)
                } else {
                    tx.encode(Value::iri(source_tx_iri(&ctx.fork_uuid, c as i64)))
                }
            }
            _ => {
                let v = decode_store_value(child, oid)?;
                tx.encode(v)
            }
        }
    };

    // Helper: check if a child statement referent makes this statement a late arrival (D68).
    let check_late_arrival =
        |tx: &mut TxHandle<'_>, child_ref_raw: i64, parent_ref: ObjectId| -> Result<bool> {
            if ObjectId::from_raw(child_ref_raw).tag().ok() != Some(Tag::Stmt) {
                return Ok(false);
            }
            let Some(child_ref_row) = child.statement(child_ref_raw)? else {
                return Ok(false);
            };
            if !is_live_at(&child_ref_row, c1) {
                // Also retracted in child (e.g., sys:supersedes target) -> NOT a late arrival!
                return Ok(false);
            }
            let p_eid = eid_of(parent_ref.raw());
            let p_live = tx.statement(p_eid)?.is_some_and(|r| r.live());
            Ok(!p_live)
        };

    // Helper: write provenance rows for an inserted/existing statement (preserving
    // original author fork/tx/instant when rebased!).
    let record_provenance = |tx: &mut TxHandle<'_>,
                             parent_raw: i64,
                             op: MergeSourceOp,
                             child_row: &StmtRow,
                             contributing: &mut BTreeSet<(String, i64)>|
     -> Result<()> {
        if let Some(orig_rows) = child_origin_source.get(&child_row.eid) {
            for orig in orig_rows {
                tx.put_merge_source(&MergeSourceRow {
                    eid: parent_raw,
                    merge_t,
                    op,
                    fork: orig.fork.clone(),
                    child_eid: orig.child_eid,
                    child_t: orig.child_t,
                    child_instant: orig.child_instant,
                })?;
                contributing.insert((orig.fork.clone(), orig.child_t));
            }
        } else {
            let ct = child_row.t_add;
            let ci = child.tx_instant(ct)?.unwrap_or(0);
            tx.put_merge_source(&MergeSourceRow {
                eid: parent_raw,
                merge_t,
                op,
                fork: ctx.fork_uuid.clone(),
                child_eid: child_row.eid,
                child_t: ct,
                child_instant: ci,
            })?;
            contributing.insert((ctx.fork_uuid.clone(), ct));
        }
        Ok(())
    };

    // Step 2: Insert child-new statements in ascending child eid order (references-first).
    let mut newly_inserted_for_embed: Vec<(i64, Eid)> = Vec::new();
    for add in &added {
        let p_iri = store_term_iri(child, add.p)?.unwrap_or_default();
        let add_graphs = child_graphs_at_c1
            .get(&add.eid)
            .cloned()
            .unwrap_or_default();
        if !check_scope(&p_iri, &add_graphs) && p_iri != vocab::SYS_IN_GRAPH {
            out_of_scope_eids.insert(add.eid);
        }

        // Map subject, predicate, object, and supports (if derived).
        let s_id = match map_term(tx, add.s, &stmt_map, &mut node_map, &mut bnode_map) {
            Ok(id) => id,
            Err(e) if opts.preview => {
                report.failures.push(e.to_string());
                continue;
            }
            Err(e) => return Err(e),
        };
        let p_id = map_term(tx, add.p, &stmt_map, &mut node_map, &mut bnode_map)?;
        let o_id = if ObjectId::from_raw(add.o).tag().ok() == Some(Tag::Sealed) {
            // B9: the child's plaintext, sealed again under the parent's key for the subject
            match decode_store_value(child, ObjectId::from_raw(add.o))? {
                Value::Erased => {
                    report.erased_skipped += 1;
                    continue;
                }
                v => tx.seal_for(s_id, p_id, &v)?,
            }
        } else {
            match map_term(tx, add.o, &stmt_map, &mut node_map, &mut bnode_map) {
                Ok(id) => id,
                Err(e) if opts.preview => {
                    report.failures.push(e.to_string());
                    continue;
                }
                Err(e) => return Err(e),
            }
        };

        let child_supports = supports_by_stmt.get(&add.eid).cloned().unwrap_or_default();
        let mut parent_supports = Vec::with_capacity(child_supports.len());
        let mut late_arrival =
            check_late_arrival(tx, add.s, s_id)? || check_late_arrival(tx, add.o, o_id)?;
        for &sup_raw in &child_supports {
            let sup_id = map_term(tx, sup_raw, &stmt_map, &mut node_map, &mut bnode_map)?;
            if check_late_arrival(tx, sup_raw, sup_id)? {
                late_arrival = true;
            }
            parent_supports.push(eid_of(sup_id.raw()));
        }

        let valid = Valid {
            from: add.v_from,
            to: add.v_to,
        };
        let s_val = tx.decode(s_id)?;
        let o_val = tx.decode(o_id)?;
        let child_eid = eid_of(add.eid);

        // Late arrival (D68): insert and immediately retract as Cascade in same tx.
        if late_arrival {
            let inserted_eid = match tx.insert_merged(s_id, p_id, o_id, valid, false, true) {
                Ok(a) => a.eid(),
                Err(e) if opts.preview => {
                    report.failures.push(e.to_string());
                    continue;
                }
                Err(e) => return Err(e),
            };
            // For derived late arrivals, also write their support links (allow_dead_refs = true).
            if !parent_supports.is_empty() {
                let df = tx.encode(Value::iri(vocab::SYS_DERIVED_FROM))?;
                for &sup in &parent_supports {
                    tx.insert_merged(inserted_eid.oid(), df, sup.oid(), Valid::ALWAYS, true, true)?;
                }
            }
            tx.retract_merged(inserted_eid, RetKind::Cascade)?;
            stmt_map.insert(add.eid, inserted_eid.oid().raw());
            record_mapping(tx, MapKind::Stmt, add.eid, inserted_eid.oid().raw())?;
            record_provenance(
                tx,
                inserted_eid.oid().raw(),
                MergeSourceOp::Insert,
                add,
                &mut contributing_txs,
            )?;
            let ms = MergedStatement {
                child_eid,
                parent_eid: inserted_eid,
                s: s_val.clone(),
                p: p_iri.clone(),
                o: o_val.clone(),
                valid,
            };
            report.inserted.push(ms.clone());
            report.late_arrivals.push(ms);
            report.cascaded.push(inserted_eid);
            *report.by_predicate.entry(p_iri.clone()).or_default() += 1;
            for g in &add_graphs {
                *report.by_graph.entry(g.clone()).or_default() += 1;
            }
            digest_effects.push(DigestEffect::Insert {
                child_eid,
                s: canon_digest_value(child, add.s, &base_canon, hw_stmt, hw_node, hw_bnode)?,
                p: p_iri,
                o: canon_digest_value(child, add.o, &base_canon, hw_stmt, hw_node, hw_bnode)?,
                valid,
                late_arrival: true,
                derived: !parent_supports.is_empty(),
            });
            continue;
        }

        // Existing content check (D83 for plain statements, D70 for derivations).
        if parent_supports.is_empty() {
            let existing_match = tx
                .live_rows(Some(s_id), Some(p_id), Some(o_id))?
                .into_iter()
                .find(|r| {
                    Valid {
                        from: r.v_from,
                        to: r.v_to,
                    }
                    .overlaps(&valid)
                });
            if let Some(ex) = existing_match {
                let parent_eid = eid_of(ex.eid);
                stmt_map.insert(add.eid, ex.eid);
                record_mapping(tx, MapKind::Stmt, add.eid, ex.eid)?;
                record_provenance(
                    tx,
                    ex.eid,
                    MergeSourceOp::Existing,
                    add,
                    &mut contributing_txs,
                )?;
                report.existing.push(MergedStatement {
                    child_eid,
                    parent_eid,
                    s: s_val,
                    p: p_iri.clone(),
                    o: o_val,
                    valid,
                });
                digest_effects.push(DigestEffect::Existing(child_eid, parent_eid));
                continue;
            }
        } else {
            // Check derivation idempotency BEFORE conflict checks!
            let df_id = tx.lookup(&Value::iri(vocab::SYS_DERIVED_FROM))?;
            if let Some(df) = df_id {
                let target_set: BTreeSet<Eid> = parent_supports.iter().copied().collect();
                let mut existing_deriv = None;
                for cand in tx.live_rows(Some(s_id), Some(p_id), Some(o_id))? {
                    let cv = Valid {
                        from: cand.v_from,
                        to: cand.v_to,
                    };
                    if !cv.overlaps(&valid) {
                        continue;
                    }
                    let c_set: BTreeSet<Eid> = tx
                        .live_rows(Some(ObjectId::from_raw(cand.eid)), Some(df), None)?
                        .into_iter()
                        .map(|l| eid_of(l.o))
                        .collect();
                    if c_set == target_set {
                        existing_deriv = Some(cand.eid);
                        break;
                    }
                }
                if let Some(ex_raw) = existing_deriv {
                    let parent_eid = eid_of(ex_raw);
                    stmt_map.insert(add.eid, ex_raw);
                    record_mapping(tx, MapKind::Stmt, add.eid, ex_raw)?;
                    record_provenance(
                        tx,
                        ex_raw,
                        MergeSourceOp::Existing,
                        add,
                        &mut contributing_txs,
                    )?;
                    report.existing.push(MergedStatement {
                        child_eid,
                        parent_eid,
                        s: s_val,
                        p: p_iri.clone(),
                        o: o_val,
                        valid,
                    });
                    digest_effects.push(DigestEffect::Existing(child_eid, parent_eid));
                    continue;
                }
            }
        }

        // B4: Check sys:unique and sys:one conflicts against live parent state.
        let schema = tx.schema(p_id)?;
        let mut prefer_parent_retract = false;

        // 1) sys:unique clash
        if schema.unique {
            let clashes: Vec<StmtRow> = tx
                .live_rows(None, Some(p_id), Some(o_id))?
                .into_iter()
                .filter(|r| r.s != s_id.raw())
                .collect();
            if !clashes.is_empty() {
                let clash_eids: Vec<Eid> = clashes.iter().map(|r| eid_of(r.eid)).collect();
                match opts.on_conflict {
                    OnConflict::KeepBoth => {
                        if !opts.preview {
                            return Err(Error::MergeConflictUnresolved {
                                predicate: p_id,
                                value: o_id,
                                parent_eid: clash_eids[0],
                                child_eid,
                            });
                        }
                        report.conflicts.push(MergeConflict {
                            kind: MergeConflictKind::Unique,
                            predicate: p_iri.clone(),
                            subject: Some(s_val.clone()),
                            parent_eids: clash_eids.clone(),
                            child_eid,
                            mapped_eid: None,
                            inherited_eid: None,
                            resolved: false,
                        });
                        digest_effects.push(DigestEffect::Conflict(
                            MergeConflictKind::Unique,
                            p_iri.clone(),
                            clash_eids,
                            child_eid,
                            false,
                        ));
                        continue;
                    }
                    OnConflict::PreferParent => {
                        prefer_parent_retract = true;
                        report.conflicts.push(MergeConflict {
                            kind: MergeConflictKind::Unique,
                            predicate: p_iri.clone(),
                            subject: Some(s_val.clone()),
                            parent_eids: clash_eids.clone(),
                            child_eid,
                            mapped_eid: None,
                            inherited_eid: None,
                            resolved: true,
                        });
                        digest_effects.push(DigestEffect::Conflict(
                            MergeConflictKind::Unique,
                            p_iri.clone(),
                            clash_eids,
                            child_eid,
                            true,
                        ));
                    }
                    OnConflict::PreferChild => {
                        for &ce in &clash_eids {
                            let set = tx.retract_merged(ce, RetKind::Cardinality)?;
                            for &dep in set.iter().skip(1) {
                                let dt = tx.statement(dep)?.map_or(0, |r| r.t_add);
                                if dt > parent_fork_t {
                                    report.layers_lost.push(dep);
                                    digest_effects.push(DigestEffect::LayerLost(dep));
                                } else {
                                    report.cascaded.push(dep);
                                    digest_effects.push(DigestEffect::Cascade(dep));
                                }
                            }
                        }
                        report.conflicts.push(MergeConflict {
                            kind: MergeConflictKind::Unique,
                            predicate: p_iri.clone(),
                            subject: Some(s_val.clone()),
                            parent_eids: clash_eids.clone(),
                            child_eid,
                            mapped_eid: None,
                            inherited_eid: None,
                            resolved: true,
                        });
                        digest_effects.push(DigestEffect::Conflict(
                            MergeConflictKind::Unique,
                            p_iri.clone(),
                            clash_eids,
                            child_eid,
                            true,
                        ));
                    }
                }
            }
        }

        // 2) sys:one conflict
        let mut card_conflict_idx: Option<usize> = None;
        if schema.one && !prefer_parent_retract {
            let overlapping: Vec<Eid> = tx
                .live_rows(Some(s_id), Some(p_id), None)?
                .into_iter()
                .filter(|r| {
                    r.o != o_id.raw()
                        && Valid {
                            from: r.v_from,
                            to: r.v_to,
                        }
                        .overlaps(&valid)
                })
                .map(|r| eid_of(r.eid))
                .collect();
            if !overlapping.is_empty() {
                let resolved = opts.on_conflict != OnConflict::KeepBoth;
                match opts.on_conflict {
                    OnConflict::KeepBoth => {}
                    OnConflict::PreferParent => {
                        prefer_parent_retract = true;
                    }
                    OnConflict::PreferChild => {
                        for &oe in &overlapping {
                            let set = tx.retract_merged(oe, RetKind::Cardinality)?;
                            for &dep in set.iter().skip(1) {
                                let dt = tx.statement(dep)?.map_or(0, |r| r.t_add);
                                if dt > parent_fork_t {
                                    report.layers_lost.push(dep);
                                    digest_effects.push(DigestEffect::LayerLost(dep));
                                } else {
                                    report.cascaded.push(dep);
                                    digest_effects.push(DigestEffect::Cascade(dep));
                                }
                            }
                        }
                    }
                }
                card_conflict_idx = Some(report.conflicts.len());
                report.conflicts.push(MergeConflict {
                    kind: MergeConflictKind::CardinalityOne,
                    predicate: p_iri.clone(),
                    subject: Some(s_val.clone()),
                    parent_eids: overlapping.clone(),
                    child_eid,
                    mapped_eid: None,
                    inherited_eid: None,
                    resolved,
                });
                digest_effects.push(DigestEffect::Conflict(
                    MergeConflictKind::CardinalityOne,
                    p_iri.clone(),
                    overlapping,
                    child_eid,
                    resolved,
                ));
            }
        }

        // Insert statement (or derivation) without cardinality replacement!
        let inserted = if parent_supports.is_empty() {
            tx.insert_merged(s_id, p_id, o_id, valid, false, false)
        } else {
            tx.derive_merged(s_id, p_id, o_id, valid, &parent_supports)
        };
        let parent_eid = match inserted {
            Ok(Asserted::New(e)) => e,
            Ok(Asserted::Existing(e)) => {
                stmt_map.insert(add.eid, e.oid().raw());
                record_mapping(tx, MapKind::Stmt, add.eid, e.oid().raw())?;
                record_provenance(
                    tx,
                    e.oid().raw(),
                    MergeSourceOp::Existing,
                    add,
                    &mut contributing_txs,
                )?;
                report.existing.push(MergedStatement {
                    child_eid,
                    parent_eid: e,
                    s: s_val,
                    p: p_iri.clone(),
                    o: o_val,
                    valid,
                });
                digest_effects.push(DigestEffect::Existing(child_eid, e));
                continue;
            }
            Err(e) if opts.preview => {
                report.failures.push(e.to_string());
                continue;
            }
            Err(e) => return Err(e),
        };

        if prefer_parent_retract {
            tx.retract_merged(parent_eid, RetKind::Cardinality)?;
        }
        if let Some(ci) = card_conflict_idx {
            report.conflicts[ci].mapped_eid = Some(parent_eid);
        }

        stmt_map.insert(add.eid, parent_eid.oid().raw());
        record_mapping(tx, MapKind::Stmt, add.eid, parent_eid.oid().raw())?;
        record_provenance(
            tx,
            parent_eid.oid().raw(),
            MergeSourceOp::Insert,
            add,
            &mut contributing_txs,
        )?;
        newly_inserted_for_embed.push((add.eid, parent_eid));

        // B3: Report DivergentCorrection if this statement superseded an inherited stmt
        // that the parent also retracted after fork_t.
        if let Some(&old_raw) = child_supersedes_link_for_new.get(&add.eid) {
            if let Some(parent_repls) = divergent_parent_old.get(&old_raw) {
                let inh_eid = eid_of(old_raw);
                report.conflicts.push(MergeConflict {
                    kind: MergeConflictKind::DivergentCorrection,
                    predicate: p_iri.clone(),
                    subject: Some(s_val.clone()),
                    parent_eids: parent_repls.clone(),
                    child_eid,
                    mapped_eid: Some(parent_eid),
                    inherited_eid: Some(inh_eid),
                    resolved: false,
                });
                digest_effects.push(DigestEffect::Conflict(
                    MergeConflictKind::DivergentCorrection,
                    p_iri.clone(),
                    parent_repls.clone(),
                    child_eid,
                    false,
                ));
            }
        }

        report.inserted.push(MergedStatement {
            child_eid,
            parent_eid,
            s: s_val,
            p: p_iri.clone(),
            o: o_val,
            valid,
        });
        *report.by_predicate.entry(p_iri.clone()).or_default() += 1;
        for g in &add_graphs {
            *report.by_graph.entry(g.clone()).or_default() += 1;
        }
        digest_effects.push(DigestEffect::Insert {
            child_eid,
            s: canon_digest_value(child, add.s, &base_canon, hw_stmt, hw_node, hw_bnode)?,
            p: p_iri,
            o: canon_digest_value(child, add.o, &base_canon, hw_stmt, hw_node, hw_bnode)?,
            valid,
            late_arrival: false,
            derived: !parent_supports.is_empty(),
        });
    }

    // Step 3 (Task 2.13): Copy embeddings for newly inserted statements whose model
    // exists in the target; list statements lacking an embedding for any defined
    // target model in `unembedded`.
    let mut parent_models: Vec<String> = Vec::new();
    if let Some(dim_pred) = tx.lookup(&Value::iri(vocab::SYS_DIMENSIONS))? {
        for r in tx.live_rows(None, Some(dim_pred), None)? {
            if let Ok(Value::Iri(m_iri)) = tx.decode(ObjectId::from_raw(r.s)) {
                if !parent_models.contains(&m_iri) {
                    parent_models.push(m_iri);
                }
            }
        }
    }
    parent_models.sort();
    for (child_eid_raw, parent_eid) in newly_inserted_for_embed {
        let mut embedded_models: HashSet<String> = HashSet::new();
        if let Some(embs) = child_embeddings.get(&child_eid_raw) {
            for emb in embs {
                let Some(model_iri) = store_term_iri(child, emb.model)? else {
                    continue;
                };
                let Some(def) = tx.embedding_model(Value::iri(model_iri.clone()))? else {
                    continue;
                };
                if let Some(vec) =
                    vector::decode_vector(&emb.vec, def.encoding, def.dimensions as usize)
                {
                    let _ = tx.set_embedding(parent_eid, Value::iri(model_iri.clone()), &vec)?;
                    embedded_models.insert(model_iri);
                }
            }
        }
        for model_iri in &parent_models {
            if !embedded_models.contains(model_iri) {
                report.unembedded.push((parent_eid, model_iri.clone()));
            }
        }
    }

    // Step 3b (B9): subjects the child erased that the parent still holds a key for.
    erasure_step(
        tx,
        child,
        ctx,
        opts,
        target,
        &node_map,
        &bnode_map,
        &mut report,
        &mut digest_effects,
    )?;

    // Step 4 (B6): Write source transaction metadata statements idempotently onto
    // `<urn:tiramemsu:fork:UUID/tx/N>`!
    write_source_tx_metadata(tx, child, &ctx.fork_uuid, &contributing_txs, &child_ids)?;

    // Step 5 (B6 + B10): Record sys:mergedBack, sys:mergeApproval, clear pending
    // sys:mergeRequested, and advance merge_cursor (when unfiltered).
    if target == ReplayTarget::MergeBack {
        let f_iri = fork_iri(&ctx.fork_uuid);
        tx.write_engine(
            Value::iri(f_iri.clone()),
            Value::iri(vocab::SYS_MERGED_BACK),
            tx.t().oid(),
            Valid::ALWAYS,
        )?;
        let approval = opts
            .approval
            .clone()
            .unwrap_or_else(|| "reviewed".to_string());
        tx.write_engine(
            tx.t().oid(),
            Value::iri(vocab::SYS_MERGE_APPROVAL),
            Value::str(&approval),
            Valid::ALWAYS,
        )?;
        report.approval = Some(approval);

        // Retract any pending sys:mergeRequested for this fork.
        if let (Some(f_id), Some(req_p)) = (
            tx.lookup(&Value::iri(&f_iri))?,
            tx.lookup(&Value::iri(vocab::SYS_MERGE_REQUESTED))?,
        ) {
            for r in tx.live_rows(Some(f_id), Some(req_p), None)? {
                tx.retract_merged(eid_of(r.eid), RetKind::Explicit)?;
            }
        }
        if !is_filtered {
            tx.set_merge_cursor(&ctx.fork_uuid, c1)?;
        }
    }

    // Step 6 (B7, D78, D79): Compute canonical SHA-256 digest & evaluate MergePolicy.
    report.digest = compute_digest(&report, opts, &digest_effects);
    evaluate_policy(
        &mut report,
        ctx,
        opts,
        parent_retracted_count,
        corrections_count,
        parent_cascades_count,
        &out_of_scope_eids,
    );

    if let Some(expected) = opts.expect.as_deref() {
        if expected != report.digest && !opts.preview {
            return Err(Error::PreviewStale {
                expected: expected.to_string(),
                actual: report.digest,
            });
        }
    }

    if !opts.preview {
        report.merge_t = Some(tx.t().0);
        report.applied = true;
    }

    Ok(report)
}

/// Copies metadata statements of each contributing child transaction onto
/// `<urn:tiramemsu:fork:UUID/tx/N>` idempotently.
fn write_source_tx_metadata(
    tx: &mut TxHandle<'_>,
    child: &dyn ReadStore,
    child_fork_uuid: &str,
    contributing_txs: &BTreeSet<(String, i64)>,
    child_ids: &CheckpointIds,
) -> Result<()> {
    let reverted_to = lookup_iri_raw(child, vocab::SYS_REVERTED_TO)?;
    for (src_fork, src_t) in contributing_txs {
        let stx_iri = source_tx_iri(src_fork, *src_t);
        let meta_rows: Vec<StmtRow> = if src_fork == child_fork_uuid {
            let child_tx_oid = TxId(*src_t as u64).oid().raw();
            child.scan_eid(Pattern::new(Some(child_tx_oid), None, None), Scope::Live)?
        } else {
            // Rebased statement: read its source transaction metadata from child's
            // `<urn:tiramemsu:fork:src_fork/tx/src_t>` subject.
            match lookup_iri_raw(child, &stx_iri)? {
                Some(subj) => child.scan_eid(Pattern::new(Some(subj), None, None), Scope::Live)?,
                None => Vec::new(),
            }
        };
        let stx_id = tx.encode(Value::iri(stx_iri))?;
        for m in meta_rows {
            if Some(m.p) == child_ids.tag || Some(m.p) == reverted_to || child_ids.is_lineage(m.p) {
                continue;
            }
            let p_val = decode_store_value(child, ObjectId::from_raw(m.p))?;
            let o_val = decode_store_value(child, ObjectId::from_raw(m.o))?;
            let p_id = tx.encode(p_val)?;
            let o_id = tx.encode(o_val)?;
            if tx
                .live_rows(Some(stx_id), Some(p_id), Some(o_id))?
                .is_empty()
            {
                tx.write_engine(stx_id, p_id, o_id, Valid::ALWAYS)?;
            }
        }
    }
    Ok(())
}

/// Evaluates `MergePolicy` against the computed report and populates
/// `review_reasons`, `clean`, and `needs_review`.
pub fn evaluate_policy(
    report: &mut MergeBackReport,
    ctx: &ForkContext,
    opts: &MergeBackOptions,
    parent_retracted_count: usize,
    corrections_count: usize,
    parent_cascades_count: usize,
    out_of_scope: &HashSet<i64>,
) {
    let default_policy = MergePolicy::default();
    let policy = opts.policy.as_ref().unwrap_or(&default_policy);
    let mut reasons = Vec::new();

    if !report.conflicts.is_empty() {
        reasons.push(ReviewReason {
            kind: ReviewReasonKind::Conflict,
            count: report.conflicts.len(),
        });
    }
    if !report.failures.is_empty() {
        reasons.push(ReviewReason {
            kind: ReviewReasonKind::CheckFailure,
            count: report.failures.len(),
        });
    }
    let excess_corrections = corrections_count.saturating_sub(policy.max_corrections);
    let retracts_parent = parent_retracted_count + excess_corrections;
    if retracts_parent > 0 {
        reasons.push(ReviewReason {
            kind: ReviewReasonKind::RetractsParent,
            count: retracts_parent,
        });
    }
    if parent_cascades_count > 0 {
        reasons.push(ReviewReason {
            kind: ReviewReasonKind::CascadesIntoParent,
            count: parent_cascades_count,
        });
    }
    if !report.layers_lost.is_empty() {
        reasons.push(ReviewReason {
            kind: ReviewReasonKind::LayersLost,
            count: report.layers_lost.len(),
        });
    }
    if !out_of_scope.is_empty() {
        reasons.push(ReviewReason {
            kind: ReviewReasonKind::OutOfScope,
            count: out_of_scope.len(),
        });
    }
    let total_changes = report.inserted.len() + report.retracted.len() + report.cascaded.len();
    if total_changes > policy.max_changes {
        reasons.push(ReviewReason {
            kind: ReviewReasonKind::TooLarge,
            count: total_changes,
        });
    }
    if let Some(max_b) = policy.max_behind {
        if ctx.parent_behind > max_b {
            reasons.push(ReviewReason {
                kind: ReviewReasonKind::Stale,
                count: ctx.parent_behind as usize,
            });
        }
    }
    if ctx.expired_at.is_some() && !opts.allow_expired {
        reasons.push(ReviewReason {
            kind: ReviewReasonKind::Expired,
            count: 1,
        });
    }

    report.clean = reasons.is_empty();
    report.review_reasons = reasons;
}

/// Canonical digest effect item (never includes minted parent eids).
enum DigestEffect {
    /// A subject the child erased, and whether this merge erases it in the parent.
    Erase(String, bool),
    Retract(Eid, RetKind),
    AlreadyRetracted(Eid),
    Cascade(Eid),
    LayerLost(Eid),
    Insert {
        child_eid: Eid,
        s: String,
        p: String,
        o: String,
        valid: Valid,
        late_arrival: bool,
        derived: bool,
    },
    Existing(Eid, Eid),
    Conflict(MergeConflictKind, String, Vec<Eid>, Eid, bool),
}

fn canon_digest_value(
    child: &dyn ReadStore,
    raw: i64,
    base_canon: &HashMap<i64, i64>,
    hw_stmt: u64,
    hw_node: u64,
    hw_bnode: u64,
) -> Result<String> {
    let oid = ObjectId::from_raw(raw);
    match oid.tag()? {
        Tag::Stmt => {
            let eff = base_canon.get(&raw).copied().unwrap_or(raw);
            let c = ObjectId::from_raw(eff).counter().unwrap_or(0);
            if c <= hw_stmt {
                Ok(format!("inh_stmt:{c}"))
            } else {
                Ok(format!("child_stmt:{c}"))
            }
        }
        Tag::Node => {
            let c = oid.counter().unwrap_or(0);
            if c <= hw_node {
                Ok(format!("inh_node:{c}"))
            } else {
                Ok(format!("child_node:{c}"))
            }
        }
        Tag::BNode => {
            let c = oid.counter().unwrap_or(0);
            if c <= hw_bnode {
                Ok(format!("inh_bnode:{c}"))
            } else {
                Ok(format!("child_bnode:{c}"))
            }
        }
        _ => Ok(format!("{:?}", decode_store_value(child, oid)?)),
    }
}

fn compute_digest(
    report: &MergeBackReport,
    opts: &MergeBackOptions,
    effects: &[DigestEffect],
) -> String {
    let mut h = Sha256::new();
    h.update_str("tiramemsu-merge-back-digest/1");
    h.update_str(&report.fork);
    h.update_u64(report.from);
    h.update_u64(report.through);
    h.update_str(opts.on_conflict.as_str());
    h.update_str(opts.derived.as_str());
    if let Some(f) = &opts.filter {
        h.update_u8(1);
        let mut gs = f.graphs.clone();
        gs.sort();
        h.update_u64(gs.len() as u64);
        for g in &gs {
            h.update_str(g);
        }
        let mut ps = f.predicates.clone();
        ps.sort();
        h.update_u64(ps.len() as u64);
        for p in &ps {
            h.update_str(p);
        }
    } else {
        h.update_u8(0);
    }
    h.update_u64(effects.len() as u64);
    for eff in effects {
        match eff {
            DigestEffect::Erase(subject, propagated) => {
                h.update_u8(8);
                h.update_str(subject);
                h.update_u8(*propagated as u8);
            }
            DigestEffect::Retract(eid, kind) => {
                h.update_u8(1);
                h.update_i64(eid.oid().raw());
                h.update_i64(*kind as i64);
            }
            DigestEffect::AlreadyRetracted(eid) => {
                h.update_u8(2);
                h.update_i64(eid.oid().raw());
            }
            DigestEffect::Cascade(eid) => {
                h.update_u8(3);
                h.update_i64(eid.oid().raw());
            }
            DigestEffect::LayerLost(eid) => {
                h.update_u8(4);
                h.update_i64(eid.oid().raw());
            }
            DigestEffect::Insert {
                child_eid,
                s,
                p,
                o,
                valid,
                late_arrival,
                derived,
            } => {
                h.update_u8(5);
                h.update_i64(child_eid.oid().raw());
                h.update_str(s);
                h.update_str(p);
                h.update_str(o);
                h.update_u8(valid.from.is_some() as u8);
                h.update_i64(valid.from.unwrap_or(0));
                h.update_u8(valid.to.is_some() as u8);
                h.update_i64(valid.to.unwrap_or(0));
                h.update_u8(*late_arrival as u8);
                h.update_u8(*derived as u8);
            }
            DigestEffect::Existing(child_eid, parent_eid) => {
                h.update_u8(6);
                h.update_i64(child_eid.oid().raw());
                h.update_i64(parent_eid.oid().raw());
            }
            DigestEffect::Conflict(kind, pred, parent_eids, child_eid, resolved) => {
                h.update_u8(7);
                h.update_str(kind.as_str());
                h.update_str(pred);
                h.update_u64(parent_eids.len() as u64);
                for pe in parent_eids {
                    h.update_i64(pe.oid().raw());
                }
                h.update_i64(child_eid.oid().raw());
                h.update_u8(*resolved as u8);
            }
        }
    }
    h.update_u64(report.failures.len() as u64);
    for f in &report.failures {
        h.update_str(f);
    }
    h.finalize_hex()
}

/// Runs `f` on `tx`'s state through `&dyn ReadStore`, on either backend.
pub fn with_tx_reader<R>(
    tx: &mut TxHandle<'_>,
    f: impl FnOnce(&dyn ReadStore) -> Result<R>,
) -> Result<R> {
    let mut f = Some(f);
    if let Some(r) = tx.read_store(|s| (f.take().expect("once"))(s)) {
        return r;
    }
    let f = f.take().expect("not run on store path");
    tx.read_with(|e| f(&crate::sqlstore::SqlStore::new(e)))
}

/// Recomputes a `MergeBackReport` digest after commit-time constraint failures
/// (Datalog/ELPI) were added during preview.
pub fn recompute_digest_with_failures(base_digest: &str, failures: &[String]) -> String {
    if failures.is_empty() {
        return base_digest.to_string();
    }
    let mut h = Sha256::new();
    h.update_str("tiramemsu-merge-back-failures/1");
    h.update_str(base_digest);
    h.update_u64(failures.len() as u64);
    for f in failures {
        h.update_str(f);
    }
    h.finalize_hex()
}

/// Undoes one merge-back transaction `(fork, merge_t)` (B11, D85).
///
/// - Retracts every still-live statement inserted by `(fork, merge_t)` with
///   `RetKind::Explicit` (cascading later dependents).
/// - Restores every statement retracted by `merge_t` (whose `t_add < merge_t`),
///   with a fresh eid and `sys:restoredFrom`, skipping any whose referent is not
///   live or that a check refuses (recording them in `not_restored`).
/// - Records `(<fork> sys:mergeUndone tx:<merge_t>)`.
/// - Leaves `merge_map` untouched so undone statements stay undone.
// @tg: implements:: [[openspec:memory-merge-back#One merge-back can be undone]]
// @tg: implements:: [[openspec:memory-merge-back#An undone merge-back stays undone]]
pub fn undo_merge_back_in_tx(
    tx: &mut TxHandle<'_>,
    fork: &str,
    merge_t: u64,
    preview: bool,
) -> Result<UndoMergeReport> {
    let mut report = UndoMergeReport {
        fork: fork.to_string(),
        merge_t,
        ..Default::default()
    };

    let merge_ti = merge_t as i64;
    let sources = with_tx_reader(tx, |r| r.merge_source_for_tx(fork, merge_ti))?;
    let mut inserted_eids: Vec<Eid> = sources
        .iter()
        .filter(|s| s.op == MergeSourceOp::Insert)
        .map(|s| eid_of(s.eid))
        .collect();
    inserted_eids.sort();
    inserted_eids.dedup();
    let inserted_set: HashSet<Eid> = inserted_eids.iter().copied().collect();

    // Collect every non-bookkeeping statement that `merge_t` retracted (with t_add < merge_t).
    let ids = with_tx_reader(tx, checkpoint_ids_of)?;
    let mut to_restore: Vec<StmtRow> = with_tx_reader(tx, |r| {
        let mut out = Vec::new();
        for row in r.retracted_since(merge_ti.saturating_sub(1))? {
            let row = row?;
            if row.t_ret == Some(merge_ti) && row.t_add < merge_ti {
                // Skip bookkeeping (tags, lineage, restoredFrom, etc.).
                if ObjectId::from_raw(row.s).tag().ok() == Some(Tag::Tx)
                    || Some(row.p) == ids.restored_from
                    || ids.is_lineage(row.p)
                {
                    continue;
                }
                if store_term_iri(r, row.s)?.is_some_and(|s| s.starts_with(vocab::FORK_IRI_PREFIX))
                {
                    continue;
                }
                out.push(row);
            }
        }
        out.sort_by_key(|row| row.eid);
        Ok(out)
    })?;

    // 1) Retract every still-live statement inserted by `merge_t`.
    let mut retracted_by_undo: HashSet<Eid> = HashSet::new();
    for eid in inserted_eids {
        if retracted_by_undo.contains(&eid) {
            continue;
        }
        let set = tx.retract_merged(eid, RetKind::Explicit)?;
        if set.is_empty() {
            continue;
        }
        retracted_by_undo.insert(set[0]);
        report.retracted.push(set[0]);
        for &dep in &set[1..] {
            retracted_by_undo.insert(dep);
            if !inserted_set.contains(&dep) {
                report.cascaded.push(dep);
            } else {
                report.retracted.push(dep);
            }
        }
    }

    // 2) Restore statements that `merge_t` retracted, in ascending eid order
    // (references-first), remapping references to earlier restored statements.
    let mut restore_map: HashMap<i64, i64> = HashMap::new();
    let derived_from = tx.lookup(&Value::iri(vocab::SYS_DERIVED_FROM))?;
    let mut support_links_to_restore: Vec<StmtRow> = Vec::new();
    if let Some(df) = derived_from {
        let mut regular = Vec::with_capacity(to_restore.len());
        for r in to_restore {
            if r.p == df.raw() {
                support_links_to_restore.push(r);
            } else {
                regular.push(r);
            }
        }
        to_restore = regular;
    }

    for row in to_restore {
        let orig_eid = eid_of(row.eid);
        let s_raw = restore_map.get(&row.s).copied().unwrap_or(row.s);
        let o_raw = restore_map.get(&row.o).copied().unwrap_or(row.o);
        let s = ObjectId::from_raw(s_raw);
        let p = ObjectId::from_raw(row.p);
        let o = ObjectId::from_raw(o_raw);
        let valid = Valid {
            from: row.v_from,
            to: row.v_to,
        };
        // Check referents are live (except lineage predicates like sys:supersedes).
        let mut dead_ref = None;
        let is_sup = ids.supersedes == Some(row.p);
        if !is_sup {
            for pos in [s, o] {
                if let Some(ref_eid) = Eid::from_oid(pos) {
                    if !tx.statement(ref_eid)?.is_some_and(|r| r.live()) {
                        dead_ref = Some(ref_eid);
                        break;
                    }
                }
            }
        }
        if let Some(dead) = dead_ref {
            report
                .not_restored
                .push((orig_eid, format!("referent {dead} is not live")));
            continue;
        }
        // Check sys:unique constraint before restoring.
        let schema = tx.schema(p)?;
        if schema.unique {
            let clash = tx
                .live_rows(None, Some(p), Some(o))?
                .into_iter()
                .any(|r| r.s != s.raw());
            if clash {
                report.not_restored.push((
                    orig_eid,
                    "unique value is now held by another subject".into(),
                ));
                continue;
            }
        }
        match tx.insert_merged(s, p, o, valid, false, is_sup) {
            Ok(Asserted::New(new_eid)) | Ok(Asserted::Existing(new_eid)) => {
                tx.write_engine(
                    new_eid.oid(),
                    Value::iri(vocab::SYS_RESTORED_FROM),
                    orig_eid.oid(),
                    Valid::ALWAYS,
                )?;
                restore_map.insert(row.eid, new_eid.oid().raw());
                report.restored.push((orig_eid, new_eid));
            }
            Err(e) => {
                report.not_restored.push((orig_eid, e.to_string()));
            }
        }
    }
    // Restore any sys:derivedFrom links whose both endpoints are live.
    for link in support_links_to_restore {
        let s_raw = restore_map.get(&link.s).copied().unwrap_or(link.s);
        let o_raw = restore_map.get(&link.o).copied().unwrap_or(link.o);
        let s_ok = tx.statement(eid_of(s_raw))?.is_some_and(|r| r.live());
        let o_ok = tx.statement(eid_of(o_raw))?.is_some_and(|r| r.live());
        if s_ok && o_ok {
            let _ = tx.write_engine(
                ObjectId::from_raw(s_raw),
                ObjectId::from_raw(link.p),
                ObjectId::from_raw(o_raw),
                Valid::ALWAYS,
            );
        }
    }

    // 3) Record sys:mergeUndone on the fork.
    tx.write_engine(
        Value::iri(fork_iri(fork)),
        Value::iri(vocab::SYS_MERGE_UNDONE),
        TxId(merge_t).oid(),
        Valid::ALWAYS,
    )?;

    if !preview {
        report.undo_t = Some(tx.t().0);
    }
    Ok(report)
}

/// Follows `sys:supersedes` and `sys:restoredFrom` chains backward from `eid`
/// until finding a statement that has `merge_source` rows (B6).
pub fn merge_sources_following_lineage(
    store: &dyn ReadStore,
    eid: Eid,
) -> Result<Vec<MergeSourceRow>> {
    let mut cur = eid.oid().raw();
    let mut visited = HashSet::new();
    let sup = lookup_iri_raw(store, vocab::SYS_SUPERSEDES)?;
    let rf = lookup_iri_raw(store, vocab::SYS_RESTORED_FROM)?;
    while visited.insert(cur) {
        let rows = store.merge_source_for_eid(cur)?;
        if !rows.is_empty() {
            return Ok(rows);
        }
        // Follow sys:supersedes or sys:restoredFrom backward.
        let mut next = None;
        for pred in [sup, rf].into_iter().flatten() {
            let links = store.scan_eid(Pattern::new(Some(cur), Some(pred), None), Scope::All)?;
            if let Some(l) = links.first() {
                next = Some(l.o);
                break;
            }
        }
        match next {
            Some(n) => cur = n,
            None => break,
        }
    }
    Ok(Vec::new())
}

/// Resolves a skolem IRI (`urn:tiramemsu:stmt:N`, `node:N`, `bnode:N`) created
/// in `fork` to its mapped parent `ObjectId` through `merge_map` (B2).
// @tg: implements:: [[openspec:memory-merge-back#Child ids resolve in the parent]]
pub fn resolve_merged_iri(
    store: &dyn ReadStore,
    fork: &str,
    iri: &str,
) -> Result<Option<ObjectId>> {
    let Some(val) = codec::parse_skolem(iri) else {
        return Ok(None);
    };
    let (kind, child_oid) = match val {
        Value::Stmt(e) => (MapKind::Stmt, e.oid()),
        Value::Node(n) => (MapKind::Node, ObjectId::from_unsigned(Tag::Node, n)),
        Value::BNode(n) => (MapKind::BNode, ObjectId::from_unsigned(Tag::BNode, n)),
        _ => return Ok(None),
    };
    if let Some(parent_raw) = store.merge_map_get(fork, kind, child_oid.raw())? {
        return Ok(Some(ObjectId::from_raw(parent_raw)));
    }
    Ok(None)
}

/// Resolves a skolem IRI created in `old_fork` to its rebased `ObjectId`
/// through `rebase_map` (R4).
pub fn resolve_rebased_iri(
    store: &dyn ReadStore,
    old_fork: &str,
    iri: &str,
) -> Result<Option<ObjectId>> {
    let Some(val) = codec::parse_skolem(iri) else {
        return Ok(None);
    };
    let (kind, old_oid) = match val {
        Value::Stmt(e) => (MapKind::Stmt, e.oid()),
        Value::Node(n) => (MapKind::Node, ObjectId::from_unsigned(Tag::Node, n)),
        Value::BNode(n) => (MapKind::BNode, ObjectId::from_unsigned(Tag::BNode, n)),
        _ => return Ok(None),
    };
    if let Some(new_raw) = store.rebase_map_get(old_fork, kind, old_oid.raw())? {
        return Ok(Some(ObjectId::from_raw(new_raw)));
    }
    if let Some(parent_raw) = store.merge_map_get(old_fork, kind, old_oid.raw())? {
        return Ok(Some(ObjectId::from_raw(parent_raw)));
    }
    Ok(None)
}

/// Extracts `(authors, sources)` from the source transactions of `eid` (B6).
/// Used to enrich conflict and recall evidence so original fork authors appear.
pub fn merge_source_authors_and_sources(
    store: &dyn ReadStore,
    eid: Eid,
) -> Result<(Vec<Value>, Vec<Value>)> {
    let rows = merge_sources_following_lineage(store, eid)?;
    if rows.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let author_p = lookup_iri_raw(store, vocab::SYS_AUTHOR)?;
    let source_p = lookup_iri_raw(store, vocab::SYS_SOURCE)?;
    let mut authors = Vec::new();
    let mut sources = Vec::new();
    let mut seen_stx = HashSet::new();
    for r in rows {
        if r.op == MergeSourceOp::Retract {
            continue;
        }
        let stx = source_tx_iri(&r.fork, r.child_t);
        if !seen_stx.insert(stx.clone()) {
            continue;
        }
        let Some(stx_id) = lookup_iri_raw(store, &stx)? else {
            continue;
        };
        if let Some(ap) = author_p {
            for m in store.scan_eid(Pattern::new(Some(stx_id), Some(ap), None), Scope::Live)? {
                let v = decode_store_value(store, ObjectId::from_raw(m.o))?;
                if !authors.contains(&v) {
                    authors.push(v);
                }
            }
        }
        if let Some(sp) = source_p {
            for m in store.scan_eid(Pattern::new(Some(stx_id), Some(sp), None), Scope::Live)? {
                let v = decode_store_value(store, ObjectId::from_raw(m.o))?;
                if !sources.contains(&v) {
                    sources.push(v);
                }
            }
        }
    }
    Ok((authors, sources))
}

/// Returns the `source_tx_iri` values linked to `eid` via `merge_source`
/// (used by the virtual predicate `tm:mergedFrom` and `tiramemsu.mergedFrom`).
// @tg: implements:: [[openspec:memory-merge-back#Provenance is queryable]]
pub fn merged_from_iris(store: &dyn ReadStore, eid: Eid) -> Result<Vec<String>> {
    let rows = store.merge_source_for_eid(eid.oid().raw())?;
    let mut out = Vec::new();
    for r in rows {
        if r.op == MergeSourceOp::Retract {
            continue;
        }
        let iri = source_tx_iri(&r.fork, r.child_t);
        if !out.contains(&iri) {
            out.push(iri);
        }
    }
    // a peer sync names the origin transaction `tx:<origin>.<t>` (design D10)
    for (origin, t, _) in store.merged_from_rows(eid.oid().raw())? {
        let iri = codec::skolem_text(
            vocab::SKOLEM_TX,
            (u64::from(origin) << crate::id::COUNTER_BITS) | t as u64,
        );
        if !out.contains(&iri) {
            out.push(iri);
        }
    }
    Ok(out)
}

/// Checks if a file's `parent` lineage matches `parent_uuid`.
pub fn parent_record_of(store: &dyn ReadStore) -> Result<(LineageRow, Option<LineageRow>)> {
    let me = store
        .lineage(Role::SelfRow)?
        .ok_or_else(|| Error::storage("the file has no `self` identity row"))?;
    let parent = store.lineage(Role::Parent)?;
    Ok((me, parent))
}

/// Parses a source transaction IRI (re-exported helper for query engines).
pub fn parse_merged_from_iri(iri: &str) -> Option<(&str, i64)> {
    parse_source_tx_iri(iri)
}
