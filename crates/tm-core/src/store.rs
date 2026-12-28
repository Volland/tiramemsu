//! The storage contract: typed rows and the `ReadStore` / `WriteStore` traits
//! (`lat.md/architecture#Storage Backends`). The transaction engine over them is
//! in the `tm-store` crate.
//!
//! Every value is the integer the SQLite file stores for it (ObjectId raws,
//! transaction numbers, epoch-ms instants), so two backends holding the same
//! history hold equal rows. The traits are named after the Lean classes of
//! `lean/Tiramemsu/Store/` and implement the access shapes of the transaction
//! engine: point reads, prefix scans with any bound positions, the log, and
//! appends. Nothing here deletes or rewrites a statement, a term or a
//! transaction; the only change to a statement is its single retraction.

use std::ops::ControlFlow;

use crate::term::TermKey;
use crate::{
    Error, LineageRow, MapKind, MergeMapRow, MergeSourceRow, RebaseMapRow, Result, RetKind, Role,
};

/// One statement row: the content of the `triple` table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StmtRow {
    /// Statement id (the full `STMT` ObjectId raw).
    pub eid: i64,
    /// Subject ObjectId raw.
    pub s: i64,
    /// Predicate ObjectId raw.
    pub p: i64,
    /// Object ObjectId raw.
    pub o: i64,
    /// Transaction that inserted it.
    pub t_add: i64,
    /// Transaction that retracted it; `None` while live.
    pub t_ret: Option<i64>,
    /// Valid-time start (inclusive); `None` is unbounded.
    pub v_from: Option<i64>,
    /// Valid-time end (exclusive); `None` is unbounded.
    pub v_to: Option<i64>,
    /// Why it was retracted (a [`RetKind`] number).
    pub ret_kind: Option<i64>,
}

impl StmtRow {
    /// True while the statement is not retracted.
    pub fn live(&self) -> bool {
        self.t_ret.is_none()
    }

    /// The retraction kind, decoded.
    pub fn kind(&self) -> Option<RetKind> {
        self.ret_kind.and_then(RetKind::from_i64)
    }
}

/// One dictionary term (the `term` table without its id).
#[derive(Clone, Debug, PartialEq)]
pub struct TermRow {
    /// Tag number.
    pub tag: u8,
    /// Lexical form.
    pub lex: String,
    /// Datatype IRI ObjectId raw.
    pub dt: Option<i64>,
    /// Language tag (lower-cased).
    pub lang: Option<String>,
    /// Numeric value of `DOUBLE` and `DECIMAL` terms.
    pub num: Option<f64>,
}

impl TermRow {
    /// The identity key of this term.
    pub fn key(&self) -> TermKey {
        TermKey {
            tag: self.tag,
            lex: self.lex.clone(),
            dt: self.dt,
            lang: self.lang.clone(),
        }
    }
}

/// One lease (see [`crate::lease`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeaseRow {
    /// The holder's ObjectId raw.
    pub holder: i64,
    /// Caller instant of the latest claim or renewal.
    pub claimed_at: i64,
    /// Caller instant the lease expires at (exclusive).
    pub expires_at: i64,
}

/// One volatile value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VolatileRow {
    /// The value's ObjectId raw.
    pub value: i64,
    /// Instant of the transaction that last set it.
    pub updated_at: i64,
}

/// One stored embedding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbeddingRow {
    /// Model IRI ObjectId raw.
    pub model: i64,
    /// Statement eid raw.
    pub eid: i64,
    /// Transaction that stored it.
    pub t: i64,
    /// Sign bits, one per dimension.
    pub bits: Vec<u8>,
    /// The packed vector.
    pub vec: Vec<u8>,
}

/// The text-index record of one indexed string value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextDoc {
    /// Number of tokens.
    pub len: u32,
    /// Language tag of a `LANG_STR` value.
    pub lang: Option<String>,
}

/// Bound positions of a scan; `None` is a wildcard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Pattern {
    /// Subject.
    pub s: Option<i64>,
    /// Predicate.
    pub p: Option<i64>,
    /// Object.
    pub o: Option<i64>,
}

impl Pattern {
    /// Every statement.
    pub const ANY: Pattern = Pattern {
        s: None,
        p: None,
        o: None,
    };

    /// A pattern from optional positions.
    pub fn new(s: Option<i64>, p: Option<i64>, o: Option<i64>) -> Pattern {
        Pattern { s, p, o }
    }

    /// True when `row` matches the bound positions.
    pub fn matches(&self, row: &StmtRow) -> bool {
        self.s.is_none_or(|s| s == row.s)
            && self.p.is_none_or(|p| p == row.p)
            && self.o.is_none_or(|o| o == row.o)
    }

    /// Number of bound positions.
    pub fn bound(&self) -> usize {
        [self.s, self.p, self.o]
            .iter()
            .filter(|x| x.is_some())
            .count()
    }
}

/// Which statements a scan returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    /// Only live statements.
    Live,
    /// Every statement ever inserted, live or retracted.
    All,
}

/// One `seal_key` row as stored (the key bytes are as the key manager wrote them,
/// wrapped or raw; none once destroyed or held by a provider).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SealKeyRow {
    /// The data subject (raw ObjectId).
    pub subject: i64,
    /// The generation, from 1.
    pub generation: i64,
    /// The transaction that created it.
    pub created_t: i64,
    /// The transaction that destroyed it.
    pub destroyed_t: Option<i64>,
    /// The stored key bytes.
    pub key: Option<Vec<u8>>,
    /// The provider's reference for the key.
    pub provider_ref: Option<String>,
}

/// A fallible row iterator borrowed from a store.
pub type RowIter<'a> = Box<dyn Iterator<Item = Result<StmtRow>> + 'a>;

/// Read access to one consistent snapshot (or, for a [`WriteStore`], to the
/// transaction's own state including its uncommitted writes).
///
/// Scans return rows in the order of the permutation the backend picks for the
/// bound positions; callers that need eid order sort, or use [`ReadStore::scan_eid`].
// @tg: implements:: [[openspec:storage-trait#Typed storage operations]] {since: "2026-10-27"}
pub trait ReadStore {
    /// The value of a `meta` key (`format_version`, the counters, `text_index`, ...).
    fn meta(&self, key: &str) -> Result<Option<i64>>;

    /// The term with this id.
    fn term(&self, id: i64) -> Result<Option<TermRow>>;

    /// The value of a `SEALED` term with lexical form `lex`, or [`crate::Value::Erased`]
    /// when its key is destroyed. Only a SQLite store with a key manager can.
    fn unseal(&self, _lex: &str) -> Result<crate::Value> {
        Err(Error::unsupported("sealed values on this store"))
    }

    /// The data subjects (raw ids) whose sealing key was destroyed after
    /// transaction `t` and has no live generation now.
    fn erased_subjects_since(&self, t: i64) -> Result<Vec<i64>> {
        use std::collections::{BTreeMap, BTreeSet};
        let mut live: BTreeSet<i64> = BTreeSet::new();
        let mut destroyed_after: BTreeMap<i64, ()> = BTreeMap::new();
        for k in self.seal_keys_all()? {
            match k.destroyed_t {
                None => {
                    live.insert(k.subject);
                }
                Some(d) if d > t => {
                    destroyed_after.insert(k.subject, ());
                }
                Some(_) => {}
            }
        }
        Ok(destroyed_after
            .into_keys()
            .filter(|s| !live.contains(s))
            .collect())
    }

    /// The id of the term with this key.
    fn term_id(&self, key: &TermKey) -> Result<Option<i64>>;

    /// The instant of transaction `t`.
    fn tx_instant(&self, t: i64) -> Result<Option<i64>>;

    /// The largest transaction number whose instant is at most `instant`, 0 when none.
    fn tx_at_or_before(&self, instant: i64) -> Result<i64>;

    /// The statement with this eid.
    fn statement(&self, eid: i64) -> Result<Option<StmtRow>>;

    /// The statements matching `pat` in `scope`, in the backend's permutation order.
    fn scan(&self, pat: Pattern, scope: Scope) -> Result<RowIter<'_>>;

    /// Streams every statement matching `pat` in `scope` to `f` without boxing an
    /// iterator. Returning `ControlFlow::Break(())` stops early.
    fn scan_each(
        &self,
        pat: Pattern,
        scope: Scope,
        f: &mut dyn FnMut(&StmtRow) -> Result<ControlFlow<()>>,
    ) -> Result<()> {
        for r in self.scan(pat, scope)? {
            let r = r?;
            if f(&r)?.is_break() {
                break;
            }
        }
        Ok(())
    }

    /// The statements matching `pat` in `scope`, in ascending eid order.
    fn scan_eid(&self, pat: Pattern, scope: Scope) -> Result<Vec<StmtRow>> {
        let mut rows = self.scan(pat, scope)?.collect::<Result<Vec<_>>>()?;
        rows.sort_unstable_by_key(|r| r.eid);
        Ok(rows)
    }

    /// The number of statements matching `pat` in `scope`, exact up to `cap` and
    /// `cap` when there are more.
    fn count(&self, pat: Pattern, scope: Scope, cap: u64) -> Result<u64> {
        let mut n = 0;
        for r in self.scan(pat, scope)? {
            r?;
            n += 1;
            if n >= cap {
                break;
            }
        }
        Ok(n)
    }

    /// The number of dictionary terms, when the store can tell without a scan.
    fn term_count(&self) -> Result<Option<u64>> {
        Ok(None)
    }

    /// This store, when it can be read from several threads at once (the
    /// native runner's parallel morsels).
    fn as_sync(&self) -> Option<&(dyn ReadStore + Sync)> {
        None
    }

    /// The index a scan of `pat` in `scope` reads, for explain (`"pos live"`),
    /// when the store has more than one.
    fn access_path(&self, pat: Pattern, scope: Scope) -> Option<String> {
        let _ = (pat, scope);
        None
    }

    /// Exact statistics of predicate `p` when the store keeps them: live
    /// statements, distinct live subjects, distinct live objects.
    fn predicate_stats(&self, p: i64) -> Result<Option<(u64, u64, u64)>> {
        let _ = p;
        Ok(None)
    }

    /// Statements with `t_add > t`, ordered by `(t_add, eid)`.
    fn added_since(&self, t: i64) -> Result<RowIter<'_>>;

    /// Statements with `t_ret > t`, ordered by `(t_ret, eid)`.
    fn retracted_since(&self, t: i64) -> Result<RowIter<'_>>;

    /// True when `p` is recorded in `pred_multi`.
    fn pred_multi(&self, p: i64) -> Result<bool>;

    /// Every predicate in `pred_multi`, ascending.
    fn pred_multi_all(&self) -> Result<Vec<i64>>;

    /// The volatile value of `(s, key)`.
    fn volatile(&self, s: i64, key: i64) -> Result<Option<VolatileRow>>;

    /// Every volatile value as `(s, key, row)`, ascending by `(s, key)`.
    fn volatile_all(&self) -> Result<Vec<(i64, i64, VolatileRow)>>;

    /// The lease on `(s, key)`, live or expired.
    fn lease(&self, s: i64, key: i64) -> Result<Option<LeaseRow>>;

    /// Every lease as `(s, key, row)`, live or expired, ascending by `(s, key)`.
    fn lease_all(&self) -> Result<Vec<(i64, i64, LeaseRow)>>;

    /// True when the `volatile` table holds at least one entry.
    fn has_volatile_any(&self) -> Result<bool> {
        Ok(!self.volatile_all()?.is_empty())
    }

    /// True when the `volatile` table holds at least one entry for `key`.
    fn has_volatile_key(&self, key: i64) -> Result<bool> {
        if !self.has_volatile_any()? {
            return Ok(false);
        }
        Ok(self.volatile_all()?.iter().any(|(_, k, _)| *k == key))
    }

    /// The embedding of `eid` under `model`.
    fn embedding(&self, model: i64, eid: i64) -> Result<Option<EmbeddingRow>>;

    /// Every embedding, ascending by `(model, eid)`.
    fn embeddings_all(&self) -> Result<Vec<EmbeddingRow>>;

    /// The lineage record of `role`: the file's identity or, in a fork, its
    /// parent record ([`crate::lineage`]).
    fn lineage(&self, role: Role) -> Result<Option<LineageRow>>;

    /// Parent id mapped for `(fork, kind, child_id)` in `merge_map`, if any.
    fn merge_map_get(&self, fork: &str, kind: MapKind, child_id: i64) -> Result<Option<i64>> {
        let _ = (fork, kind, child_id);
        Ok(None)
    }

    /// All `merge_map` rows for `fork`, ordered by `(kind, child_id)`.
    fn merge_map_for_fork(&self, fork: &str) -> Result<Vec<MergeMapRow>> {
        let _ = fork;
        Ok(Vec::new())
    }

    /// Every row of `merge_map`, ordered by `(fork, kind, child_id)`.
    fn merge_map_all(&self) -> Result<Vec<MergeMapRow>> {
        Ok(Vec::new())
    }

    /// The last child transaction merged into this parent for `fork`.
    fn merge_cursor(&self, fork: &str) -> Result<Option<i64>> {
        let _ = fork;
        Ok(None)
    }

    /// Every row of `merge_cursor`, ordered by `fork`.
    fn merge_cursor_all(&self) -> Result<Vec<(String, i64)>> {
        Ok(Vec::new())
    }

    /// All `merge_source` rows for parent statement `eid`, ordered by `(merge_t, op, fork, child_eid)`.
    fn merge_source_for_eid(&self, eid: i64) -> Result<Vec<MergeSourceRow>> {
        let _ = eid;
        Ok(Vec::new())
    }

    /// The `(origin, origin_t, origin_instant)` of statement `eid` when a peer sync
    /// inserted it (`merged_from`); empty otherwise.
    fn merged_from_rows(&self, eid: i64) -> Result<Vec<(u16, i64, i64)>> {
        let _ = eid;
        Ok(Vec::new())
    }

    /// The sealing key row `(subject, generation)` (crypto-shredding), `None` when
    /// the store keeps none.
    fn seal_key_row(&self, subject: i64, generation: i64) -> Result<Option<crate::seal::KeyRow>> {
        let _ = (subject, generation);
        Ok(None)
    }

    /// The newest key generation of `subject` and whether it was destroyed.
    fn seal_key_latest(&self, subject: i64) -> Result<Option<(i64, bool)>> {
        let _ = subject;
        Ok(None)
    }

    /// The live key generation of `subject` with its provider reference.
    fn seal_key_live(&self, subject: i64) -> Result<Option<(i64, Option<String>)>> {
        let _ = subject;
        Ok(None)
    }

    /// Every sealing key row of the store, for a copy to another backend.
    fn seal_keys_all(&self) -> Result<Vec<SealKeyRow>> {
        Ok(Vec::new())
    }

    /// Every key generation of `subject`: `(generation, created_t, destroyed_t)`.
    fn seal_key_generations(&self, subject: i64) -> Result<Vec<(i64, i64, Option<i64>)>> {
        let _ = subject;
        Ok(Vec::new())
    }

    /// Every registered origin of peer sync, ascending by number (empty in a file
    /// that never took part).
    fn origins(&self) -> Result<Vec<crate::sync::OriginRow>> {
        Ok(Vec::new())
    }

    /// The inherited id ranges of peer sync, ascending by kind and `hi`.
    fn origin_ranges(&self) -> Result<Vec<crate::sync::OriginRange>> {
        Ok(Vec::new())
    }

    /// Every `merged_from` row: `(eid, origin, origin_t, origin_instant)`.
    fn merged_from_all(&self) -> Result<Vec<(i64, u16, i64, i64)>> {
        Ok(Vec::new())
    }

    /// The sync cursors per peer: `(uuid, received_to_t, sent_to_t)`, by UUID.
    fn sync_peers(&self) -> Result<Vec<(String, i64, i64)>> {
        Ok(Vec::new())
    }

    /// All `merge_source` rows for merge transaction `(fork, merge_t)`, ordered by `(op, eid, child_eid)`.
    fn merge_source_for_tx(&self, fork: &str, merge_t: i64) -> Result<Vec<MergeSourceRow>> {
        let _ = (fork, merge_t);
        Ok(Vec::new())
    }

    /// Every row of `merge_source`, ordered by `(eid, merge_t, op, fork, child_eid)`.
    fn merge_source_all(&self) -> Result<Vec<MergeSourceRow>> {
        Ok(Vec::new())
    }

    /// New id mapped for `(fork, kind, old_id)` in `rebase_map`, if any.
    fn rebase_map_get(&self, fork: &str, kind: MapKind, old_id: i64) -> Result<Option<i64>> {
        let _ = (fork, kind, old_id);
        Ok(None)
    }

    /// Every row of `rebase_map`, ordered by `(fork, kind, old_id)`.
    fn rebase_map_all(&self) -> Result<Vec<RebaseMapRow>> {
        Ok(Vec::new())
    }

    /// Every embedding of `model`, in eid order.
    fn embeddings(&self, model: i64)
        -> Result<Box<dyn Iterator<Item = Result<EmbeddingRow>> + '_>>;

    /// The text-index record of string value `value`.
    fn text_doc(&self, value: i64) -> Result<Option<TextDoc>>;

    /// The postings of `token`: `(value, positions)` in value order.
    fn text_postings(&self, token: &str) -> Result<Vec<(i64, Vec<u32>)>>;

    /// The indexed tokens starting with `prefix`, ascending.
    fn text_tokens_with_prefix(&self, prefix: &str) -> Result<Vec<String>>;

    /// Number of indexed values and their total token count.
    fn text_stats(&self) -> Result<(u64, u64)>;
}

/// One write transaction. Reads see the transaction's own writes.
// @tg: implements:: [[openspec:storage-trait#Never forget by construction]] {since: "2026-10-27"}
pub trait WriteStore: ReadStore {
    /// Sets a `meta` key.
    fn set_meta(&mut self, key: &str, value: i64) -> Result<()>;

    /// Inserts a term. Fails when the id or the key exists.
    fn insert_term(&mut self, id: i64, row: &TermRow) -> Result<()>;

    /// Inserts a transaction. Fails when `t` exists.
    fn insert_tx(&mut self, t: i64, instant: i64) -> Result<()>;

    /// Inserts a live statement. Fails when its eid exists or it is not live.
    fn insert_statement(&mut self, row: &StmtRow) -> Result<()>;

    /// Retracts a live statement at `t` with `kind`. Returns false (and changes
    /// nothing) when it is unknown or already retracted.
    fn retract(&mut self, eid: i64, t: i64, kind: RetKind) -> Result<bool>;

    /// Retracts a live statement at `t` with `kind`, returning its predicate raw id
    /// when it was live (`None` when unknown or already retracted).
    fn retract_returning_p(&mut self, eid: i64, t: i64, kind: RetKind) -> Result<Option<i64>> {
        let Some(old) = self.statement(eid)? else {
            return Ok(None);
        };
        if !old.live() {
            return Ok(None);
        }
        if self.retract(eid, t, kind)? {
            Ok(Some(old.p))
        } else {
            Ok(None)
        }
    }

    /// Records `p` in `pred_multi`; returns false when it was there.
    fn add_pred_multi(&mut self, p: i64) -> Result<bool>;

    /// Upserts a volatile value.
    fn put_volatile(&mut self, s: i64, key: i64, row: VolatileRow) -> Result<()>;

    /// Removes a volatile value; returns whether one existed.
    fn delete_volatile(&mut self, s: i64, key: i64) -> Result<bool>;

    /// Upserts the lease on `(s, key)`.
    fn put_lease(&mut self, s: i64, key: i64, row: LeaseRow) -> Result<()>;

    /// Removes the lease on `(s, key)`; returns whether one existed.
    fn delete_lease(&mut self, s: i64, key: i64) -> Result<bool>;

    /// Inserts an embedding. Fails when `(model, eid)` exists.
    fn insert_embedding(&mut self, row: &EmbeddingRow) -> Result<()>;

    /// Deletes the embedding of `eid` under `model`, if any. Only the erase
    /// transaction does this: a vector can leak what a sealed value said.
    fn delete_embedding(&mut self, _model: i64, _eid: i64) -> Result<()> {
        Err(Error::unsupported("deleting an embedding on this store"))
    }

    /// The key manager that seals and unseals values on this store.
    fn seal_keys(&self) -> std::sync::Arc<crate::seal::SealKeys> {
        std::sync::Arc::new(crate::seal::SealKeys::disabled())
    }

    /// Writes the lineage record of `role`, replacing the previous one. Used by
    /// `convert` (which keeps a file's identity) and by `fork` (which rewrites the
    /// clone's identity once).
    fn put_lineage(&mut self, role: Role, row: &LineageRow) -> Result<()>;

    /// Appends one row to `merge_map`. Fails if `(fork, kind, child_id)` already exists.
    fn insert_merge_map(&mut self, row: &MergeMapRow) -> Result<()> {
        let _ = row;
        Ok(())
    }

    /// Updates `merge_cursor` for `fork` to `last_child_t`.
    fn set_merge_cursor(&mut self, fork: &str, last_child_t: i64) -> Result<()> {
        let _ = (fork, last_child_t);
        Ok(())
    }

    /// Stores a new sealing key row.
    fn insert_seal_key(
        &mut self,
        subject: i64,
        generation: i64,
        key: Option<&[u8]>,
        provider_ref: Option<&str>,
        created_t: i64,
    ) -> Result<()> {
        let _ = (subject, generation, key, provider_ref, created_t);
        Err(Error::unsupported("sealing keys on this store"))
    }

    /// Destroys a live sealing key: the bytes are overwritten and `destroyed_t`
    /// recorded. Fails for a row that is missing or already destroyed.
    fn destroy_seal_key(&mut self, subject: i64, generation: i64, t: i64) -> Result<()> {
        let _ = (subject, generation, t);
        Err(Error::unsupported("sealing keys on this store"))
    }

    /// `n` random bytes for a new sealing key.
    fn random_bytes(&mut self, n: usize) -> Result<Vec<u8>> {
        let _ = n;
        Err(Error::unsupported("random bytes on this store"))
    }

    /// Registers an origin. A number or UUID that is already registered is left as
    /// it is (the caller checks for conflicts first).
    fn insert_origin(&mut self, row: &crate::sync::OriginRow) -> Result<()> {
        let _ = row;
        Ok(())
    }

    /// Adds an inherited range, idempotently.
    fn insert_origin_range(&mut self, range: &crate::sync::OriginRange) -> Result<()> {
        let _ = range;
        Ok(())
    }

    /// Records where a merged statement came from.
    fn insert_merged_from(
        &mut self,
        eid: i64,
        origin: u16,
        origin_t: i64,
        instant: i64,
    ) -> Result<()> {
        let _ = (eid, origin, origin_t, instant);
        Ok(())
    }

    /// Advances a peer's cursors to at least the given transactions (a `None` keeps
    /// the stored one; a new peer starts at 0).
    fn advance_sync_peer(
        &mut self,
        uuid: &str,
        received_to_t: Option<i64>,
        sent_to_t: Option<i64>,
    ) -> Result<()> {
        let _ = (uuid, received_to_t, sent_to_t);
        Ok(())
    }

    /// Clears every sync cursor (a copy of a peer is a new file).
    fn clear_sync_peers(&mut self) -> Result<()> {
        Ok(())
    }

    /// Appends one row to `merge_source`. Fails if the primary key already exists.
    fn insert_merge_source(&mut self, row: &MergeSourceRow) -> Result<()> {
        let _ = row;
        Ok(())
    }

    /// Appends one row to `rebase_map`. Fails if `(fork, kind, old_id)` already exists.
    fn insert_rebase_map(&mut self, row: &RebaseMapRow) -> Result<()> {
        let _ = row;
        Ok(())
    }

    /// Indexes string value `value` with its tokens and their positions. Returns
    /// false (and changes nothing) when the value is already indexed.
    fn text_insert(
        &mut self,
        value: i64,
        doc: &TextDoc,
        tokens: &[(String, Vec<u32>)],
    ) -> Result<bool>;

    /// Drops the whole text index (derived data, rebuilt from the statements).
    fn text_clear(&mut self) -> Result<()>;
}

/// A write transaction that can be committed or aborted.
pub trait WriteTxn: WriteStore + Send {
    /// Commits every write.
    fn commit(self: Box<Self>) -> Result<()>;
    /// Discards every write.
    fn abort(self: Box<Self>) -> Result<()>;
}

/// A store: hands out snapshot readers and one writer at a time.
pub trait Backend: Send + Sync {
    /// A short name for errors and explain (`"redb"`, `"memory"`).
    fn name(&self) -> &'static str;
    /// A reader on the last committed state.
    fn read(&self) -> Result<Box<dyn ReadStore + Send>>;
    /// A write transaction. Callers serialise writers; a backend may block.
    fn write(&self) -> Result<Box<dyn WriteTxn>>;

    /// Runs `f` inside a scoped write transaction, committing when `f` returns
    /// `Ok(true)` and aborting when `f` returns `Ok(false)` or `Err`. Backends
    /// may hold stack-borrowed table handles for the entire session.
    fn write_with(&self, f: &mut dyn FnMut(&mut dyn WriteStore) -> Result<bool>) -> Result<()> {
        let mut w = self.write()?;
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&mut *w)));
        match res {
            Ok(Ok(true)) => w.commit(),
            Ok(Ok(false)) => w.abort(),
            Ok(Err(e)) => {
                let _ = w.abort();
                Err(e)
            }
            Err(panic) => {
                let _ = w.abort();
                std::panic::resume_unwind(panic);
            }
        }
    }
}

/// The error of a refused duplicate key.
pub fn duplicate(what: &str, key: impl std::fmt::Display) -> Error {
    Error::storage(format!("{what} {key} already exists; it is never replaced"))
}
