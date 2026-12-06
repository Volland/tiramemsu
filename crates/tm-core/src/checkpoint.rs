//! Memory checkpoints: tags on transactions, the net diff between two moments,
//! and revert as a compensating transaction (OpenSpec change
//! `add-memory-checkpoints`).
//!
//! Everything here is built on the event information every backend already
//! keeps (`added_since`, `retracted_since`) and on the backend-neutral write
//! handle, so the SQL and the storage-trait engines share one implementation.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::error::{Error, Result};
use crate::handle::TxHandle;
use crate::id::{Eid, ObjectId, Tag, TxId};
use crate::report::Valid;
use crate::store::{Pattern, ReadStore, Scope, StmtRow};
use crate::value::Value;
use crate::vocab;

/// Longest tag name, in Unicode scalar values.
pub const MAX_TAG_LEN: usize = 128;

/// A moment in transaction time: the last committed transaction, a transaction
/// number, or a live tag.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TxRef {
    /// The last committed transaction.
    Now,
    /// A transaction number.
    Tx(u64),
    /// A live tag name.
    Tag(String),
}

impl TxRef {
    /// Reads `now`, a transaction number, or otherwise a tag name.
    pub fn parse(s: &str) -> TxRef {
        if s == "now" {
            TxRef::Now
        } else if let Ok(n) = s.parse::<u64>() {
            TxRef::Tx(n)
        } else {
            TxRef::Tag(s.to_string())
        }
    }
}

impl From<u64> for TxRef {
    fn from(t: u64) -> TxRef {
        TxRef::Tx(t)
    }
}

impl From<TxId> for TxRef {
    fn from(t: TxId) -> TxRef {
        TxRef::Tx(t.0)
    }
}

impl From<&str> for TxRef {
    fn from(s: &str) -> TxRef {
        TxRef::parse(s)
    }
}

/// Checks a tag name: 1 to 128 scalar values, no control character, and not
/// readable as a transaction number or `now` (so references stay unambiguous).
pub fn check_tag_name(name: &str) -> Result<()> {
    let bad = |reason: &str| {
        Err(Error::InvalidTag {
            name: name.to_string(),
            reason: reason.to_string(),
        })
    };
    let n = name.chars().count();
    if n == 0 {
        return bad("empty");
    }
    if n > MAX_TAG_LEN {
        return bad("longer than 128 characters");
    }
    if name.chars().any(char::is_control) {
        return bad("contains a control character");
    }
    if name == "now" || name.parse::<u64>().is_ok() {
        return bad("reads as a transaction reference");
    }
    Ok(())
}

/// The term ids of the vocabulary checkpoints read (raw ids; `None` when the
/// term was never interned, so no statement can use it).
#[derive(Copy, Clone, Debug, Default)]
pub struct CheckpointIds {
    /// `sys:tag`.
    pub tag: Option<i64>,
    /// `sys:restoredFrom`.
    pub restored_from: Option<i64>,
    /// `sys:supersedes`.
    pub supersedes: Option<i64>,
    /// The lineage predicates ([`vocab::SYS_LINEAGE`]), in that order.
    pub lineage: [Option<i64>; vocab::SYS_LINEAGE.len()],
}

impl CheckpointIds {
    /// True when `p` is a lineage predicate (bookkeeping).
    pub fn is_lineage(&self, p: i64) -> bool {
        self.lineage.contains(&Some(p))
    }
}

/// Options of a diff.
#[derive(Clone, Debug, Default)]
pub struct DiffOptions {
    /// Compare by content `(s, p, o, valid)` instead of by statement id: a removed
    /// and an added statement with equal content cancel. Statement references are
    /// compared through `sys:restoredFrom`, so a revert shows as no change.
    pub by_content: bool,
    /// Also list statements asserted and retracted inside the range.
    pub include_transient: bool,
    /// Also list bookkeeping: statements about transactions (tags, transaction
    /// metadata), `sys:restoredFrom` links, and statements that stand on those
    /// (annotations of history). Left out by default.
    pub include_bookkeeping: bool,
    /// At most this many statements over all lists; `complete` is false when
    /// the diff was cut.
    pub limit: Option<usize>,
}

/// The net change between `asOf(from)` and `asOf(to)`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Diff {
    /// The resolved start.
    pub from: TxId,
    /// The resolved end.
    pub to: TxId,
    /// Live at `to`, not at `from`, ascending eid.
    pub added: Vec<StmtRow>,
    /// Live at `from`, not at `to`, ascending eid.
    pub removed: Vec<StmtRow>,
    /// `(removed, added)` pairs linked by `sys:supersedes`.
    pub superseded: Vec<(Eid, Eid)>,
    /// Asserted and retracted inside the range (only with `include_transient`).
    pub transient: Vec<StmtRow>,
    /// False when `limit` cut the lists.
    pub complete: bool,
}

fn eid_of(raw: i64) -> Eid {
    Eid::from_oid(ObjectId::from_raw(raw)).unwrap_or(Eid::new(0))
}

fn is_fork_subject(store: &dyn ReadStore, s: i64) -> Result<bool> {
    let oid = ObjectId::from_raw(s);
    if oid.tag().ok() != Some(Tag::Iri) {
        return Ok(false);
    }
    let term_id = oid.unsigned_payload() as i64;
    Ok(store
        .term(term_id)?
        .is_some_and(|t| t.lex.starts_with(vocab::FORK_IRI_PREFIX)))
}

/// Bookkeeping: a statement about a transaction (tags, transaction metadata), a
/// `sys:restoredFrom` link, or a statement that stands on one of those in
/// subject or object position (an annotation of history). Memoized per eid.
fn is_bookkeeping(
    store: &dyn ReadStore,
    r: &StmtRow,
    ids: &CheckpointIds,
    memo: &mut HashMap<i64, bool>,
) -> Result<bool> {
    if let Some(&b) = memo.get(&r.eid) {
        return Ok(b);
    }
    let mut b = ObjectId::from_raw(r.s).tag().ok() == Some(Tag::Tx)
        || Some(r.p) == ids.restored_from
        || ids.is_lineage(r.p)
        || is_fork_subject(store, r.s)?;
    if !b {
        for id in [r.s, r.o] {
            if ObjectId::from_raw(id).tag().ok() != Some(Tag::Stmt) {
                continue;
            }
            if let Some(base) = store.statement(id)? {
                if is_bookkeeping(store, &base, ids, memo)? {
                    b = true;
                    break;
                }
            }
        }
    }
    memo.insert(r.eid, b);
    Ok(b)
}

/// The original of each restored statement, from every `sys:restoredFrom` link
/// ever written.
fn restored_map(store: &dyn ReadStore, ids: &CheckpointIds) -> Result<HashMap<i64, i64>> {
    let mut map = HashMap::new();
    if let Some(rf) = ids.restored_from {
        for r in store.scan(Pattern::new(None, Some(rf), None), Scope::All)? {
            let r = r?;
            map.insert(r.s, r.o);
        }
    }
    Ok(map)
}

/// The original a statement was restored from, following chains of reverts.
fn canon(map: &HashMap<i64, i64>, mut id: i64) -> i64 {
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

/// The net diff between `asOf(from)` and `asOf(to)`, read from the rows with an
/// event in the range. `to` may be the transaction being written (its rows are
/// already visible to the writer). A reversed range exchanges `added` and
/// `removed`.
// @tg: implements:: [[openspec:memory-checkpoints#Net diff between two moments]]
pub fn diff(
    store: &dyn ReadStore,
    from: u64,
    to: u64,
    ids: &CheckpointIds,
    opts: &DiffOptions,
) -> Result<Diff> {
    let (a, b, swapped) = if from <= to {
        (from, to, false)
    } else {
        (to, from, true)
    };
    let (ai, bi) = (a as i64, b as i64);
    let mut memo = HashMap::new();
    let mut keep = |r: &StmtRow| -> Result<bool> {
        Ok(opts.include_bookkeeping || !is_bookkeeping(store, r, ids, &mut memo)?)
    };
    let mut added = Vec::new();
    let mut transient = Vec::new();
    for r in store.added_since(ai)? {
        let r = r?;
        if r.t_add > bi || !keep(&r)? {
            continue;
        }
        if r.t_ret.is_some_and(|t| t <= bi) {
            transient.push(r);
        } else {
            added.push(r);
        }
    }
    let mut removed = Vec::new();
    for r in store.retracted_since(ai)? {
        let r = r?;
        if r.t_add <= ai && r.t_ret.is_some_and(|t| t <= bi) && keep(&r)? {
            removed.push(r);
        }
    }
    added.sort_by_key(|r| r.eid);
    removed.sort_by_key(|r| r.eid);
    transient.sort_by_key(|r| r.eid);

    if opts.by_content {
        let map = restored_map(store, ids)?;
        let key = |r: &StmtRow| (canon(&map, r.s), r.p, canon(&map, r.o), r.v_from, r.v_to);
        let mut pending: BTreeMap<_, Vec<usize>> = BTreeMap::new();
        for (i, r) in removed.iter().enumerate() {
            pending.entry(key(r)).or_default().push(i);
        }
        let mut drop_removed = HashSet::new();
        added.retain(|r| match pending.get_mut(&key(r)).and_then(Vec::pop) {
            Some(i) => {
                drop_removed.insert(i);
                false
            }
            None => true,
        });
        let mut i = 0;
        removed.retain(|_| {
            let k = !drop_removed.contains(&i);
            i += 1;
            k
        });
    }

    let mut superseded = Vec::new();
    if let Some(sp) = ids.supersedes {
        let added_set: HashSet<i64> = added.iter().map(|r| r.eid).collect();
        let removed_set: HashSet<i64> = removed.iter().map(|r| r.eid).collect();
        for link in added.iter().filter(|r| r.p == sp) {
            if added_set.contains(&link.s) && removed_set.contains(&link.o) {
                superseded.push((eid_of(link.o), eid_of(link.s)));
            }
        }
    }
    if !opts.include_transient {
        transient.clear();
    }
    if swapped {
        std::mem::swap(&mut added, &mut removed);
        for p in &mut superseded {
            *p = (p.1, p.0);
        }
    }
    let mut complete = true;
    if let Some(limit) = opts.limit {
        let mut left = limit;
        for list in [&mut added, &mut removed, &mut transient] {
            if list.len() > left {
                list.truncate(left);
                complete = false;
            }
            left -= list.len();
        }
        if !complete {
            let kept: HashSet<i64> = added.iter().chain(&removed).map(|r| r.eid).collect();
            superseded
                .retain(|(x, y)| kept.contains(&x.oid().raw()) && kept.contains(&y.oid().raw()));
        }
    }
    Ok(Diff {
        from: TxId(from),
        to: TxId(to),
        added,
        removed,
        superseded,
        transient,
        complete,
    })
}

/// Options of a revert.
#[derive(Clone, Debug, Default)]
pub struct RevertOptions {
    /// Tag the last committed transaction before the revert with this name, in
    /// the same transaction, so the revert can itself be reverted.
    pub tag_before: Option<String>,
}

/// What a revert did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RevertReport {
    /// The reverting transaction.
    pub t: TxId,
    /// The transaction reverted to.
    pub target: TxId,
    /// Statements live before the revert and not at the target, now retracted
    /// (with whatever they cascaded to among themselves), ascending.
    pub retracted: Vec<Eid>,
    /// `(original, restored)` for every statement asserted again.
    pub restored: Vec<(Eid, Eid)>,
    /// Statements live at the target whose content was erased and that were
    /// therefore not restored (always empty until erasure exists).
    pub erased: Vec<Eid>,
}

/// Checkpoint operations on the write handle.
impl TxHandle<'_> {
    /// Runs `f` on this transaction's state through the storage trait, on either
    /// engine.
    fn with_reader<R>(&mut self, f: impl FnOnce(&dyn ReadStore) -> Result<R>) -> Result<R> {
        let mut f = Some(f);
        if let Some(r) = self.read_store(|s| (f.take().expect("once"))(s)) {
            return r;
        }
        let f = f.take().expect("not run on the store path");
        self.read_with(|e| f(&crate::sqlstore::SqlStore::new(e)))
    }

    fn sys_id(&mut self, iri: &str) -> Result<Option<i64>> {
        Ok(self.lookup(&Value::iri(iri))?.map(ObjectId::raw))
    }

    fn lineage_ids(&mut self) -> Result<[Option<i64>; vocab::SYS_LINEAGE.len()]> {
        let mut out = [None; vocab::SYS_LINEAGE.len()];
        for (slot, iri) in out.iter_mut().zip(vocab::SYS_LINEAGE) {
            *slot = self.sys_id(iri)?;
        }
        Ok(out)
    }

    fn checkpoint_ids(&mut self) -> Result<CheckpointIds> {
        Ok(CheckpointIds {
            tag: self.sys_id(vocab::SYS_TAG)?,
            restored_from: self.sys_id(vocab::SYS_RESTORED_FROM)?,
            supersedes: self.sys_id(vocab::SYS_SUPERSEDES)?,
            lineage: self.lineage_ids()?,
        })
    }

    /// The last committed transaction (the one before this).
    pub fn last_committed(&self) -> TxId {
        TxId(self.t().0.saturating_sub(1))
    }

    /// The live tag statement named `name`, if any, and the transaction it tags.
    fn live_tag(&mut self, name: &str) -> Result<Option<(Eid, TxId)>> {
        let (Some(tp), Some(n)) = (
            self.lookup(&Value::iri(vocab::SYS_TAG))?,
            self.lookup(&Value::str(name))?,
        ) else {
            return Ok(None);
        };
        let rows = self.live_rows(None, Some(tp), Some(n))?;
        Ok(rows.first().map(|r| {
            let t = ObjectId::from_raw(r.s).counter().unwrap_or(0);
            (eid_of(r.eid), TxId(t))
        }))
    }

    /// Resolves a reference against this transaction's state: `Now` is the last
    /// committed transaction, a number must be committed, a tag must be live.
    ///
    /// # Errors
    ///
    /// `InvalidTx` for 0 or an uncommitted number, `TagNotFound`.
    // @tg: implements:: [[openspec:memory-checkpoints#References resolve to transactions]] {confidence: partial}
    pub fn resolve(&mut self, r: &TxRef) -> Result<TxId> {
        let last = self.last_committed().0;
        match r {
            TxRef::Now => Ok(TxId(last)),
            TxRef::Tx(n) if *n >= 1 && *n <= last => Ok(TxId(*n)),
            TxRef::Tx(n) => Err(Error::InvalidTx { t: *n, last }),
            TxRef::Tag(name) => match self.live_tag(name)? {
                Some((_, t)) => Ok(t),
                None => Err(Error::TagNotFound { name: name.clone() }),
            },
        }
    }

    /// Names transaction `at` with `name`: writes the engine-owned statement
    /// `(tx:<at> sys:tag "name")` and returns its eid. `at` may be this
    /// transaction (a number equal to [`TxHandle::t`]).
    ///
    /// # Errors
    ///
    /// `InvalidTag`, `TagExists` while a live tag has the name, `InvalidTx`,
    /// `TagNotFound` when `at` names an unknown tag.
    // @tg: implements:: [[openspec:memory-checkpoints#Tags name committed transactions]]
    pub fn tag(&mut self, name: &str, at: &TxRef) -> Result<Eid> {
        check_tag_name(name)?;
        let target = match at {
            TxRef::Tx(n) if *n == self.t().0 => self.t(),
            other => self.resolve(other)?,
        };
        if self.live_tag(name)?.is_some() {
            return Err(Error::TagExists {
                name: name.to_string(),
            });
        }
        self.write_engine(
            target.oid(),
            Value::iri(vocab::SYS_TAG),
            Value::str(name),
            Valid::ALWAYS,
        )
    }

    /// Retracts the live tag `name` and returns the transaction it named. The
    /// name may then be used again.
    ///
    /// # Errors
    ///
    /// `TagNotFound`.
    pub fn untag(&mut self, name: &str) -> Result<TxId> {
        match self.live_tag(name)? {
            Some((eid, t)) => {
                self.retract(eid)?;
                Ok(t)
            }
            None => Err(Error::TagNotFound {
                name: name.to_string(),
            }),
        }
    }

    /// The net diff from `from` to this transaction's current state (see
    /// [`diff`]), with bookkeeping left out.
    pub fn diff_to_here(&mut self, from: &TxRef, opts: &DiffOptions) -> Result<Diff> {
        let from = self.resolve(from)?;
        let ids = self.checkpoint_ids()?;
        let to = self.t().0;
        self.with_reader(|s| diff(s, from.0, to, &ids, opts))
    }

    /// Makes the live statements equal in content to those of `asOf(target)`,
    /// inside this transaction, without deleting or rewriting any row:
    /// statements live now and not at the target are retracted (explicitly, so
    /// they cascade), then statements live at the target and not now are asserted
    /// again with fresh eids, their original content and valid time, references
    /// among them remapped, and a `sys:restoredFrom` link to the original. Tags
    /// and transaction metadata are left alone. The transaction records
    /// `(tx sys:revertedTo tx:<target>)`.
    ///
    /// # Errors
    ///
    /// Those of [`TxHandle::resolve`] and of the writes (schema, unique,
    /// cascade limit), and `TagExists` for a taken `tag_before`; commit-time
    /// constraint checks run as for any transaction. Any failure fails the whole
    /// transaction.
    // @tg: implements:: [[openspec:memory-checkpoints#Revert restores content without deleting history]]
    // @tg: implements:: [[openspec:memory-checkpoints#Revert respects constraints and erasure]] {confidence: partial, note: "erasure arrives with add-crypto-shredding"}
    pub fn revert_to(&mut self, target: &TxRef, opts: &RevertOptions) -> Result<RevertReport> {
        let target = self.resolve(target)?;
        if let Some(name) = &opts.tag_before {
            let last = self.last_committed();
            self.tag(name, &TxRef::Tx(last.0))?;
        }
        let d = self.diff_to_here(&TxRef::Tx(target.0), &DiffOptions::default())?;
        let mut report = RevertReport {
            t: self.t(),
            target,
            ..RevertReport::default()
        };
        // 1. retract what the target did not hold, before anything is asserted, so
        //    unique and cardinality-one checks see the past values free
        for r in &d.added {
            let eid = eid_of(r.eid);
            if self.statement(eid)?.is_some_and(|row| row.live()) {
                self.retract(eid)?;
            }
            report.retracted.push(eid);
        }
        // 2. restore what it held, references first (a statement always has a
        //    larger eid than the statements it references)
        let mut map: HashMap<i64, i64> = HashMap::new();
        for r in &d.removed {
            let s = *map.get(&r.s).unwrap_or(&r.s);
            let o = *map.get(&r.o).unwrap_or(&r.o);
            let new = self.write_engine(
                ObjectId::from_raw(s),
                ObjectId::from_raw(r.p),
                ObjectId::from_raw(o),
                Valid {
                    from: r.v_from,
                    to: r.v_to,
                },
            )?;
            map.insert(r.eid, new.oid().raw());
            self.write_engine(
                new,
                Value::iri(vocab::SYS_RESTORED_FROM),
                ObjectId::from_raw(r.eid),
                Valid::ALWAYS,
            )?;
            report.restored.push((eid_of(r.eid), new));
        }
        let t = self.t();
        self.write_engine(
            t.oid(),
            Value::iri(vocab::SYS_REVERTED_TO),
            target.oid(),
            Valid::ALWAYS,
        )?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_parse() {
        assert_eq!(TxRef::parse("now"), TxRef::Now);
        assert_eq!(TxRef::parse("12"), TxRef::Tx(12));
        assert_eq!(TxRef::parse("v1"), TxRef::Tag("v1".into()));
    }

    #[test]
    fn tag_names() {
        assert!(check_tag_name("before-import").is_ok());
        assert!(check_tag_name("").is_err());
        assert!(check_tag_name("now").is_err());
        assert!(check_tag_name("42").is_err());
        assert!(check_tag_name("a\nb").is_err());
        assert!(check_tag_name(&"x".repeat(129)).is_err());
        assert!(check_tag_name(&"é".repeat(128)).is_ok());
    }
}
