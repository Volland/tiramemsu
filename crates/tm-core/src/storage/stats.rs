//! Planner statistics kept by the store (design D-18).

use crate::exec::Executor;

/// Counts mutated statements and runs `ANALYZE` / `PRAGMA optimize` when
/// statistics may be stale, scaling the threshold with database size.
#[derive(Clone, Debug)]
pub struct Stats {
    every: u64,
    mutated: u64,
    last_analyzed_statements: u64,
    runs: u64,
    /// A bulk import session suppresses the per-commit trigger.
    deferred: bool,
    /// Commits have changed the data since statistics were last refreshed by a
    /// deferred session: the next commit runs the upkeep.
    due: bool,
}

impl Stats {
    /// A counter that optimises once mutated statements reach
    /// `max(every, last_analyzed_statements / 4)`.
    pub fn new(every: u64) -> Stats {
        Stats {
            every: every.max(1),
            mutated: 0,
            last_analyzed_statements: 0,
            runs: 0,
            deferred: false,
            due: false,
        }
    }

    /// Initialises the analyzed-statement baseline from the existing `triple` table.
    pub fn init_baseline(&mut self, exec: &mut dyn Executor) {
        self.last_analyzed_statements = triple_count(exec);
    }

    /// How many times automatic statistics upkeep ran after a commit since opening.
    pub fn runs(&self) -> u64 {
        self.runs
    }

    /// Called after every successful `COMMIT` of a real transaction (never for dry
    /// runs or speculation). Runs `ANALYZE`, `PRAGMA optimize`, and refreshes pooled
    /// readers when mutated statements since the last analysis reach
    /// `max(every, last_analyzed_statements / 4)`.
    // @lat: [[query#Physical Planning#Join Ordering]]
    // @tg: implements:: [[openspec:storage-format#Planner statistics are part of the store]] {since: "2026-12-05"}
    pub fn after_commit(&mut self, exec: &mut dyn Executor, mutated: usize) {
        if self.deferred {
            self.due = true;
            return;
        }
        self.mutated += mutated.max(1) as u64;
        let threshold = self.every.max(self.last_analyzed_statements / 4);
        if self.due || self.mutated >= threshold {
            self.mutated = 0;
            self.due = false;
            self.runs += 1;
            optimize(exec);
            refresh_readers(exec);
            self.last_analyzed_statements = triple_count(exec);
        }
    }

    /// Suppresses (`true`) or restores (`false`) the per-commit trigger. A bulk
    /// import session defers statistics and refreshes them once when it finishes.
    // @lat: [[query#Bulk Import]]
    pub fn set_deferred(&mut self, deferred: bool) {
        self.deferred = deferred;
    }

    /// True while the per-commit trigger is suppressed.
    pub fn deferred(&self) -> bool {
        self.deferred
    }

    /// True when deferred commits changed the data and no refresh has run since.
    pub fn due(&self) -> bool {
        self.due
    }

    /// Records a successful full analysis: statistics are no longer due and the
    /// growth baseline is updated to `statements`.
    pub fn refreshed_with(&mut self, statements: u64) {
        self.due = false;
        self.mutated = 0;
        self.last_analyzed_statements = statements;
    }

    /// Records a successful full analysis without changing the baseline.
    pub fn refreshed(&mut self) {
        self.due = false;
        self.mutated = 0;
    }
}

/// Current row count of `triple` (fast B-tree count), or 0 on error.
pub(crate) fn triple_count(exec: &mut dyn Executor) -> u64 {
    exec.query_i64("SELECT count(*) FROM triple", &[])
        .ok()
        .flatten()
        .unwrap_or(0)
        .max(0) as u64
}

/// Makes other connections reload the planner statistics. SQLite reads
/// `sqlite_stat1` / `sqlite_stat4` only when a connection loads the schema, and
/// `ANALYZE` does not bump the schema cookie, so pooled readers opened before the
/// first analysis would plan without statistics forever. Bumping the cookie makes
/// every reader reload the schema, and the statistics with it, at its next read.
/// Errors are ignored: statistics never change results.
pub fn refresh_readers(exec: &mut dyn Executor) {
    if let Ok(Some(v)) = exec.query_i64("PRAGMA schema_version", &[]) {
        let _ = exec.execute_batch(&format!("PRAGMA schema_version = {}", v + 1));
    }
}

/// Runs a full `ANALYZE`.
pub fn analyze(exec: &mut dyn Executor) -> crate::error::Result<()> {
    exec.execute_batch("ANALYZE")?;
    refresh_readers(exec);
    Ok(())
}

/// Runs `PRAGMA optimize=0x10002` (analyse tables that were never analysed) and,
/// when the file holds statements but no STAT4 samples yet, a full `ANALYZE`.
pub fn optimize_at_open(exec: &mut dyn Executor) -> crate::error::Result<()> {
    let _ = exec.execute_batch("PRAGMA optimize=0x10002");
    let has_rows = exec
        .query_i64("SELECT 1 FROM triple LIMIT 1", &[])
        .ok()
        .flatten()
        .is_some();
    let sampled = exec
        .query_i64(
            "SELECT 1 FROM sqlite_stat4 WHERE tbl = 'triple' LIMIT 1",
            &[],
        )
        .ok()
        .flatten()
        .is_some();
    if has_rows && !sampled {
        let _ = exec.execute_batch("ANALYZE");
    }
    Ok(())
}

/// Statistics upkeep at the trigger points: `PRAGMA optimize` decides which
/// tables are due, but it analyses with an analysis limit and leaves out the STAT4
/// samples that let the planner tell a 50-row predicate from an 18 000-row one
/// (measured: without them the plan started from the big pattern). So the trigger
/// runs a full `ANALYZE` (with STAT4), then the cheap `PRAGMA optimize`. Errors are
/// ignored: statistics never change results.
fn optimize(exec: &mut dyn Executor) {
    let _ = exec.execute_batch("ANALYZE");
    let _ = exec.execute_batch("PRAGMA optimize");
}
