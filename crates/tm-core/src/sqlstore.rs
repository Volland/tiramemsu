//! The storage traits over a SQL [`Executor`]: a SQLite file read and written as a
//! [`ReadStore`] / [`WriteStore`].
//!
//! Lossless conversion between backends (`tiramemsu::convert`) copies through
//! these traits. The statements are the ones the SQL engine issues for the same
//! purpose. The text index is FTS5 here and is rebuilt after a copy, so the text
//! operations of the traits are no-ops on this store.

use std::cell::RefCell;

use crate::error::{Error, Result};
use crate::exec::{Executor, SqlValue};
use crate::lineage::{
    LineageRow, MapKind, MergeMapRow, MergeSourceOp, MergeSourceRow, RebaseMapRow, Role,
};
use crate::report::RetKind;
use crate::store::{
    EmbeddingRow, LeaseRow, Pattern, ReadStore, RowIter, Scope, StmtRow, TermRow, TextDoc,
    VolatileRow, WriteStore,
};
use crate::term::TermKey;

const COLS: &str = "eid, s, p, o, t_add, t_ret, v_from, v_to, ret_kind";

fn row_of(r: &[SqlValue]) -> StmtRow {
    let i = |k: usize| r[k].as_i64();
    StmtRow {
        eid: i(0).unwrap_or(0),
        s: i(1).unwrap_or(0),
        p: i(2).unwrap_or(0),
        o: i(3).unwrap_or(0),
        t_add: i(4).unwrap_or(0),
        t_ret: i(5),
        v_from: i(6),
        v_to: i(7),
        ret_kind: i(8),
    }
}

/// The connection of a [`SqlStore`]: borrowed from a caller, or owned by a
/// transaction of [`SqlBackend`].
enum Conn<'a> {
    Borrowed(&'a mut dyn Executor),
    Owned(Box<dyn Executor>),
    /// A finished backend transaction: its connection went back to the backend.
    Gone,
}

impl Conn<'_> {
    fn get(&mut self) -> Result<&mut dyn Executor> {
        match self {
            Conn::Borrowed(e) => Ok(&mut **e),
            Conn::Owned(e) => Ok(e.as_mut()),
            Conn::Gone => Err(Error::storage("the SQLite transaction already ended")),
        }
    }
}

/// Where a backend transaction's connection goes when it ends.
type Slot = std::sync::Arc<std::sync::Mutex<Option<Box<dyn Executor>>>>;

/// A SQLite connection in an open transaction, seen through the storage traits.
pub struct SqlStore<'a> {
    exec: RefCell<Conn<'a>>,
    /// Set for a transaction of [`SqlBackend`]: the slot its connection returns to.
    home: Option<Slot>,
    /// The key manager that opens `SEALED` terms (see [`SqlStore::with_keys`]).
    keys: Option<std::sync::Arc<crate::seal::SealKeys>>,
}

impl<'a> SqlStore<'a> {
    /// This store with the key manager of its database, so sealed terms can be read.
    #[must_use]
    pub fn with_keys(mut self, keys: std::sync::Arc<crate::seal::SealKeys>) -> SqlStore<'a> {
        self.keys = Some(keys);
        self
    }

    /// Wraps a connection; the caller owns the transaction around it.
    pub fn new(exec: &'a mut dyn Executor) -> SqlStore<'a> {
        SqlStore {
            exec: RefCell::new(Conn::Borrowed(exec)),
            home: None,
            keys: None,
        }
    }

    /// Ends a backend transaction (commit or rollback) and returns its
    /// connection to the backend; a no-op on a borrowed connection.
    fn finish(&mut self, commit: bool) -> Result<()> {
        let Some(home) = self.home.take() else {
            return Ok(());
        };
        let conn = std::mem::replace(self.exec.get_mut(), Conn::Gone);
        let Conn::Owned(mut exec) = conn else {
            return Ok(());
        };
        let r = if commit {
            exec.commit()
        } else {
            exec.rollback()
        };
        if let Ok(mut slot) = home.lock() {
            *slot = Some(exec);
        }
        r
    }

    fn rows(&self, sql: &str, params: &[SqlValue]) -> Result<Vec<Vec<SqlValue>>> {
        self.exec
            .try_borrow_mut()
            .map_err(|_| Error::Reentrant)?
            .get()?
            .rows(sql, params)
    }

    fn one(&self, sql: &str, params: &[SqlValue]) -> Result<Option<i64>> {
        self.exec
            .try_borrow_mut()
            .map_err(|_| Error::Reentrant)?
            .get()?
            .query_i64(sql, params)
    }

    fn execute(&self, sql: &str, params: &[SqlValue]) -> Result<usize> {
        self.exec
            .try_borrow_mut()
            .map_err(|_| Error::Reentrant)?
            .get()?
            .execute(sql, params)
    }

    fn stmts(&self, sql: &str, params: &[SqlValue]) -> Result<RowIter<'_>> {
        let rows: Vec<Result<StmtRow>> = self
            .rows(sql, params)?
            .iter()
            .map(|r| Ok(row_of(r)))
            .collect();
        Ok(Box::new(rows.into_iter()))
    }
}

impl ReadStore for SqlStore<'_> {
    fn meta(&self, key: &str) -> Result<Option<i64>> {
        self.one(
            "SELECT value FROM meta WHERE key = ?1",
            &[SqlValue::from(key)],
        )
    }

    fn term(&self, id: i64) -> Result<Option<TermRow>> {
        let mut exec = self.exec.try_borrow_mut().map_err(|_| Error::Reentrant)?;
        Ok(crate::term::load_term(exec.get()?, id)?.map(|t| TermRow {
            tag: t.tag as u8,
            lex: t.lex,
            dt: t.dt.map(|d| d.raw()),
            lang: t.lang,
            num: t.num,
        }))
    }

    fn unseal(&self, lex: &str) -> Result<crate::Value> {
        let keys = self
            .keys
            .clone()
            .ok_or_else(|| Error::unsupported("sealed values without a key manager"))?;
        let mut exec = self.exec.try_borrow_mut().map_err(|_| Error::Reentrant)?;
        keys.unseal(&mut crate::seal::SqlKeys(exec.get()?), lex)
    }

    fn erased_subjects_since(&self, t: i64) -> Result<Vec<i64>> {
        let rows = match self.rows(
            "SELECT DISTINCT subject FROM seal_key k WHERE destroyed_t > ?1 \
             AND NOT EXISTS (SELECT 1 FROM seal_key l WHERE l.subject = k.subject \
             AND l.destroyed_t IS NULL) ORDER BY subject",
            &[SqlValue::Integer(t)],
        ) {
            Ok(r) => r,
            // a file older than the sealing format has no keys
            Err(e) if e.to_string().contains("no such table") => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        Ok(rows.iter().filter_map(|r| r[0].as_i64()).collect())
    }

    fn term_id(&self, k: &TermKey) -> Result<Option<i64>> {
        self.one(
            "SELECT id FROM term WHERE tag = +?1 AND lex = +?2 \
             AND ifnull(dt, 0) = ifnull(+?3, 0) AND ifnull(lang, '') = ifnull(+?4, '')",
            &[
                SqlValue::Integer(i64::from(k.tag)),
                SqlValue::Text(k.lex.clone()),
                SqlValue::from(k.dt),
                k.lang.clone().map_or(SqlValue::Null, SqlValue::Text),
            ],
        )
    }

    fn tx_instant(&self, t: i64) -> Result<Option<i64>> {
        self.one(
            "SELECT instant FROM tx WHERE t = ?1",
            &[SqlValue::Integer(t)],
        )
    }

    fn tx_at_or_before(&self, instant: i64) -> Result<i64> {
        Ok(self
            .one(
                "SELECT coalesce(max(t), 0) FROM tx WHERE instant <= ?1",
                &[SqlValue::Integer(instant)],
            )?
            .unwrap_or(0))
    }

    fn statement(&self, eid: i64) -> Result<Option<StmtRow>> {
        Ok(self
            .rows(
                &format!("SELECT {COLS} FROM triple WHERE eid = ?1"),
                &[SqlValue::Integer(eid)],
            )?
            .first()
            .map(|r| row_of(r)))
    }

    fn scan(&self, pat: Pattern, scope: Scope) -> Result<RowIter<'_>> {
        let mut conds = Vec::new();
        let mut params = Vec::new();
        for (col, v) in [("s", pat.s), ("p", pat.p), ("o", pat.o)] {
            if let Some(v) = v {
                params.push(SqlValue::Integer(v));
                conds.push(format!("{col} = +?{}", params.len()));
            }
        }
        if scope == Scope::Live {
            conds.push("t_ret IS NULL".to_string());
        }
        let where_ = if conds.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", conds.join(" AND "))
        };
        self.stmts(&format!("SELECT {COLS} FROM triple{where_}"), &params)
    }

    fn added_since(&self, t: i64) -> Result<RowIter<'_>> {
        self.stmts(
            &format!("SELECT {COLS} FROM triple WHERE t_add > ?1 ORDER BY t_add, eid"),
            &[SqlValue::Integer(t)],
        )
    }

    fn retracted_since(&self, t: i64) -> Result<RowIter<'_>> {
        self.stmts(
            &format!("SELECT {COLS} FROM triple WHERE t_ret > ?1 ORDER BY t_ret, eid"),
            &[SqlValue::Integer(t)],
        )
    }

    fn pred_multi(&self, p: i64) -> Result<bool> {
        Ok(self
            .one(
                "SELECT p FROM pred_multi WHERE p = ?1",
                &[SqlValue::Integer(p)],
            )?
            .is_some())
    }

    fn pred_multi_all(&self) -> Result<Vec<i64>> {
        Ok(self
            .rows("SELECT p FROM pred_multi ORDER BY p", &[])?
            .iter()
            .filter_map(|r| r[0].as_i64())
            .collect())
    }

    fn volatile(&self, s: i64, key: i64) -> Result<Option<VolatileRow>> {
        Ok(self
            .rows(
                "SELECT value, updated_at FROM volatile WHERE s = ?1 AND key = ?2",
                &[SqlValue::Integer(s), SqlValue::Integer(key)],
            )?
            .first()
            .map(|r| VolatileRow {
                value: r[0].as_i64().unwrap_or(0),
                updated_at: r[1].as_i64().unwrap_or(0),
            }))
    }

    fn volatile_all(&self) -> Result<Vec<(i64, i64, VolatileRow)>> {
        Ok(self
            .rows(
                "SELECT s, key, value, updated_at FROM volatile ORDER BY s, key",
                &[],
            )?
            .iter()
            .map(|r| {
                let i = |k: usize| r[k].as_i64().unwrap_or(0);
                (
                    i(0),
                    i(1),
                    VolatileRow {
                        value: i(2),
                        updated_at: i(3),
                    },
                )
            })
            .collect())
    }

    fn lease(&self, s: i64, key: i64) -> Result<Option<LeaseRow>> {
        Ok(self
            .rows(
                "SELECT holder, claimed_at, expires_at FROM lease WHERE s = ?1 AND key = ?2",
                &[SqlValue::Integer(s), SqlValue::Integer(key)],
            )?
            .first()
            .map(|r| LeaseRow {
                holder: r[0].as_i64().unwrap_or(0),
                claimed_at: r[1].as_i64().unwrap_or(0),
                expires_at: r[2].as_i64().unwrap_or(0),
            }))
    }

    fn lease_all(&self) -> Result<Vec<(i64, i64, LeaseRow)>> {
        Ok(self
            .rows(
                "SELECT s, key, holder, claimed_at, expires_at FROM lease ORDER BY s, key",
                &[],
            )?
            .iter()
            .map(|r| {
                let i = |k: usize| r[k].as_i64().unwrap_or(0);
                (
                    i(0),
                    i(1),
                    LeaseRow {
                        holder: i(2),
                        claimed_at: i(3),
                        expires_at: i(4),
                    },
                )
            })
            .collect())
    }

    fn embedding(&self, model: i64, eid: i64) -> Result<Option<EmbeddingRow>> {
        Ok(self
            .rows(
                "SELECT model, eid, t, bits, vec FROM embedding WHERE model = ?1 AND eid = ?2",
                &[SqlValue::Integer(model), SqlValue::Integer(eid)],
            )?
            .first()
            .map(|r| embedding_of(r)))
    }

    fn embeddings(
        &self,
        model: i64,
    ) -> Result<Box<dyn Iterator<Item = Result<EmbeddingRow>> + '_>> {
        let rows: Vec<Result<EmbeddingRow>> = self
            .rows(
                "SELECT model, eid, t, bits, vec FROM embedding WHERE model = ?1 ORDER BY eid",
                &[SqlValue::Integer(model)],
            )?
            .iter()
            .map(|r| Ok(embedding_of(r)))
            .collect();
        Ok(Box::new(rows.into_iter()))
    }

    fn embeddings_all(&self) -> Result<Vec<EmbeddingRow>> {
        Ok(self
            .rows(
                "SELECT model, eid, t, bits, vec FROM embedding ORDER BY model, eid",
                &[],
            )?
            .iter()
            .map(|r| embedding_of(r))
            .collect())
    }

    fn lineage(&self, role: Role) -> Result<Option<LineageRow>> {
        let rows = self.rows(
            "SELECT uuid, created_instant, fork_t, base_t, hw_stmt, hw_node, hw_bnode \
             FROM lineage WHERE role = ?1",
            &[SqlValue::from(role.as_str())],
        )?;
        Ok(rows.first().map(|r| LineageRow {
            uuid: r[0].as_str().unwrap_or_default().to_string(),
            created_instant: r[1].as_i64().unwrap_or(0),
            fork_t: r[2].as_i64(),
            base_t: r[3].as_i64(),
            hw_stmt: r[4].as_i64(),
            hw_node: r[5].as_i64(),
            hw_bnode: r[6].as_i64(),
        }))
    }

    fn merge_map_get(&self, fork: &str, kind: MapKind, child_id: i64) -> Result<Option<i64>> {
        let rows = self.rows(
            "SELECT parent_id FROM merge_map WHERE fork = ?1 AND kind = ?2 AND child_id = ?3",
            &[
                SqlValue::from(fork),
                SqlValue::Integer(kind.as_i64()),
                SqlValue::Integer(child_id),
            ],
        )?;
        Ok(rows.first().and_then(|r| r[0].as_i64()))
    }

    fn merge_map_for_fork(&self, fork: &str) -> Result<Vec<MergeMapRow>> {
        let rows = self.rows(
            "SELECT fork, kind, child_id, parent_id FROM merge_map \
             WHERE fork = ?1 ORDER BY kind, child_id",
            &[SqlValue::from(fork)],
        )?;
        rows.iter().map(|r| merge_map_of(r)).collect()
    }

    fn merge_map_all(&self) -> Result<Vec<MergeMapRow>> {
        let rows = self.rows(
            "SELECT fork, kind, child_id, parent_id FROM merge_map ORDER BY fork, kind, child_id",
            &[],
        )?;
        rows.iter().map(|r| merge_map_of(r)).collect()
    }

    fn merge_cursor(&self, fork: &str) -> Result<Option<i64>> {
        let rows = self.rows(
            "SELECT last_child_t FROM merge_cursor WHERE fork = ?1",
            &[SqlValue::from(fork)],
        )?;
        Ok(rows.first().and_then(|r| r[0].as_i64()))
    }

    fn merge_cursor_all(&self) -> Result<Vec<(String, i64)>> {
        let rows = self.rows(
            "SELECT fork, last_child_t FROM merge_cursor ORDER BY fork",
            &[],
        )?;
        Ok(rows
            .iter()
            .map(|r| {
                (
                    r[0].as_str().unwrap_or_default().to_string(),
                    r[1].as_i64().unwrap_or(0),
                )
            })
            .collect())
    }

    fn merge_source_for_eid(&self, eid: i64) -> Result<Vec<MergeSourceRow>> {
        let rows = self.rows(
            "SELECT eid, merge_t, op, fork, child_eid, child_t, child_instant FROM merge_source \
             WHERE eid = ?1 ORDER BY merge_t, op, fork, child_eid",
            &[SqlValue::Integer(eid)],
        )?;
        rows.iter().map(|r| merge_source_of(r)).collect()
    }

    fn seal_key_row(&self, subject: i64, generation: i64) -> Result<Option<crate::seal::KeyRow>> {
        let mut exec = self.exec.try_borrow_mut().map_err(|_| Error::Reentrant)?;
        crate::seal::KeyRows::row(&mut crate::seal::SqlKeys(exec.get()?), subject, generation)
    }

    fn seal_key_latest(&self, subject: i64) -> Result<Option<(i64, bool)>> {
        let mut exec = self.exec.try_borrow_mut().map_err(|_| Error::Reentrant)?;
        crate::seal::KeyRows::latest(&mut crate::seal::SqlKeys(exec.get()?), subject)
    }

    fn seal_key_live(&self, subject: i64) -> Result<Option<(i64, Option<String>)>> {
        let mut exec = self.exec.try_borrow_mut().map_err(|_| Error::Reentrant)?;
        crate::seal::KeyRows::live(&mut crate::seal::SqlKeys(exec.get()?), subject)
    }

    fn seal_keys_all(&self) -> Result<Vec<crate::store::SealKeyRow>> {
        let rows = match self.rows(
            "SELECT subject, generation, created_t, destroyed_t, key, provider_ref \
             FROM seal_key ORDER BY subject, generation",
            &[],
        ) {
            Ok(r) => r,
            Err(e) if e.to_string().contains("no such table") => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        Ok(rows
            .iter()
            .map(|r| crate::store::SealKeyRow {
                subject: r[0].as_i64().unwrap_or(0),
                generation: r[1].as_i64().unwrap_or(0),
                created_t: r[2].as_i64().unwrap_or(0),
                destroyed_t: r[3].as_i64(),
                key: match &r[4] {
                    SqlValue::Blob(b) => Some(b.clone()),
                    _ => None,
                },
                provider_ref: r[5].as_str().map(str::to_string),
            })
            .collect())
    }

    fn seal_key_generations(&self, subject: i64) -> Result<Vec<(i64, i64, Option<i64>)>> {
        let rows = match self.rows(
            "SELECT generation, created_t, destroyed_t FROM seal_key WHERE subject = ?1 ORDER BY generation",
            &[SqlValue::Integer(subject)],
        ) {
            Ok(r) => r,
            Err(e) if e.to_string().contains("no such table") => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        Ok(rows
            .iter()
            .map(|r| {
                (
                    r[0].as_i64().unwrap_or(0),
                    r[1].as_i64().unwrap_or(0),
                    r[2].as_i64(),
                )
            })
            .collect())
    }

    fn origins(&self) -> Result<Vec<crate::sync::OriginRow>> {
        let rows = match self.rows(
            "SELECT n, uuid, label, registered_t FROM origin ORDER BY n",
            &[],
        ) {
            Ok(r) => r,
            Err(e) if e.to_string().contains("no such table") => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        Ok(rows
            .iter()
            .map(|r| crate::sync::OriginRow {
                n: r[0].as_i64().unwrap_or(0) as u16,
                uuid: r[1].as_str().unwrap_or_default().to_string(),
                label: r[2].as_str().map(str::to_string),
                registered_t: r[3].as_i64().unwrap_or(0),
            })
            .collect())
    }

    fn origin_ranges(&self) -> Result<Vec<crate::sync::OriginRange>> {
        use crate::sync::{IdKind, OriginRange};
        let rows = match self.rows(
            "SELECT kind, hi, origin FROM origin_range ORDER BY kind, hi",
            &[],
        ) {
            Ok(r) => r,
            Err(e) if e.to_string().contains("no such table") => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        Ok(rows
            .iter()
            .map(|r| OriginRange {
                kind: match r[0].as_i64() {
                    Some(1) => IdKind::Node,
                    Some(2) => IdKind::BNode,
                    _ => IdKind::Stmt,
                },
                hi: r[1].as_i64().unwrap_or(0) as u64,
                origin: r[2].as_i64().unwrap_or(0) as u16,
            })
            .collect())
    }

    fn merged_from_all(&self) -> Result<Vec<(i64, u16, i64, i64)>> {
        let rows = match self.rows(
            "SELECT eid, origin, origin_t, origin_instant FROM merged_from ORDER BY eid",
            &[],
        ) {
            Ok(r) => r,
            Err(e) if e.to_string().contains("no such table") => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        Ok(rows
            .iter()
            .map(|r| {
                (
                    r[0].as_i64().unwrap_or(0),
                    r[1].as_i64().unwrap_or(0) as u16,
                    r[2].as_i64().unwrap_or(0),
                    r[3].as_i64().unwrap_or(0),
                )
            })
            .collect())
    }

    fn sync_peers(&self) -> Result<Vec<(String, i64, i64)>> {
        let rows = match self.rows(
            "SELECT uuid, received_to_t, sent_to_t FROM sync_peer ORDER BY uuid",
            &[],
        ) {
            Ok(r) => r,
            Err(e) if e.to_string().contains("no such table") => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        Ok(rows
            .iter()
            .map(|r| {
                (
                    r[0].as_str().unwrap_or_default().to_string(),
                    r[1].as_i64().unwrap_or(0),
                    r[2].as_i64().unwrap_or(0),
                )
            })
            .collect())
    }

    fn merged_from_rows(&self, eid: i64) -> Result<Vec<(u16, i64, i64)>> {
        let rows = match self.rows(
            "SELECT origin, origin_t, origin_instant FROM merged_from WHERE eid = ?1",
            &[SqlValue::Integer(eid)],
        ) {
            Ok(r) => r,
            Err(e) if e.to_string().contains("no such table") => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        Ok(rows
            .iter()
            .map(|r| {
                (
                    r[0].as_i64().unwrap_or(0) as u16,
                    r[1].as_i64().unwrap_or(0),
                    r[2].as_i64().unwrap_or(0),
                )
            })
            .collect())
    }

    fn merge_source_for_tx(&self, fork: &str, merge_t: i64) -> Result<Vec<MergeSourceRow>> {
        let rows = self.rows(
            "SELECT eid, merge_t, op, fork, child_eid, child_t, child_instant FROM merge_source \
             WHERE fork = ?1 AND merge_t = ?2 ORDER BY op, eid, child_eid",
            &[SqlValue::from(fork), SqlValue::Integer(merge_t)],
        )?;
        rows.iter().map(|r| merge_source_of(r)).collect()
    }

    fn merge_source_all(&self) -> Result<Vec<MergeSourceRow>> {
        let rows = self.rows(
            "SELECT eid, merge_t, op, fork, child_eid, child_t, child_instant FROM merge_source \
             ORDER BY eid, merge_t, op, fork, child_eid",
            &[],
        )?;
        rows.iter().map(|r| merge_source_of(r)).collect()
    }

    fn rebase_map_get(&self, fork: &str, kind: MapKind, old_id: i64) -> Result<Option<i64>> {
        let rows = self.rows(
            "SELECT new_id FROM rebase_map WHERE fork = ?1 AND kind = ?2 AND old_id = ?3",
            &[
                SqlValue::from(fork),
                SqlValue::Integer(kind.as_i64()),
                SqlValue::Integer(old_id),
            ],
        )?;
        Ok(rows.first().and_then(|r| r[0].as_i64()))
    }

    fn rebase_map_all(&self) -> Result<Vec<RebaseMapRow>> {
        let rows = self.rows(
            "SELECT fork, kind, old_id, new_id FROM rebase_map ORDER BY fork, kind, old_id",
            &[],
        )?;
        rows.iter().map(|r| rebase_map_of(r)).collect()
    }

    fn text_doc(&self, _value: i64) -> Result<Option<TextDoc>> {
        Ok(None)
    }

    fn text_postings(&self, _token: &str) -> Result<Vec<(i64, Vec<u32>)>> {
        Ok(Vec::new())
    }

    fn text_tokens_with_prefix(&self, _prefix: &str) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    fn text_stats(&self) -> Result<(u64, u64)> {
        Ok((0, 0))
    }
}

fn embedding_of(r: &[SqlValue]) -> EmbeddingRow {
    EmbeddingRow {
        model: r[0].as_i64().unwrap_or(0),
        eid: r[1].as_i64().unwrap_or(0),
        t: r[2].as_i64().unwrap_or(0),
        bits: r[3].as_blob().unwrap_or_default().to_vec(),
        vec: r[4].as_blob().unwrap_or_default().to_vec(),
    }
}

impl WriteStore for SqlStore<'_> {
    fn set_meta(&mut self, key: &str, value: i64) -> Result<()> {
        self.execute(
            "INSERT INTO meta(key, value) VALUES (?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            &[SqlValue::from(key), SqlValue::Integer(value)],
        )?;
        Ok(())
    }

    fn insert_term(&mut self, id: i64, row: &TermRow) -> Result<()> {
        self.execute(
            "INSERT INTO term(id, tag, lex, dt, lang, num) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            &[
                SqlValue::Integer(id),
                SqlValue::Integer(i64::from(row.tag)),
                SqlValue::Text(row.lex.clone()),
                SqlValue::from(row.dt),
                row.lang.clone().map_or(SqlValue::Null, SqlValue::Text),
                SqlValue::from(row.num),
            ],
        )?;
        Ok(())
    }

    fn insert_tx(&mut self, t: i64, instant: i64) -> Result<()> {
        self.execute(
            "INSERT INTO tx(t, instant) VALUES (?1, ?2)",
            &[SqlValue::Integer(t), SqlValue::Integer(instant)],
        )?;
        Ok(())
    }

    fn insert_statement(&mut self, r: &StmtRow) -> Result<()> {
        if !r.live() {
            return Err(Error::storage("a statement is inserted live"));
        }
        self.execute(
            "INSERT INTO triple(eid, s, p, o, t_add, v_from, v_to) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            &[
                SqlValue::Integer(r.eid),
                SqlValue::Integer(r.s),
                SqlValue::Integer(r.p),
                SqlValue::Integer(r.o),
                SqlValue::Integer(r.t_add),
                SqlValue::from(r.v_from),
                SqlValue::from(r.v_to),
            ],
        )?;
        Ok(())
    }

    fn retract(&mut self, eid: i64, t: i64, kind: RetKind) -> Result<bool> {
        Ok(self.execute(
            "UPDATE triple SET t_ret = ?1, ret_kind = ?2 WHERE eid = ?3 AND t_ret IS NULL",
            &[
                SqlValue::Integer(t),
                SqlValue::Integer(kind as i64),
                SqlValue::Integer(eid),
            ],
        )? > 0)
    }

    fn add_pred_multi(&mut self, p: i64) -> Result<bool> {
        Ok(self.execute(
            "INSERT INTO pred_multi(p) SELECT ?1 WHERE NOT EXISTS (SELECT 1 FROM pred_multi WHERE p = ?1)",
            &[SqlValue::Integer(p)],
        )? > 0)
    }

    fn put_volatile(&mut self, s: i64, key: i64, row: VolatileRow) -> Result<()> {
        self.execute(
            "INSERT INTO volatile(s, key, value, updated_at) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(s, key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            &[
                SqlValue::Integer(s),
                SqlValue::Integer(key),
                SqlValue::Integer(row.value),
                SqlValue::Integer(row.updated_at),
            ],
        )?;
        Ok(())
    }

    fn delete_volatile(&mut self, s: i64, key: i64) -> Result<bool> {
        Ok(self.execute(
            "DELETE FROM volatile WHERE s = ?1 AND key = ?2",
            &[SqlValue::Integer(s), SqlValue::Integer(key)],
        )? > 0)
    }

    fn put_lease(&mut self, s: i64, key: i64, row: LeaseRow) -> Result<()> {
        self.execute(
            "INSERT INTO lease(s, key, holder, claimed_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(s, key) DO UPDATE SET holder = excluded.holder, \
             claimed_at = excluded.claimed_at, expires_at = excluded.expires_at",
            &[
                SqlValue::Integer(s),
                SqlValue::Integer(key),
                SqlValue::Integer(row.holder),
                SqlValue::Integer(row.claimed_at),
                SqlValue::Integer(row.expires_at),
            ],
        )?;
        Ok(())
    }

    fn delete_lease(&mut self, s: i64, key: i64) -> Result<bool> {
        Ok(self.execute(
            "DELETE FROM lease WHERE s = ?1 AND key = ?2",
            &[SqlValue::Integer(s), SqlValue::Integer(key)],
        )? > 0)
    }

    fn insert_embedding(&mut self, row: &EmbeddingRow) -> Result<()> {
        self.execute(
            "INSERT INTO embedding(model, eid, t, bits, vec) VALUES (?1, ?2, ?3, ?4, ?5)",
            &[
                SqlValue::Integer(row.model),
                SqlValue::Integer(row.eid),
                SqlValue::Integer(row.t),
                SqlValue::Blob(row.bits.clone()),
                SqlValue::Blob(row.vec.clone()),
            ],
        )?;
        Ok(())
    }

    fn put_lineage(&mut self, role: Role, row: &LineageRow) -> Result<()> {
        let opt = |v: Option<i64>| v.map_or(SqlValue::Null, SqlValue::Integer);
        self.execute(
            "INSERT OR REPLACE INTO lineage VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            &[
                SqlValue::from(role.as_str()),
                SqlValue::from(row.uuid.as_str()),
                opt(row.fork_t),
                opt(row.base_t),
                opt(row.hw_stmt),
                opt(row.hw_node),
                opt(row.hw_bnode),
                SqlValue::Integer(row.created_instant),
            ],
        )?;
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
        let mut exec = self.exec.try_borrow_mut().map_err(|_| Error::Reentrant)?;
        crate::seal::KeyRows::insert(
            &mut crate::seal::SqlKeys(exec.get()?),
            subject,
            generation,
            key,
            provider_ref,
            created_t,
        )
    }

    fn destroy_seal_key(&mut self, subject: i64, generation: i64, t: i64) -> Result<()> {
        let mut exec = self.exec.try_borrow_mut().map_err(|_| Error::Reentrant)?;
        crate::seal::KeyRows::destroy(
            &mut crate::seal::SqlKeys(exec.get()?),
            subject,
            generation,
            t,
        )
    }

    fn random_bytes(&mut self, n: usize) -> Result<Vec<u8>> {
        let mut exec = self.exec.try_borrow_mut().map_err(|_| Error::Reentrant)?;
        let r = exec
            .get()?
            .first_row("SELECT randomblob(?1)", &[SqlValue::Integer(n as i64)])?;
        r.and_then(|r| r[0].as_blob().map(<[u8]>::to_vec))
            .ok_or_else(|| Error::storage("the host gave no random bytes"))
    }

    fn insert_origin(&mut self, row: &crate::sync::OriginRow) -> Result<()> {
        self.execute(
            "INSERT OR IGNORE INTO origin(n, uuid, label, registered_t) VALUES (?1, ?2, ?3, ?4)",
            &[
                SqlValue::Integer(i64::from(row.n)),
                SqlValue::from(row.uuid.as_str()),
                row.label.as_deref().map_or(SqlValue::Null, SqlValue::from),
                SqlValue::Integer(row.registered_t),
            ],
        )?;
        Ok(())
    }

    fn insert_origin_range(&mut self, r: &crate::sync::OriginRange) -> Result<()> {
        self.execute(
            "INSERT OR IGNORE INTO origin_range(kind, hi, origin) VALUES (?1, ?2, ?3)",
            &[
                SqlValue::Integer(r.kind as i64),
                SqlValue::Integer(r.hi as i64),
                SqlValue::Integer(i64::from(r.origin)),
            ],
        )?;
        Ok(())
    }

    fn insert_merged_from(
        &mut self,
        eid: i64,
        origin: u16,
        origin_t: i64,
        instant: i64,
    ) -> Result<()> {
        self.execute(
            "INSERT INTO merged_from(eid, origin, origin_t, origin_instant) VALUES (?1, ?2, ?3, ?4)",
            &[
                SqlValue::Integer(eid),
                SqlValue::Integer(i64::from(origin)),
                SqlValue::Integer(origin_t),
                SqlValue::Integer(instant),
            ],
        )?;
        Ok(())
    }

    fn advance_sync_peer(
        &mut self,
        uuid: &str,
        received_to_t: Option<i64>,
        sent_to_t: Option<i64>,
    ) -> Result<()> {
        self.execute(
            "INSERT INTO sync_peer(uuid, received_to_t, sent_to_t) VALUES (?1, ?2, ?3) \
             ON CONFLICT(uuid) DO UPDATE SET \
               received_to_t = max(received_to_t, excluded.received_to_t), \
               sent_to_t = max(sent_to_t, excluded.sent_to_t)",
            &[
                SqlValue::from(uuid),
                SqlValue::Integer(received_to_t.unwrap_or(0)),
                SqlValue::Integer(sent_to_t.unwrap_or(0)),
            ],
        )?;
        Ok(())
    }

    fn clear_sync_peers(&mut self) -> Result<()> {
        self.execute("DELETE FROM sync_peer", &[])?;
        Ok(())
    }

    fn insert_merge_map(&mut self, row: &MergeMapRow) -> Result<()> {
        self.execute(
            "INSERT INTO merge_map(fork, kind, child_id, parent_id) VALUES (?1, ?2, ?3, ?4)",
            &[
                SqlValue::from(row.fork.as_str()),
                SqlValue::Integer(row.kind.as_i64()),
                SqlValue::Integer(row.child_id),
                SqlValue::Integer(row.parent_id),
            ],
        )?;
        Ok(())
    }

    fn set_merge_cursor(&mut self, fork: &str, last_child_t: i64) -> Result<()> {
        self.execute(
            "INSERT OR REPLACE INTO merge_cursor(fork, last_child_t) VALUES (?1, ?2)",
            &[SqlValue::from(fork), SqlValue::Integer(last_child_t)],
        )?;
        Ok(())
    }

    fn insert_merge_source(&mut self, row: &MergeSourceRow) -> Result<()> {
        self.execute(
            "INSERT INTO merge_source(eid, merge_t, op, fork, child_eid, child_t, child_instant) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            &[
                SqlValue::Integer(row.eid),
                SqlValue::Integer(row.merge_t),
                SqlValue::Integer(row.op.as_i64()),
                SqlValue::from(row.fork.as_str()),
                SqlValue::Integer(row.child_eid),
                SqlValue::Integer(row.child_t),
                SqlValue::Integer(row.child_instant),
            ],
        )?;
        Ok(())
    }

    fn insert_rebase_map(&mut self, row: &RebaseMapRow) -> Result<()> {
        self.execute(
            "INSERT INTO rebase_map(fork, kind, old_id, new_id) VALUES (?1, ?2, ?3, ?4)",
            &[
                SqlValue::from(row.fork.as_str()),
                SqlValue::Integer(row.kind.as_i64()),
                SqlValue::Integer(row.old_id),
                SqlValue::Integer(row.new_id),
            ],
        )?;
        Ok(())
    }

    fn text_insert(
        &mut self,
        _value: i64,
        _doc: &TextDoc,
        _tokens: &[(String, Vec<u32>)],
    ) -> Result<bool> {
        Ok(false)
    }

    fn text_clear(&mut self) -> Result<()> {
        Ok(())
    }
}

fn merge_map_of(r: &[SqlValue]) -> Result<MergeMapRow> {
    let kind = MapKind::from_i64(r[1].as_i64().unwrap_or(-1))
        .ok_or_else(|| Error::storage("merge_map: unknown kind"))?;
    Ok(MergeMapRow {
        fork: r[0].as_str().unwrap_or_default().to_string(),
        kind,
        child_id: r[2].as_i64().unwrap_or(0),
        parent_id: r[3].as_i64().unwrap_or(0),
    })
}

fn merge_source_of(r: &[SqlValue]) -> Result<MergeSourceRow> {
    let op = MergeSourceOp::from_i64(r[2].as_i64().unwrap_or(-1))
        .ok_or_else(|| Error::storage("merge_source: unknown op"))?;
    Ok(MergeSourceRow {
        eid: r[0].as_i64().unwrap_or(0),
        merge_t: r[1].as_i64().unwrap_or(0),
        op,
        fork: r[3].as_str().unwrap_or_default().to_string(),
        child_eid: r[4].as_i64().unwrap_or(0),
        child_t: r[5].as_i64().unwrap_or(0),
        child_instant: r[6].as_i64().unwrap_or(0),
    })
}

fn rebase_map_of(r: &[SqlValue]) -> Result<RebaseMapRow> {
    let kind = MapKind::from_i64(r[1].as_i64().unwrap_or(-1))
        .ok_or_else(|| Error::storage("rebase_map: unknown kind"))?;
    Ok(RebaseMapRow {
        fork: r[0].as_str().unwrap_or_default().to_string(),
        kind,
        old_id: r[2].as_i64().unwrap_or(0),
        new_id: r[3].as_i64().unwrap_or(0),
    })
}

impl Drop for SqlStore<'_> {
    fn drop(&mut self) {
        // an unfinished backend transaction rolls back
        let _ = self.finish(false);
    }
}

impl crate::store::WriteTxn for SqlStore<'static> {
    fn commit(mut self: Box<Self>) -> Result<()> {
        self.finish(true)
    }

    fn abort(mut self: Box<Self>) -> Result<()> {
        self.finish(false)
    }
}

// @lat: [[backends#One Engine In Two Phases]]
/// A SQLite file as a storage [`Backend`](crate::store::Backend) for the trait
/// engine (`tm_store::Engine`): one connection, taken by each read or write
/// transaction and given back when it ends, so reads and writes take turns.
pub struct SqlBackend {
    slot: Slot,
}

impl SqlBackend {
    /// A backend over an opened and initialised writer connection
    /// (`storage::open`).
    pub fn new(exec: Box<dyn Executor>) -> SqlBackend {
        SqlBackend {
            slot: std::sync::Arc::new(std::sync::Mutex::new(Some(exec))),
        }
    }

    fn begin(&self, write: bool) -> Result<SqlStore<'static>> {
        let mut exec = self
            .slot
            .lock()
            .map_err(|_| Error::storage("SQLite backend lock poisoned"))?
            .take()
            .ok_or(Error::Reentrant)?;
        let r = if write {
            exec.begin_immediate()
        } else {
            exec.begin_read()
        };
        if let Err(e) = r {
            if let Ok(mut slot) = self.slot.lock() {
                *slot = Some(exec);
            }
            return Err(e);
        }
        Ok(SqlStore {
            exec: RefCell::new(Conn::Owned(exec)),
            home: Some(self.slot.clone()),
            keys: None,
        })
    }
}

impl crate::store::Backend for SqlBackend {
    fn name(&self) -> &'static str {
        "sqlite"
    }

    fn read(&self) -> Result<Box<dyn ReadStore + Send>> {
        Ok(Box::new(self.begin(false)?))
    }

    fn write(&self) -> Result<Box<dyn crate::store::WriteTxn>> {
        Ok(Box::new(self.begin(true)?))
    }
}
