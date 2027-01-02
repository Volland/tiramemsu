//! Change sets for peer sync (OpenSpec change `add-memory-merge`): the value a peer
//! exports from its event log and another peer merges, with canonical ids.
//!
//! A change set names every statement, node, blank node and transaction by its
//! canonical id `(origin, counter)`, so it means the same thing in every file of
//! the fleet. Merging is a union of statements plus the earliest retraction of each
//! (a 2P-set), which is why the result does not depend on order or repetition.

// @lat: [[branching#Two Merge Modes]]

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::error::{Error, Result};
use crate::id::{Eid, ObjectId, Tag};
use crate::lineage::Role;
use crate::merge_back::decode_store_value;
use crate::report::{RetKind, Valid};
use crate::store::{Pattern, ReadStore, Scope, StmtRow};
use crate::sync::{self, IdKind, OriginContext, OriginRow};
use crate::value::Value;
use crate::vocab;

/// The canonical name of a statement, node, blank node or transaction.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CanonId {
    /// The origin number of the file that allocated it.
    pub origin: u16,
    /// Its counter in that file.
    pub counter: u64,
}

impl std::fmt::Display for CanonId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.origin, self.counter)
    }
}

/// A position of a change-set statement.
#[derive(Clone, Debug, PartialEq)]
pub enum CTerm {
    /// A statement, by canonical id.
    Stmt(CanonId),
    /// A node.
    Node(CanonId),
    /// A blank node.
    BNode(CanonId),
    /// A transaction, occurring only as a value (design D3).
    Tx(CanonId),
    /// An IRI or literal.
    Value(Value),
}

/// One asserted statement of a change set.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangeStatement {
    /// Its canonical id.
    pub id: CanonId,
    /// Subject.
    pub s: CTerm,
    /// Predicate (an IRI).
    pub p: Value,
    /// Object.
    pub o: CTerm,
    /// Valid time.
    pub valid: Valid,
    /// The transaction at its origin that asserted it.
    pub origin_t: i64,
    /// That transaction's instant.
    pub origin_instant: i64,
}

/// One retraction of a change set.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangeRetraction {
    /// The retracted statement.
    pub id: CanonId,
    /// How it was retracted.
    pub kind: RetKind,
}

/// What one peer sends another: the changes of its local transactions
/// `(since_t, to_t]`.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangeSet {
    /// The exporting file's lineage UUID.
    pub source_uuid: String,
    /// The exporting file's origin number.
    pub origin: u16,
    /// Exclusive start of the exported range of the exporter's transactions.
    pub since_t: u64,
    /// Inclusive end of the range.
    pub to_t: u64,
    /// The registry rows of every origin the change set mentions.
    pub origins: Vec<OriginRow>,
    /// Asserted statements, references first.
    pub statements: Vec<ChangeStatement>,
    /// Retractions, by statement id.
    pub retractions: Vec<ChangeRetraction>,
    /// With a graph filter: the statements left out because their closure reaches outside the
    /// named graphs, so the receiver can tell a boundary from an empty range. Empty otherwise.
    pub excluded: Vec<CanonId>,
}

/// Which statements an export keeps; whole closures only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportFilter {
    /// Keep statements that are members of one of these graphs (IRIs).
    pub graphs: Vec<String>,
    /// Keep statements with one of these predicates (IRIs).
    pub predicates: Vec<String>,
}

/// Options of [`export_changes`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportOptions {
    /// Drop whole closures that do not match.
    pub filter: Option<ExportFilter>,
    /// The receiving peer's UUID: its own assertions are not sent back.
    pub peer: Option<String>,
    /// Carry the metadata statements of the origin transactions (default true).
    pub metadata: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        ExportOptions {
            filter: None,
            peer: None,
            metadata: true,
        }
    }
}

/// Options of a merge.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergeOptions {
    /// Refuse the merge with `MergeRefused` when it would retract more statements
    /// this file originated than this (`None`: no limit).
    pub max_retracts_local: Option<usize>,
}

/// What a merge did (or, in a preview, would do).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MergeReport {
    /// The peer's UUID.
    pub source_uuid: String,
    /// Statements inserted, in change-set order.
    pub inserted: Vec<Eid>,
    /// Statements already held with equal content.
    pub unchanged: usize,
    /// Retractions applied: the statement and the reported kind.
    pub retracted: Vec<(Eid, RetKind)>,
    /// Local dependents retracted with kind `cascade` by those retractions.
    pub cascaded: Vec<Eid>,
    /// Statements inserted over a retracted referent and retracted at once.
    pub late_arrivals: Vec<Eid>,
    /// Retractions of statements this file originated.
    pub retracts_local: Vec<Eid>,
    /// Origins this merge registered.
    pub registered: Vec<OriginRow>,
    /// The peer's transaction the cursor advanced to.
    pub received_to_t: u64,
}

fn bad(reason: impl Into<String>) -> Error {
    Error::InvalidTerm {
        position: crate::error::Position::Value,
        reason: format!("change set: {}", reason.into()),
    }
}

/// The canonical id of a local allocated id under `ctx` (a foreign id names itself).
fn canon_of(ctx: &OriginContext, id: ObjectId) -> Option<CanonId> {
    let kind = IdKind::of(id.tag().ok()?);
    let payload = id.unsigned_payload();
    let origin = (payload >> crate::id::COUNTER_BITS) as u16;
    let counter = payload & crate::id::COUNTER_MAX;
    if origin != 0 {
        return Some(CanonId { origin, counter });
    }
    match kind {
        Some(k) => {
            let (o, c) = ctx.canonical(k, counter);
            Some(CanonId {
                origin: o,
                counter: c,
            })
        }
        // transactions are canonical in their own file only
        None if id.tag().ok()? == Tag::Tx => Some(CanonId {
            origin: ctx.own(),
            counter,
        }),
        None => None,
    }
}

struct Row {
    eid: i64,
    s: ObjectId,
    p: ObjectId,
    o: ObjectId,
    t_add: i64,
    t_ret: Option<i64>,
    ret_kind: Option<i64>,
    valid: Valid,
}

fn row_of(r: &StmtRow) -> Row {
    Row {
        eid: r.eid,
        s: ObjectId::from_raw(r.s),
        p: ObjectId::from_raw(r.p),
        o: ObjectId::from_raw(r.o),
        t_add: r.t_add,
        t_ret: r.t_ret,
        ret_kind: r.ret_kind,
        valid: Valid {
            from: r.v_from,
            to: r.v_to,
        },
    }
}

fn load_row(store: &dyn ReadStore, eid: i64) -> Result<Option<Row>> {
    Ok(store.statement(eid)?.map(|r| row_of(&r)))
}

/// The lineage UUID of this file.
///
/// # Errors
///
/// A storage error, or `InvalidTerm` when the file has no identity.
pub fn own_uuid(store: &dyn ReadStore) -> Result<String> {
    store
        .lineage(Role::SelfRow)?
        .map(|r| r.uuid)
        .ok_or_else(|| Error::storage("the file has no identity (no `self` lineage row)"))
}

/// This file's origin number (`meta.origin`), 0 when it is not a peer.
pub fn own_origin_of(store: &dyn ReadStore) -> Result<u16> {
    Ok(store.meta("origin")?.unwrap_or(0) as u16)
}

/// Exports the changes of this file's transactions `(since_t, last_t]`.
///
/// The change set carries, references first, every statement of any origin
/// asserted or retracted in the range (so a retraction always travels with the
/// statement it names), together with everything those reference, except tags,
/// lineage and other engine bookkeeping and sealed values; the metadata statements
/// of the origin transactions behind them unless `opts.metadata` is false; and every
/// retraction with its kind. With `opts.peer` named, assertions whose canonical
/// origin is that peer are left out and its retractions are kept.
///
/// # Errors
///
/// `OriginUnset` when this file has no origin number, `Unsupported` for an unknown
/// peer UUID, or a storage error.
// @tg: implements:: [[openspec:memory-merge#Incremental change sets]]
pub fn export_changes(
    store: &dyn ReadStore,
    since_t: u64,
    opts: &ExportOptions,
) -> Result<ChangeSet> {
    let own = own_origin_of(store)?;
    if own == 0 {
        return Err(Error::OriginUnset);
    }
    let registry = store.origins()?;
    let ranges = store.origin_ranges()?;
    let ctx = OriginContext::new(own, &registry, &ranges);
    let source_uuid = own_uuid(store)?;
    let to_t = store.meta("last_t")?.unwrap_or(0).max(0) as u64;
    let peer_origin = match &opts.peer {
        None => None,
        Some(uuid) => Some(
            registry
                .iter()
                .find(|o| &o.uuid == uuid)
                .map(|o| o.n)
                .ok_or_else(|| Error::unsupported(format!("export for unknown peer {uuid}")))?,
        ),
    };
    let ids = ExportIds::new(store)?;
    // 1. the rows the range touched: asserted or retracted after `since_t`, up to `to_t`
    let in_range = |t: i64| t > since_t as i64 && t <= to_t as i64;
    let mut touched: BTreeMap<i64, Row> = BTreeMap::new();
    for r in store.added_since(since_t as i64)? {
        let r = r?;
        if in_range(r.t_add) {
            touched.insert(r.eid, row_of(&r));
        }
    }
    for r in store.retracted_since(since_t as i64)? {
        let r = r?;
        if r.t_ret.is_some_and(in_range) {
            touched.insert(r.eid, row_of(&r));
        }
    }
    // 2. which touched rows are roots: allowed by kind, filter and graph
    let graphs = match &opts.filter {
        Some(f) if !f.graphs.is_empty() => Some(graph_scope(store, &f.graphs)?),
        _ => None,
    };
    let mut rows: BTreeMap<i64, Row> = BTreeMap::new();
    let mut roots: Vec<i64> = Vec::new();
    for (_, r) in touched {
        if !ids.travels(store, &r, opts.metadata)? {
            continue;
        }
        if let Some(f) = &opts.filter {
            let p_iri = ids.iri(store, r.p)?;
            let by_pred = f.predicates.is_empty() || f.predicates.contains(&p_iri);
            let by_graph = graphs
                .as_ref()
                .is_none_or(|g| g.members.contains(&r.eid) || g.memberships.contains(&r.eid));
            if !(by_pred && by_graph) {
                continue;
            }
        }
        roots.push(r.eid);
        rows.insert(r.eid, r);
    }
    // 3. the closure: everything a root references travels with it
    let mut queue: Vec<i64> = roots.clone();
    let mut excluded: HashSet<i64> = HashSet::new();
    while let Some(e) = queue.pop() {
        let refs: Vec<i64> = {
            let r = &rows[&e];
            [r.s, r.o]
                .into_iter()
                .filter(|x| x.tag().ok() == Some(Tag::Stmt))
                .map(ObjectId::raw)
                .collect()
        };
        for t in refs {
            if rows.contains_key(&t) || excluded.contains(&t) {
                continue;
            }
            match load_row(store, t)? {
                Some(row)
                    if ids.travels(store, &row, opts.metadata)?
                        && graphs.as_ref().is_none_or(|g| g.members.contains(&t)) =>
                {
                    rows.insert(t, row);
                    queue.push(t);
                }
                _ => {
                    excluded.insert(t);
                }
            }
        }
    }
    // a statement that references an excluded one cannot travel either
    loop {
        let drop: Vec<i64> = rows
            .values()
            .filter(|r| {
                [r.s, r.o]
                    .into_iter()
                    .any(|x| x.tag().ok() == Some(Tag::Stmt) && !rows.contains_key(&x.raw()))
            })
            .map(|r| r.eid)
            .collect();
        if drop.is_empty() {
            break;
        }
        for d in drop {
            rows.remove(&d);
            excluded.insert(d);
        }
    }
    // 4. the origin transactions behind the statements: their metadata travels
    let mut meta_rows: Vec<Row> = Vec::new();
    if opts.metadata {
        let mut txs: BTreeSet<i64> = BTreeSet::new();
        for r in rows.values() {
            txs.insert(r.t_add);
            if let Some(t) = r.t_ret.filter(|t| in_range(*t)) {
                txs.insert(t);
            }
        }
        for t in txs {
            let tx_oid = ObjectId::from_unsigned(Tag::Tx, t as u64);
            let pat = Pattern {
                s: Some(tx_oid.raw()),
                p: None,
                o: None,
            };
            for r in store.scan(pat, Scope::All)? {
                let r = row_of(&r?);
                if !rows.contains_key(&r.eid) && ids.travels(store, &r, true)? {
                    meta_rows.push(r);
                }
            }
        }
    }
    for r in meta_rows {
        rows.insert(r.eid, r);
    }
    // 5. order: references first, ties by eid, cycles last
    let order = order_rows(&rows);
    // 6. terms and records
    let mut mentioned: BTreeSet<u16> = BTreeSet::new();
    mentioned.insert(own);
    let mut statements = Vec::with_capacity(order.len());
    let mut retractions = Vec::new();
    for eid in &order {
        let r = &rows[eid];
        let id = canon_of(&ctx, ObjectId::from_raw(r.eid)).ok_or_else(|| bad("a statement id"))?;
        // what the origin knows of the statement's own transaction
        let (origin_t, origin_instant) =
            ids.origin_time(store, ObjectId::from_raw(r.eid), r.t_add)?;
        let skip_assertion = peer_origin == Some(id.origin);
        let s = cterm(store, &ctx, r.s, &mut mentioned)?;
        let o = cterm(store, &ctx, r.o, &mut mentioned)?;
        mentioned.insert(id.origin);
        let p = decode_store_value(store, r.p)?;
        if !skip_assertion {
            statements.push(ChangeStatement {
                id,
                s,
                p,
                o,
                valid: r.valid,
                origin_t,
                origin_instant,
            });
        }
        if let (Some(t), Some(k)) = (r.t_ret, r.ret_kind) {
            if in_range(t) {
                retractions.push(ChangeRetraction {
                    id,
                    kind: RetKind::from_i64(k).unwrap_or(RetKind::Explicit),
                });
            }
        }
    }
    let origins = registry
        .into_iter()
        .filter(|o| mentioned.contains(&o.n))
        .collect();
    // a named-graph export reports what its boundary cut off, by canonical id
    let mut excluded_ids: Vec<CanonId> = Vec::new();
    if graphs.is_some() {
        let mut sorted: Vec<i64> = excluded.iter().copied().collect();
        sorted.sort_unstable();
        for e in sorted {
            if let Some(id) = canon_of(&ctx, ObjectId::from_raw(e)) {
                excluded_ids.push(id);
            }
        }
    }
    Ok(ChangeSet {
        source_uuid,
        origin: own,
        since_t,
        to_t,
        origins,
        statements,
        retractions,
        excluded: excluded_ids,
    })
}

fn cterm(
    store: &dyn ReadStore,
    ctx: &OriginContext,
    id: ObjectId,
    mentioned: &mut BTreeSet<u16>,
) -> Result<CTerm> {
    let canon = |mentioned: &mut BTreeSet<u16>| -> Result<CanonId> {
        let c = canon_of(ctx, id).ok_or_else(|| bad("an id without a canonical form"))?;
        mentioned.insert(c.origin);
        Ok(c)
    };
    Ok(match id.tag()? {
        Tag::Stmt => CTerm::Stmt(canon(mentioned)?),
        Tag::Node => CTerm::Node(canon(mentioned)?),
        Tag::BNode => CTerm::BNode(canon(mentioned)?),
        Tag::Tx => CTerm::Tx(canon(mentioned)?),
        _ => CTerm::Value(decode_store_value(store, id)?),
    })
}

/// The statements of the named graphs and the `sys:inGraph` rows that place them there.
struct GraphScope {
    /// Statements that are members of one of the graphs: live now, or retracted together with
    /// their membership (a cascade), so a retraction in the range still belongs to its graph.
    /// A statement whose membership was retracted on its own has left the graph and is not one.
    members: HashSet<i64>,
    /// The membership rows themselves, which travel with the statements they place.
    memberships: HashSet<i64>,
}

fn graph_scope(store: &dyn ReadStore, graphs: &[String]) -> Result<GraphScope> {
    let mut out = GraphScope {
        members: HashSet::new(),
        memberships: HashSet::new(),
    };
    let Some(ig) = crate::term::lookup_value(store, &Value::iri(vocab::SYS_IN_GRAPH))? else {
        return Ok(out);
    };
    for g in graphs {
        let Some(gid) = crate::term::lookup_value(store, &Value::iri(g.as_str()))? else {
            continue;
        };
        let pat = Pattern {
            s: None,
            p: Some(ig.raw()),
            o: Some(gid.raw()),
        };
        for r in store.scan(pat, Scope::All)? {
            let r = r?;
            let kept = match r.t_ret {
                None => true,
                Some(t) => load_row(store, r.s)?.is_some_and(|st| st.t_ret == Some(t)),
            };
            if kept {
                out.members.insert(r.s);
                out.memberships.insert(r.eid);
            }
        }
    }
    Ok(out)
}

/// References first, ties by eid, statements on a cycle last.
fn order_rows(rows: &BTreeMap<i64, Row>) -> Vec<i64> {
    let ids: Vec<i64> = rows.keys().copied().collect();
    let at: HashMap<i64, usize> = ids.iter().enumerate().map(|(i, e)| (*e, i)).collect();
    let n = ids.len();
    let mut pending = vec![0usize; n];
    let mut users: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, e) in ids.iter().enumerate() {
        let r = &rows[e];
        let mut refs: Vec<usize> = [r.s, r.o]
            .into_iter()
            .filter(|x| x.tag().ok() == Some(Tag::Stmt))
            .filter_map(|x| at.get(&x.raw()).copied())
            .collect();
        refs.sort_unstable();
        refs.dedup();
        pending[i] = refs.len();
        for d in refs {
            users[d].push(i);
        }
    }
    let mut ready: std::collections::BinaryHeap<std::cmp::Reverse<usize>> = (0..n)
        .filter(|i| pending[*i] == 0)
        .map(std::cmp::Reverse)
        .collect();
    let mut out = Vec::with_capacity(n);
    let mut placed = vec![false; n];
    while let Some(std::cmp::Reverse(i)) = ready.pop() {
        out.push(ids[i]);
        placed[i] = true;
        for &u in &users[i] {
            pending[u] -= 1;
            if pending[u] == 0 {
                ready.push(std::cmp::Reverse(u));
            }
        }
    }
    out.extend((0..n).filter(|i| !placed[*i]).map(|i| ids[i]));
    out
}

/// What the export needs to know about the file, cached across rows.
struct ExportIds {
    /// `merged_from` rows by eid: the original transaction and instant.
    merged: HashMap<i64, (i64, i64)>,
    tag_pred: Option<ObjectId>,
    lineage: HashSet<i64>,
}

impl ExportIds {
    fn new(store: &dyn ReadStore) -> Result<ExportIds> {
        let merged = store
            .merged_from_all()?
            .into_iter()
            .map(|(e, _, t, i)| (e, (t, i)))
            .collect();
        let tag_pred = crate::term::lookup_value(store, &Value::iri(vocab::SYS_TAG))?;
        let mut lineage = HashSet::new();
        for p in vocab::SYS_LINEAGE {
            if let Some(id) = crate::term::lookup_value(store, &Value::iri(p))? {
                lineage.insert(id.raw());
            }
        }
        Ok(ExportIds {
            merged,
            tag_pred,
            lineage,
        })
    }

    fn iri(&self, store: &dyn ReadStore, id: ObjectId) -> Result<String> {
        Ok(match decode_store_value(store, id)? {
            Value::Iri(s) => s,
            other => other.to_string(),
        })
    }

    /// The origin transaction and instant of a statement: where a sync recorded it,
    /// else this file's own `t_add`.
    fn origin_time(&self, store: &dyn ReadStore, eid: ObjectId, t_add: i64) -> Result<(i64, i64)> {
        match self.merged.get(&eid.raw()) {
            Some(x) => Ok(*x),
            None => Ok((t_add, store.tx_instant(t_add)?.unwrap_or(0))),
        }
    }

    /// Whether a row may travel: not bookkeeping, not sealed, and a transaction
    /// subject only as metadata.
    fn travels(&self, store: &dyn ReadStore, r: &Row, metadata: bool) -> Result<bool> {
        if r.o.tag()? == Tag::Sealed {
            return Ok(false);
        }
        if self.lineage.contains(&r.p.raw()) || Some(r.p) == self.tag_pred {
            return Ok(false);
        }
        let st = r.s.tag()?;
        let p_iri = self.iri(store, r.p)?;
        let travels = p_iri == vocab::SYS_IN_GRAPH || p_iri == vocab::SYS_DERIVED_FROM;
        if !travels && crate::engine::reserved::check_predicate(&p_iri, st).is_err() {
            return Ok(false);
        }
        if st == Tag::Tx && !metadata {
            return Ok(false);
        }
        Ok(true)
    }
}

// ---------------------------------------------------------------------------
// Merge

/// A statement as a host stores it.
#[derive(Clone, Debug, PartialEq)]
pub struct KnownRow {
    /// Subject.
    pub s: ObjectId,
    /// Predicate.
    pub p: ObjectId,
    /// Object.
    pub o: ObjectId,
    /// Valid time.
    pub valid: Valid,
    /// False once retracted.
    pub live: bool,
}

/// What a transaction engine offers [`merge_into`]: the registry, the statement rows,
/// the insert that keeps a canonical id, and the cascade. Both engines (SQL and the
/// storage-trait one) implement it, so a merge is one algorithm on every backend.
pub trait MergeHost {
    /// This file's origin number, 0 when it is not a peer.
    fn own_origin(&mut self) -> Result<u16>;
    /// This file's lineage UUID.
    fn own_uuid(&mut self) -> Result<String>;
    /// The registered origins.
    fn origins(&mut self) -> Result<Vec<OriginRow>>;
    /// The inherited id ranges.
    fn ranges(&mut self) -> Result<Vec<sync::OriginRange>>;
    /// Registers an origin (already checked against the registry).
    fn insert_origin(&mut self, row: &OriginRow) -> Result<()>;
    /// Sets this file's own origin number (`meta.origin`).
    fn set_own_origin(&mut self, n: u16) -> Result<()>;
    /// This transaction's number.
    fn tx_number(&self) -> u64;
    /// Interns a value and returns its id.
    fn intern(&mut self, v: &Value) -> Result<ObjectId>;
    /// The stored row of a statement, if any.
    fn known(&mut self, eid: Eid) -> Result<Option<KnownRow>>;
    /// Inserts a statement under `eid`, checking positions and nothing else.
    fn insert_canonical(
        &mut self,
        eid: Eid,
        s: ObjectId,
        p: ObjectId,
        o: ObjectId,
        valid: Valid,
    ) -> Result<()>;
    /// Records where a merged statement came from.
    fn insert_merged_from(
        &mut self,
        eid: Eid,
        origin: u16,
        origin_t: i64,
        instant: i64,
    ) -> Result<()>;
    /// Retracts a statement with `kind` and its dependents with `cascade`; the
    /// statement first in the result, empty when it was not live.
    fn retract_cascade(&mut self, eid: Eid, kind: RetKind) -> Result<Vec<Eid>>;
    /// Advances the cursor of the peer `uuid` to its transaction `received_to_t`.
    fn advance_peer(&mut self, uuid: &str, received_to_t: i64) -> Result<()>;
}

/// Merges a peer's change set through `host`. See `Tx::merge` for the semantics.
///
/// # Errors
///
/// `OriginUnset`, `SameIdentity`, `OriginConflict`, `MergeConflict`, `MergeRefused`,
/// `Unsupported` for an unregistered origin, or a storage error.
// @tg: implements:: [[openspec:memory-merge#Merge is union with earliest retraction]]
pub fn merge_into(
    host: &mut dyn MergeHost,
    cs: &ChangeSet,
    opts: &MergeOptions,
) -> Result<MergeReport> {
    use std::sync::Arc;
    let own = host.own_origin()?;
    if own == 0 {
        return Err(Error::OriginUnset);
    }
    let my_uuid = host.own_uuid()?;
    if cs.source_uuid == my_uuid {
        return Err(Error::SameIdentity { uuid: my_uuid });
    }
    if cs.origin == 0 || cs.origin > sync::MAX_ORIGIN || cs.origin == own {
        return Err(Error::OriginConflict {
            origin: cs.origin,
            reason: format!(
                "the change set claims number {}, this file is {own}",
                cs.origin
            ),
        });
    }
    let mut report = MergeReport {
        source_uuid: cs.source_uuid.clone(),
        received_to_t: cs.to_t,
        ..MergeReport::default()
    };
    // 1. the registry: the source and every origin the change set mentions
    if !cs
        .origins
        .iter()
        .any(|o| o.n == cs.origin && o.uuid == cs.source_uuid)
    {
        return Err(Error::OriginConflict {
            origin: cs.origin,
            reason: "the change set does not register its own source".to_string(),
        });
    }
    let mut held = host.origins()?;
    for row in &cs.origins {
        if row.n == own {
            if row.uuid != my_uuid {
                return Err(Error::OriginConflict {
                    origin: row.n,
                    reason: format!(
                        "this file's number is held by {}, not {}",
                        row.uuid, my_uuid
                    ),
                });
            }
            continue;
        }
        let row = OriginRow {
            registered_t: host.tx_number() as i64,
            ..row.clone()
        };
        if sync::check_registration(&held, &row)? {
            host.insert_origin(&row)?;
            held.push(row.clone());
            report.registered.push(row);
        }
    }
    let ctx = Arc::new(OriginContext::new(own, &held, &host.ranges()?));
    let _scope = sync::OriginScope::enter(ctx.clone());
    let local = |kind: Option<IdKind>, tag: Tag, id: &CanonId| -> Result<ObjectId> {
        let payload = ctx.localize(kind, id.origin, id.counter);
        let origin = (payload >> crate::id::COUNTER_BITS) as u16;
        if origin != 0 && !sync::accepts(origin) {
            return Err(Error::Unsupported {
                feature: crate::id::origin_feature(origin),
            });
        }
        Ok(ObjectId::from_unsigned(tag, payload))
    };
    let term = |host: &mut dyn MergeHost, t: &CTerm| -> Result<ObjectId> {
        Ok(match t {
            CTerm::Stmt(c) => local(Some(IdKind::Stmt), Tag::Stmt, c)?,
            CTerm::Node(c) => local(Some(IdKind::Node), Tag::Node, c)?,
            CTerm::BNode(c) => local(Some(IdKind::BNode), Tag::BNode, c)?,
            CTerm::Tx(c) => local(None, Tag::Tx, c)?,
            CTerm::Value(v) => host.intern(v)?,
        })
    };
    let retracted_in_cs: HashSet<CanonId> = cs.retractions.iter().map(|r| r.id).collect();
    // 2. statements: union by canonical id
    for st in &cs.statements {
        let eid =
            Eid::from_oid(local(Some(IdKind::Stmt), Tag::Stmt, &st.id)?).expect("a statement id");
        let s = term(host, &st.s)?;
        let p = host.intern(&st.p)?;
        let o = term(host, &st.o)?;
        if let Some(k) = host.known(eid)? {
            let same = k.s == s && k.p == p && k.o == o && k.valid == st.valid;
            if !same {
                return Err(Error::MergeConflict {
                    id: st.id.to_string(),
                    reason: "the id is held with other content".to_string(),
                });
            }
            report.unchanged += 1;
            continue;
        }
        // a referent retracted here, or in this change set, makes a late arrival
        let mut late = false;
        for (id, c) in [(s, &st.s), (o, &st.o)] {
            if let Some(e) = Eid::from_oid(id) {
                let retracted_here = host.known(e)?.is_some_and(|k| !k.live);
                let in_cs = matches!(c, CTerm::Stmt(cid) if retracted_in_cs.contains(cid));
                late |= retracted_here || in_cs;
            }
        }
        host.insert_canonical(eid, s, p, o, st.valid)?;
        host.insert_merged_from(eid, st.id.origin, st.origin_t, st.origin_instant)?;
        report.inserted.push(eid);
        if late {
            host.retract_cascade(eid, RetKind::Cascade)?;
            report.late_arrivals.push(eid);
        }
    }
    // 3. retractions: the earliest one wins
    for r in &cs.retractions {
        let eid =
            Eid::from_oid(local(Some(IdKind::Stmt), Tag::Stmt, &r.id)?).expect("a statement id");
        if !host.known(eid)?.is_some_and(|k| k.live) {
            continue;
        }
        let set = host.retract_cascade(eid, r.kind)?;
        report.retracted.push((eid, r.kind));
        report.cascaded.extend(set.iter().skip(1).copied());
        let (origin, _) = ctx.canonical(IdKind::Stmt, eid.oid().counter().unwrap_or(0));
        if origin == own {
            report.retracts_local.push(eid);
        }
    }
    if let Some(max) = opts.max_retracts_local {
        if report.retracts_local.len() > max {
            return Err(Error::MergeRefused {
                retracts_local: report.retracts_local.len(),
                max,
            });
        }
    }
    // 4. the cursor
    host.advance_peer(&cs.source_uuid, cs.to_t as i64)?;
    Ok(report)
}

/// What [`assign_peer`] decided.
#[derive(Clone, Debug, PartialEq)]
pub struct PeerAssigned {
    /// The fork's origin number.
    pub origin: u16,
    /// False when the fork already held it.
    pub new: bool,
    /// This file's own number (taken first when it had none).
    pub parent_origin: u16,
    /// The registry after the assignment, for the fork to receive.
    pub registry: Vec<OriginRow>,
}

/// Gives the fork `child_uuid` an origin number in this file's registry (a root file
/// without a number takes the next one first). Idempotent for a fork that already
/// holds one.
///
/// # Errors
///
/// `OriginUnset` when this file is itself a fork without a number,
/// `OriginsExhausted`, `OriginConflict`.
// @tg: implements:: [[openspec:memory-merge#Peers take origin numbers from their parent]]
pub fn assign_peer(
    host: &mut dyn MergeHost,
    child_uuid: &str,
    label: Option<String>,
    parent_is_fork: bool,
) -> Result<PeerAssigned> {
    let t = host.tx_number() as i64;
    let mut parent_origin = host.own_origin()?;
    let mut held = host.origins()?;
    if parent_origin == 0 {
        if parent_is_fork {
            return Err(Error::OriginUnset);
        }
        let row = OriginRow {
            n: sync::next_free_in(&held)?,
            uuid: host.own_uuid()?,
            label: None,
            registered_t: t,
        };
        sync::check_registration(&held, &row)?;
        host.insert_origin(&row)?;
        host.set_own_origin(row.n)?;
        parent_origin = row.n;
        held.push(row);
    }
    let (origin, new) = match held.iter().find(|o| o.uuid == child_uuid) {
        Some(o) => (o.n, false),
        None => {
            let row = OriginRow {
                n: sync::next_free_in(&held)?,
                uuid: child_uuid.to_string(),
                label,
                registered_t: t,
            };
            sync::check_registration(&held, &row)?;
            host.insert_origin(&row)?;
            held.push(row.clone());
            (row.n, true)
        }
    };
    Ok(PeerAssigned {
        origin,
        new,
        parent_origin,
        registry: held,
    })
}
