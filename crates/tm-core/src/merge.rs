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
use crate::exec::{Executor, SqlValue};
use crate::id::{Eid, ObjectId, Tag};
use crate::lineage::Role;
use crate::report::{RetKind, Valid};
use crate::sync::{self, IdKind, OriginContext, OriginRow};
use crate::term::TermReader;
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

fn load_row(exec: &mut dyn Executor, eid: i64) -> Result<Option<Row>> {
    Ok(exec
        .first_row(
            "SELECT eid, s, p, o, t_add, t_ret, ret_kind, v_from, v_to FROM triple WHERE eid = ?1",
            &[SqlValue::Integer(eid)],
        )?
        .map(|r| row_of(&r)))
}

fn row_of(r: &[SqlValue]) -> Row {
    Row {
        eid: r[0].as_i64().unwrap_or(0),
        s: ObjectId::from_raw(r[1].as_i64().unwrap_or(0)),
        p: ObjectId::from_raw(r[2].as_i64().unwrap_or(0)),
        o: ObjectId::from_raw(r[3].as_i64().unwrap_or(0)),
        t_add: r[4].as_i64().unwrap_or(0),
        t_ret: r[5].as_i64(),
        ret_kind: r[6].as_i64(),
        valid: Valid {
            from: r[7].as_i64(),
            to: r[8].as_i64(),
        },
    }
}

fn instant_of(exec: &mut dyn Executor, t: i64) -> Result<i64> {
    Ok(exec
        .query_i64("SELECT instant FROM tx WHERE t = ?1", &[SqlValue::Integer(t)])?
        .unwrap_or(0))
}

/// The lineage UUID of this file.
///
/// # Errors
///
/// A storage error, or `InvalidTerm` when the file has no identity.
pub fn own_uuid(exec: &mut dyn Executor) -> Result<String> {
    use crate::store::ReadStore;
    crate::sqlstore::SqlStore::new(exec)
        .lineage(Role::SelfRow)?
        .map(|r| r.uuid)
        .ok_or_else(|| Error::storage("the file has no identity (no `self` lineage row)"))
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
    exec: &mut dyn Executor,
    since_t: u64,
    opts: &ExportOptions,
) -> Result<ChangeSet> {
    let own = sync::own_origin(exec)?;
    if own == 0 {
        return Err(Error::OriginUnset);
    }
    let registry = sync::origins(exec)?;
    let ranges = sync::ranges(exec)?;
    let ctx = OriginContext::new(own, &registry, &ranges);
    let source_uuid = own_uuid(exec)?;
    let to_t = exec
        .query_i64("SELECT value FROM meta WHERE key = 'last_t'", &[])?
        .unwrap_or(0)
        .max(0) as u64;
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
    let terms = TermReader::new(64);
    let ids = ExportIds::new(exec)?;
    // 1. the rows the range touched
    let mut touched: Vec<Row> = Vec::new();
    exec.query(
        "SELECT eid, s, p, o, t_add, t_ret, ret_kind, v_from, v_to FROM triple \
         WHERE (t_add > ?1 AND t_add <= ?2) OR (t_ret > ?1 AND t_ret <= ?2) ORDER BY eid",
        &[SqlValue::Integer(since_t as i64), SqlValue::Integer(to_t as i64)],
        &mut |r| {
            touched.push(row_of(r));
            Ok(())
        },
    )?;
    let in_range = |t: i64| t > since_t as i64 && t <= to_t as i64;
    // 2. which touched rows are roots: allowed by kind, filter and graph
    let graphs = match &opts.filter {
        Some(f) if !f.graphs.is_empty() => Some(graph_members(exec, &terms, &f.graphs)?),
        _ => None,
    };
    let mut rows: BTreeMap<i64, Row> = BTreeMap::new();
    let mut roots: Vec<i64> = Vec::new();
    for r in touched {
        if !ids.travels(exec, &terms, &r, opts.metadata)? {
            continue;
        }
        if let Some(f) = &opts.filter {
            let p_iri = ids.iri(exec, &terms, r.p)?;
            let by_pred = f.predicates.is_empty() || f.predicates.contains(&p_iri);
            let by_graph = graphs.as_ref().is_none_or(|g| g.contains(&r.eid));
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
            match load_row(exec, t)? {
                Some(row) if ids.travels(exec, &terms, &row, opts.metadata)? => {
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
            let mut found = Vec::new();
            exec.query(
                "SELECT eid, s, p, o, t_add, t_ret, ret_kind, v_from, v_to FROM triple \
                 WHERE s = ?1 ORDER BY eid",
                &[SqlValue::Integer(tx_oid.raw())],
                &mut |r| {
                    found.push(row_of(r));
                    Ok(())
                },
            )?;
            for r in found {
                if !rows.contains_key(&r.eid) && ids.travels(exec, &terms, &r, true)? {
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
        let (origin_t, origin_instant) = ids.origin_time(exec, ObjectId::from_raw(r.eid), r.t_add)?;
        let skip_assertion = peer_origin == Some(id.origin);
        let s = cterm(exec, &terms, &ctx, r.s, &mut mentioned)?;
        let o = cterm(exec, &terms, &ctx, r.o, &mut mentioned)?;
        mentioned.insert(id.origin);
        let p = ids.value(exec, &terms, r.p)?;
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
    Ok(ChangeSet {
        source_uuid,
        origin: own,
        since_t,
        to_t,
        origins,
        statements,
        retractions,
    })
}

fn cterm(
    exec: &mut dyn Executor,
    terms: &TermReader,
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
        _ => CTerm::Value(terms.decode(exec, id, true)?),
    })
}

/// Eids that are members of one of the graphs (`sys:inGraph` rows visible now).
fn graph_members(
    exec: &mut dyn Executor,
    terms: &TermReader,
    graphs: &[String],
) -> Result<HashSet<i64>> {
    let mut out = HashSet::new();
    let Some(ig) = TermReader::encode(exec, &Value::iri(vocab::SYS_IN_GRAPH))? else {
        return Ok(out);
    };
    let _ = terms;
    for g in graphs {
        let Some(gid) = TermReader::encode(exec, &Value::iri(g.as_str()))? else {
            continue;
        };
        exec.query(
            "SELECT s FROM triple WHERE p = ?1 AND o = ?2",
            &[SqlValue::Integer(ig.raw()), SqlValue::Integer(gid.raw())],
            &mut |r| {
                out.extend(r[0].as_i64());
                Ok(())
            },
        )?;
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
    let mut ready: std::collections::BinaryHeap<std::cmp::Reverse<usize>> =
        (0..n).filter(|i| pending[*i] == 0).map(std::cmp::Reverse).collect();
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
    fn new(exec: &mut dyn Executor) -> Result<ExportIds> {
        let mut merged = HashMap::new();
        let r = exec.query(
            "SELECT eid, origin_t, origin_instant FROM merged_from",
            &[],
            &mut |r| {
                merged.insert(
                    r[0].as_i64().unwrap_or(0),
                    (r[1].as_i64().unwrap_or(0), r[2].as_i64().unwrap_or(0)),
                );
                Ok(())
            },
        );
        if let Err(e) = r {
            if !e.to_string().contains("no such table") {
                return Err(e);
            }
        }
        let tag_pred = TermReader::encode(exec, &Value::iri(vocab::SYS_TAG))?;
        let mut lineage = HashSet::new();
        for p in vocab::SYS_LINEAGE {
            if let Some(id) = TermReader::encode(exec, &Value::iri(p))? {
                lineage.insert(id.raw());
            }
        }
        Ok(ExportIds {
            merged,
            tag_pred,
            lineage,
        })
    }

    fn value(&self, exec: &mut dyn Executor, terms: &TermReader, id: ObjectId) -> Result<Value> {
        terms.decode(exec, id, true)
    }

    fn iri(&self, exec: &mut dyn Executor, terms: &TermReader, id: ObjectId) -> Result<String> {
        Ok(match self.value(exec, terms, id)? {
            Value::Iri(s) => s,
            other => other.to_string(),
        })
    }

    /// The origin transaction and instant of a statement: where a sync recorded it,
    /// else this file's own `t_add`.
    fn origin_time(&self, exec: &mut dyn Executor, eid: ObjectId, t_add: i64) -> Result<(i64, i64)> {
        match self.merged.get(&eid.raw()) {
            Some(x) => Ok(*x),
            None => Ok((t_add, instant_of(exec, t_add)?)),
        }
    }

    /// Whether a row may travel: not bookkeeping, not sealed, and a transaction
    /// subject only as metadata.
    fn travels(
        &self,
        exec: &mut dyn Executor,
        terms: &TermReader,
        r: &Row,
        metadata: bool,
    ) -> Result<bool> {
        if r.o.tag()? == Tag::Sealed {
            return Ok(false);
        }
        if self.lineage.contains(&r.p.raw()) || Some(r.p) == self.tag_pred {
            return Ok(false);
        }
        let st = r.s.tag()?;
        let p_iri = self.iri(exec, terms, r.p)?;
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
