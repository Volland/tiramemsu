//! The in-memory reference store.
//!
//! Ordered maps behind one lock: the executable statement of the storage
//! contract and the fast backend for property tests. A reader holds an `Arc` of
//! the committed state; a writer works on a private copy that replaces the
//! committed state on commit. Copying makes writes O(size), which is fine for a
//! reference store and keeps snapshot isolation obvious.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Bound;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tm_core::term::TermKey;
use tm_core::{
    Error, LineageRow, MapKind, MergeMapRow, MergeSourceOp, MergeSourceRow, RebaseMapRow, Result,
    RetKind, Role,
};

use crate::store::{
    duplicate, Backend, EmbeddingRow, LeaseRow, Pattern, ReadStore, RowIter, Scope, StmtRow,
    TermRow, TextDoc, VolatileRow, WriteStore, WriteTxn,
};

type Key4 = (i64, i64, i64, i64);

/// The three permutations: `spo`, `pos`, `osp` (each key ends with the eid).
#[derive(Clone, Debug, Default)]
struct Perms {
    spo: BTreeSet<Key4>,
    pos: BTreeSet<Key4>,
    osp: BTreeSet<Key4>,
}

impl Perms {
    fn insert(&mut self, r: &StmtRow) {
        self.spo.insert((r.s, r.p, r.o, r.eid));
        self.pos.insert((r.p, r.o, r.s, r.eid));
        self.osp.insert((r.o, r.s, r.p, r.eid));
    }

    fn remove(&mut self, r: &StmtRow) {
        self.spo.remove(&(r.s, r.p, r.o, r.eid));
        self.pos.remove(&(r.p, r.o, r.s, r.eid));
        self.osp.remove(&(r.o, r.s, r.p, r.eid));
    }

    /// The eids whose key starts with the bound positions, using the permutation
    /// whose prefix covers them. `None` when nothing is bound.
    fn eids(&self, pat: Pattern) -> Option<Vec<i64>> {
        let (set, prefix): (&BTreeSet<Key4>, Vec<i64>) = match (pat.s, pat.p, pat.o) {
            (None, None, None) => return None,
            (Some(s), None, None) => (&self.spo, vec![s]),
            (Some(s), Some(p), None) => (&self.spo, vec![s, p]),
            (Some(s), Some(p), Some(o)) => (&self.spo, vec![s, p, o]),
            (None, Some(p), None) => (&self.pos, vec![p]),
            (None, Some(p), Some(o)) => (&self.pos, vec![p, o]),
            (None, None, Some(o)) => (&self.osp, vec![o]),
            (Some(s), None, Some(o)) => (&self.osp, vec![o, s]),
        };
        let lo = pad(&prefix, i64::MIN);
        let hi = pad(&prefix, i64::MAX);
        Some(set.range(lo..=hi).map(|k| k.3).collect())
    }
}

fn pad(prefix: &[i64], fill: i64) -> Key4 {
    let at = |i: usize| prefix.get(i).copied().unwrap_or(fill);
    (at(0), at(1), at(2), at(3))
}

/// The key manager of a [`MemStore`], shared by every snapshot.
#[derive(Clone)]
struct MemKeys(Arc<tm_core::seal::SealKeys>);

impl Default for MemKeys {
    fn default() -> Self {
        MemKeys(Arc::new(tm_core::seal::SealKeys::new()))
    }
}

impl std::fmt::Debug for MemKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MemKeys")
    }
}

/// The whole state of a [`MemStore`].
#[derive(Clone, Debug, Default)]
struct State {
    keys: MemKeys,
    meta: BTreeMap<String, i64>,
    terms: BTreeMap<i64, TermRow>,
    term_keys: HashMap<TermKey, i64>,
    txs: BTreeMap<i64, i64>,
    tx_by_instant: BTreeMap<i64, i64>,
    stmts: BTreeMap<i64, StmtRow>,
    live: Perms,
    all: Perms,
    log_add: BTreeSet<(i64, i64)>,
    log_ret: BTreeSet<(i64, i64)>,
    pred_multi: BTreeSet<i64>,
    volatile: BTreeMap<(i64, i64), VolatileRow>,
    leases: BTreeMap<(i64, i64), LeaseRow>,
    embeddings: BTreeMap<(i64, i64), EmbeddingRow>,
    lineage: BTreeMap<&'static str, LineageRow>,
    merge_map: BTreeMap<(String, MapKind, i64), i64>,
    merge_cursor: BTreeMap<String, i64>,
    #[allow(clippy::type_complexity)]
    merge_source: BTreeMap<(i64, i64, MergeSourceOp, String, i64), (i64, i64)>,
    rebase_map: BTreeMap<(String, MapKind, i64), i64>,
    #[allow(clippy::type_complexity)]
    seal_keys: BTreeMap<(i64, i64), (i64, Option<i64>, Option<Vec<u8>>, Option<String>)>,
    origins: BTreeMap<u16, tm_core::sync::OriginRow>,
    origin_ranges: BTreeSet<(u8, u64, u16)>,
    merged_from: BTreeMap<i64, (u16, i64, i64)>,
    sync_peers: BTreeMap<String, (i64, i64)>,
    text_docs: BTreeMap<i64, TextDoc>,
    postings: BTreeMap<(String, i64), Vec<u32>>,
    text_total: u64,
}

impl State {
    fn rows(&self, eids: impl IntoIterator<Item = i64>) -> Vec<StmtRow> {
        eids.into_iter()
            .filter_map(|e| self.stmts.get(&e).copied())
            .collect()
    }

    fn scan(&self, pat: Pattern, scope: Scope) -> Vec<StmtRow> {
        let perms = match scope {
            Scope::Live => &self.live,
            Scope::All => &self.all,
        };
        let rows = match perms.eids(pat) {
            Some(eids) => self.rows(eids),
            None => self
                .stmts
                .values()
                .filter(|r| scope == Scope::All || r.live())
                .copied()
                .collect(),
        };
        rows.into_iter().filter(|r| pat.matches(r)).collect()
    }

    fn log(&self, set: &BTreeSet<(i64, i64)>, t: i64) -> Vec<StmtRow> {
        let eids: Vec<i64> = set
            .range((Bound::Excluded((t, i64::MAX)), Bound::Unbounded))
            .map(|k| k.1)
            .collect();
        self.rows(eids)
    }
}

macro_rules! read_impl {
    ($ty:ty, $state:ident, sync) => {
        read_impl!($ty, $state, {
            fn as_sync(&self) -> Option<&(dyn ReadStore + Sync)> {
                Some(self)
            }
        });
    };
    ($ty:ty, $state:ident) => {
        read_impl!($ty, $state, {});
    };
    ($ty:ty, $state:ident, { $($extra:tt)* }) => {
        impl ReadStore for $ty {
            $($extra)*

            fn meta(&self, key: &str) -> Result<Option<i64>> {
                Ok(self.$state().meta.get(key).copied())
            }

            fn term(&self, id: i64) -> Result<Option<TermRow>> {
                Ok(self.$state().terms.get(&id).cloned())
            }

            fn term_count(&self) -> Result<Option<u64>> {
                Ok(Some(self.$state().terms.len() as u64))
            }

            fn term_id(&self, key: &TermKey) -> Result<Option<i64>> {
                Ok(self.$state().term_keys.get(key).copied())
            }

            fn tx_instant(&self, t: i64) -> Result<Option<i64>> {
                Ok(self.$state().txs.get(&t).copied())
            }

            fn tx_at_or_before(&self, instant: i64) -> Result<i64> {
                Ok(self
                    .$state()
                    .tx_by_instant
                    .range(..=instant)
                    .map(|(_, t)| *t)
                    .max()
                    .unwrap_or(0))
            }

            fn statement(&self, eid: i64) -> Result<Option<StmtRow>> {
                Ok(self.$state().stmts.get(&eid).copied())
            }

            fn scan(&self, pat: Pattern, scope: Scope) -> Result<RowIter<'_>> {
                Ok(Box::new(self.$state().scan(pat, scope).into_iter().map(Ok)))
            }

            fn added_since(&self, t: i64) -> Result<RowIter<'_>> {
                let st = self.$state();
                Ok(Box::new(st.log(&st.log_add, t).into_iter().map(Ok)))
            }

            fn retracted_since(&self, t: i64) -> Result<RowIter<'_>> {
                let st = self.$state();
                Ok(Box::new(st.log(&st.log_ret, t).into_iter().map(Ok)))
            }

            fn pred_multi(&self, p: i64) -> Result<bool> {
                Ok(self.$state().pred_multi.contains(&p))
            }

            fn pred_multi_all(&self) -> Result<Vec<i64>> {
                Ok(self.$state().pred_multi.iter().copied().collect())
            }

            fn volatile(&self, s: i64, key: i64) -> Result<Option<VolatileRow>> {
                Ok(self.$state().volatile.get(&(s, key)).copied())
            }

            fn lease(&self, s: i64, key: i64) -> Result<Option<LeaseRow>> {
                Ok(self.$state().leases.get(&(s, key)).copied())
            }

            fn lease_all(&self) -> Result<Vec<(i64, i64, LeaseRow)>> {
                Ok(self
                    .$state()
                    .leases
                    .iter()
                    .map(|((s, k), l)| (*s, *k, *l))
                    .collect())
            }

            fn volatile_all(&self) -> Result<Vec<(i64, i64, VolatileRow)>> {
                Ok(self
                    .$state()
                    .volatile
                    .iter()
                    .map(|((s, k), v)| (*s, *k, *v))
                    .collect())
            }

            fn embedding(&self, model: i64, eid: i64) -> Result<Option<EmbeddingRow>> {
                Ok(self.$state().embeddings.get(&(model, eid)).cloned())
            }

            fn embeddings_all(&self) -> Result<Vec<EmbeddingRow>> {
                Ok(self.$state().embeddings.values().cloned().collect())
            }

            fn lineage(&self, role: Role) -> Result<Option<LineageRow>> {
                Ok(self.$state().lineage.get(role.as_str()).cloned())
            }

            fn merge_map_get(
                &self,
                fork: &str,
                kind: MapKind,
                child_id: i64,
            ) -> Result<Option<i64>> {
                Ok(self
                    .$state()
                    .merge_map
                    .get(&(fork.to_string(), kind, child_id))
                    .copied())
            }

            fn merge_map_for_fork(&self, fork: &str) -> Result<Vec<MergeMapRow>> {
                Ok(self
                    .$state()
                    .merge_map
                    .iter()
                    .filter(|((f, _, _), _)| f == fork)
                    .map(|((f, kind, child_id), &parent_id)| MergeMapRow {
                        fork: f.clone(),
                        kind: *kind,
                        child_id: *child_id,
                        parent_id,
                    })
                    .collect())
            }

            fn merge_map_all(&self) -> Result<Vec<MergeMapRow>> {
                Ok(self
                    .$state()
                    .merge_map
                    .iter()
                    .map(|((f, kind, child_id), &parent_id)| MergeMapRow {
                        fork: f.clone(),
                        kind: *kind,
                        child_id: *child_id,
                        parent_id,
                    })
                    .collect())
            }

            fn unseal(&self, lex: &str) -> Result<tm_core::Value> {
                let keys = self.$state().keys.0.clone();
                keys.unseal(&mut tm_core::seal::ReadKeys(self), lex)
            }

            fn seal_key_row(&self, subject: i64, generation: i64) -> Result<Option<tm_core::seal::KeyRow>> {
                Ok(self.$state().seal_keys.get(&(subject, generation)).map(
                    |(_, destroyed, key, provider_ref)| tm_core::seal::KeyRow {
                        key: key.clone(),
                        provider_ref: provider_ref.clone(),
                        destroyed: destroyed.is_some(),
                    },
                ))
            }

            fn seal_keys_all(&self) -> Result<Vec<tm_core::store::SealKeyRow>> {
                Ok(self
                    .$state()
                    .seal_keys
                    .iter()
                    .map(|((s, g), (c, d, k, r))| tm_core::store::SealKeyRow {
                        subject: *s,
                        generation: *g,
                        created_t: *c,
                        destroyed_t: *d,
                        key: k.clone(),
                        provider_ref: r.clone(),
                    })
                    .collect())
            }

            fn seal_key_latest(&self, subject: i64) -> Result<Option<(i64, bool)>> {
                Ok(self
                    .$state()
                    .seal_keys
                    .range((subject, i64::MIN)..=(subject, i64::MAX))
                    .next_back()
                    .map(|((_, g), (_, d, _, _))| (*g, d.is_some())))
            }

            fn seal_key_live(&self, subject: i64) -> Result<Option<(i64, Option<String>)>> {
                Ok(self
                    .$state()
                    .seal_keys
                    .range((subject, i64::MIN)..=(subject, i64::MAX))
                    .find(|(_, (_, d, _, _))| d.is_none())
                    .map(|((_, g), (_, _, _, r))| (*g, r.clone())))
            }

            fn seal_key_generations(&self, subject: i64) -> Result<Vec<(i64, i64, Option<i64>)>> {
                Ok(self
                    .$state()
                    .seal_keys
                    .range((subject, i64::MIN)..=(subject, i64::MAX))
                    .map(|((_, g), (c, d, _, _))| (*g, *c, *d))
                    .collect())
            }

            fn origins(&self) -> Result<Vec<tm_core::sync::OriginRow>> {
                Ok(self.$state().origins.values().cloned().collect())
            }

            fn origin_ranges(&self) -> Result<Vec<tm_core::sync::OriginRange>> {
                use tm_core::sync::{IdKind, OriginRange};
                Ok(self
                    .$state()
                    .origin_ranges
                    .iter()
                    .map(|&(k, hi, origin)| OriginRange {
                        kind: match k {
                            1 => IdKind::Node,
                            2 => IdKind::BNode,
                            _ => IdKind::Stmt,
                        },
                        hi,
                        origin,
                    })
                    .collect())
            }

            fn merged_from_all(&self) -> Result<Vec<(i64, u16, i64, i64)>> {
                Ok(self
                    .$state()
                    .merged_from
                    .iter()
                    .map(|(&e, &(o, t, i))| (e, o, t, i))
                    .collect())
            }

            fn merged_from_rows(&self, eid: i64) -> Result<Vec<(u16, i64, i64)>> {
                Ok(self.$state().merged_from.get(&eid).copied().into_iter().collect())
            }

            fn sync_peers(&self) -> Result<Vec<(String, i64, i64)>> {
                Ok(self
                    .$state()
                    .sync_peers
                    .iter()
                    .map(|(u, &(r, s))| (u.clone(), r, s))
                    .collect())
            }

            fn merge_cursor(&self, fork: &str) -> Result<Option<i64>> {
                Ok(self.$state().merge_cursor.get(fork).copied())
            }

            fn merge_cursor_all(&self) -> Result<Vec<(String, i64)>> {
                Ok(self
                    .$state()
                    .merge_cursor
                    .iter()
                    .map(|(f, &t)| (f.clone(), t))
                    .collect())
            }

            fn merge_source_for_eid(&self, eid: i64) -> Result<Vec<MergeSourceRow>> {
                Ok(self
                    .$state()
                    .merge_source
                    .iter()
                    .filter(|((e, _, _, _, _), _)| *e == eid)
                    .map(
                        |((eid, merge_t, op, fork, child_eid), &(child_t, child_instant))| {
                            MergeSourceRow {
                                eid: *eid,
                                merge_t: *merge_t,
                                op: *op,
                                fork: fork.clone(),
                                child_eid: *child_eid,
                                child_t,
                                child_instant,
                            }
                        },
                    )
                    .collect())
            }

            fn merge_source_for_tx(&self, fork: &str, merge_t: i64) -> Result<Vec<MergeSourceRow>> {
                let mut rows: Vec<MergeSourceRow> = self
                    .$state()
                    .merge_source
                    .iter()
                    .filter(|((_, mt, _, f, _), _)| *mt == merge_t && f == fork)
                    .map(
                        |((eid, merge_t, op, fork, child_eid), &(child_t, child_instant))| {
                            MergeSourceRow {
                                eid: *eid,
                                merge_t: *merge_t,
                                op: *op,
                                fork: fork.clone(),
                                child_eid: *child_eid,
                                child_t,
                                child_instant,
                            }
                        },
                    )
                    .collect();
                rows.sort_by_key(|r| (r.op, r.eid, r.child_eid));
                Ok(rows)
            }

            fn merge_source_all(&self) -> Result<Vec<MergeSourceRow>> {
                Ok(self
                    .$state()
                    .merge_source
                    .iter()
                    .map(
                        |((eid, merge_t, op, fork, child_eid), &(child_t, child_instant))| {
                            MergeSourceRow {
                                eid: *eid,
                                merge_t: *merge_t,
                                op: *op,
                                fork: fork.clone(),
                                child_eid: *child_eid,
                                child_t,
                                child_instant,
                            }
                        },
                    )
                    .collect())
            }

            fn rebase_map_get(&self, fork: &str, kind: MapKind, old_id: i64) -> Result<Option<i64>> {
                Ok(self
                    .$state()
                    .rebase_map
                    .get(&(fork.to_string(), kind, old_id))
                    .copied())
            }

            fn rebase_map_all(&self) -> Result<Vec<RebaseMapRow>> {
                Ok(self
                    .$state()
                    .rebase_map
                    .iter()
                    .map(|((f, kind, old_id), &new_id)| RebaseMapRow {
                        fork: f.clone(),
                        kind: *kind,
                        old_id: *old_id,
                        new_id,
                    })
                    .collect())
            }

            fn embeddings(
                &self,
                model: i64,
            ) -> Result<Box<dyn Iterator<Item = Result<EmbeddingRow>> + '_>> {
                let rows: Vec<EmbeddingRow> = self
                    .$state()
                    .embeddings
                    .range((model, i64::MIN)..=(model, i64::MAX))
                    .map(|(_, r)| r.clone())
                    .collect();
                Ok(Box::new(rows.into_iter().map(Ok)))
            }

            fn text_doc(&self, value: i64) -> Result<Option<TextDoc>> {
                Ok(self.$state().text_docs.get(&value).cloned())
            }

            fn text_postings(&self, token: &str) -> Result<Vec<(i64, Vec<u32>)>> {
                Ok(self
                    .$state()
                    .postings
                    .range((token.to_string(), i64::MIN)..=(token.to_string(), i64::MAX))
                    .map(|((_, v), pos)| (*v, pos.clone()))
                    .collect())
            }

            fn text_tokens_with_prefix(&self, prefix: &str) -> Result<Vec<String>> {
                let mut out: Vec<String> = Vec::new();
                for ((tok, _), _) in self.$state().postings.range((prefix.to_string(), i64::MIN)..) {
                    if !tok.starts_with(prefix) {
                        break;
                    }
                    if out.last() != Some(tok) {
                        out.push(tok.clone());
                    }
                }
                Ok(out)
            }

            fn text_stats(&self) -> Result<(u64, u64)> {
                let st = self.$state();
                Ok((st.text_docs.len() as u64, st.text_total))
            }
        }
    };
}

/// A snapshot reader of a [`MemStore`].
#[derive(Debug)]
// @tg: implements:: [[openspec:storage-trait#Snapshot reads]] {since: "2026-10-27"}
pub struct MemReader {
    state: Arc<State>,
}

impl MemReader {
    fn state(&self) -> &State {
        &self.state
    }
}

read_impl!(MemReader, state, sync);

/// Clears the store's writer flag when the transaction ends, however it ends.
#[derive(Debug)]
struct WriteGuard(Arc<Shared>);

impl Drop for WriteGuard {
    fn drop(&mut self) {
        self.0.writing.store(false, Ordering::Release);
    }
}

/// The write transaction of a [`MemStore`].
#[derive(Debug)]
pub struct MemWriter {
    state: State,
    guard: WriteGuard,
}

impl MemWriter {
    fn state(&self) -> &State {
        &self.state
    }
}

read_impl!(MemWriter, state);

impl WriteStore for MemWriter {
    fn set_meta(&mut self, key: &str, value: i64) -> Result<()> {
        self.state.meta.insert(key.to_string(), value);
        Ok(())
    }

    fn insert_term(&mut self, id: i64, row: &TermRow) -> Result<()> {
        let key = row.key();
        if self.state.terms.contains_key(&id) {
            return Err(duplicate("term id", id));
        }
        if self.state.term_keys.contains_key(&key) {
            return Err(duplicate("term", format!("{:?}", row.lex)));
        }
        self.state.terms.insert(id, row.clone());
        self.state.term_keys.insert(key, id);
        Ok(())
    }

    fn insert_tx(&mut self, t: i64, instant: i64) -> Result<()> {
        if self.state.txs.contains_key(&t) {
            return Err(duplicate("transaction", t));
        }
        if self.state.tx_by_instant.contains_key(&instant) {
            return Err(duplicate("transaction instant", instant));
        }
        self.state.txs.insert(t, instant);
        self.state.tx_by_instant.insert(instant, t);
        Ok(())
    }

    fn insert_statement(&mut self, row: &StmtRow) -> Result<()> {
        if !row.live() {
            return Err(Error::storage("a statement is inserted live"));
        }
        if self.state.stmts.contains_key(&row.eid) {
            return Err(duplicate("statement", row.eid));
        }
        self.state.stmts.insert(row.eid, *row);
        self.state.live.insert(row);
        self.state.all.insert(row);
        self.state.log_add.insert((row.t_add, row.eid));
        Ok(())
    }

    fn retract(&mut self, eid: i64, t: i64, kind: RetKind) -> Result<bool> {
        let Some(row) = self.state.stmts.get_mut(&eid) else {
            return Ok(false);
        };
        if !row.live() {
            return Ok(false);
        }
        row.t_ret = Some(t);
        row.ret_kind = Some(kind as i64);
        let row = *row;
        self.state.live.remove(&row);
        self.state.log_ret.insert((t, eid));
        Ok(true)
    }

    fn add_pred_multi(&mut self, p: i64) -> Result<bool> {
        Ok(self.state.pred_multi.insert(p))
    }

    fn put_volatile(&mut self, s: i64, key: i64, row: VolatileRow) -> Result<()> {
        self.state.volatile.insert((s, key), row);
        Ok(())
    }

    fn delete_volatile(&mut self, s: i64, key: i64) -> Result<bool> {
        Ok(self.state.volatile.remove(&(s, key)).is_some())
    }

    fn put_lease(&mut self, s: i64, key: i64, row: LeaseRow) -> Result<()> {
        self.state.leases.insert((s, key), row);
        Ok(())
    }

    fn delete_lease(&mut self, s: i64, key: i64) -> Result<bool> {
        Ok(self.state.leases.remove(&(s, key)).is_some())
    }

    fn insert_embedding(&mut self, row: &EmbeddingRow) -> Result<()> {
        let k = (row.model, row.eid);
        if self.state.embeddings.contains_key(&k) {
            return Err(duplicate("embedding", format!("{k:?}")));
        }
        self.state.embeddings.insert(k, row.clone());
        Ok(())
    }

    fn delete_embedding(&mut self, model: i64, eid: i64) -> Result<()> {
        self.state.embeddings.remove(&(model, eid));
        Ok(())
    }

    fn seal_keys(&self) -> std::sync::Arc<tm_core::seal::SealKeys> {
        self.state.keys.0.clone()
    }

    fn put_lineage(&mut self, role: Role, row: &LineageRow) -> Result<()> {
        self.state.lineage.insert(role.as_str(), row.clone());
        Ok(())
    }

    fn insert_seal_key(
        &mut self,
        subject: i64,
        generation: i64,
        key: Option<&[u8]>,
        provider_ref: Option<&str>,
        created_t: i64,
    ) -> Result<()> {
        if self.state.seal_keys.contains_key(&(subject, generation)) {
            return Err(duplicate("seal_key", format!("({subject}, {generation})")));
        }
        self.state.seal_keys.insert(
            (subject, generation),
            (
                created_t,
                None,
                key.map(<[u8]>::to_vec),
                provider_ref.map(str::to_string),
            ),
        );
        Ok(())
    }

    fn destroy_seal_key(&mut self, subject: i64, generation: i64, t: i64) -> Result<()> {
        match self.state.seal_keys.get_mut(&(subject, generation)) {
            Some(row) if row.1.is_none() => {
                row.1 = Some(t);
                row.2 = None;
                Ok(())
            }
            _ => Err(tm_core::Error::storage("no live sealing key to destroy")),
        }
    }

    fn random_bytes(&mut self, n: usize) -> Result<Vec<u8>> {
        // an in-memory oracle for tests: not a source of secrets
        let mut x = self.state.seal_keys.len() as u64 + 0x9E37_79B9_7F4A_7C15;
        Ok((0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect())
    }

    fn insert_origin(&mut self, row: &tm_core::sync::OriginRow) -> Result<()> {
        self.state
            .origins
            .entry(row.n)
            .or_insert_with(|| row.clone());
        Ok(())
    }

    fn insert_origin_range(&mut self, r: &tm_core::sync::OriginRange) -> Result<()> {
        self.state
            .origin_ranges
            .insert((r.kind as u8, r.hi, r.origin));
        Ok(())
    }

    fn insert_merged_from(
        &mut self,
        eid: i64,
        origin: u16,
        origin_t: i64,
        instant: i64,
    ) -> Result<()> {
        if self.state.merged_from.contains_key(&eid) {
            return Err(duplicate("merged_from", eid.to_string()));
        }
        self.state
            .merged_from
            .insert(eid, (origin, origin_t, instant));
        Ok(())
    }

    fn advance_sync_peer(
        &mut self,
        uuid: &str,
        received_to_t: Option<i64>,
        sent_to_t: Option<i64>,
    ) -> Result<()> {
        let e = self
            .state
            .sync_peers
            .entry(uuid.to_string())
            .or_insert((0, 0));
        e.0 = e.0.max(received_to_t.unwrap_or(0));
        e.1 = e.1.max(sent_to_t.unwrap_or(0));
        Ok(())
    }

    fn clear_sync_peers(&mut self) -> Result<()> {
        self.state.sync_peers.clear();
        Ok(())
    }

    fn insert_merge_map(&mut self, row: &MergeMapRow) -> Result<()> {
        let k = (row.fork.clone(), row.kind, row.child_id);
        if self.state.merge_map.contains_key(&k) {
            return Err(duplicate("merge_map", format!("{k:?}")));
        }
        self.state.merge_map.insert(k, row.parent_id);
        Ok(())
    }

    fn set_merge_cursor(&mut self, fork: &str, last_child_t: i64) -> Result<()> {
        self.state
            .merge_cursor
            .insert(fork.to_string(), last_child_t);
        Ok(())
    }

    fn insert_merge_source(&mut self, row: &MergeSourceRow) -> Result<()> {
        let k = (
            row.eid,
            row.merge_t,
            row.op,
            row.fork.clone(),
            row.child_eid,
        );
        if self.state.merge_source.contains_key(&k) {
            return Err(duplicate("merge_source", format!("{k:?}")));
        }
        self.state
            .merge_source
            .insert(k, (row.child_t, row.child_instant));
        Ok(())
    }

    fn insert_rebase_map(&mut self, row: &RebaseMapRow) -> Result<()> {
        let k = (row.fork.clone(), row.kind, row.old_id);
        if self.state.rebase_map.contains_key(&k) {
            return Err(duplicate("rebase_map", format!("{k:?}")));
        }
        self.state.rebase_map.insert(k, row.new_id);
        Ok(())
    }

    fn text_insert(
        &mut self,
        value: i64,
        doc: &TextDoc,
        tokens: &[(String, Vec<u32>)],
    ) -> Result<bool> {
        if self.state.text_docs.contains_key(&value) {
            return Ok(false);
        }
        self.state.text_docs.insert(value, doc.clone());
        self.state.text_total += u64::from(doc.len);
        for (tok, pos) in tokens {
            self.state
                .postings
                .insert((tok.clone(), value), pos.clone());
        }
        Ok(true)
    }

    fn text_clear(&mut self) -> Result<()> {
        self.state.text_docs.clear();
        self.state.postings.clear();
        self.state.text_total = 0;
        Ok(())
    }
}

impl WriteTxn for MemWriter {
    fn commit(self: Box<Self>) -> Result<()> {
        let MemWriter { state, guard } = *self;
        *guard.0.state.lock().expect("mem store") = Arc::new(state);
        Ok(())
    }

    fn abort(self: Box<Self>) -> Result<()> {
        Ok(())
    }
}

#[derive(Debug, Default)]
struct Shared {
    state: Mutex<Arc<State>>,
    writing: AtomicBool,
}

/// The in-memory reference store.
///
/// ```
/// use tm_store::{mem::MemStore, Backend, Pattern, Scope, StmtRow, ReadStore};
///
/// let store = MemStore::new();
/// let mut w = store.write()?;
/// w.insert_statement(&StmtRow { eid: 1, s: 2, p: 3, o: 4, t_add: 1, t_ret: None, v_from: None, v_to: None, ret_kind: None })?;
/// w.commit()?;
/// let r = store.read()?;
/// assert_eq!(r.scan(Pattern::new(Some(2), None, None), Scope::Live)?.count(), 1);
/// # Ok::<(), tm_core::Error>(())
/// ```
#[derive(Clone, Debug, Default)]
pub struct MemStore {
    shared: Arc<Shared>,
}

impl MemStore {
    /// An empty store.
    pub fn new() -> MemStore {
        MemStore::default()
    }
}

impl Backend for MemStore {
    fn name(&self) -> &'static str {
        "memory"
    }

    fn read(&self) -> Result<Box<dyn ReadStore + Send>> {
        let state = self.shared.state.lock().expect("mem store").clone();
        Ok(Box::new(MemReader { state }))
    }

    fn write(&self) -> Result<Box<dyn WriteTxn>> {
        if self.shared.writing.swap(true, Ordering::AcqRel) {
            return Err(Error::storage("a write transaction is already open"));
        }
        let state = (**self.shared.state.lock().expect("mem store")).clone();
        Ok(Box::new(MemWriter {
            state,
            guard: WriteGuard(self.shared.clone()),
        }))
    }
}
