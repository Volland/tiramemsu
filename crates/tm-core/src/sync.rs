//! The origin registry of peer sync (OpenSpec change `add-memory-merge`).
//!
//! Local ids always carry origin 0. A file becomes a peer when it receives an
//! origin number `meta.origin = n`; the `origin` table maps numbers to lineage
//! UUIDs, and `origin_range` records which counters of each id kind were inherited
//! from which ancestor at the fork, so every id has one canonical `(origin,
//! counter)` name across all peers. SQLite only: the functions take the connection.

// @lat: [[branching#Two Merge Modes]]

use crate::error::{Error, Result};
use crate::exec::{Executor, SqlValue};
use crate::id::{ObjectId, Tag};

/// The largest origin number.
pub const MAX_ORIGIN: u16 = 4095;

/// One registered origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OriginRow {
    /// The number, 1 to 4095.
    pub n: u16,
    /// The lineage UUID of the file that owns it.
    pub uuid: String,
    /// An optional name.
    pub label: Option<String>,
    /// The transaction that registered it (in the file that wrote the row).
    pub registered_t: i64,
}

/// Which id kind a range covers.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum IdKind {
    /// `STMT` counters.
    Stmt = 0,
    /// `NODE` counters.
    Node = 1,
    /// `BNODE` counters.
    BNode = 2,
}

impl IdKind {
    /// The kind of an allocated tag, `None` for other tags.
    pub fn of(tag: Tag) -> Option<IdKind> {
        match tag {
            Tag::Stmt => Some(IdKind::Stmt),
            Tag::Node => Some(IdKind::Node),
            Tag::BNode => Some(IdKind::BNode),
            _ => None,
        }
    }
}

/// Counters of `kind` up to `hi` belong to `origin`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct OriginRange {
    /// The id kind.
    pub kind: IdKind,
    /// The highest counter covered.
    pub hi: u64,
    /// The origin they belong to.
    pub origin: u16,
}

fn table_missing(e: &Error) -> bool {
    e.to_string().contains("no such table")
}

/// This file's origin number, 0 when it is not a peer.
///
/// # Errors
///
/// A storage error.
pub fn own_origin(exec: &mut dyn Executor) -> Result<u16> {
    Ok(exec
        .query_i64("SELECT value FROM meta WHERE key = 'origin'", &[])?
        .unwrap_or(0) as u16)
}

/// Every registered origin, by number.
///
/// # Errors
///
/// A storage error.
pub fn origins(exec: &mut dyn Executor) -> Result<Vec<OriginRow>> {
    let mut out = Vec::new();
    let r = exec.query(
        "SELECT n, uuid, label, registered_t FROM origin ORDER BY n",
        &[],
        &mut |r| {
            out.push(OriginRow {
                n: r[0].as_i64().unwrap_or(0) as u16,
                uuid: r[1].as_str().unwrap_or_default().to_string(),
                label: r[2].as_str().map(str::to_string),
                registered_t: r[3].as_i64().unwrap_or(0),
            });
            Ok(())
        },
    );
    match r {
        Err(e) if table_missing(&e) => Ok(Vec::new()),
        r => r.map(|_| out),
    }
}

/// Every inherited range, ascending by kind then `hi`.
///
/// # Errors
///
/// A storage error.
pub fn ranges(exec: &mut dyn Executor) -> Result<Vec<OriginRange>> {
    let mut out = Vec::new();
    let r = exec.query(
        "SELECT kind, hi, origin FROM origin_range ORDER BY kind, hi",
        &[],
        &mut |r| {
            out.push(OriginRange {
                kind: match r[0].as_i64() {
                    Some(1) => IdKind::Node,
                    Some(2) => IdKind::BNode,
                    _ => IdKind::Stmt,
                },
                hi: r[1].as_i64().unwrap_or(0) as u64,
                origin: r[2].as_i64().unwrap_or(0) as u16,
            });
            Ok(())
        },
    );
    match r {
        Err(e) if table_missing(&e) => Ok(Vec::new()),
        r => r.map(|_| out),
    }
}

/// Sets `meta.origin`.
///
/// # Errors
///
/// A storage error.
pub fn set_own_origin(exec: &mut dyn Executor, n: u16) -> Result<()> {
    exec.execute(
        "INSERT INTO meta(key, value) VALUES ('origin', ?1) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        &[SqlValue::Integer(i64::from(n))],
    )?;
    Ok(())
}

/// Registers origin `n` for `uuid`, idempotently. A number already held by another
/// UUID, or a UUID already holding another number, is an `OriginConflict`.
///
/// # Errors
///
/// `OriginConflict`, or a storage error.
pub fn register(exec: &mut dyn Executor, row: &OriginRow) -> Result<()> {
    if row.n == 0 || row.n > MAX_ORIGIN {
        return Err(Error::OriginConflict {
            origin: row.n,
            reason: "origin numbers run from 1 to 4095".to_string(),
        });
    }
    for held in origins(exec)? {
        if held.n == row.n && held.uuid == row.uuid {
            return Ok(());
        }
        if held.n == row.n {
            return Err(Error::OriginConflict {
                origin: row.n,
                reason: format!("held by {}, not {}", held.uuid, row.uuid),
            });
        }
        if held.uuid == row.uuid {
            return Err(Error::OriginConflict {
                origin: row.n,
                reason: format!("{} already holds origin {}", row.uuid, held.n),
            });
        }
    }
    exec.execute(
        "INSERT INTO origin(n, uuid, label, registered_t) VALUES (?1, ?2, ?3, ?4)",
        &[
            SqlValue::Integer(i64::from(row.n)),
            SqlValue::from(row.uuid.as_str()),
            row.label
                .as_deref()
                .map_or(SqlValue::Null, SqlValue::from),
            SqlValue::Integer(row.registered_t),
        ],
    )?;
    Ok(())
}

/// Whether registering `row` against the registry `held` adds a row (`true`) or
/// repeats one (`false`).
///
/// # Errors
///
/// `OriginConflict` for a number outside 1 to 4095, a number held by another UUID, or
/// a UUID that already holds another number.
pub fn check_registration(held: &[OriginRow], row: &OriginRow) -> Result<bool> {
    if row.n == 0 || row.n > MAX_ORIGIN {
        return Err(Error::OriginConflict {
            origin: row.n,
            reason: "origin numbers run from 1 to 4095".to_string(),
        });
    }
    for h in held {
        if h.n == row.n && h.uuid == row.uuid {
            return Ok(false);
        }
        if h.n == row.n {
            return Err(Error::OriginConflict {
                origin: row.n,
                reason: format!("held by {}, not {}", h.uuid, row.uuid),
            });
        }
        if h.uuid == row.uuid {
            return Err(Error::OriginConflict {
                origin: row.n,
                reason: format!("{} already holds origin {}", row.uuid, h.n),
            });
        }
    }
    Ok(true)
}

/// Adds an inherited range, idempotently.
///
/// # Errors
///
/// A storage error.
pub fn add_range(exec: &mut dyn Executor, r: &OriginRange) -> Result<()> {
    exec.execute(
        "INSERT OR IGNORE INTO origin_range(kind, hi, origin) VALUES (?1, ?2, ?3)",
        &[
            SqlValue::Integer(r.kind as i64),
            SqlValue::Integer(r.hi as i64),
            SqlValue::Integer(i64::from(r.origin)),
        ],
    )?;
    Ok(())
}

/// The next free number given the registry `held`.
///
/// # Errors
///
/// `OriginsExhausted` past 4 095.
pub fn next_free_in(held: &[OriginRow]) -> Result<u16> {
    let top = held.iter().map(|o| o.n).max().unwrap_or(0);
    if top >= MAX_ORIGIN {
        return Err(Error::OriginsExhausted);
    }
    Ok(top + 1)
}

/// The next free origin number: one above the highest registered, since numbers
/// are never reused.
///
/// # Errors
///
/// `OriginsExhausted` past 4 095, or a storage error.
pub fn next_free(exec: &mut dyn Executor) -> Result<u16> {
    let top = origins(exec)?.iter().map(|o| o.n).max().unwrap_or(0);
    if top >= MAX_ORIGIN {
        return Err(Error::OriginsExhausted);
    }
    Ok(top + 1)
}

/// The canonical `(origin, counter)` of a local allocated id in a file with origin
/// `own` and inherited `ranges`; `None` for ids that are not allocated kinds. An id
/// with origin bits already set (a foreign id) names itself.
pub fn canonical(own: u16, ranges: &[OriginRange], id: ObjectId) -> Option<(u16, u64)> {
    let kind = IdKind::of(id.tag().ok()?)?;
    if id.origin().unwrap_or(0) != 0 {
        return Some((id.origin().unwrap_or(0), id.counter()?));
    }
    let counter = id.counter()?;
    let origin = ranges
        .iter()
        .filter(|r| r.kind == kind && counter <= r.hi)
        .map(|r| (r.hi, r.origin))
        .min()
        .map_or(own, |(_, o)| o);
    Some((origin, counter))
}

/// What the current operation knows about the file it runs against: its own origin
/// number, the origins registered in it and the ranges it inherited. Installed per
/// thread by [`OriginScope`], so the context-free id functions (`check_origin`,
/// skolem parsing and rendering) can accept registered foreign origins and map own
/// and inherited ids back to local ones. Without a scope every non-zero origin is
/// rejected, as in files that are not peers.
#[derive(Clone, Debug, Default)]
pub struct OriginContext {
    own: u16,
    accepted: Vec<u16>,
    ranges: Vec<OriginRange>,
    /// Origin numbers, highest rank first (0 ends the list): the view option
    /// `origin_precedence`.
    precedence: [u16; MAX_PRECEDENCE],
}

/// The most origins a view's precedence list can name.
pub const MAX_PRECEDENCE: usize = 8;

impl OriginContext {
    /// The context of a file with origin `own`, registry `origins` and `ranges`.
    pub fn new(own: u16, origins: &[OriginRow], ranges: &[OriginRange]) -> OriginContext {
        OriginContext {
            own,
            accepted: origins
                .iter()
                .map(|o| o.n)
                .filter(|n| *n != own)
                .collect(),
            ranges: ranges.to_vec(),
            precedence: [0; MAX_PRECEDENCE],
        }
    }

    /// This context with `order` as the origin precedence (highest rank first, at
    /// most [`MAX_PRECEDENCE`] entries; extra entries are ignored).
    #[must_use]
    pub fn with_precedence(&self, order: &[u16]) -> OriginContext {
        let mut c = self.clone();
        c.precedence = [0; MAX_PRECEDENCE];
        for (slot, o) in c.precedence.iter_mut().zip(order) {
            *slot = *o;
        }
        c
    }

    /// The SQL `origin(eid)` of statement column `x`: the origin bits when set, else
    /// the inherited range that covers the counter, else this file's own number.
    fn origin_sql(&self, x: &str) -> String {
        let mut ranges: Vec<&OriginRange> = self
            .ranges
            .iter()
            .filter(|r| r.kind == IdKind::Stmt)
            .collect();
        ranges.sort_by_key(|r| r.hi);
        let mut sql = format!("CASE WHEN ({x} >> 52) <> 0 THEN ({x} >> 52)");
        for r in ranges {
            sql.push_str(&format!(
                " WHEN (({x} >> 4) & {}) <= {} THEN {}",
                crate::id::COUNTER_MAX,
                r.hi,
                r.origin
            ));
        }
        sql.push_str(&format!(" ELSE {} END", self.own));
        sql
    }

    /// The SQL rank of statement column `x`: the position of its origin in the
    /// precedence list (0 is highest), 99 when unlisted.
    fn rank_sql(&self, x: &str) -> String {
        let mut sql = format!("CASE {}", self.origin_sql(x));
        for (i, o) in self.precedence.iter().take_while(|o| **o != 0).enumerate() {
            sql.push_str(&format!(" WHEN {o} THEN {i}"));
        }
        sql.push_str(" ELSE 99 END");
        sql
    }

    /// The visibility predicate of `origin_precedence` for rows of alias `a`: a
    /// `sys:one` value is hidden when an overlapping live value of the same subject
    /// comes from an origin that ranks higher. `None` without a precedence list.
    // @tg: implements:: [[openspec:memory-merge#Cross-origin cardinality as read policies]]
    pub fn precedence_condition(&self, a: &str) -> Option<String> {
        if self.precedence[0] == 0 {
            return None;
        }
        let iri = |lex: &str| format!("(SELECT (id << 4) FROM term WHERE tag = 0 AND lex = '{lex}')");
        Some(format!(
            "NOT ({a}.p IN (SELECT pc.s FROM triple pc WHERE pc.p = {} AND pc.o = {} \
             AND pc.t_ret IS NULL) \
             AND EXISTS (SELECT 1 FROM triple pb WHERE pb.s = {a}.s AND pb.p = {a}.p \
             AND pb.eid <> {a}.eid AND pb.t_ret IS NULL \
             AND ({a}.v_from IS NULL OR pb.v_to IS NULL OR {a}.v_from < pb.v_to) \
             AND (pb.v_from IS NULL OR {a}.v_to IS NULL OR pb.v_from < {a}.v_to) \
             AND {} < {}))",
            iri(crate::vocab::SYS_CARDINALITY),
            iri(crate::vocab::SYS_ONE),
            self.rank_sql("pb.eid"),
            self.rank_sql(&format!("{a}.eid")),
        ))
    }

    /// True when this file has no origin number and no registry.
    pub fn is_empty(&self) -> bool {
        self.own == 0 && self.accepted.is_empty()
    }

    /// The file's own origin number.
    pub fn own(&self) -> u16 {
        self.own
    }

    /// The canonical `(origin, counter)` of local counter `counter` of `kind`: the
    /// origin of the smallest inherited range that covers it, else this file's own.
    pub fn canonical(&self, kind: IdKind, counter: u64) -> (u16, u64) {
        let origin = self
            .ranges
            .iter()
            .filter(|r| r.kind == kind && counter <= r.hi)
            .map(|r| (r.hi, r.origin))
            .min()
            .map_or(self.own, |(_, o)| o);
        (origin, counter)
    }

    /// The payload (`origin << 48 | counter`, or the bare counter for a local id)
    /// that names canonical id `(origin, counter)` of `kind` in this file: local
    /// when the origin is the file's own or the range that covers the counter
    /// belongs to that origin.
    pub fn localize(&self, kind: Option<IdKind>, origin: u16, counter: u64) -> u64 {
        if origin == self.own && self.own != 0 {
            return counter;
        }
        if let Some(kind) = kind {
            let covering = self
                .ranges
                .iter()
                .filter(|r| r.kind == kind && counter <= r.hi)
                .map(|r| (r.hi, r.origin))
                .min();
            if let Some((_, o)) = covering {
                if o == origin {
                    return counter;
                }
            }
        }
        (u64::from(origin) << crate::id::COUNTER_BITS) | counter
    }
}

thread_local! {
    static SCOPE: std::cell::RefCell<Option<std::sync::Arc<OriginContext>>> =
        const { std::cell::RefCell::new(None) };
}

/// Installs an [`OriginContext`] on this thread until dropped; scopes nest.
pub struct OriginScope {
    prev: Option<std::sync::Arc<OriginContext>>,
}

/// The context of the current scope when it carries an origin precedence list.
pub fn current_precedence() -> Option<std::sync::Arc<OriginContext>> {
    SCOPE.with(|s| {
        s.borrow()
            .as_ref()
            .filter(|c| c.precedence[0] != 0)
            .cloned()
    })
}

impl OriginContext {
    /// The rank of statement `eid` (raw) in the precedence list: 0 is highest, 99
    /// when its origin is unlisted.
    pub fn rank_of(&self, eid: i64) -> usize {
        let id = ObjectId::from_raw(eid);
        let origin = match id.origin() {
            Some(o) if o != 0 => o,
            _ => self.canonical(IdKind::Stmt, id.counter().unwrap_or(0)).0,
        };
        self.precedence
            .iter()
            .take_while(|o| **o != 0)
            .position(|o| *o == origin)
            .unwrap_or(99)
    }
}

/// The read policy `origin_precedence` over a storage-trait store: hides a live
/// `sys:one` value when an overlapping live value of the same subject comes from an
/// origin that ranks higher. The storage-trait counterpart of
/// [`OriginContext::precedence_condition`].
pub struct PrecedenceFilter<'a> {
    store: &'a dyn crate::store::ReadStore,
    ctx: std::sync::Arc<OriginContext>,
    card: Option<ObjectId>,
    one: Option<ObjectId>,
    one_preds: std::cell::RefCell<std::collections::HashMap<i64, bool>>,
}

impl<'a> PrecedenceFilter<'a> {
    /// The filter of the current scope, `None` when it has no precedence list.
    ///
    /// # Errors
    ///
    /// A storage error.
    pub fn current(store: &'a dyn crate::store::ReadStore) -> Result<Option<PrecedenceFilter<'a>>> {
        let Some(ctx) = current_precedence() else {
            return Ok(None);
        };
        let find = |iri: &str| crate::term::lookup_value(store, &crate::value::Value::iri(iri));
        Ok(Some(PrecedenceFilter {
            store,
            ctx,
            card: find(crate::vocab::SYS_CARDINALITY)?,
            one: find(crate::vocab::SYS_ONE)?,
            one_preds: Default::default(),
        }))
    }

    fn is_one(&self, p: i64) -> Result<bool> {
        let (Some(card), Some(one)) = (self.card, self.one) else {
            return Ok(false);
        };
        if let Some(b) = self.one_preds.borrow().get(&p) {
            return Ok(*b);
        }
        let pat = crate::store::Pattern {
            s: Some(p),
            p: Some(card.raw()),
            o: Some(one.raw()),
        };
        let found = self
            .store
            .scan(pat, crate::store::Scope::Live)?
            .next()
            .transpose()?
            .is_some();
        self.one_preds.borrow_mut().insert(p, found);
        Ok(found)
    }

    /// True when `r` (a live row) is hidden by the policy.
    ///
    /// # Errors
    ///
    /// A storage error.
    pub fn hides(&self, r: &crate::store::StmtRow) -> Result<bool> {
        if r.t_ret.is_some() || !self.is_one(r.p)? {
            return Ok(false);
        }
        let mine = self.ctx.rank_of(r.eid);
        let pat = crate::store::Pattern {
            s: Some(r.s),
            p: Some(r.p),
            o: None,
        };
        for other in self.store.scan(pat, crate::store::Scope::Live)? {
            let other = other?;
            let overlap = (r.v_from.is_none() || other.v_to.is_none() || r.v_from < other.v_to)
                && (other.v_from.is_none() || r.v_to.is_none() || other.v_from < r.v_to);
            if other.eid != r.eid && overlap && self.ctx.rank_of(other.eid) < mine {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// The precedence condition of the current scope for alias `a`, if it has one.
pub fn precedence_condition(a: &str) -> Option<String> {
    SCOPE.with(|s| s.borrow().as_ref().and_then(|c| c.precedence_condition(a)))
}

/// True when a scope is active on this thread.
pub fn scope_active() -> bool {
    SCOPE.with(|s| s.borrow().is_some())
}

impl OriginScope {
    /// Enters `ctx` unless a scope is already active on this thread, which then
    /// stays (a view's precedence list outlives the connection scope inside it).
    pub fn enter_if_none(ctx: std::sync::Arc<OriginContext>) -> Option<OriginScope> {
        (!scope_active()).then(|| OriginScope::enter(ctx))
    }

    /// Enters `ctx`.
    pub fn enter(ctx: std::sync::Arc<OriginContext>) -> OriginScope {
        OriginScope {
            prev: SCOPE.with(|s| s.replace(Some(ctx))),
        }
    }
}

impl Drop for OriginScope {
    fn drop(&mut self) {
        SCOPE.with(|s| *s.borrow_mut() = self.prev.take());
    }
}

/// True when the current scope accepts foreign origin `o` (it is registered and not
/// the file's own number).
pub fn accepts(o: u16) -> bool {
    SCOPE.with(|s| s.borrow().as_ref().is_some_and(|c| c.accepted.contains(&o)))
}

/// The id payload for canonical `(origin, counter)` under the current scope.
pub fn localize(kind: Option<IdKind>, origin: u16, counter: u64) -> u64 {
    SCOPE.with(|s| match s.borrow().as_ref() {
        Some(c) => c.localize(kind, origin, counter),
        None => (u64::from(origin) << crate::id::COUNTER_BITS) | counter,
    })
}
