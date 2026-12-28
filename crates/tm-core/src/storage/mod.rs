//! The database file: schema, pragmas, initialisation, format checks and migrations.

pub mod meta;
pub mod migrate;
pub mod stats;

use std::path::Path;

use crate::error::{Error, Result};
use crate::exec::{Executor, Host, HostOptions, SqlValue};

/// The format version this build writes and reads. Format 2 adds the bookkeeping
/// of the derived text index (`meta.text_index`, `meta.text_stale`), so that a
/// format-1 build, which would not keep `term_fts` current, refuses the file.
/// Format 3 adds the derived saved-answer tables ([`DDL_SAVED_ANSWERS`]); format 4
/// validates statement addition and retraction dates ([`DDL_DATE_GUARDS`]); format 5
/// adds the append-only `embedding` table of vector recall ([`DDL_EMBEDDING`]); format 6
/// adds the `lineage` table with the file's UUID ([`DDL_LINEAGE`]); format 7 adds
/// `merge_map`, `merge_cursor`, `merge_source` and `rebase_map` ([`DDL_MERGE_BACK`]);
/// format 8 adds the `seal_key` table of crypto-shredding ([`DDL_SEAL`]); format 9
/// the peer-sync tables ([`DDL_SYNC`]); format 10 the `lease` table ([`DDL_LEASE`]).
pub const FORMAT_VERSION: i64 = 10;

/// The format-1 DDL: tables, indexes, the `event` view and the invariant triggers.
// @lat: [[storage#Schema]]
// @lat: [[storage#Invariant Triggers]]
pub const DDL_V1: &str = include_str!("ddl_v1.sql");

/// The format-3 DDL: the derived `saved_answer` and `saved_answer_dep` tables.
pub const DDL_SAVED_ANSWERS: &str = include_str!("ddl_saved_answers.sql");

/// The transaction-date guard triggers of format 4.
pub const DDL_DATE_GUARDS: &str = include_str!("ddl_date_guards.sql");

/// The guard `erase_subject` lifts for its own transaction and puts back.
pub const EMBEDDING_NO_DELETE: &str =
    "CREATE TRIGGER embedding_no_delete BEFORE DELETE ON embedding \
BEGIN SELECT RAISE(ABORT, 'tiramemsu: embeddings are never deleted'); END";

/// The format-5 DDL: the `embedding` table and its never-forget triggers.
// @lat: [[storage#Embeddings]]
pub const DDL_EMBEDDING: &str = include_str!("ddl_embedding.sql");

/// The format-6 DDL: the `lineage` table of file identity and fork records.
// @lat: [[branching#Files Have An Identity And A Lineage]]
pub const DDL_LINEAGE: &str = include_str!("ddl_lineage.sql");

/// The format-7 DDL: the `merge_map`, `merge_cursor`, `merge_source` and `rebase_map` tables.
// @lat: [[branching#Squash Keeps Inherited Ids And Maps New Ones]]
pub const DDL_MERGE_BACK: &str = include_str!("ddl_merge_back.sql");

/// The format-8 DDL: the `seal_key` table and its no-delete and destroy-once triggers.
// @lat: [[time-model#Erasure]]
pub const DDL_SEAL: &str = include_str!("ddl_seal.sql");

/// The format-9 DDL: the origin registry, inherited ranges, `merged_from` and `sync_peer`.
// @lat: [[branching#Two Merge Modes]]
pub const DDL_SYNC: &str = include_str!("ddl_sync.sql");

/// The format-10 DDL: the `lease` table of expiring claims.
// @lat: [[storage#Leases]]
pub const DDL_LEASE: &str = include_str!("ddl_lease.sql");

/// Names reserved by format 1 for later milestones (never created by format 1).
/// `seal_key` is created by format 8.
pub const RESERVED_NAMES: [&str; 2] = ["seal_key", "term_fts"];
/// Prefix reserved for retrieval tables (M7).
pub const RESERVED_PREFIX: &str = "vec_";

/// Splits a SQL script into statements (trigger bodies stay whole).
pub fn split_statements(sql: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = sql.chars().peekable();
    let mut in_str = false;
    while let Some(c) = chars.next() {
        if in_str {
            cur.push(c);
            if c == '\'' {
                in_str = false;
            }
            continue;
        }
        match c {
            '\'' => {
                in_str = true;
                cur.push(c);
            }
            '-' if chars.peek() == Some(&'-') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        cur.push('\n');
                        break;
                    }
                }
            }
            ';' => {
                cur.push(';');
                let t = cur.trim();
                let upper = t.to_ascii_uppercase();
                let is_trigger = upper.starts_with("CREATE TRIGGER");
                if !is_trigger || upper.trim_end_matches(';').trim_end().ends_with("END") {
                    if t != ";" {
                        out.push(t.to_string());
                    }
                    cur.clear();
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

/// Default SQLite writer page cache size in bytes (64 MiB).
pub const DEFAULT_SQLITE_CACHE_SIZE: usize = 64 << 20;

/// Default SQLite reader memory-mapped I/O window in bytes (256 MiB).
pub const DEFAULT_SQLITE_MMAP_SIZE: usize = 256 << 20;

/// Connection-level SQLite memory and I/O tuning pragmas.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SqliteTuning {
    /// Writer page cache size in bytes (`PRAGMA cache_size = -KiB`; 0 leaves SQLite default).
    pub cache_size: usize,
    /// Reader `PRAGMA mmap_size` in bytes on native hosts with `reader_pool` (0 disables mmap).
    pub mmap_size: usize,
    /// Optional `PRAGMA wal_autocheckpoint` frame count on the writer (`None` leaves SQLite default).
    pub wal_autocheckpoint: Option<u32>,
}

impl Default for SqliteTuning {
    fn default() -> Self {
        SqliteTuning {
            cache_size: DEFAULT_SQLITE_CACHE_SIZE,
            mmap_size: DEFAULT_SQLITE_MMAP_SIZE,
            wal_autocheckpoint: None,
        }
    }
}

/// Sets the per-connection pragmas of a writer connection with default tuning.
pub fn configure_writer(exec: &mut dyn Executor) -> Result<()> {
    configure_writer_with(exec, &SqliteTuning::default())
}

/// Sets the per-connection pragmas of a writer connection with explicit tuning.
// @tg: implements:: [[openspec:storage-format#SQLite memory and I/O connection tuning]] {since: "2026-12-05"}
pub fn configure_writer_with(exec: &mut dyn Executor, tuning: &SqliteTuning) -> Result<()> {
    let mut sql = String::from(
        "PRAGMA synchronous = NORMAL; PRAGMA recursive_triggers = ON; PRAGMA temp_store = MEMORY; \
         PRAGMA secure_delete = ON;",
    );
    if tuning.cache_size > 0 {
        let kib = (tuning.cache_size / 1024).max(1);
        sql.push_str(&format!(" PRAGMA cache_size = -{kib};"));
    }
    if let Some(pages) = tuning.wal_autocheckpoint {
        sql.push_str(&format!(" PRAGMA wal_autocheckpoint = {pages};"));
    }
    exec.execute_batch(&sql)
}

/// Sets the per-connection pragmas of a read-only connection with default tuning.
pub fn configure_reader(exec: &mut dyn Executor) -> Result<()> {
    configure_reader_with(exec, &SqliteTuning::default())
}

/// Sets the per-connection pragmas of a read-only connection with explicit tuning.
pub fn configure_reader_with(exec: &mut dyn Executor, tuning: &SqliteTuning) -> Result<()> {
    let mut sql = String::from(
        "PRAGMA synchronous = NORMAL; PRAGMA recursive_triggers = ON; PRAGMA temp_store = MEMORY; PRAGMA query_only = ON;",
    );
    if tuning.mmap_size > 0 && exec.capabilities().reader_pool {
        sql.push_str(&format!(" PRAGMA mmap_size = {};", tuning.mmap_size));
    }
    exec.execute_batch(&sql)
}

/// Opens (creating or migrating) the database at `path` and returns the writer.
pub fn open(host: &dyn Host, path: &Path, opts: &HostOptions) -> Result<Box<dyn Executor>> {
    open_with_tuning(
        host,
        path,
        opts,
        &SqliteTuning::default(),
        migrate::MIGRATIONS,
        FORMAT_VERSION,
    )
}

/// [`open`] with explicit SQLite connection tuning.
pub fn open_tuned(
    host: &dyn Host,
    path: &Path,
    opts: &HostOptions,
    tuning: &SqliteTuning,
) -> Result<Box<dyn Executor>> {
    open_with_tuning(
        host,
        path,
        opts,
        tuning,
        migrate::MIGRATIONS,
        FORMAT_VERSION,
    )
}

/// [`open`] with an explicit migration list and supported version (tests only).
#[doc(hidden)]
pub fn open_with(
    host: &dyn Host,
    path: &Path,
    opts: &HostOptions,
    migrations: &[migrate::Migration],
    supported: i64,
) -> Result<Box<dyn Executor>> {
    open_with_tuning(
        host,
        path,
        opts,
        &SqliteTuning::default(),
        migrations,
        supported,
    )
}

fn open_with_tuning(
    host: &dyn Host,
    path: &Path,
    opts: &HostOptions,
    tuning: &SqliteTuning,
    migrations: &[migrate::Migration],
    supported: i64,
) -> Result<Box<dyn Executor>> {
    let mut exec = host.open_writer(path, opts)?;
    configure_writer_with(exec.as_mut(), tuning)?;
    exec.begin_immediate()?;
    match init_or_check(exec.as_mut(), path, migrations, supported) {
        Ok(()) => exec.commit()?,
        Err(e) => {
            let _ = exec.rollback();
            return Err(e);
        }
    }
    exec.execute_batch("PRAGMA journal_mode = WAL")?;
    stats::optimize_at_open(exec.as_mut())?;
    Ok(exec)
}

fn init_or_check(
    exec: &mut dyn Executor,
    path: &Path,
    migrations: &[migrate::Migration],
    supported: i64,
) -> Result<()> {
    let objects = exec
        .query_i64(
            "SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",
            &[],
        )?
        .unwrap_or(0);
    if objects == 0 {
        for stmt in split_statements(DDL_V1) {
            exec.execute_batch(&stmt)?;
        }
        for (k, v) in meta::INITIAL {
            exec.execute(
                "INSERT INTO meta(key, value) VALUES (?1, ?2)",
                &[SqlValue::from(k), SqlValue::Integer(v)],
            )?;
        }
        // a new file is created as format 1 and migrated forward like an old one,
        // so a fresh file and a migrated file have the same schema
        return migrate::run_migrations(exec, 1, supported, migrations);
    }
    let has_meta = exec
        .query_i64(
            "SELECT count(*) FROM sqlite_schema WHERE type = 'table' AND name = 'meta'",
            &[],
        )?
        .unwrap_or(0)
        > 0;
    let found = if has_meta {
        exec.query_i64("SELECT value FROM meta WHERE key = 'format_version'", &[])?
    } else {
        None
    };
    let Some(found) = found else {
        return Err(Error::ForeignFile(path.to_path_buf()));
    };
    migrate::run_migrations(exec, found, supported, migrations)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ddl_splits_into_statements() {
        let stmts = split_statements(DDL_V1);
        let triggers = stmts
            .iter()
            .filter(|s| s.starts_with("CREATE TRIGGER"))
            .count();
        assert_eq!(triggers, 9);
        assert!(stmts.iter().all(|s| s.ends_with(';')));
        let tables = stmts
            .iter()
            .filter(|s| s.starts_with("CREATE TABLE"))
            .count();
        assert_eq!(tables, 6);
        assert_eq!(
            stmts
                .iter()
                .filter(|s| s.starts_with("CREATE VIEW"))
                .count(),
            1
        );
    }
}
