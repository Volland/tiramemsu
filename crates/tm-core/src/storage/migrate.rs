//! Forward migrations between format versions.

// @lat: [[storage#Format Versioning]]

use crate::error::{Error, Result};
use crate::exec::{Executor, SqlValue};

/// One forward migration step from format version `from` to `from + 1`.
///
/// A migration may only add tables, columns, indexes, views or triggers, and must
/// never delete or rewrite rows of `triple`, `term` or `tx`.
#[derive(Copy, Clone)]
pub struct Migration {
    /// The version this step migrates from.
    pub from: i64,
    /// Applies the step inside the open's `BEGIN IMMEDIATE`.
    pub apply: fn(&mut dyn Executor) -> Result<()>,
}

impl std::fmt::Debug for Migration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Migration")
            .field("from", &self.from)
            .finish()
    }
}

/// The migrations of this build: format 1 to 2 adds the text-index bookkeeping,
/// format 2 to 3 the saved-answer tables, format 3 to 4 the transaction-date guards,
/// format 4 to 5 the embedding table, format 5 to 6 the lineage table, format 6 to 7
/// the merge-back and rebase tables, format 7 to 8 the `seal_key` table, format 8 to 9 the sync tables,
/// format 9 to 10 the `lease` table.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        from: 1,
        apply: v1_to_v2,
    },
    Migration {
        from: 2,
        apply: v2_to_v3,
    },
    Migration {
        from: 3,
        apply: v3_to_v4,
    },
    Migration {
        from: 4,
        apply: v4_to_v5,
    },
    Migration {
        from: 5,
        apply: v5_to_v6,
    },
    Migration {
        from: 6,
        apply: v6_to_v7,
    },
    Migration {
        from: 7,
        apply: v7_to_v8,
    },
    Migration {
        from: 8,
        apply: v8_to_v9,
    },
    Migration {
        from: 9,
        apply: v9_to_v10,
    },
];

/// Format 9 to 10: the empty `lease` table of `add-volatile-leases`. No graph row is
/// read or written; a file without leases behaves as before.
// @lat: [[storage#Leases]]
// @tg: implements:: [[openspec:storage-format#Format 10 adds the lease table]]
fn v9_to_v10(exec: &mut dyn Executor) -> Result<()> {
    for stmt in super::split_statements(super::DDL_LEASE) {
        exec.execute_batch(&stmt)?;
    }
    Ok(())
}

/// Format 8 to 9: the empty sync tables of `add-memory-merge` and `meta.origin = 0`.
/// No graph row is read or written; a file that never syncs behaves as before.
// @lat: [[branching#Two Merge Modes]]
fn v8_to_v9(exec: &mut dyn Executor) -> Result<()> {
    for stmt in super::split_statements(super::DDL_SYNC) {
        exec.execute_batch(&stmt)?;
    }
    exec.execute_batch("INSERT OR IGNORE INTO meta(key, value) VALUES ('origin', 0)")?;
    Ok(())
}

/// Format 7 to 8: the empty `seal_key` table of crypto-shredding (OpenSpec change
/// `add-crypto-shredding`) with its no-delete and destroy-once triggers. No graph
/// row is read or written. A file stays usable by a build without the `sealing`
/// feature until its first key is created.
// @lat: [[time-model#Erasure]]
fn v7_to_v8(exec: &mut dyn Executor) -> Result<()> {
    for stmt in super::split_statements(super::DDL_SEAL) {
        exec.execute_batch(&stmt)?;
    }
    Ok(())
}

/// Format 6 to 7: the `merge_map`, `merge_cursor`, `merge_source` and `rebase_map`
/// tables (OpenSpec changes `add-memory-merge-back` and `add-memory-rebase`). No graph
/// row is read or written.
fn v6_to_v7(exec: &mut dyn Executor) -> Result<()> {
    for stmt in super::split_statements(super::DDL_MERGE_BACK) {
        exec.execute_batch(&stmt)?;
    }
    Ok(())
}

/// Format 5 to 6: the `lineage` table (OpenSpec change `add-memory-fork`) and the
/// file's own identity, a v4 UUID. No graph row is read or written. The UUID is
/// a column default built from `randomblob`, so every host can run the step.
// @tg: implements:: [[openspec:memory-fork#Every file has an identity]]
fn v5_to_v6(exec: &mut dyn Executor) -> Result<()> {
    for stmt in super::split_statements(super::DDL_LINEAGE) {
        exec.execute_batch(&stmt)?;
    }
    exec.execute_batch("INSERT INTO lineage DEFAULT VALUES")?;
    Ok(())
}

/// Format 4 to 5: the empty `embedding` table of vector recall (OpenSpec change
/// `add-vector-recall`) with its no-update and no-delete triggers. No graph row is
/// read or written, and it needs no host capability.
// @lat: [[storage#Embeddings]]
fn v4_to_v5(exec: &mut dyn Executor) -> Result<()> {
    for stmt in super::split_statements(super::DDL_EMBEDDING) {
        exec.execute_batch(&stmt)?;
    }
    Ok(())
}

/// Format 3 to 4 adds clock validation without rewriting historical rows.
fn v3_to_v4(exec: &mut dyn Executor) -> Result<()> {
    for stmt in super::split_statements(super::DDL_DATE_GUARDS) {
        exec.execute_batch(&stmt)?;
    }
    Ok(())
}

/// Format 1 to 2: the `meta` rows of the derived text index (OpenSpec change
/// `add-text-retrieval`). `text_index` is the index version (0: not built) and
/// `text_stale` the lowest statement eid a host without FTS5 wrote while the
/// index was built (0: none). The FTS5 table itself (`term_fts`, reserved by
/// format 1) is created only when the index is built, on a host with FTS5, so the
/// migration runs on every host and touches no graph row.
// @lat: [[storage#Text Index]]
fn v1_to_v2(exec: &mut dyn Executor) -> Result<()> {
    for key in ["text_index", "text_stale"] {
        exec.execute(
            "INSERT INTO meta(key, value) SELECT ?1, 0 WHERE NOT EXISTS \
             (SELECT 1 FROM meta WHERE key = ?1)",
            &[SqlValue::from(key)],
        )?;
    }
    Ok(())
}

/// Format 2 to 3: the derived saved-answer records (OpenSpec change
/// `add-saved-answer-invalidation`), `saved_answer` and `saved_answer_dep`. They
/// are empty until an answer is saved; no graph row is read or written.
// @lat: [[storage#Saved Answers]]
fn v2_to_v3(exec: &mut dyn Executor) -> Result<()> {
    for stmt in super::split_statements(super::DDL_SAVED_ANSWERS) {
        exec.execute_batch(&stmt)?;
    }
    Ok(())
}

/// Checks `found` against `supported` and applies the pending migrations in order,
/// then records the new version. Runs inside the caller's transaction.
pub fn run_migrations(
    exec: &mut dyn Executor,
    found: i64,
    supported: i64,
    migrations: &[Migration],
) -> Result<()> {
    if found > supported {
        return Err(Error::FormatVersion { found, supported });
    }
    if found == supported {
        return Ok(());
    }
    let mut steps: Vec<&Migration> = migrations
        .iter()
        .filter(|m| m.from >= found && m.from < supported)
        .collect();
    steps.sort_by_key(|m| m.from);
    let mut v = found;
    for m in steps {
        if m.from != v {
            break;
        }
        (m.apply)(exec)?;
        v += 1;
    }
    if v != supported {
        return Err(Error::FormatVersion { found, supported });
    }
    exec.execute(
        "UPDATE meta SET value = ?1 WHERE key = 'format_version'",
        &[SqlValue::Integer(supported)],
    )?;
    Ok(())
}
