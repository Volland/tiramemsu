//! `ReadStore` / `WriteStore` on redb, the backend handle, durability and
//! maintenance.

use std::cell::{Ref, RefCell};
use std::collections::HashMap;
use std::ops::ControlFlow;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use redb::{
    CompactionMode, Database, ReadOnlyTable, ReadTransaction, ReadableDatabase, ReadableTable,
    ReadableTableMetadata, Table, WriteTransaction,
};
use tm_core::storage::FORMAT_VERSION;
use tm_core::term::TermKey;
use tm_core::{
    Clock, Error, LineageRow, MapKind, MergeMapRow, MergeSourceOp, MergeSourceRow, RebaseMapRow,
    Result, RetKind, Role, SystemClock,
};
use tm_store::{
    store::duplicate, Backend, EmbeddingRow, LeaseRow, Pattern, ReadStore, RowIter, Scope, StmtRow,
    TermRow, TextDoc, VolatileRow, WriteStore, WriteTxn,
};

use crate::keys::{at, dec, enc, prefix_end, Prefix};
use crate::rows::*;
use crate::tables::*;

/// The layout version this build writes and reads.
pub const LAYOUT: &str = "5";

/// The layout of files written before file identity existed. They are upgraded in
/// place on open: `lineage` (with `self`) and the merge-back/rebase tables are
/// added and `meta.format_version` advances to `FORMAT_VERSION`. No graph row is
/// read or written.
const LAYOUT_1: &str = "1";

/// Layout 2 (file identity, before merge-back/rebase tables). Upgraded in place on open.
const LAYOUT_2: &str = "2";

/// Layout 3 (before the peer-sync tables). Upgraded in place on open.
const LAYOUT_3: &str = "3";

/// Layout 4 (before the `lease` table). Upgraded in place on open.
const LAYOUT_4: &str = "4";

/// When commits become durable (`OpenOptions::durability` in the facade).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Durability {
    /// Commits are atomic and visible at once; a background flusher makes them
    /// durable at most `flush_interval` later or every `flush_commits` commits.
    #[default]
    Normal,
    /// Every commit is durable when it returns.
    Immediate,
    /// Durable only on [`RedbStore::sync`] and when the store is dropped.
    None,
}

/// Options of a [`RedbStore`].
#[derive(Clone, Debug)]
pub struct RedbOptions {
    /// When commits become durable.
    pub durability: Durability,
    /// The longest a `Normal` commit stays non-durable while the store is open.
    pub flush_interval: Duration,
    /// A `Normal` commit after this many non-durable commits is durable.
    pub flush_commits: u64,
    /// redb page cache size in bytes.
    pub cache_size: usize,
}

impl Default for RedbOptions {
    fn default() -> Self {
        RedbOptions {
            durability: Durability::Normal,
            flush_interval: Duration::from_millis(50),
            flush_commits: 1_000,
            cache_size: 256 << 20,
        }
    }
}

struct Inner {
    /// Read-locked to begin a transaction, write-locked to compact.
    db: RwLock<Database>,
    path: PathBuf,
    opts: RedbOptions,
    writing: AtomicBool,
    /// Non-durable commits since the last durable one.
    pending: AtomicU64,
    last_durable: Mutex<Instant>,
    stop: Mutex<bool>,
    wake: Condvar,
    /// The sealing key manager (crypto-shredding), set by the facade.
    keys: Mutex<Arc<tm_core::seal::SealKeys>>,
}

impl Inner {
    fn keys(&self) -> Arc<tm_core::seal::SealKeys> {
        self.keys.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

/// A tiramemsu database in one redb file.
// @tg: implements:: [[openspec:redb-storage#Same logical database]] {since: "2026-10-27"}
pub struct RedbStore {
    inner: Arc<Inner>,
    flusher: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for RedbStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedbStore")
            .field("path", &self.inner.path)
            .finish()
    }
}

/// The first bytes of every redb file.
pub const MAGIC: [u8; 9] = [b'r', b'e', b'd', b'b', 0x1A, 0x0A, 0xA9, 0x0D, 0x0A];

fn create_tables(w: &WriteTransaction) -> Result<()> {
    w.open_table(INFO).map_err(st)?;
    w.open_table(META).map_err(st)?;
    w.open_table(TERM).map_err(st)?;
    w.open_table(TERM_KEY).map_err(st)?;
    w.open_table(TX).map_err(st)?;
    w.open_table(TX_INSTANT).map_err(st)?;
    w.open_table(STMT).map_err(st)?;
    w.open_table(LOG_ADD).map_err(st)?;
    w.open_table(LOG_RET).map_err(st)?;
    w.open_table(PRED_MULTI).map_err(st)?;
    w.open_table(PRED_STATS).map_err(st)?;
    w.open_table(VOLATILE).map_err(st)?;
    w.open_table(LEASE).map_err(st)?;
    w.open_table(EMBEDDING).map_err(st)?;
    w.open_table(LINEAGE).map_err(st)?;
    w.open_table(MERGE_MAP).map_err(st)?;
    w.open_table(MERGE_CURSOR).map_err(st)?;
    w.open_table(MERGE_SOURCE).map_err(st)?;
    w.open_table(MERGE_SOURCE_TX).map_err(st)?;
    w.open_table(REBASE_MAP).map_err(st)?;
    w.open_table(ORIGIN).map_err(st)?;
    w.open_table(ORIGIN_RANGE).map_err(st)?;
    w.open_table(MERGED_FROM).map_err(st)?;
    w.open_table(SYNC_PEER).map_err(st)?;
    w.open_table(SEAL_KEY).map_err(st)?;
    w.open_table(TEXT_DOC).map_err(st)?;
    w.open_table(TEXT_TOKEN).map_err(st)?;
    w.open_table(TEXT_POST).map_err(st)?;
    for (t, _) in LIVE {
        w.open_table(t).map_err(st)?;
    }
    for (t, _) in HIST {
        w.open_table(t).map_err(st)?;
    }
    Ok(())
}

/// Writes the `self` row of a file that has none: a fresh version-4 UUID.
fn insert_identity(w: &WriteTransaction) -> Result<()> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| Error::storage(format!("no random bytes: {e}")))?;
    let now = SystemClock.now_ms();
    let row = LineageRow::identity(tm_core::lineage::uuid_v4(bytes), now);
    let mut t = w.open_table(LINEAGE).map_err(st)?;
    if t.get(Role::SelfRow.as_str()).map_err(st)?.is_none() {
        t.insert(Role::SelfRow.as_str(), row.encode().as_slice())
            .map_err(st)?;
    }
    Ok(())
}

/// Upgrades layout 1, 2, 3 or 4 to layout 5 in one write transaction: creates any
/// missing tables (`lineage`, `merge_map`, `merge_cursor`, `merge_source`,
/// `merge_source_tx`, `rebase_map`, `origin`, `origin_range`, `merged_from`,
/// `sync_peer`, `seal_key`, `lease`), writes a `self` identity if absent, advances
/// `meta.format_version` to `FORMAT_VERSION`, and sets `info.layout = LAYOUT`.
// @tg: implements:: [[openspec:memory-fork#Every file has an identity]]
// @tg: implements:: [[openspec:storage-format#Format 10 adds the lease table]] {note: "layout 4 to 5"}
fn upgrade_layout(db: &Database, from_layout_1: bool) -> Result<()> {
    let w = db.begin_write().map_err(st)?;
    if from_layout_1 {
        w.open_table(LINEAGE).map_err(st)?;
        insert_identity(&w)?;
    }
    w.open_table(MERGE_MAP).map_err(st)?;
    w.open_table(MERGE_CURSOR).map_err(st)?;
    w.open_table(MERGE_SOURCE).map_err(st)?;
    w.open_table(MERGE_SOURCE_TX).map_err(st)?;
    w.open_table(REBASE_MAP).map_err(st)?;
    w.open_table(ORIGIN).map_err(st)?;
    w.open_table(ORIGIN_RANGE).map_err(st)?;
    w.open_table(MERGED_FROM).map_err(st)?;
    w.open_table(SYNC_PEER).map_err(st)?;
    w.open_table(SEAL_KEY).map_err(st)?;
    w.open_table(LEASE).map_err(st)?;
    {
        let mut meta = w.open_table(META).map_err(st)?;
        let found = meta.get("format_version").map_err(st)?.map(|v| v.value());
        if matches!(found, Some(5..=9)) {
            meta.insert("format_version", FORMAT_VERSION).map_err(st)?;
        }
    }
    {
        let mut info = w.open_table(INFO).map_err(st)?;
        info.insert("layout", LAYOUT).map_err(st)?;
    }
    w.commit().map_err(st)
}

impl RedbStore {
    /// Creates a new database file. Fails when `path` exists.
    pub fn create(path: &Path, opts: RedbOptions) -> Result<RedbStore> {
        if path.exists() {
            return Err(Error::storage(format!("{} already exists", path.display())));
        }
        let db = Database::builder()
            .set_cache_size(opts.cache_size)
            .create(path)
            .map_err(st)?;
        let w = db.begin_write().map_err(st)?;
        create_tables(&w)?;
        {
            let mut info = w.open_table(INFO).map_err(st)?;
            info.insert("engine", "tiramemsu").map_err(st)?;
            info.insert("layout", LAYOUT).map_err(st)?;
        }
        insert_identity(&w)?;
        w.commit().map_err(st)?;
        Ok(RedbStore::start(db, path, opts))
    }

    /// Opens an existing database file.
    ///
    /// # Errors
    ///
    /// [`Error::ForeignFile`] for a redb file that is not a tiramemsu database,
    /// [`Error::FormatVersion`] for an unknown layout.
    pub fn open(path: &Path, opts: RedbOptions) -> Result<RedbStore> {
        let db = Database::builder()
            .set_cache_size(opts.cache_size)
            .open(path)
            .map_err(st)?;
        let layout = {
            let r = db.begin_read().map_err(st)?;
            let info = r
                .open_table(INFO)
                .map_err(|_| Error::ForeignFile(path.to_path_buf()))?;
            let engine = info
                .get("engine")
                .map_err(st)?
                .map(|v| v.value().to_string());
            if engine.as_deref() != Some("tiramemsu") {
                return Err(Error::ForeignFile(path.to_path_buf()));
            }
            let layout = info
                .get("layout")
                .map_err(st)?
                .map(|v| v.value().to_string());
            layout
        };
        match layout.as_deref() {
            Some(LAYOUT) => {}
            Some(LAYOUT_1) => upgrade_layout(&db, true)?,
            Some(LAYOUT_2) | Some(LAYOUT_3) | Some(LAYOUT_4) => upgrade_layout(&db, false)?,
            other => {
                return Err(Error::FormatVersion {
                    found: other.and_then(|l| l.parse().ok()).unwrap_or(-1),
                    supported: LAYOUT.parse().unwrap_or(4),
                })
            }
        }
        Ok(RedbStore::start(db, path, opts))
    }

    fn start(db: Database, path: &Path, opts: RedbOptions) -> RedbStore {
        let inner = Arc::new(Inner {
            db: RwLock::new(db),
            path: path.to_path_buf(),
            opts: opts.clone(),
            writing: AtomicBool::new(false),
            pending: AtomicU64::new(0),
            last_durable: Mutex::new(Instant::now()),
            stop: Mutex::new(false),
            wake: Condvar::new(),
            keys: Mutex::new(Arc::new(tm_core::seal::SealKeys::new())),
        });
        let flusher = (opts.durability == Durability::Normal).then(|| {
            let weak = Arc::downgrade(&inner);
            std::thread::Builder::new()
                .name("tm-redb-flush".into())
                .spawn(move || flush_loop(weak))
                .expect("spawn the redb flusher")
        });
        RedbStore { inner, flusher }
    }

    /// The lineage record of `role`: the file's own identity or, in a fork, the
    /// parent record.
    pub fn lineage(&self, role: Role) -> Result<Option<LineageRow>> {
        let r = self
            .inner
            .db
            .read()
            .expect("redb database lock")
            .begin_read()
            .map_err(st)?;
        let t = r.open_table(LINEAGE).map_err(st)?;
        let v = t.get(role.as_str()).map_err(st)?;
        v.map(|v| LineageRow::decode(v.value())).transpose()
    }

    /// Uses `keys` to seal and unseal values (the facade's key manager).
    pub fn set_seal_keys(&self, keys: Arc<tm_core::seal::SealKeys>) {
        *self.inner.keys.lock().unwrap_or_else(|p| p.into_inner()) = keys;
    }

    /// The database file.
    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    /// Makes every committed transaction durable.
    pub fn sync(&self) -> Result<()> {
        sync_inner(&self.inner)
    }

    /// Runs `f` on the database file while it is closed, then reopens it.
    ///
    /// redb marks a file it has open for writing as needing repair until it is
    /// closed cleanly, so a copy of a live file is repaired by a scan of the
    /// whole file the first time it is opened. A copy taken here is clean.
    /// Every reader and writer waits for the lock while `f` runs, and the file is
    /// made durable first.
    ///
    /// # Errors
    ///
    /// A storage error from the sync, the close or the reopen, or from `f`.
    // @tg: implements:: [[openspec:memory-fork#Fork clones where it can]]
    pub fn with_closed<R>(&self, f: impl FnOnce(&Path) -> Result<R>) -> Result<R> {
        self.sync()?;
        let mut guard = self.inner.db.write().expect("redb database lock");
        let placeholder = Database::builder()
            .create_with_backend(redb::backends::InMemoryBackend::new())
            .map_err(st)?;
        // dropping the old handle closes the file and clears its repair flag
        drop(std::mem::replace(&mut *guard, placeholder));
        let out = f(&self.inner.path);
        let reopened = Database::builder()
            .set_cache_size(self.inner.opts.cache_size)
            .open(&self.inner.path)
            .map_err(st)?;
        *guard = reopened;
        out
    }

    /// Reclaims free pages. Fails while a reader or writer is open.
    // @tg: implements:: [[openspec:redb-storage#Compaction]] {since: "2026-10-27"}
    pub fn compact(&self) -> Result<bool> {
        self.sync()?;
        let mut db = self.inner.db.write().expect("redb database lock");
        // `Balanced` is what 4.x `compact()` did; `Maximum` would also repack
        // partly filled pages and slow the next inserts (upgrade-redb, U-3)
        db.compact(CompactionMode::Balanced)
            .map_err(|e| Error::storage(format!("redb: compaction refused: {e}")))
    }

    /// The exact statistics of predicate `p`: live statements, distinct live
    /// subjects, distinct live objects.
    pub fn predicate_stats(&self, p: i64) -> Result<(u64, u64, u64)> {
        let r = self
            .inner
            .db
            .read()
            .expect("redb database lock")
            .begin_read()
            .map_err(st)?;
        let t = r.open_table(PRED_STATS).map_err(st)?;
        let v = t.get(p).map_err(st)?.map(|v| *v.value());
        Ok(stats_of(v))
    }

    /// Which of the six live and three history permutations hold statement `eid`
    /// (tests of the layout).
    #[doc(hidden)]
    pub fn presence(&self, eid: i64) -> Result<(Vec<bool>, Vec<bool>)> {
        let r = self
            .inner
            .db
            .read()
            .expect("redb database lock")
            .begin_read()
            .map_err(st)?;
        let stmt = r.open_table(STMT).map_err(st)?;
        let Some(v) = stmt.get(eid).map_err(st)? else {
            return Ok((vec![false; 6], vec![false; 3]));
        };
        let row = stmt_row(eid, v.value());
        let mut live = Vec::new();
        for (def, order) in LIVE {
            let t = r.open_table(def).map_err(st)?;
            live.push(
                t.get(live_key(order, &row).as_slice())
                    .map_err(st)?
                    .is_some(),
            );
        }
        let mut hist = Vec::new();
        for (def, order) in HIST {
            let t = r.open_table(def).map_err(st)?;
            hist.push(
                t.get(hist_key(order, &row).as_slice())
                    .map_err(st)?
                    .is_some(),
            );
        }
        Ok((live, hist))
    }

    /// Opens a typed [`RedbRead`] snapshot (useful for layout and lazy-open checks).
    pub fn open_read(&self) -> Result<RedbRead> {
        let txn = self
            .inner
            .db
            .read()
            .expect("redb database lock")
            .begin_read()
            .map_err(st)?;
        Ok(RedbRead::new(txn, self.inner.keys()))
    }

    /// File size and redb's own statistics, for `tm info`.
    pub fn file_size(&self) -> u64 {
        std::fs::metadata(&self.inner.path).map_or(0, |m| m.len())
    }
}

fn sync_inner(inner: &Inner) -> Result<()> {
    // the lock is held until the commit, so `compact` (which takes it
    // exclusively) never finds this transaction still open
    let db = inner.db.read().expect("redb database lock");
    let mut w = db.begin_write().map_err(st)?;
    w.set_durability(redb::Durability::Immediate).map_err(st)?;
    w.commit().map_err(st)?;
    drop(db);
    inner.pending.store(0, Ordering::Release);
    *inner.last_durable.lock().expect("redb flush") = Instant::now();
    Ok(())
}

fn flush_loop(weak: Weak<Inner>) {
    loop {
        let Some(inner) = weak.upgrade() else { return };
        let interval = inner.opts.flush_interval;
        {
            let stop = inner.stop.lock().expect("redb flush");
            let (stop, _) = inner.wake.wait_timeout(stop, interval).expect("redb flush");
            if *stop {
                return;
            }
        }
        if inner.pending.load(Ordering::Acquire) > 0
            && inner.last_durable.lock().expect("redb flush").elapsed() >= interval
        {
            let _ = sync_inner(&inner);
        }
    }
}

impl Drop for RedbStore {
    fn drop(&mut self) {
        *self.inner.stop.lock().expect("redb flush") = true;
        self.inner.wake.notify_all();
        if let Some(h) = self.flusher.take() {
            let _ = h.join();
        }
        if self.inner.pending.load(Ordering::Acquire) > 0 {
            let _ = sync_inner(&self.inner);
        }
    }
}

fn stats_of(v: Option<[u8; 24]>) -> (u64, u64, u64) {
    match v {
        Some(v) => (at(&v, 0) as u64, at(&v, 1) as u64, at(&v, 2) as u64),
        None => (0, 0, 0),
    }
}

fn stats_value(s: (u64, u64, u64)) -> [u8; 24] {
    let mut v = [0u8; 24];
    v[0..8].copy_from_slice(&enc(s.0 as i64));
    v[8..16].copy_from_slice(&enc(s.1 as i64));
    v[16..24].copy_from_slice(&enc(s.2 as i64));
    v
}

struct WritingGuard<'a>(&'a Inner);

impl Drop for WritingGuard<'_> {
    fn drop(&mut self) {
        self.0.writing.store(false, Ordering::Release);
    }
}

fn begin_write_txn(inner: &Inner) -> Result<WriteTransaction> {
    if inner.writing.swap(true, Ordering::AcqRel) {
        return Err(Error::storage("a write transaction is already open"));
    }
    let begun = inner.db.read().expect("redb database lock").begin_write();
    match begun {
        Ok(t) => Ok(t),
        Err(e) => {
            inner.writing.store(false, Ordering::Release);
            Err(st(e))
        }
    }
}

fn commit_write_txn(inner: &Inner, mut txn: WriteTransaction) -> Result<()> {
    let durable = match inner.opts.durability {
        Durability::Immediate => true,
        Durability::None => false,
        Durability::Normal => {
            inner.pending.load(Ordering::Acquire) + 1 >= inner.opts.flush_commits
                || inner.last_durable.lock().expect("redb flush").elapsed()
                    >= inner.opts.flush_interval
        }
    };
    txn.set_durability(if durable {
        redb::Durability::Immediate
    } else {
        redb::Durability::None
    })
    .map_err(st)?;
    txn.commit().map_err(st)?;
    if durable {
        inner.pending.store(0, Ordering::Release);
        *inner.last_durable.lock().expect("redb flush") = Instant::now();
    } else {
        inner.pending.fetch_add(1, Ordering::AcqRel);
    }
    Ok(())
}

impl Backend for RedbStore {
    fn name(&self) -> &'static str {
        "redb"
    }

    fn read(&self) -> Result<Box<dyn ReadStore + Send>> {
        Ok(Box::new(self.open_read()?))
    }

    fn write(&self) -> Result<Box<dyn WriteTxn>> {
        let txn = begin_write_txn(&self.inner)?;
        Ok(Box::new(RedbWrite {
            txn: Some(txn),
            inner: self.inner.clone(),
        }))
    }

    // @tg: implements:: [[openspec:redb-storage#Held write tables and allocation-free keys]] {since: "2026-12-05"}
    fn write_with(&self, f: &mut dyn FnMut(&mut dyn WriteStore) -> Result<bool>) -> Result<()> {
        let txn = begin_write_txn(&self.inner)?;
        let _guard = WritingGuard(&self.inner);
        let outcome = {
            let mut session = RedbWriteSession::new(&txn, self.inner.keys());
            let res = catch_unwind(AssertUnwindSafe(|| f(&mut session)));
            match res {
                Ok(Ok(true)) => match session.flush_stats() {
                    Ok(()) => Ok(true),
                    Err(e) => Err(e),
                },
                Ok(Ok(false)) => Ok(false),
                Ok(Err(e)) => Err(e),
                Err(panic) => {
                    drop(session);
                    let _ = txn.abort();
                    resume_unwind(panic);
                }
            }
        };
        match outcome {
            Ok(true) => commit_write_txn(&self.inner, txn),
            Ok(false) => txn.abort().map_err(st),
            Err(e) => {
                let _ = txn.abort();
                Err(e)
            }
        }
    }
}

/// A read snapshot: one redb read transaction whose tables open lazily on first
/// access (`OnceLock`), so a point lookup opens only the tables it reads.
// @tg: implements:: [[openspec:redb-storage#Readers without a pool]] {since: "2026-10-27"}
// @tg: implements:: [[openspec:redb-storage#Lazy table opening and single snapshot per query]] {since: "2026-12-05"}
pub struct RedbRead {
    txn: ReadTransaction,
    keys: Arc<tm_core::seal::SealKeys>,
    meta: OnceLock<ReadOnlyTable<&'static str, i64>>,
    term: OnceLock<ReadOnlyTable<i64, &'static [u8]>>,
    term_key: OnceLock<ReadOnlyTable<&'static [u8], i64>>,
    tx: OnceLock<ReadOnlyTable<i64, i64>>,
    tx_instant: OnceLock<ReadOnlyTable<i64, i64>>,
    stmt: OnceLock<ReadOnlyTable<i64, &'static [u8; 64]>>,
    live: [OnceLock<ReadOnlyTable<&'static [u8], &'static [u8; 24]>>; 6],
    hist: [OnceLock<ReadOnlyTable<&'static [u8], &'static [u8; 32]>>; 3],
    log_add: OnceLock<ReadOnlyTable<&'static [u8], ()>>,
    log_ret: OnceLock<ReadOnlyTable<&'static [u8], ()>>,
    pred_multi: OnceLock<ReadOnlyTable<i64, ()>>,
    pred_stats: OnceLock<ReadOnlyTable<i64, &'static [u8; 24]>>,
    volatile: OnceLock<ReadOnlyTable<&'static [u8], &'static [u8; 16]>>,
    embedding: OnceLock<ReadOnlyTable<&'static [u8], &'static [u8]>>,
    lineage: OnceLock<ReadOnlyTable<&'static str, &'static [u8]>>,
    merge_map: OnceLock<ReadOnlyTable<&'static [u8], i64>>,
    merge_cursor: OnceLock<ReadOnlyTable<&'static str, i64>>,
    merge_source: OnceLock<ReadOnlyTable<&'static [u8], &'static [u8; 16]>>,
    merge_source_tx: OnceLock<ReadOnlyTable<&'static [u8], &'static [u8; 16]>>,
    rebase_map: OnceLock<ReadOnlyTable<&'static [u8], i64>>,
    text_doc: OnceLock<ReadOnlyTable<i64, &'static [u8]>>,
    text_token: OnceLock<ReadOnlyTable<&'static str, u64>>,
    text_post: OnceLock<ReadOnlyTable<&'static [u8], &'static [u8]>>,
}

impl RedbRead {
    fn new(txn: ReadTransaction, keys: Arc<tm_core::seal::SealKeys>) -> RedbRead {
        RedbRead {
            txn,
            keys,
            meta: OnceLock::new(),
            term: OnceLock::new(),
            term_key: OnceLock::new(),
            tx: OnceLock::new(),
            tx_instant: OnceLock::new(),
            stmt: OnceLock::new(),
            live: std::array::from_fn(|_| OnceLock::new()),
            hist: std::array::from_fn(|_| OnceLock::new()),
            log_add: OnceLock::new(),
            log_ret: OnceLock::new(),
            pred_multi: OnceLock::new(),
            pred_stats: OnceLock::new(),
            volatile: OnceLock::new(),
            embedding: OnceLock::new(),
            lineage: OnceLock::new(),
            merge_map: OnceLock::new(),
            merge_cursor: OnceLock::new(),
            merge_source: OnceLock::new(),
            merge_source_tx: OnceLock::new(),
            rebase_map: OnceLock::new(),
            text_doc: OnceLock::new(),
            text_token: OnceLock::new(),
            text_post: OnceLock::new(),
        }
    }

    #[inline]
    fn get_table<'a, K: redb::Key + 'static, V: redb::Value + 'static>(
        &'a self,
        slot: &'a OnceLock<ReadOnlyTable<K, V>>,
        def: redb::TableDefinition<'static, K, V>,
    ) -> Result<&'a ReadOnlyTable<K, V>> {
        if let Some(t) = slot.get() {
            return Ok(t);
        }
        let t = self.txn.open_table(def).map_err(st)?;
        Ok(slot.get_or_init(|| t))
    }

    /// Number of redb tables opened in this snapshot so far (diagnostics & tests).
    pub fn opened_table_count(&self) -> usize {
        let mut n = 0usize;
        n += usize::from(self.meta.get().is_some());
        n += usize::from(self.term.get().is_some());
        n += usize::from(self.term_key.get().is_some());
        n += usize::from(self.tx.get().is_some());
        n += usize::from(self.tx_instant.get().is_some());
        n += usize::from(self.stmt.get().is_some());
        n += self.live.iter().filter(|s| s.get().is_some()).count();
        n += self.hist.iter().filter(|s| s.get().is_some()).count();
        n += usize::from(self.log_add.get().is_some());
        n += usize::from(self.log_ret.get().is_some());
        n += usize::from(self.pred_multi.get().is_some());
        n += usize::from(self.pred_stats.get().is_some());
        n += usize::from(self.volatile.get().is_some());
        n += usize::from(self.embedding.get().is_some());
        n += usize::from(self.lineage.get().is_some());
        n += usize::from(self.text_doc.get().is_some());
        n += usize::from(self.text_token.get().is_some());
        n += usize::from(self.text_post.get().is_some());
        n
    }

    /// The exact statistics of predicate `p` in this snapshot.
    pub fn predicate_stats(&self, p: i64) -> Result<(u64, u64, u64)> {
        let t = self.get_table(&self.pred_stats, PRED_STATS)?;
        Ok(stats_of(t.get(p).map_err(st)?.map(|v| *v.value())))
    }
}

fn log_after<T: ReadableTable<&'static [u8], ()>>(t: &T, after: i64) -> Result<Vec<i64>> {
    let lo = key2(after, i64::MAX);
    let mut out = Vec::new();
    for e in t.range(lo.as_slice()..).map_err(st)? {
        let (k, _) = e.map_err(st)?;
        if k.value() == lo.as_slice() {
            continue;
        }
        out.push(at(k.value(), 1));
    }
    Ok(out)
}

fn volatile_rows<T: ReadableTable<&'static [u8], &'static [u8; 16]>>(
    t: &T,
) -> Result<Vec<(i64, i64, VolatileRow)>> {
    let mut out = Vec::new();
    for e in t.range(..).map_err(st)? {
        let (k, v) = e.map_err(st)?;
        let v = v.value();
        out.push((
            at(k.value(), 0),
            at(k.value(), 1),
            VolatileRow {
                value: at(v, 0),
                updated_at: at(v, 1),
            },
        ));
    }
    Ok(out)
}

fn lease_value(row: LeaseRow) -> [u8; 24] {
    let mut v = [0u8; 24];
    v[0..8].copy_from_slice(&enc(row.holder));
    v[8..16].copy_from_slice(&enc(row.claimed_at));
    v[16..24].copy_from_slice(&enc(row.expires_at));
    v
}

fn lease_row(v: &[u8; 24]) -> LeaseRow {
    LeaseRow {
        holder: at(v, 0),
        claimed_at: at(v, 1),
        expires_at: at(v, 2),
    }
}

fn lease_get<T: ReadableTable<&'static [u8], &'static [u8; 24]>>(
    t: &T,
    s: i64,
    k: i64,
) -> Result<Option<LeaseRow>> {
    Ok(t.get(key2(s, k).as_slice())
        .map_err(st)?
        .map(|v| lease_row(v.value())))
}

fn lease_rows<T: ReadableTable<&'static [u8], &'static [u8; 24]>>(
    t: &T,
) -> Result<Vec<(i64, i64, LeaseRow)>> {
    let mut out = Vec::new();
    for e in t.range(..).map_err(st)? {
        let (k, v) = e.map_err(st)?;
        out.push((at(k.value(), 0), at(k.value(), 1), lease_row(v.value())));
    }
    Ok(out)
}

fn embedding_rows<T: ReadableTable<&'static [u8], &'static [u8]>>(
    t: &T,
) -> Result<Vec<EmbeddingRow>> {
    let mut out = Vec::new();
    for e in t.range(..).map_err(st)? {
        let (k, v) = e.map_err(st)?;
        out.push(embedding_row(at(k.value(), 0), at(k.value(), 1), v.value()));
    }
    Ok(out)
}

fn tokens_with_prefix<T: ReadableTable<&'static str, u64>>(
    t: &T,
    prefix: &str,
) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for e in t.range(prefix..).map_err(st)? {
        let (k, _) = e.map_err(st)?;
        if !k.value().starts_with(prefix) {
            break;
        }
        out.push(k.value().to_string());
    }
    Ok(out)
}

fn postings<T: ReadableTable<&'static [u8], &'static [u8]>>(
    t: &T,
    token: &str,
) -> Result<Vec<(i64, Vec<u32>)>> {
    let mut pre = token.as_bytes().to_vec();
    pre.push(0);
    let end = prefix_end(&pre).expect("a token prefix ends");
    let mut out = Vec::new();
    for e in t.range(pre.as_slice()..end.as_slice()).map_err(st)? {
        let (k, v) = e.map_err(st)?;
        out.push((at(&k.value()[pre.len()..], 0), positions(v.value())));
    }
    Ok(out)
}

impl ReadStore for RedbRead {
    fn meta(&self, key: &str) -> Result<Option<i64>> {
        Ok(self
            .get_table(&self.meta, META)?
            .get(key)
            .map_err(st)?
            .map(|v| v.value()))
    }

    fn term(&self, id: i64) -> Result<Option<TermRow>> {
        self.get_table(&self.term, TERM)?
            .get(id)
            .map_err(st)?
            .map(|v| term_row(v.value()))
            .transpose()
    }

    fn term_id(&self, k: &TermKey) -> Result<Option<i64>> {
        Ok(self
            .get_table(&self.term_key, TERM_KEY)?
            .get(term_key(k).as_slice())
            .map_err(st)?
            .map(|v| v.value()))
    }

    fn tx_instant(&self, t: i64) -> Result<Option<i64>> {
        Ok(self
            .get_table(&self.tx, TX)?
            .get(t)
            .map_err(st)?
            .map(|v| v.value()))
    }

    fn tx_at_or_before(&self, instant: i64) -> Result<i64> {
        Ok(self
            .get_table(&self.tx_instant, TX_INSTANT)?
            .range(..=instant)
            .map_err(st)?
            .next_back()
            .transpose()
            .map_err(st)?
            .map_or(0, |(_, t)| t.value()))
    }

    fn statement(&self, eid: i64) -> Result<Option<StmtRow>> {
        Ok(self
            .get_table(&self.stmt, STMT)?
            .get(eid)
            .map_err(st)?
            .map(|v| stmt_row(eid, v.value())))
    }

    fn scan(&self, pat: Pattern, scope: Scope) -> Result<RowIter<'_>> {
        let (s, p, o) = (pat.s.is_some(), pat.p.is_some(), pat.o.is_some());
        if !(s || p || o) {
            let t = self.get_table(&self.stmt, STMT)?;
            return Ok(Box::new(scan_stmt(t, scope == Scope::Live)?));
        }
        Ok(match scope {
            Scope::Live => {
                let i = live_for(s, p, o);
                let order = LIVE[i].1;
                let t = self.get_table(&self.live[i], LIVE[i].0)?;
                Box::new(scan_live(t, order, prefix(order, &pat), pat)?)
            }
            Scope::All => {
                let i = hist_for(s, p, o);
                let order = HIST[i].1;
                let t = self.get_table(&self.hist[i], HIST[i].0)?;
                Box::new(scan_hist(t, order, prefix(order, &pat), pat)?)
            }
        })
    }

    fn scan_each(
        &self,
        pat: Pattern,
        scope: Scope,
        f: &mut dyn FnMut(&StmtRow) -> Result<ControlFlow<()>>,
    ) -> Result<()> {
        let (s, p, o) = (pat.s.is_some(), pat.p.is_some(), pat.o.is_some());
        if !(s || p || o) {
            let t = self.get_table(&self.stmt, STMT)?;
            return scan_stmt_each(t, scope == Scope::Live, f);
        }
        match scope {
            Scope::Live => {
                let i = live_for(s, p, o);
                let order = LIVE[i].1;
                let t = self.get_table(&self.live[i], LIVE[i].0)?;
                scan_live_each(t, order, prefix(order, &pat), pat, f)
            }
            Scope::All => {
                let i = hist_for(s, p, o);
                let order = HIST[i].1;
                let t = self.get_table(&self.hist[i], HIST[i].0)?;
                scan_hist_each(t, order, prefix(order, &pat), pat, f)
            }
        }
    }

    fn predicate_stats(&self, p: i64) -> Result<Option<(u64, u64, u64)>> {
        Ok(Some(RedbRead::predicate_stats(self, p)?))
    }

    fn access_path(&self, pat: Pattern, scope: Scope) -> Option<String> {
        Some(access_path(pat, scope))
    }

    fn as_sync(&self) -> Option<&(dyn ReadStore + Sync)> {
        Some(self)
    }

    fn term_count(&self) -> Result<Option<u64>> {
        Ok(Some(self.get_table(&self.term, TERM)?.len().map_err(st)?))
    }

    fn count(&self, pat: Pattern, scope: Scope, cap: u64) -> Result<u64> {
        if cap == 0 {
            return Ok(0);
        }
        if let (Scope::Live, None, Some(p), None) = (scope, pat.s, pat.p, pat.o) {
            return Ok(RedbRead::predicate_stats(self, p)?.0.min(cap));
        }
        if pat == Pattern::ANY {
            return match scope {
                Scope::All => Ok(self
                    .get_table(&self.stmt, STMT)?
                    .len()
                    .map_err(st)?
                    .min(cap)),
                Scope::Live => Ok(self
                    .get_table(&self.live[0], LIVE[0].0)?
                    .len()
                    .map_err(st)?
                    .min(cap)),
            };
        }
        let (s, p, o) = (pat.s.is_some(), pat.p.is_some(), pat.o.is_some());
        match scope {
            Scope::Live => {
                let i = live_for(s, p, o);
                let order = LIVE[i].1;
                let (pre, covered) = prefix(order, &pat);
                let t = self.get_table(&self.live[i], LIVE[i].0)?;
                if covered {
                    return count_prefix(t, pre, cap);
                }
            }
            Scope::All => {
                let i = hist_for(s, p, o);
                let order = HIST[i].1;
                let (pre, covered) = prefix(order, &pat);
                let t = self.get_table(&self.hist[i], HIST[i].0)?;
                if covered {
                    return count_prefix(t, pre, cap);
                }
            }
        }
        let mut n = 0;
        self.scan_each(pat, scope, &mut |_| {
            n += 1;
            Ok(if n >= cap {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            })
        })?;
        Ok(n)
    }

    fn added_since(&self, t: i64) -> Result<RowIter<'_>> {
        let eids = log_after(self.get_table(&self.log_add, LOG_ADD)?, t)?;
        Ok(Box::new(
            eids.into_iter()
                .filter_map(|e| self.statement(e).transpose()),
        ))
    }

    fn retracted_since(&self, t: i64) -> Result<RowIter<'_>> {
        let eids = log_after(self.get_table(&self.log_ret, LOG_RET)?, t)?;
        Ok(Box::new(
            eids.into_iter()
                .filter_map(|e| self.statement(e).transpose()),
        ))
    }

    fn pred_multi(&self, p: i64) -> Result<bool> {
        Ok(self
            .get_table(&self.pred_multi, PRED_MULTI)?
            .get(p)
            .map_err(st)?
            .is_some())
    }

    fn pred_multi_all(&self) -> Result<Vec<i64>> {
        self.get_table(&self.pred_multi, PRED_MULTI)?
            .range(..)
            .map_err(st)?
            .map(|e| e.map(|(k, _)| k.value()).map_err(st))
            .collect()
    }

    fn volatile(&self, s: i64, k: i64) -> Result<Option<VolatileRow>> {
        Ok(self
            .get_table(&self.volatile, VOLATILE)?
            .get(key2(s, k).as_slice())
            .map_err(st)?
            .map(|v| {
                let v = v.value();
                VolatileRow {
                    value: at(v, 0),
                    updated_at: at(v, 1),
                }
            }))
    }

    fn volatile_all(&self) -> Result<Vec<(i64, i64, VolatileRow)>> {
        volatile_rows(self.get_table(&self.volatile, VOLATILE)?)
    }

    fn has_volatile_any(&self) -> Result<bool> {
        Ok(self
            .get_table(&self.volatile, VOLATILE)?
            .len()
            .map_err(st)?
            > 0)
    }

    fn embeddings_all(&self) -> Result<Vec<EmbeddingRow>> {
        embedding_rows(self.get_table(&self.embedding, EMBEDDING)?)
    }

    fn lineage(&self, role: Role) -> Result<Option<LineageRow>> {
        let v = self
            .get_table(&self.lineage, LINEAGE)?
            .get(role.as_str())
            .map_err(st)?;
        v.map(|v| LineageRow::decode(v.value())).transpose()
    }

    fn merge_map_get(&self, fork: &str, kind: MapKind, child_id: i64) -> Result<Option<i64>> {
        let k = id_map_key(fork, kind, child_id);
        Ok(self
            .get_table(&self.merge_map, MERGE_MAP)?
            .get(k.as_slice())
            .map_err(st)?
            .map(|v| v.value()))
    }

    fn merge_map_for_fork(&self, fork: &str) -> Result<Vec<MergeMapRow>> {
        merge_map_rows_for_fork(self.get_table(&self.merge_map, MERGE_MAP)?, fork)
    }

    fn merge_map_all(&self) -> Result<Vec<MergeMapRow>> {
        merge_map_rows_all(self.get_table(&self.merge_map, MERGE_MAP)?)
    }

    fn merge_cursor(&self, fork: &str) -> Result<Option<i64>> {
        Ok(self
            .get_table(&self.merge_cursor, MERGE_CURSOR)?
            .get(fork)
            .map_err(st)?
            .map(|v| v.value()))
    }

    fn merge_cursor_all(&self) -> Result<Vec<(String, i64)>> {
        merge_cursor_rows_all(self.get_table(&self.merge_cursor, MERGE_CURSOR)?)
    }

    fn seal_key_row(&self, subject: i64, generation: i64) -> Result<Option<tm_core::seal::KeyRow>> {
        seal_row_get(
            &self.txn.open_table(SEAL_KEY).map_err(st)?,
            subject,
            generation,
        )
    }

    fn seal_keys_all(&self) -> Result<Vec<tm_core::store::SealKeyRow>> {
        let t = self.txn.open_table(SEAL_KEY).map_err(st)?;
        let mut out = Vec::new();
        for e in t.iter().map_err(st)? {
            let (k, v) = e.map_err(st)?;
            let r = seal_row_decode(v.value())?;
            out.push(tm_core::store::SealKeyRow {
                subject: dec(&k.value()[0..8]),
                generation: dec(&k.value()[8..16]),
                created_t: r.created_t,
                destroyed_t: r.destroyed_t,
                key: r.key,
                provider_ref: r.provider_ref,
            });
        }
        Ok(out)
    }

    fn seal_key_latest(&self, subject: i64) -> Result<Option<(i64, bool)>> {
        Ok(
            seal_generations(&self.txn.open_table(SEAL_KEY).map_err(st)?, subject)?
                .last()
                .map(|(g, _, d, _)| (*g, d.is_some())),
        )
    }

    fn seal_key_live(&self, subject: i64) -> Result<Option<(i64, Option<String>)>> {
        Ok(
            seal_generations(&self.txn.open_table(SEAL_KEY).map_err(st)?, subject)?
                .into_iter()
                .find(|(_, _, d, _)| d.is_none())
                .map(|(g, _, _, r)| (g, r)),
        )
    }

    fn seal_key_generations(&self, subject: i64) -> Result<Vec<(i64, i64, Option<i64>)>> {
        Ok(
            seal_generations(&self.txn.open_table(SEAL_KEY).map_err(st)?, subject)?
                .into_iter()
                .map(|(g, c, d, _)| (g, c, d))
                .collect(),
        )
    }

    fn unseal(&self, lex: &str) -> Result<tm_core::Value> {
        self.keys.unseal(&mut tm_core::seal::ReadKeys(self), lex)
    }

    fn origins(&self) -> Result<Vec<tm_core::sync::OriginRow>> {
        origin_rows(&self.txn.open_table(ORIGIN).map_err(st)?)
    }

    fn lease(&self, s: i64, k: i64) -> Result<Option<LeaseRow>> {
        lease_get(&self.txn.open_table(LEASE).map_err(st)?, s, k)
    }

    fn lease_all(&self) -> Result<Vec<(i64, i64, LeaseRow)>> {
        lease_rows(&self.txn.open_table(LEASE).map_err(st)?)
    }

    fn origin_ranges(&self) -> Result<Vec<tm_core::sync::OriginRange>> {
        origin_range_rows(&self.txn.open_table(ORIGIN_RANGE).map_err(st)?)
    }

    fn merged_from_all(&self) -> Result<Vec<(i64, u16, i64, i64)>> {
        merged_from_all_rows(&self.txn.open_table(MERGED_FROM).map_err(st)?)
    }

    fn merged_from_rows(&self, eid: i64) -> Result<Vec<(u16, i64, i64)>> {
        Ok(self
            .txn
            .open_table(MERGED_FROM)
            .map_err(st)?
            .get(eid)
            .map_err(st)?
            .map(|v| {
                let (o, t, i) = v.value();
                (o as u16, t, i)
            })
            .into_iter()
            .collect())
    }

    fn sync_peers(&self) -> Result<Vec<(String, i64, i64)>> {
        sync_peer_rows(&self.txn.open_table(SYNC_PEER).map_err(st)?)
    }

    fn merge_source_for_eid(&self, eid: i64) -> Result<Vec<MergeSourceRow>> {
        merge_source_rows_for_eid(self.get_table(&self.merge_source, MERGE_SOURCE)?, eid)
    }

    fn merge_source_for_tx(&self, fork: &str, merge_t: i64) -> Result<Vec<MergeSourceRow>> {
        merge_source_rows_for_tx(
            self.get_table(&self.merge_source_tx, MERGE_SOURCE_TX)?,
            fork,
            merge_t,
        )
    }

    fn merge_source_all(&self) -> Result<Vec<MergeSourceRow>> {
        merge_source_rows_all(self.get_table(&self.merge_source, MERGE_SOURCE)?)
    }

    fn rebase_map_get(&self, fork: &str, kind: MapKind, old_id: i64) -> Result<Option<i64>> {
        let k = id_map_key(fork, kind, old_id);
        Ok(self
            .get_table(&self.rebase_map, REBASE_MAP)?
            .get(k.as_slice())
            .map_err(st)?
            .map(|v| v.value()))
    }

    fn rebase_map_all(&self) -> Result<Vec<RebaseMapRow>> {
        rebase_map_rows_all(self.get_table(&self.rebase_map, REBASE_MAP)?)
    }

    fn embedding(&self, model: i64, eid: i64) -> Result<Option<EmbeddingRow>> {
        Ok(self
            .get_table(&self.embedding, EMBEDDING)?
            .get(key2(model, eid).as_slice())
            .map_err(st)?
            .map(|v| embedding_row(model, eid, v.value())))
    }

    fn embeddings(
        &self,
        model: i64,
    ) -> Result<Box<dyn Iterator<Item = Result<EmbeddingRow>> + '_>> {
        let mut pre = Prefix::EMPTY;
        pre.push(model);
        let end = pre.end().expect("an id prefix ends");
        let range = self
            .get_table(&self.embedding, EMBEDDING)?
            .range(pre.as_slice()..end.as_slice())
            .map_err(st)?;
        Ok(Box::new(range.map(move |e| {
            let (k, v) = e.map_err(st)?;
            Ok(embedding_row(model, at(k.value(), 1), v.value()))
        })))
    }

    fn text_doc(&self, value: i64) -> Result<Option<TextDoc>> {
        Ok(self
            .get_table(&self.text_doc, TEXT_DOC)?
            .get(value)
            .map_err(st)?
            .map(|v| text_doc(v.value())))
    }

    fn text_postings(&self, token: &str) -> Result<Vec<(i64, Vec<u32>)>> {
        postings(self.get_table(&self.text_post, TEXT_POST)?, token)
    }

    fn text_tokens_with_prefix(&self, prefix: &str) -> Result<Vec<String>> {
        tokens_with_prefix(self.get_table(&self.text_token, TEXT_TOKEN)?, prefix)
    }

    fn text_stats(&self) -> Result<(u64, u64)> {
        Ok((
            self.meta("text_docs")?.unwrap_or(0) as u64,
            self.meta("text_len")?.unwrap_or(0) as u64,
        ))
    }
}

type LiveWriteSlot<'txn> = RefCell<Option<Table<'txn, &'static [u8], &'static [u8; 24]>>>;
type HistWriteSlot<'txn> = RefCell<Option<Table<'txn, &'static [u8], &'static [u8; 32]>>>;
type StatsBufEntry = ((u64, u64, u64), bool);

/// A scoped write session over a stack-owned [`WriteTransaction`]: each table is
/// opened at most once per transaction and held until commit/abort, fixed-width
/// keys are encoded on the stack, and predicate statistics deltas are buffered
/// in memory and flushed once per modified predicate before commit.
// @tg: implements:: [[openspec:redb-storage#Held write tables and allocation-free keys]] {since: "2026-12-05"}
// @tg: implements:: [[openspec:redb-storage#Exact predicate statistics]] {since: "2026-12-05"}
struct RedbWriteSession<'txn> {
    txn: &'txn WriteTransaction,
    keys: Arc<tm_core::seal::SealKeys>,
    meta: RefCell<Option<Table<'txn, &'static str, i64>>>,
    term: RefCell<Option<Table<'txn, i64, &'static [u8]>>>,
    term_key: RefCell<Option<Table<'txn, &'static [u8], i64>>>,
    tx: RefCell<Option<Table<'txn, i64, i64>>>,
    tx_instant: RefCell<Option<Table<'txn, i64, i64>>>,
    stmt: RefCell<Option<Table<'txn, i64, &'static [u8; 64]>>>,
    live: [LiveWriteSlot<'txn>; 6],
    hist: [HistWriteSlot<'txn>; 3],
    log_add: RefCell<Option<Table<'txn, &'static [u8], ()>>>,
    log_ret: RefCell<Option<Table<'txn, &'static [u8], ()>>>,
    pred_multi: RefCell<Option<Table<'txn, i64, ()>>>,
    pred_stats: RefCell<Option<Table<'txn, i64, &'static [u8; 24]>>>,
    volatile: RefCell<Option<Table<'txn, &'static [u8], &'static [u8; 16]>>>,
    embedding: RefCell<Option<Table<'txn, &'static [u8], &'static [u8]>>>,
    lineage: RefCell<Option<Table<'txn, &'static str, &'static [u8]>>>,
    merge_map: RefCell<Option<Table<'txn, &'static [u8], i64>>>,
    merge_cursor: RefCell<Option<Table<'txn, &'static str, i64>>>,
    merge_source: RefCell<Option<Table<'txn, &'static [u8], &'static [u8; 16]>>>,
    merge_source_tx: RefCell<Option<Table<'txn, &'static [u8], &'static [u8; 16]>>>,
    rebase_map: RefCell<Option<Table<'txn, &'static [u8], i64>>>,
    text_doc: RefCell<Option<Table<'txn, i64, &'static [u8]>>>,
    text_token: RefCell<Option<Table<'txn, &'static str, u64>>>,
    text_post: RefCell<Option<Table<'txn, &'static [u8], &'static [u8]>>>,
    stats_buf: RefCell<HashMap<i64, StatsBufEntry>>,
}

impl<'txn> RedbWriteSession<'txn> {
    fn new(txn: &'txn WriteTransaction, keys: Arc<tm_core::seal::SealKeys>) -> Self {
        Self {
            txn,
            keys,
            meta: RefCell::new(None),
            term: RefCell::new(None),
            term_key: RefCell::new(None),
            tx: RefCell::new(None),
            tx_instant: RefCell::new(None),
            stmt: RefCell::new(None),
            live: std::array::from_fn(|_| RefCell::new(None)),
            hist: std::array::from_fn(|_| RefCell::new(None)),
            log_add: RefCell::new(None),
            log_ret: RefCell::new(None),
            pred_multi: RefCell::new(None),
            pred_stats: RefCell::new(None),
            volatile: RefCell::new(None),
            embedding: RefCell::new(None),
            lineage: RefCell::new(None),
            merge_map: RefCell::new(None),
            merge_cursor: RefCell::new(None),
            merge_source: RefCell::new(None),
            merge_source_tx: RefCell::new(None),
            rebase_map: RefCell::new(None),
            text_doc: RefCell::new(None),
            text_token: RefCell::new(None),
            text_post: RefCell::new(None),
            stats_buf: RefCell::new(HashMap::new()),
        }
    }

    #[inline]
    fn get_table<'a, K: redb::Key + 'static, V: redb::Value + 'static>(
        &'a self,
        slot: &'a RefCell<Option<Table<'txn, K, V>>>,
        def: redb::TableDefinition<'static, K, V>,
    ) -> Result<Ref<'a, Table<'txn, K, V>>> {
        if slot.borrow().is_none() {
            let t = self.txn.open_table(def).map_err(st)?;
            *slot.borrow_mut() = Some(t);
        }
        Ok(Ref::map(slot.borrow(), |o| o.as_ref().unwrap()))
    }

    #[inline]
    fn get_table_mut<'a, K: redb::Key + 'static, V: redb::Value + 'static>(
        txn: &'txn WriteTransaction,
        slot: &'a mut RefCell<Option<Table<'txn, K, V>>>,
        def: redb::TableDefinition<'static, K, V>,
    ) -> Result<&'a mut Table<'txn, K, V>> {
        let opt = slot.get_mut();
        if opt.is_none() {
            *opt = Some(txn.open_table(def).map_err(st)?);
        }
        Ok(opt.as_mut().unwrap())
    }

    fn load_stats_mut(&mut self, p: i64) -> Result<(u64, u64, u64)> {
        if let Some(&(s, _)) = self.stats_buf.get_mut().get(&p) {
            return Ok(s);
        }
        let t = Self::get_table_mut(self.txn, &mut self.pred_stats, PRED_STATS)?;
        let v = t.get(p).map_err(st)?.map(|v| *v.value());
        let s = stats_of(v);
        self.stats_buf.get_mut().insert(p, (s, false));
        Ok(s)
    }

    fn put_stats_buf(&mut self, p: i64, s: (u64, u64, u64)) {
        self.stats_buf.get_mut().insert(p, (s, true));
    }

    fn flush_stats(&mut self) -> Result<()> {
        let buf = self.stats_buf.get_mut();
        if !buf.values().any(|&(_, dirty)| dirty) {
            return Ok(());
        }
        let t = Self::get_table_mut(self.txn, &mut self.pred_stats, PRED_STATS)?;
        for (&p, &(s, dirty)) in buf.iter() {
            if dirty {
                t.insert(p, &stats_value(s)).map_err(st)?;
            }
        }
        Ok(())
    }

    /// Number of live keys with the given two-position prefix in permutation `i`, up to 2.
    fn prefix_count_mut(&mut self, i: usize, a: i64, b: i64) -> Result<usize> {
        let t = Self::get_table_mut(self.txn, &mut self.live[i], LIVE[i].0)?;
        let mut pre = Prefix::EMPTY;
        pre.push(a);
        pre.push(b);
        let end = pre.end().expect("an id prefix ends");
        let n = t
            .range(pre.as_slice()..end.as_slice())
            .map_err(st)?
            .take(2)
            .count();
        Ok(n)
    }
}

impl ReadStore for RedbWriteSession<'_> {
    fn meta(&self, k: &str) -> Result<Option<i64>> {
        Ok(self
            .get_table(&self.meta, META)?
            .get(k)
            .map_err(st)?
            .map(|v| v.value()))
    }

    fn term(&self, id: i64) -> Result<Option<TermRow>> {
        let t = self.get_table(&self.term, TERM)?;
        let v = t.get(id).map_err(st)?;
        v.map(|v| term_row(v.value())).transpose()
    }

    fn term_id(&self, k: &TermKey) -> Result<Option<i64>> {
        let t = self.get_table(&self.term_key, TERM_KEY)?;
        let v = t
            .get(term_key(k).as_slice())
            .map_err(st)?
            .map(|v| v.value());
        Ok(v)
    }

    fn tx_instant(&self, t: i64) -> Result<Option<i64>> {
        let tbl = self.get_table(&self.tx, TX)?;
        let v = tbl.get(t).map_err(st)?.map(|v| v.value());
        Ok(v)
    }

    fn tx_at_or_before(&self, instant: i64) -> Result<i64> {
        let t = self.get_table(&self.tx_instant, TX_INSTANT)?;
        let last = t
            .range(..=instant)
            .map_err(st)?
            .next_back()
            .transpose()
            .map_err(st)?
            .map_or(0, |(_, t)| t.value());
        Ok(last)
    }

    fn statement(&self, eid: i64) -> Result<Option<StmtRow>> {
        let t = self.get_table(&self.stmt, STMT)?;
        let v = t.get(eid).map_err(st)?.map(|v| stmt_row(eid, v.value()));
        Ok(v)
    }

    fn scan(&self, pat: Pattern, scope: Scope) -> Result<RowIter<'_>> {
        let mut rows: Vec<Result<StmtRow>> = Vec::new();
        self.scan_each(pat, scope, &mut |r| {
            rows.push(Ok(*r));
            Ok(ControlFlow::Continue(()))
        })?;
        Ok(Box::new(rows.into_iter()))
    }

    fn scan_each(
        &self,
        pat: Pattern,
        scope: Scope,
        f: &mut dyn FnMut(&StmtRow) -> Result<ControlFlow<()>>,
    ) -> Result<()> {
        let (s, p, o) = (pat.s.is_some(), pat.p.is_some(), pat.o.is_some());
        if !(s || p || o) {
            let t = self.get_table(&self.stmt, STMT)?;
            return scan_stmt_each(&*t, scope == Scope::Live, f);
        }
        match scope {
            Scope::Live => {
                let i = live_for(s, p, o);
                let order = LIVE[i].1;
                let t = self.get_table(&self.live[i], LIVE[i].0)?;
                scan_live_each(&*t, order, prefix(order, &pat), pat, f)
            }
            Scope::All => {
                let i = hist_for(s, p, o);
                let order = HIST[i].1;
                let t = self.get_table(&self.hist[i], HIST[i].0)?;
                scan_hist_each(&*t, order, prefix(order, &pat), pat, f)
            }
        }
    }

    fn count(&self, pat: Pattern, scope: Scope, cap: u64) -> Result<u64> {
        if cap == 0 {
            return Ok(0);
        }
        if let (Scope::Live, None, Some(p), None) = (scope, pat.s, pat.p, pat.o) {
            return Ok(self.predicate_stats(p)?.map_or(0, |s| s.0).min(cap));
        }
        if pat == Pattern::ANY {
            return match scope {
                Scope::All => {
                    let n = self.get_table(&self.stmt, STMT)?.len().map_err(st)?;
                    Ok(n.min(cap))
                }
                Scope::Live => {
                    let n = self
                        .get_table(&self.live[0], LIVE[0].0)?
                        .len()
                        .map_err(st)?;
                    Ok(n.min(cap))
                }
            };
        }
        let (s, p, o) = (pat.s.is_some(), pat.p.is_some(), pat.o.is_some());
        match scope {
            Scope::Live => {
                let i = live_for(s, p, o);
                let order = LIVE[i].1;
                let (pre, covered) = prefix(order, &pat);
                if covered {
                    let t = self.get_table(&self.live[i], LIVE[i].0)?;
                    return count_prefix(&*t, pre, cap);
                }
            }
            Scope::All => {
                let i = hist_for(s, p, o);
                let order = HIST[i].1;
                let (pre, covered) = prefix(order, &pat);
                if covered {
                    let t = self.get_table(&self.hist[i], HIST[i].0)?;
                    return count_prefix(&*t, pre, cap);
                }
            }
        }
        let mut n = 0u64;
        self.scan_each(pat, scope, &mut |_| {
            n += 1;
            Ok(if n >= cap {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            })
        })?;
        Ok(n)
    }

    fn term_count(&self) -> Result<Option<u64>> {
        let n = self.get_table(&self.term, TERM)?.len().map_err(st)?;
        Ok(Some(n))
    }

    fn access_path(&self, pat: Pattern, scope: Scope) -> Option<String> {
        Some(access_path(pat, scope))
    }

    fn predicate_stats(&self, p: i64) -> Result<Option<(u64, u64, u64)>> {
        if let Some(&(s, _)) = self.stats_buf.borrow().get(&p) {
            return Ok(Some(s));
        }
        let t = self.get_table(&self.pred_stats, PRED_STATS)?;
        let v = t.get(p).map_err(st)?.map(|v| *v.value());
        Ok(Some(stats_of(v)))
    }

    fn added_since(&self, t: i64) -> Result<RowIter<'_>> {
        let eids = log_after(&*self.get_table(&self.log_add, LOG_ADD)?, t)?;
        let rows: Vec<Result<StmtRow>> = eids
            .into_iter()
            .filter_map(|e| self.statement(e).transpose())
            .collect();
        Ok(Box::new(rows.into_iter()))
    }

    fn retracted_since(&self, t: i64) -> Result<RowIter<'_>> {
        let eids = log_after(&*self.get_table(&self.log_ret, LOG_RET)?, t)?;
        let rows: Vec<Result<StmtRow>> = eids
            .into_iter()
            .filter_map(|e| self.statement(e).transpose())
            .collect();
        Ok(Box::new(rows.into_iter()))
    }

    fn pred_multi(&self, p: i64) -> Result<bool> {
        Ok(self
            .get_table(&self.pred_multi, PRED_MULTI)?
            .get(p)
            .map_err(st)?
            .is_some())
    }

    fn pred_multi_all(&self) -> Result<Vec<i64>> {
        let t = self.get_table(&self.pred_multi, PRED_MULTI)?;
        let out: Result<Vec<i64>> = t
            .range(..)
            .map_err(st)?
            .map(|e| e.map(|(k, _)| k.value()).map_err(st))
            .collect();
        out
    }

    fn volatile(&self, s: i64, k: i64) -> Result<Option<VolatileRow>> {
        Ok(self
            .get_table(&self.volatile, VOLATILE)?
            .get(key2(s, k).as_slice())
            .map_err(st)?
            .map(|v| {
                let v = v.value();
                VolatileRow {
                    value: at(v, 0),
                    updated_at: at(v, 1),
                }
            }))
    }

    fn volatile_all(&self) -> Result<Vec<(i64, i64, VolatileRow)>> {
        volatile_rows(&*self.get_table(&self.volatile, VOLATILE)?)
    }

    fn has_volatile_any(&self) -> Result<bool> {
        Ok(self
            .get_table(&self.volatile, VOLATILE)?
            .len()
            .map_err(st)?
            > 0)
    }

    fn embeddings_all(&self) -> Result<Vec<EmbeddingRow>> {
        embedding_rows(&*self.get_table(&self.embedding, EMBEDDING)?)
    }

    fn lineage(&self, role: Role) -> Result<Option<LineageRow>> {
        let t = self.get_table(&self.lineage, LINEAGE)?;
        let v = t.get(role.as_str()).map_err(st)?;
        v.map(|v| LineageRow::decode(v.value())).transpose()
    }

    fn merge_map_get(&self, fork: &str, kind: MapKind, child_id: i64) -> Result<Option<i64>> {
        let k = id_map_key(fork, kind, child_id);
        let t = self.get_table(&self.merge_map, MERGE_MAP)?;
        let out = t.get(k.as_slice()).map_err(st)?.map(|v| v.value());
        Ok(out)
    }

    fn merge_map_for_fork(&self, fork: &str) -> Result<Vec<MergeMapRow>> {
        merge_map_rows_for_fork(&*self.get_table(&self.merge_map, MERGE_MAP)?, fork)
    }

    fn merge_map_all(&self) -> Result<Vec<MergeMapRow>> {
        merge_map_rows_all(&*self.get_table(&self.merge_map, MERGE_MAP)?)
    }

    fn merge_cursor(&self, fork: &str) -> Result<Option<i64>> {
        let t = self.get_table(&self.merge_cursor, MERGE_CURSOR)?;
        let out = t.get(fork).map_err(st)?.map(|v| v.value());
        Ok(out)
    }

    fn merge_cursor_all(&self) -> Result<Vec<(String, i64)>> {
        merge_cursor_rows_all(&*self.get_table(&self.merge_cursor, MERGE_CURSOR)?)
    }

    fn seal_key_row(&self, subject: i64, generation: i64) -> Result<Option<tm_core::seal::KeyRow>> {
        seal_row_get(
            &self.txn.open_table(SEAL_KEY).map_err(st)?,
            subject,
            generation,
        )
    }

    fn seal_keys_all(&self) -> Result<Vec<tm_core::store::SealKeyRow>> {
        let t = self.txn.open_table(SEAL_KEY).map_err(st)?;
        let mut out = Vec::new();
        for e in t.iter().map_err(st)? {
            let (k, v) = e.map_err(st)?;
            let r = seal_row_decode(v.value())?;
            out.push(tm_core::store::SealKeyRow {
                subject: dec(&k.value()[0..8]),
                generation: dec(&k.value()[8..16]),
                created_t: r.created_t,
                destroyed_t: r.destroyed_t,
                key: r.key,
                provider_ref: r.provider_ref,
            });
        }
        Ok(out)
    }

    fn seal_key_latest(&self, subject: i64) -> Result<Option<(i64, bool)>> {
        Ok(
            seal_generations(&self.txn.open_table(SEAL_KEY).map_err(st)?, subject)?
                .last()
                .map(|(g, _, d, _)| (*g, d.is_some())),
        )
    }

    fn seal_key_live(&self, subject: i64) -> Result<Option<(i64, Option<String>)>> {
        Ok(
            seal_generations(&self.txn.open_table(SEAL_KEY).map_err(st)?, subject)?
                .into_iter()
                .find(|(_, _, d, _)| d.is_none())
                .map(|(g, _, _, r)| (g, r)),
        )
    }

    fn seal_key_generations(&self, subject: i64) -> Result<Vec<(i64, i64, Option<i64>)>> {
        Ok(
            seal_generations(&self.txn.open_table(SEAL_KEY).map_err(st)?, subject)?
                .into_iter()
                .map(|(g, c, d, _)| (g, c, d))
                .collect(),
        )
    }

    fn unseal(&self, lex: &str) -> Result<tm_core::Value> {
        self.keys.unseal(&mut tm_core::seal::ReadKeys(self), lex)
    }

    fn origins(&self) -> Result<Vec<tm_core::sync::OriginRow>> {
        origin_rows(&self.txn.open_table(ORIGIN).map_err(st)?)
    }

    fn lease(&self, s: i64, k: i64) -> Result<Option<LeaseRow>> {
        lease_get(&self.txn.open_table(LEASE).map_err(st)?, s, k)
    }

    fn lease_all(&self) -> Result<Vec<(i64, i64, LeaseRow)>> {
        lease_rows(&self.txn.open_table(LEASE).map_err(st)?)
    }

    fn origin_ranges(&self) -> Result<Vec<tm_core::sync::OriginRange>> {
        origin_range_rows(&self.txn.open_table(ORIGIN_RANGE).map_err(st)?)
    }

    fn merged_from_all(&self) -> Result<Vec<(i64, u16, i64, i64)>> {
        merged_from_all_rows(&self.txn.open_table(MERGED_FROM).map_err(st)?)
    }

    fn merged_from_rows(&self, eid: i64) -> Result<Vec<(u16, i64, i64)>> {
        Ok(self
            .txn
            .open_table(MERGED_FROM)
            .map_err(st)?
            .get(eid)
            .map_err(st)?
            .map(|v| {
                let (o, t, i) = v.value();
                (o as u16, t, i)
            })
            .into_iter()
            .collect())
    }

    fn sync_peers(&self) -> Result<Vec<(String, i64, i64)>> {
        sync_peer_rows(&self.txn.open_table(SYNC_PEER).map_err(st)?)
    }

    fn merge_source_for_eid(&self, eid: i64) -> Result<Vec<MergeSourceRow>> {
        merge_source_rows_for_eid(&*self.get_table(&self.merge_source, MERGE_SOURCE)?, eid)
    }

    fn merge_source_for_tx(&self, fork: &str, merge_t: i64) -> Result<Vec<MergeSourceRow>> {
        merge_source_rows_for_tx(
            &*self.get_table(&self.merge_source_tx, MERGE_SOURCE_TX)?,
            fork,
            merge_t,
        )
    }

    fn merge_source_all(&self) -> Result<Vec<MergeSourceRow>> {
        merge_source_rows_all(&*self.get_table(&self.merge_source, MERGE_SOURCE)?)
    }

    fn rebase_map_get(&self, fork: &str, kind: MapKind, old_id: i64) -> Result<Option<i64>> {
        let k = id_map_key(fork, kind, old_id);
        let t = self.get_table(&self.rebase_map, REBASE_MAP)?;
        let out = t.get(k.as_slice()).map_err(st)?.map(|v| v.value());
        Ok(out)
    }

    fn rebase_map_all(&self) -> Result<Vec<RebaseMapRow>> {
        rebase_map_rows_all(&*self.get_table(&self.rebase_map, REBASE_MAP)?)
    }

    fn embedding(&self, model: i64, eid: i64) -> Result<Option<EmbeddingRow>> {
        Ok(self
            .get_table(&self.embedding, EMBEDDING)?
            .get(key2(model, eid).as_slice())
            .map_err(st)?
            .map(|v| embedding_row(model, eid, v.value())))
    }

    fn embeddings(
        &self,
        model: i64,
    ) -> Result<Box<dyn Iterator<Item = Result<EmbeddingRow>> + '_>> {
        let t = self.get_table(&self.embedding, EMBEDDING)?;
        let mut pre = Prefix::EMPTY;
        pre.push(model);
        let end = pre.end().expect("an id prefix ends");
        let rows: Vec<Result<EmbeddingRow>> = t
            .range(pre.as_slice()..end.as_slice())
            .map_err(st)?
            .map(|e| {
                let (k, v) = e.map_err(st)?;
                Ok(embedding_row(model, at(k.value(), 1), v.value()))
            })
            .collect();
        Ok(Box::new(rows.into_iter()))
    }

    fn text_doc(&self, value: i64) -> Result<Option<TextDoc>> {
        Ok(self
            .get_table(&self.text_doc, TEXT_DOC)?
            .get(value)
            .map_err(st)?
            .map(|v| text_doc(v.value())))
    }

    fn text_postings(&self, token: &str) -> Result<Vec<(i64, Vec<u32>)>> {
        postings(&*self.get_table(&self.text_post, TEXT_POST)?, token)
    }

    fn text_tokens_with_prefix(&self, prefix: &str) -> Result<Vec<String>> {
        tokens_with_prefix(&*self.get_table(&self.text_token, TEXT_TOKEN)?, prefix)
    }

    fn text_stats(&self) -> Result<(u64, u64)> {
        Ok((
            self.meta("text_docs")?.unwrap_or(0) as u64,
            self.meta("text_len")?.unwrap_or(0) as u64,
        ))
    }
}

impl WriteStore for RedbWriteSession<'_> {
    fn set_meta(&mut self, k: &str, value: i64) -> Result<()> {
        Self::get_table_mut(self.txn, &mut self.meta, META)?
            .insert(k, value)
            .map_err(st)?;
        Ok(())
    }

    fn insert_term(&mut self, id: i64, row: &TermRow) -> Result<()> {
        let k = term_key(&row.key());
        {
            let keys = Self::get_table_mut(self.txn, &mut self.term_key, TERM_KEY)?;
            if keys.get(k.as_slice()).map_err(st)?.is_some() {
                return Err(duplicate("term", format!("{:?}", row.lex)));
            }
            keys.insert(k.as_slice(), id).map_err(st)?;
        }
        let t = Self::get_table_mut(self.txn, &mut self.term, TERM)?;
        if t.get(id).map_err(st)?.is_some() {
            return Err(duplicate("term id", id));
        }
        t.insert(id, term_value(row).as_slice()).map_err(st)?;
        Ok(())
    }

    fn insert_tx(&mut self, t: i64, instant: i64) -> Result<()> {
        {
            let tx = Self::get_table_mut(self.txn, &mut self.tx, TX)?;
            if tx.get(t).map_err(st)?.is_some() {
                return Err(duplicate("transaction", t));
            }
            tx.insert(t, instant).map_err(st)?;
        }
        let by = Self::get_table_mut(self.txn, &mut self.tx_instant, TX_INSTANT)?;
        if by.get(instant).map_err(st)?.is_some() {
            return Err(duplicate("transaction instant", instant));
        }
        by.insert(instant, t).map_err(st)?;
        Ok(())
    }

    fn insert_statement(&mut self, r: &StmtRow) -> Result<()> {
        if !r.live() {
            return Err(Error::storage("a statement is inserted live"));
        }
        {
            let stmt = Self::get_table_mut(self.txn, &mut self.stmt, STMT)?;
            if stmt.get(r.eid).map_err(st)?.is_some() {
                return Err(duplicate("statement", r.eid));
            }
            stmt.insert(r.eid, &stmt_value(r)).map_err(st)?;
        }
        let lv = live_value(r);
        for (i, (def, order)) in LIVE.into_iter().enumerate() {
            let k = live_key_arr(order, r);
            Self::get_table_mut(self.txn, &mut self.live[i], def)?
                .insert(k.as_slice(), &lv)
                .map_err(st)?;
        }
        let hv = hist_value(r);
        for (i, (def, order)) in HIST.into_iter().enumerate() {
            let k = hist_key_arr(order, r);
            Self::get_table_mut(self.txn, &mut self.hist[i], def)?
                .insert(k.as_slice(), &hv)
                .map_err(st)?;
        }
        let lk = key2(r.t_add, r.eid);
        Self::get_table_mut(self.txn, &mut self.log_add, LOG_ADD)?
            .insert(lk.as_slice(), ())
            .map_err(st)?;
        let (mut live, mut ds, mut dobj) = self.load_stats_mut(r.p)?;
        live += 1;
        if self.prefix_count_mut(2, r.p, r.s)? == 1 {
            ds += 1;
        }
        if self.prefix_count_mut(3, r.p, r.o)? == 1 {
            dobj += 1;
        }
        self.put_stats_buf(r.p, (live, ds, dobj));
        Ok(())
    }

    fn retract(&mut self, eid: i64, t: i64, kind: RetKind) -> Result<bool> {
        Ok(self.retract_returning_p(eid, t, kind)?.is_some())
    }

    fn retract_returning_p(&mut self, eid: i64, t: i64, kind: RetKind) -> Result<Option<i64>> {
        let old = {
            let stmt = Self::get_table_mut(self.txn, &mut self.stmt, STMT)?;
            let Some(v) = stmt.get(eid).map_err(st)? else {
                return Ok(None);
            };
            let old = stmt_row(eid, v.value());
            if !old.live() {
                return Ok(None);
            }
            let new = StmtRow {
                t_ret: Some(t),
                ret_kind: Some(kind as i64),
                ..old
            };
            drop(v);
            stmt.insert(eid, &stmt_value(&new)).map_err(st)?;
            old
        };
        let new = StmtRow {
            t_ret: Some(t),
            ret_kind: Some(kind as i64),
            ..old
        };
        for (i, (def, order)) in LIVE.into_iter().enumerate() {
            let k = live_key_arr(order, &old);
            Self::get_table_mut(self.txn, &mut self.live[i], def)?
                .remove(k.as_slice())
                .map_err(st)?;
        }
        let hv = hist_value(&new);
        for (i, (def, order)) in HIST.into_iter().enumerate() {
            let k = hist_key_arr(order, &old);
            Self::get_table_mut(self.txn, &mut self.hist[i], def)?
                .insert(k.as_slice(), &hv)
                .map_err(st)?;
        }
        let lk = key2(t, eid);
        Self::get_table_mut(self.txn, &mut self.log_ret, LOG_RET)?
            .insert(lk.as_slice(), ())
            .map_err(st)?;
        let (mut live, mut ds, mut dobj) = self.load_stats_mut(old.p)?;
        live = live.saturating_sub(1);
        if self.prefix_count_mut(2, old.p, old.s)? == 0 {
            ds = ds.saturating_sub(1);
        }
        if self.prefix_count_mut(3, old.p, old.o)? == 0 {
            dobj = dobj.saturating_sub(1);
        }
        self.put_stats_buf(old.p, (live, ds, dobj));
        Ok(Some(old.p))
    }

    fn add_pred_multi(&mut self, p: i64) -> Result<bool> {
        let t = Self::get_table_mut(self.txn, &mut self.pred_multi, PRED_MULTI)?;
        let had = t.insert(p, ()).map_err(st)?.is_some();
        Ok(!had)
    }

    fn put_volatile(&mut self, s: i64, k: i64, row: VolatileRow) -> Result<()> {
        let mut v = [0u8; 16];
        v[0..8].copy_from_slice(&enc(row.value));
        v[8..16].copy_from_slice(&enc(row.updated_at));
        let vk = key2(s, k);
        Self::get_table_mut(self.txn, &mut self.volatile, VOLATILE)?
            .insert(vk.as_slice(), &v)
            .map_err(st)?;
        Ok(())
    }

    fn delete_volatile(&mut self, s: i64, k: i64) -> Result<bool> {
        let vk = key2(s, k);
        let t = Self::get_table_mut(self.txn, &mut self.volatile, VOLATILE)?;
        let had = t.remove(vk.as_slice()).map_err(st)?.is_some();
        Ok(had)
    }

    fn put_lease(&mut self, s: i64, k: i64, row: LeaseRow) -> Result<()> {
        let mut t = self.txn.open_table(LEASE).map_err(st)?;
        t.insert(key2(s, k).as_slice(), &lease_value(row))
            .map_err(st)?;
        Ok(())
    }

    fn delete_lease(&mut self, s: i64, k: i64) -> Result<bool> {
        let mut t = self.txn.open_table(LEASE).map_err(st)?;
        let had = t.remove(key2(s, k).as_slice()).map_err(st)?.is_some();
        Ok(had)
    }

    fn insert_embedding(&mut self, row: &EmbeddingRow) -> Result<()> {
        let k = key2(row.model, row.eid);
        let t = Self::get_table_mut(self.txn, &mut self.embedding, EMBEDDING)?;
        if t.get(k.as_slice()).map_err(st)?.is_some() {
            return Err(duplicate(
                "embedding",
                format!("({}, {})", row.model, row.eid),
            ));
        }
        t.insert(k.as_slice(), embedding_value(row).as_slice())
            .map_err(st)?;
        Ok(())
    }

    fn delete_embedding(&mut self, model: i64, eid: i64) -> Result<()> {
        let k = key2(model, eid);
        let t = Self::get_table_mut(self.txn, &mut self.embedding, EMBEDDING)?;
        t.remove(k.as_slice()).map_err(st)?;
        Ok(())
    }

    fn seal_keys(&self) -> Arc<tm_core::seal::SealKeys> {
        self.keys.clone()
    }

    fn put_lineage(&mut self, role: Role, row: &LineageRow) -> Result<()> {
        let t = Self::get_table_mut(self.txn, &mut self.lineage, LINEAGE)?;
        t.insert(role.as_str(), row.encode().as_slice())
            .map_err(st)?;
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
        let mut t = self.txn.open_table(SEAL_KEY).map_err(st)?;
        let k = key2(subject, generation);
        if t.get(k.as_slice()).map_err(st)?.is_some() {
            return Err(duplicate("seal_key", format!("({subject}, {generation})")));
        }
        t.insert(
            k.as_slice(),
            seal_row_value(created_t, None, key, provider_ref).as_slice(),
        )
        .map_err(st)?;
        Ok(())
    }

    fn destroy_seal_key(&mut self, subject: i64, generation: i64, at: i64) -> Result<()> {
        let mut t = self.txn.open_table(SEAL_KEY).map_err(st)?;
        let k = key2(subject, generation);
        let (created, provider_ref) = {
            let Some(v) = t.get(k.as_slice()).map_err(st)? else {
                return Err(Error::storage("no such sealing key"));
            };
            let r = seal_row_decode(v.value())?;
            if r.destroyed {
                return Err(Error::storage("the sealing key was already destroyed"));
            }
            (r.created_t, r.provider_ref)
        };
        // the key bytes are replaced by nothing
        t.insert(
            k.as_slice(),
            seal_row_value(created, Some(at), None, provider_ref.as_deref()).as_slice(),
        )
        .map_err(st)?;
        Ok(())
    }

    fn random_bytes(&mut self, n: usize) -> Result<Vec<u8>> {
        let mut b = vec![0u8; n];
        getrandom::fill(&mut b).map_err(|e| Error::storage(format!("no random bytes: {e}")))?;
        Ok(b)
    }

    fn insert_origin(&mut self, row: &tm_core::sync::OriginRow) -> Result<()> {
        let mut t = self.txn.open_table(ORIGIN).map_err(st)?;
        if t.get(row.n).map_err(st)?.is_none() {
            t.insert(row.n, origin_value(row).as_slice()).map_err(st)?;
        }
        Ok(())
    }

    fn insert_origin_range(&mut self, r: &tm_core::sync::OriginRange) -> Result<()> {
        let mut t = self.txn.open_table(ORIGIN_RANGE).map_err(st)?;
        t.insert(origin_range_key(r).as_slice(), r.origin)
            .map_err(st)?;
        Ok(())
    }

    fn insert_merged_from(
        &mut self,
        eid: i64,
        origin: u16,
        origin_t: i64,
        instant: i64,
    ) -> Result<()> {
        let mut t = self.txn.open_table(MERGED_FROM).map_err(st)?;
        if t.get(eid).map_err(st)?.is_some() {
            return Err(duplicate("merged_from", eid.to_string()));
        }
        t.insert(eid, (i64::from(origin), origin_t, instant))
            .map_err(st)?;
        Ok(())
    }

    fn advance_sync_peer(
        &mut self,
        uuid: &str,
        received_to_t: Option<i64>,
        sent_to_t: Option<i64>,
    ) -> Result<()> {
        let mut t = self.txn.open_table(SYNC_PEER).map_err(st)?;
        let (r0, s0) = t.get(uuid).map_err(st)?.map_or((0, 0), |v| v.value());
        t.insert(
            uuid,
            (
                r0.max(received_to_t.unwrap_or(0)),
                s0.max(sent_to_t.unwrap_or(0)),
            ),
        )
        .map_err(st)?;
        Ok(())
    }

    fn clear_sync_peers(&mut self) -> Result<()> {
        let mut t = self.txn.open_table(SYNC_PEER).map_err(st)?;
        let keys: Vec<String> = t
            .iter()
            .map_err(st)?
            .map(|e| e.map(|(k, _)| k.value().to_string()).map_err(st))
            .collect::<Result<_>>()?;
        for k in keys {
            t.remove(k.as_str()).map_err(st)?;
        }
        Ok(())
    }

    fn insert_merge_map(&mut self, row: &MergeMapRow) -> Result<()> {
        let k = id_map_key(&row.fork, row.kind, row.child_id);
        let t = Self::get_table_mut(self.txn, &mut self.merge_map, MERGE_MAP)?;
        if t.get(k.as_slice()).map_err(st)?.is_some() {
            return Err(duplicate(
                "merge_map",
                format!("({}, {:?}, {})", row.fork, row.kind, row.child_id),
            ));
        }
        t.insert(k.as_slice(), row.parent_id).map_err(st)?;
        Ok(())
    }

    fn set_merge_cursor(&mut self, fork: &str, last_child_t: i64) -> Result<()> {
        let t = Self::get_table_mut(self.txn, &mut self.merge_cursor, MERGE_CURSOR)?;
        t.insert(fork, last_child_t).map_err(st)?;
        Ok(())
    }

    fn insert_merge_source(&mut self, row: &MergeSourceRow) -> Result<()> {
        let k = merge_source_key(row);
        let v = merge_source_val(row);
        {
            let t = Self::get_table_mut(self.txn, &mut self.merge_source, MERGE_SOURCE)?;
            if t.get(k.as_slice()).map_err(st)?.is_some() {
                return Err(duplicate(
                    "merge_source",
                    format!(
                        "({}, {}, {:?}, {}, {})",
                        row.eid, row.merge_t, row.op, row.fork, row.child_eid
                    ),
                ));
            }
            t.insert(k.as_slice(), &v).map_err(st)?;
        }
        let tk = merge_source_tx_key(row);
        let tt = Self::get_table_mut(self.txn, &mut self.merge_source_tx, MERGE_SOURCE_TX)?;
        tt.insert(tk.as_slice(), &v).map_err(st)?;
        Ok(())
    }

    fn insert_rebase_map(&mut self, row: &RebaseMapRow) -> Result<()> {
        let k = id_map_key(&row.fork, row.kind, row.old_id);
        let t = Self::get_table_mut(self.txn, &mut self.rebase_map, REBASE_MAP)?;
        if t.get(k.as_slice()).map_err(st)?.is_some() {
            return Err(duplicate(
                "rebase_map",
                format!("({}, {:?}, {})", row.fork, row.kind, row.old_id),
            ));
        }
        t.insert(k.as_slice(), row.new_id).map_err(st)?;
        Ok(())
    }

    fn text_insert(
        &mut self,
        value: i64,
        doc: &TextDoc,
        tokens: &[(String, Vec<u32>)],
    ) -> Result<bool> {
        {
            let docs = Self::get_table_mut(self.txn, &mut self.text_doc, TEXT_DOC)?;
            if docs.get(value).map_err(st)?.is_some() {
                return Ok(false);
            }
            docs.insert(value, text_doc_value(doc).as_slice())
                .map_err(st)?;
        }
        {
            let post = Self::get_table_mut(self.txn, &mut self.text_post, TEXT_POST)?;
            for (tok, pos) in tokens {
                post.insert(
                    post_key(tok, value).as_slice(),
                    positions_value(pos).as_slice(),
                )
                .map_err(st)?;
            }
        }
        {
            let toks = Self::get_table_mut(self.txn, &mut self.text_token, TEXT_TOKEN)?;
            for (tok, _) in tokens {
                let n = toks.get(tok.as_str()).map_err(st)?.map_or(0, |v| v.value());
                toks.insert(tok.as_str(), n + 1).map_err(st)?;
            }
        }
        let (docs, len) = self.text_stats()?;
        self.set_meta("text_docs", docs as i64 + 1)?;
        self.set_meta("text_len", (len + u64::from(doc.len)) as i64)?;
        Ok(true)
    }

    fn text_clear(&mut self) -> Result<()> {
        // Release held table handles before deleting the tables.
        *self.text_doc.get_mut() = None;
        *self.text_token.get_mut() = None;
        *self.text_post.get_mut() = None;
        self.txn.delete_table(TEXT_DOC).map_err(st)?;
        self.txn.delete_table(TEXT_TOKEN).map_err(st)?;
        self.txn.delete_table(TEXT_POST).map_err(st)?;
        *self.text_doc.get_mut() = Some(self.txn.open_table(TEXT_DOC).map_err(st)?);
        *self.text_token.get_mut() = Some(self.txn.open_table(TEXT_TOKEN).map_err(st)?);
        *self.text_post.get_mut() = Some(self.txn.open_table(TEXT_POST).map_err(st)?);
        self.set_meta("text_docs", 0)?;
        self.set_meta("text_len", 0)
    }
}

/// A write transaction. Tables are opened per operation, so the transaction
/// never borrows from itself. Prefer [`Backend::write_with`] for multi-op
/// transactions so tables stay open across the session.
pub struct RedbWrite {
    txn: Option<WriteTransaction>,
    inner: Arc<Inner>,
}

impl Drop for RedbWrite {
    fn drop(&mut self) {
        self.inner.writing.store(false, Ordering::Release);
    }
}

impl RedbWrite {
    fn txn(&self) -> &WriteTransaction {
        self.txn.as_ref().expect("open until commit or abort")
    }

    fn table<K: redb::Key + 'static, V: redb::Value + 'static>(
        &self,
        def: redb::TableDefinition<'static, K, V>,
    ) -> Result<Table<'_, K, V>> {
        self.txn().open_table(def).map_err(st)
    }

    fn get_stats(&self, p: i64) -> Result<(u64, u64, u64)> {
        let t = self.table(PRED_STATS)?;
        let v = t.get(p).map_err(st)?.map(|v| *v.value());
        Ok(stats_of(v))
    }

    // @tg: implements:: [[openspec:redb-storage#Exact predicate statistics]] {since: "2026-10-27"}
    fn put_stats(&self, p: i64, s: (u64, u64, u64)) -> Result<()> {
        self.table(PRED_STATS)?
            .insert(p, &stats_value(s))
            .map_err(st)?;
        Ok(())
    }

    /// Number of live keys with the given two-position prefix in permutation `i`, up to 2.
    fn prefix_count(&self, i: usize, a: i64, b: i64) -> Result<usize> {
        let t = self.table(LIVE[i].0)?;
        let mut pre = Prefix::EMPTY;
        pre.push(a);
        pre.push(b);
        let end = pre.end().expect("an id prefix ends");
        let n = t
            .range(pre.as_slice()..end.as_slice())
            .map_err(st)?
            .take(2)
            .count();
        Ok(n)
    }
}

impl ReadStore for RedbWrite {
    fn meta(&self, k: &str) -> Result<Option<i64>> {
        Ok(self.table(META)?.get(k).map_err(st)?.map(|v| v.value()))
    }

    fn term(&self, id: i64) -> Result<Option<TermRow>> {
        let t = self.table(TERM)?;
        let v = t.get(id).map_err(st)?;
        v.map(|v| term_row(v.value())).transpose()
    }

    fn term_id(&self, k: &TermKey) -> Result<Option<i64>> {
        let t = self.table(TERM_KEY)?;
        let v = t
            .get(term_key(k).as_slice())
            .map_err(st)?
            .map(|v| v.value());
        Ok(v)
    }

    fn tx_instant(&self, t: i64) -> Result<Option<i64>> {
        Ok(self.table(TX)?.get(t).map_err(st)?.map(|v| v.value()))
    }

    fn tx_at_or_before(&self, instant: i64) -> Result<i64> {
        let t = self.table(TX_INSTANT)?;
        let last = t
            .range(..=instant)
            .map_err(st)?
            .next_back()
            .transpose()
            .map_err(st)?
            .map_or(0, |(_, t)| t.value());
        Ok(last)
    }

    fn statement(&self, eid: i64) -> Result<Option<StmtRow>> {
        let t = self.table(STMT)?;
        let v = t.get(eid).map_err(st)?.map(|v| stmt_row(eid, v.value()));
        Ok(v)
    }

    fn scan(&self, pat: Pattern, scope: Scope) -> Result<RowIter<'_>> {
        let mut rows: Vec<Result<StmtRow>> = Vec::new();
        self.scan_each(pat, scope, &mut |r| {
            rows.push(Ok(*r));
            Ok(ControlFlow::Continue(()))
        })?;
        Ok(Box::new(rows.into_iter()))
    }

    fn scan_each(
        &self,
        pat: Pattern,
        scope: Scope,
        f: &mut dyn FnMut(&StmtRow) -> Result<ControlFlow<()>>,
    ) -> Result<()> {
        let (s, p, o) = (pat.s.is_some(), pat.p.is_some(), pat.o.is_some());
        if !(s || p || o) {
            let t = self.table(STMT)?;
            return scan_stmt_each(&t, scope == Scope::Live, f);
        }
        match scope {
            Scope::Live => {
                let i = live_for(s, p, o);
                let order = LIVE[i].1;
                let t = self.table(LIVE[i].0)?;
                scan_live_each(&t, order, prefix(order, &pat), pat, f)
            }
            Scope::All => {
                let i = hist_for(s, p, o);
                let order = HIST[i].1;
                let t = self.table(HIST[i].0)?;
                scan_hist_each(&t, order, prefix(order, &pat), pat, f)
            }
        }
    }

    fn count(&self, pat: Pattern, scope: Scope, cap: u64) -> Result<u64> {
        if cap == 0 {
            return Ok(0);
        }
        if let (Scope::Live, None, Some(p), None) = (scope, pat.s, pat.p, pat.o) {
            return Ok(self.get_stats(p)?.0.min(cap));
        }
        if pat == Pattern::ANY {
            return match scope {
                Scope::All => Ok(self.table(STMT)?.len().map_err(st)?.min(cap)),
                Scope::Live => Ok(self.table(LIVE[0].0)?.len().map_err(st)?.min(cap)),
            };
        }
        let (s, p, o) = (pat.s.is_some(), pat.p.is_some(), pat.o.is_some());
        match scope {
            Scope::Live => {
                let i = live_for(s, p, o);
                let order = LIVE[i].1;
                let (pre, covered) = prefix(order, &pat);
                if covered {
                    let t = self.table(LIVE[i].0)?;
                    return count_prefix(&t, pre, cap);
                }
            }
            Scope::All => {
                let i = hist_for(s, p, o);
                let order = HIST[i].1;
                let (pre, covered) = prefix(order, &pat);
                if covered {
                    let t = self.table(HIST[i].0)?;
                    return count_prefix(&t, pre, cap);
                }
            }
        }
        let mut n = 0u64;
        self.scan_each(pat, scope, &mut |_| {
            n += 1;
            Ok(if n >= cap {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            })
        })?;
        Ok(n)
    }

    fn predicate_stats(&self, p: i64) -> Result<Option<(u64, u64, u64)>> {
        Ok(Some(self.get_stats(p)?))
    }

    fn added_since(&self, t: i64) -> Result<RowIter<'_>> {
        let eids = log_after(&self.table(LOG_ADD)?, t)?;
        let rows: Vec<Result<StmtRow>> = eids
            .into_iter()
            .filter_map(|e| self.statement(e).transpose())
            .collect();
        Ok(Box::new(rows.into_iter()))
    }

    fn retracted_since(&self, t: i64) -> Result<RowIter<'_>> {
        let eids = log_after(&self.table(LOG_RET)?, t)?;
        let rows: Vec<Result<StmtRow>> = eids
            .into_iter()
            .filter_map(|e| self.statement(e).transpose())
            .collect();
        Ok(Box::new(rows.into_iter()))
    }

    fn pred_multi(&self, p: i64) -> Result<bool> {
        Ok(self.table(PRED_MULTI)?.get(p).map_err(st)?.is_some())
    }

    fn pred_multi_all(&self) -> Result<Vec<i64>> {
        let t = self.table(PRED_MULTI)?;
        let v: Result<Vec<i64>> = t
            .range(..)
            .map_err(st)?
            .map(|e| e.map(|(k, _)| k.value()).map_err(st))
            .collect();
        v
    }

    fn volatile(&self, s: i64, k: i64) -> Result<Option<VolatileRow>> {
        let t = self.table(VOLATILE)?;
        let v = t.get(key2(s, k).as_slice()).map_err(st)?.map(|v| {
            let v = v.value();
            VolatileRow {
                value: at(v, 0),
                updated_at: at(v, 1),
            }
        });
        Ok(v)
    }

    fn volatile_all(&self) -> Result<Vec<(i64, i64, VolatileRow)>> {
        volatile_rows(&self.table(VOLATILE)?)
    }

    fn has_volatile_any(&self) -> Result<bool> {
        Ok(self.table(VOLATILE)?.len().map_err(st)? > 0)
    }

    fn embeddings_all(&self) -> Result<Vec<EmbeddingRow>> {
        embedding_rows(&self.table(EMBEDDING)?)
    }

    fn lineage(&self, role: Role) -> Result<Option<LineageRow>> {
        let t = self.table(LINEAGE)?;
        let v = t.get(role.as_str()).map_err(st)?;
        v.map(|v| LineageRow::decode(v.value())).transpose()
    }

    fn merge_map_get(&self, fork: &str, kind: MapKind, child_id: i64) -> Result<Option<i64>> {
        let k = id_map_key(fork, kind, child_id);
        Ok(self
            .table(MERGE_MAP)?
            .get(k.as_slice())
            .map_err(st)?
            .map(|v| v.value()))
    }

    fn merge_map_for_fork(&self, fork: &str) -> Result<Vec<MergeMapRow>> {
        merge_map_rows_for_fork(&self.table(MERGE_MAP)?, fork)
    }

    fn merge_map_all(&self) -> Result<Vec<MergeMapRow>> {
        merge_map_rows_all(&self.table(MERGE_MAP)?)
    }

    fn merge_cursor(&self, fork: &str) -> Result<Option<i64>> {
        Ok(self
            .table(MERGE_CURSOR)?
            .get(fork)
            .map_err(st)?
            .map(|v| v.value()))
    }

    fn merge_cursor_all(&self) -> Result<Vec<(String, i64)>> {
        merge_cursor_rows_all(&self.table(MERGE_CURSOR)?)
    }

    fn seal_key_row(&self, subject: i64, generation: i64) -> Result<Option<tm_core::seal::KeyRow>> {
        seal_row_get(&self.table(SEAL_KEY)?, subject, generation)
    }

    fn seal_keys_all(&self) -> Result<Vec<tm_core::store::SealKeyRow>> {
        let t = self.table(SEAL_KEY)?;
        let mut out = Vec::new();
        for e in t.iter().map_err(st)? {
            let (k, v) = e.map_err(st)?;
            let r = seal_row_decode(v.value())?;
            out.push(tm_core::store::SealKeyRow {
                subject: dec(&k.value()[0..8]),
                generation: dec(&k.value()[8..16]),
                created_t: r.created_t,
                destroyed_t: r.destroyed_t,
                key: r.key,
                provider_ref: r.provider_ref,
            });
        }
        Ok(out)
    }

    fn seal_key_latest(&self, subject: i64) -> Result<Option<(i64, bool)>> {
        Ok(seal_generations(&self.table(SEAL_KEY)?, subject)?
            .last()
            .map(|(g, _, d, _)| (*g, d.is_some())))
    }

    fn seal_key_live(&self, subject: i64) -> Result<Option<(i64, Option<String>)>> {
        Ok(seal_generations(&self.table(SEAL_KEY)?, subject)?
            .into_iter()
            .find(|(_, _, d, _)| d.is_none())
            .map(|(g, _, _, r)| (g, r)))
    }

    fn seal_key_generations(&self, subject: i64) -> Result<Vec<(i64, i64, Option<i64>)>> {
        Ok(seal_generations(&self.table(SEAL_KEY)?, subject)?
            .into_iter()
            .map(|(g, c, d, _)| (g, c, d))
            .collect())
    }

    fn unseal(&self, lex: &str) -> Result<tm_core::Value> {
        self.inner
            .keys()
            .unseal(&mut tm_core::seal::ReadKeys(self), lex)
    }

    fn origins(&self) -> Result<Vec<tm_core::sync::OriginRow>> {
        origin_rows(&self.table(ORIGIN)?)
    }

    fn lease(&self, s: i64, k: i64) -> Result<Option<LeaseRow>> {
        lease_get(&self.table(LEASE)?, s, k)
    }

    fn lease_all(&self) -> Result<Vec<(i64, i64, LeaseRow)>> {
        lease_rows(&self.table(LEASE)?)
    }

    fn origin_ranges(&self) -> Result<Vec<tm_core::sync::OriginRange>> {
        origin_range_rows(&self.table(ORIGIN_RANGE)?)
    }

    fn merged_from_all(&self) -> Result<Vec<(i64, u16, i64, i64)>> {
        merged_from_all_rows(&self.table(MERGED_FROM)?)
    }

    fn merged_from_rows(&self, eid: i64) -> Result<Vec<(u16, i64, i64)>> {
        Ok(self
            .table(MERGED_FROM)?
            .get(eid)
            .map_err(st)?
            .map(|v| {
                let (o, t, i) = v.value();
                (o as u16, t, i)
            })
            .into_iter()
            .collect())
    }

    fn sync_peers(&self) -> Result<Vec<(String, i64, i64)>> {
        sync_peer_rows(&self.table(SYNC_PEER)?)
    }

    fn merge_source_for_eid(&self, eid: i64) -> Result<Vec<MergeSourceRow>> {
        merge_source_rows_for_eid(&self.table(MERGE_SOURCE)?, eid)
    }

    fn merge_source_for_tx(&self, fork: &str, merge_t: i64) -> Result<Vec<MergeSourceRow>> {
        merge_source_rows_for_tx(&self.table(MERGE_SOURCE_TX)?, fork, merge_t)
    }

    fn merge_source_all(&self) -> Result<Vec<MergeSourceRow>> {
        merge_source_rows_all(&self.table(MERGE_SOURCE)?)
    }

    fn rebase_map_get(&self, fork: &str, kind: MapKind, old_id: i64) -> Result<Option<i64>> {
        let k = id_map_key(fork, kind, old_id);
        Ok(self
            .table(REBASE_MAP)?
            .get(k.as_slice())
            .map_err(st)?
            .map(|v| v.value()))
    }

    fn rebase_map_all(&self) -> Result<Vec<RebaseMapRow>> {
        rebase_map_rows_all(&self.table(REBASE_MAP)?)
    }

    fn embedding(&self, model: i64, eid: i64) -> Result<Option<EmbeddingRow>> {
        let t = self.table(EMBEDDING)?;
        let v = t
            .get(key2(model, eid).as_slice())
            .map_err(st)?
            .map(|v| embedding_row(model, eid, v.value()));
        Ok(v)
    }

    fn embeddings(
        &self,
        model: i64,
    ) -> Result<Box<dyn Iterator<Item = Result<EmbeddingRow>> + '_>> {
        let t = self.table(EMBEDDING)?;
        let mut pre = Prefix::EMPTY;
        pre.push(model);
        let end = pre.end().expect("an id prefix ends");
        let rows: Vec<Result<EmbeddingRow>> = t
            .range(pre.as_slice()..end.as_slice())
            .map_err(st)?
            .map(|e| {
                let (k, v) = e.map_err(st)?;
                Ok(embedding_row(model, at(k.value(), 1), v.value()))
            })
            .collect();
        Ok(Box::new(rows.into_iter()))
    }

    fn text_doc(&self, value: i64) -> Result<Option<TextDoc>> {
        let t = self.table(TEXT_DOC)?;
        let v = t.get(value).map_err(st)?.map(|v| text_doc(v.value()));
        Ok(v)
    }

    fn text_postings(&self, token: &str) -> Result<Vec<(i64, Vec<u32>)>> {
        postings(&self.table(TEXT_POST)?, token)
    }

    fn text_tokens_with_prefix(&self, prefix: &str) -> Result<Vec<String>> {
        tokens_with_prefix(&self.table(TEXT_TOKEN)?, prefix)
    }

    fn text_stats(&self) -> Result<(u64, u64)> {
        Ok((
            self.meta("text_docs")?.unwrap_or(0) as u64,
            self.meta("text_len")?.unwrap_or(0) as u64,
        ))
    }
}

impl WriteStore for RedbWrite {
    fn set_meta(&mut self, k: &str, value: i64) -> Result<()> {
        self.table(META)?.insert(k, value).map_err(st)?;
        Ok(())
    }

    fn insert_term(&mut self, id: i64, row: &TermRow) -> Result<()> {
        let k = term_key(&row.key());
        {
            let mut keys = self.table(TERM_KEY)?;
            if keys.get(k.as_slice()).map_err(st)?.is_some() {
                return Err(duplicate("term", format!("{:?}", row.lex)));
            }
            keys.insert(k.as_slice(), id).map_err(st)?;
        }
        let mut t = self.table(TERM)?;
        if t.get(id).map_err(st)?.is_some() {
            return Err(duplicate("term id", id));
        }
        t.insert(id, term_value(row).as_slice()).map_err(st)?;
        Ok(())
    }

    fn insert_tx(&mut self, t: i64, instant: i64) -> Result<()> {
        {
            let mut tx = self.table(TX)?;
            if tx.get(t).map_err(st)?.is_some() {
                return Err(duplicate("transaction", t));
            }
            tx.insert(t, instant).map_err(st)?;
        }
        let mut by = self.table(TX_INSTANT)?;
        if by.get(instant).map_err(st)?.is_some() {
            return Err(duplicate("transaction instant", instant));
        }
        by.insert(instant, t).map_err(st)?;
        Ok(())
    }

    fn insert_statement(&mut self, r: &StmtRow) -> Result<()> {
        if !r.live() {
            return Err(Error::storage("a statement is inserted live"));
        }
        {
            let mut stmt = self.table(STMT)?;
            if stmt.get(r.eid).map_err(st)?.is_some() {
                return Err(duplicate("statement", r.eid));
            }
            stmt.insert(r.eid, &stmt_value(r)).map_err(st)?;
        }
        let lv = live_value(r);
        for (def, order) in LIVE {
            let k = live_key_arr(order, r);
            self.table(def)?.insert(k.as_slice(), &lv).map_err(st)?;
        }
        let hv = hist_value(r);
        for (def, order) in HIST {
            let k = hist_key_arr(order, r);
            self.table(def)?.insert(k.as_slice(), &hv).map_err(st)?;
        }
        let lk = key2(r.t_add, r.eid);
        self.table(LOG_ADD)?.insert(lk.as_slice(), ()).map_err(st)?;
        // statistics: one more live statement; a new subject or object of p when
        // the (p, s) or (p, o) prefix holds only this statement
        let (mut live, mut ds, mut dobj) = self.get_stats(r.p)?;
        live += 1;
        if self.prefix_count(2, r.p, r.s)? == 1 {
            ds += 1;
        }
        if self.prefix_count(3, r.p, r.o)? == 1 {
            dobj += 1;
        }
        self.put_stats(r.p, (live, ds, dobj))
    }

    fn retract(&mut self, eid: i64, t: i64, kind: RetKind) -> Result<bool> {
        Ok(self.retract_returning_p(eid, t, kind)?.is_some())
    }

    fn retract_returning_p(&mut self, eid: i64, t: i64, kind: RetKind) -> Result<Option<i64>> {
        let Some(old) = self.statement(eid)? else {
            return Ok(None);
        };
        if !old.live() {
            return Ok(None);
        }
        let new = StmtRow {
            t_ret: Some(t),
            ret_kind: Some(kind as i64),
            ..old
        };
        self.table(STMT)?
            .insert(eid, &stmt_value(&new))
            .map_err(st)?;
        for (def, order) in LIVE {
            let k = live_key_arr(order, &old);
            self.table(def)?.remove(k.as_slice()).map_err(st)?;
        }
        let hv = hist_value(&new);
        for (def, order) in HIST {
            let k = hist_key_arr(order, &old);
            self.table(def)?.insert(k.as_slice(), &hv).map_err(st)?;
        }
        let lk = key2(t, eid);
        self.table(LOG_RET)?.insert(lk.as_slice(), ()).map_err(st)?;
        let (mut live, mut ds, mut dobj) = self.get_stats(old.p)?;
        live = live.saturating_sub(1);
        if self.prefix_count(2, old.p, old.s)? == 0 {
            ds = ds.saturating_sub(1);
        }
        if self.prefix_count(3, old.p, old.o)? == 0 {
            dobj = dobj.saturating_sub(1);
        }
        self.put_stats(old.p, (live, ds, dobj))?;
        Ok(Some(old.p))
    }

    fn add_pred_multi(&mut self, p: i64) -> Result<bool> {
        let mut t = self.table(PRED_MULTI)?;
        let had = t.insert(p, ()).map_err(st)?.is_some();
        Ok(!had)
    }

    fn put_volatile(&mut self, s: i64, k: i64, row: VolatileRow) -> Result<()> {
        let mut v = [0u8; 16];
        v[0..8].copy_from_slice(&enc(row.value));
        v[8..16].copy_from_slice(&enc(row.updated_at));
        let vk = key2(s, k);
        self.table(VOLATILE)?
            .insert(vk.as_slice(), &v)
            .map_err(st)?;
        Ok(())
    }

    fn delete_volatile(&mut self, s: i64, k: i64) -> Result<bool> {
        let vk = key2(s, k);
        let mut t = self.table(VOLATILE)?;
        let had = t.remove(vk.as_slice()).map_err(st)?.is_some();
        Ok(had)
    }

    fn put_lease(&mut self, s: i64, k: i64, row: LeaseRow) -> Result<()> {
        self.table(LEASE)?
            .insert(key2(s, k).as_slice(), &lease_value(row))
            .map_err(st)?;
        Ok(())
    }

    fn delete_lease(&mut self, s: i64, k: i64) -> Result<bool> {
        let mut t = self.table(LEASE)?;
        let had = t.remove(key2(s, k).as_slice()).map_err(st)?.is_some();
        Ok(had)
    }

    fn insert_embedding(&mut self, row: &EmbeddingRow) -> Result<()> {
        let k = key2(row.model, row.eid);
        let mut t = self.table(EMBEDDING)?;
        if t.get(k.as_slice()).map_err(st)?.is_some() {
            return Err(duplicate(
                "embedding",
                format!("({}, {})", row.model, row.eid),
            ));
        }
        t.insert(k.as_slice(), embedding_value(row).as_slice())
            .map_err(st)?;
        Ok(())
    }

    fn delete_embedding(&mut self, model: i64, eid: i64) -> Result<()> {
        let k = key2(model, eid);
        let mut t = self.table(EMBEDDING)?;
        t.remove(k.as_slice()).map_err(st)?;
        Ok(())
    }

    fn seal_keys(&self) -> Arc<tm_core::seal::SealKeys> {
        self.inner.keys()
    }

    fn put_lineage(&mut self, role: Role, row: &LineageRow) -> Result<()> {
        let mut t = self.table(LINEAGE)?;
        t.insert(role.as_str(), row.encode().as_slice())
            .map_err(st)?;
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
        let mut t = self.table(SEAL_KEY)?;
        let k = key2(subject, generation);
        if t.get(k.as_slice()).map_err(st)?.is_some() {
            return Err(duplicate("seal_key", format!("({subject}, {generation})")));
        }
        t.insert(
            k.as_slice(),
            seal_row_value(created_t, None, key, provider_ref).as_slice(),
        )
        .map_err(st)?;
        Ok(())
    }

    fn destroy_seal_key(&mut self, subject: i64, generation: i64, at: i64) -> Result<()> {
        let mut t = self.table(SEAL_KEY)?;
        let k = key2(subject, generation);
        let (created, provider_ref) = {
            let Some(v) = t.get(k.as_slice()).map_err(st)? else {
                return Err(Error::storage("no such sealing key"));
            };
            let r = seal_row_decode(v.value())?;
            if r.destroyed {
                return Err(Error::storage("the sealing key was already destroyed"));
            }
            (r.created_t, r.provider_ref)
        };
        // the key bytes are replaced by nothing
        t.insert(
            k.as_slice(),
            seal_row_value(created, Some(at), None, provider_ref.as_deref()).as_slice(),
        )
        .map_err(st)?;
        Ok(())
    }

    fn random_bytes(&mut self, n: usize) -> Result<Vec<u8>> {
        let mut b = vec![0u8; n];
        getrandom::fill(&mut b).map_err(|e| Error::storage(format!("no random bytes: {e}")))?;
        Ok(b)
    }

    fn insert_origin(&mut self, row: &tm_core::sync::OriginRow) -> Result<()> {
        let mut t = self.table(ORIGIN)?;
        if t.get(row.n).map_err(st)?.is_none() {
            t.insert(row.n, origin_value(row).as_slice()).map_err(st)?;
        }
        Ok(())
    }

    fn insert_origin_range(&mut self, r: &tm_core::sync::OriginRange) -> Result<()> {
        let mut t = self.table(ORIGIN_RANGE)?;
        t.insert(origin_range_key(r).as_slice(), r.origin)
            .map_err(st)?;
        Ok(())
    }

    fn insert_merged_from(
        &mut self,
        eid: i64,
        origin: u16,
        origin_t: i64,
        instant: i64,
    ) -> Result<()> {
        let mut t = self.table(MERGED_FROM)?;
        if t.get(eid).map_err(st)?.is_some() {
            return Err(duplicate("merged_from", eid.to_string()));
        }
        t.insert(eid, (i64::from(origin), origin_t, instant))
            .map_err(st)?;
        Ok(())
    }

    fn advance_sync_peer(
        &mut self,
        uuid: &str,
        received_to_t: Option<i64>,
        sent_to_t: Option<i64>,
    ) -> Result<()> {
        let mut t = self.table(SYNC_PEER)?;
        let (r0, s0) = t.get(uuid).map_err(st)?.map_or((0, 0), |v| v.value());
        t.insert(
            uuid,
            (
                r0.max(received_to_t.unwrap_or(0)),
                s0.max(sent_to_t.unwrap_or(0)),
            ),
        )
        .map_err(st)?;
        Ok(())
    }

    fn clear_sync_peers(&mut self) -> Result<()> {
        let mut t = self.table(SYNC_PEER)?;
        let keys: Vec<String> = t
            .iter()
            .map_err(st)?
            .map(|e| e.map(|(k, _)| k.value().to_string()).map_err(st))
            .collect::<Result<_>>()?;
        for k in keys {
            t.remove(k.as_str()).map_err(st)?;
        }
        Ok(())
    }

    fn insert_merge_map(&mut self, row: &MergeMapRow) -> Result<()> {
        let k = id_map_key(&row.fork, row.kind, row.child_id);
        let mut t = self.table(MERGE_MAP)?;
        if t.get(k.as_slice()).map_err(st)?.is_some() {
            return Err(duplicate(
                "merge_map",
                format!("({}, {:?}, {})", row.fork, row.kind, row.child_id),
            ));
        }
        t.insert(k.as_slice(), row.parent_id).map_err(st)?;
        Ok(())
    }

    fn set_merge_cursor(&mut self, fork: &str, last_child_t: i64) -> Result<()> {
        let mut t = self.table(MERGE_CURSOR)?;
        t.insert(fork, last_child_t).map_err(st)?;
        Ok(())
    }

    fn insert_merge_source(&mut self, row: &MergeSourceRow) -> Result<()> {
        let k = merge_source_key(row);
        let v = merge_source_val(row);
        {
            let mut t = self.table(MERGE_SOURCE)?;
            if t.get(k.as_slice()).map_err(st)?.is_some() {
                return Err(duplicate(
                    "merge_source",
                    format!(
                        "({}, {}, {:?}, {}, {})",
                        row.eid, row.merge_t, row.op, row.fork, row.child_eid
                    ),
                ));
            }
            t.insert(k.as_slice(), &v).map_err(st)?;
        }
        let tk = merge_source_tx_key(row);
        let mut tt = self.table(MERGE_SOURCE_TX)?;
        tt.insert(tk.as_slice(), &v).map_err(st)?;
        Ok(())
    }

    fn insert_rebase_map(&mut self, row: &RebaseMapRow) -> Result<()> {
        let k = id_map_key(&row.fork, row.kind, row.old_id);
        let mut t = self.table(REBASE_MAP)?;
        if t.get(k.as_slice()).map_err(st)?.is_some() {
            return Err(duplicate(
                "rebase_map",
                format!("({}, {:?}, {})", row.fork, row.kind, row.old_id),
            ));
        }
        t.insert(k.as_slice(), row.new_id).map_err(st)?;
        Ok(())
    }

    fn text_insert(
        &mut self,
        value: i64,
        doc: &TextDoc,
        tokens: &[(String, Vec<u32>)],
    ) -> Result<bool> {
        {
            let mut docs = self.table(TEXT_DOC)?;
            if docs.get(value).map_err(st)?.is_some() {
                return Ok(false);
            }
            docs.insert(value, text_doc_value(doc).as_slice())
                .map_err(st)?;
        }
        {
            let mut post = self.table(TEXT_POST)?;
            for (tok, pos) in tokens {
                post.insert(
                    post_key(tok, value).as_slice(),
                    positions_value(pos).as_slice(),
                )
                .map_err(st)?;
            }
        }
        {
            let mut toks = self.table(TEXT_TOKEN)?;
            for (tok, _) in tokens {
                let n = toks.get(tok.as_str()).map_err(st)?.map_or(0, |v| v.value());
                toks.insert(tok.as_str(), n + 1).map_err(st)?;
            }
        }
        let (docs, len) = self.text_stats()?;
        self.set_meta("text_docs", docs as i64 + 1)?;
        self.set_meta("text_len", (len + u64::from(doc.len)) as i64)?;
        Ok(true)
    }

    fn text_clear(&mut self) -> Result<()> {
        let txn = self.txn();
        txn.delete_table(TEXT_DOC).map_err(st)?;
        txn.delete_table(TEXT_TOKEN).map_err(st)?;
        txn.delete_table(TEXT_POST).map_err(st)?;
        txn.open_table(TEXT_DOC).map_err(st)?;
        txn.open_table(TEXT_TOKEN).map_err(st)?;
        txn.open_table(TEXT_POST).map_err(st)?;
        self.set_meta("text_docs", 0)?;
        self.set_meta("text_len", 0)
    }
}

impl WriteTxn for RedbWrite {
    fn commit(mut self: Box<Self>) -> Result<()> {
        let txn = self.txn.take().expect("open until commit or abort");
        commit_write_txn(&self.inner, txn)
    }

    fn abort(mut self: Box<Self>) -> Result<()> {
        if let Some(txn) = self.txn.take() {
            txn.abort().map_err(st)?;
        }
        Ok(())
    }
}

/// The permutation and scope a scan of `pat` reads, as explain names it.
fn access_path(pat: Pattern, scope: Scope) -> String {
    let (s, p, o) = (pat.s.is_some(), pat.p.is_some(), pat.o.is_some());
    if !(s || p || o) {
        return format!(
            "stmt {}",
            if scope == Scope::Live {
                "live"
            } else {
                "history"
            }
        );
    }
    let (order, kind) = match scope {
        Scope::Live => (LIVE[live_for(s, p, o)].1, "live"),
        Scope::All => (HIST[hist_for(s, p, o)].1, "history"),
    };
    let name: String = order.iter().map(|i| ['s', 'p', 'o'][*i]).collect();
    format!("{name} {kind}")
}

fn id_map_key(fork: &str, kind: MapKind, id: i64) -> Vec<u8> {
    let mut k = Vec::with_capacity(fork.len() + 10);
    k.extend_from_slice(fork.as_bytes());
    k.push(0);
    k.push(kind as u8);
    k.extend_from_slice(&enc(id));
    k
}

fn decode_id_map_key(k: &[u8]) -> Result<(String, MapKind, i64)> {
    let nul = k
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| Error::storage("id_map: malformed key"))?;
    if k.len() != nul + 10 {
        return Err(Error::storage("id_map: malformed key length"));
    }
    let fork = std::str::from_utf8(&k[..nul])
        .map_err(|_| Error::storage("id_map: malformed fork uuid"))?
        .to_string();
    let kind = MapKind::from_i64(i64::from(k[nul + 1]))
        .ok_or_else(|| Error::storage("id_map: malformed kind"))?;
    let id = dec(&k[nul + 2..]);
    Ok((fork, kind, id))
}

fn merge_map_rows_for_fork(
    t: &impl ReadableTable<&'static [u8], i64>,
    fork: &str,
) -> Result<Vec<MergeMapRow>> {
    let mut pre = Vec::with_capacity(fork.len() + 1);
    pre.extend_from_slice(fork.as_bytes());
    pre.push(0);
    let end = prefix_end(&pre).expect("fork prefix ends");
    let mut out = Vec::new();
    for e in t.range(pre.as_slice()..end.as_slice()).map_err(st)? {
        let (k, v) = e.map_err(st)?;
        let (f, kind, child_id) = decode_id_map_key(k.value())?;
        out.push(MergeMapRow {
            fork: f,
            kind,
            child_id,
            parent_id: v.value(),
        });
    }
    Ok(out)
}

fn merge_map_rows_all(t: &impl ReadableTable<&'static [u8], i64>) -> Result<Vec<MergeMapRow>> {
    let mut out = Vec::new();
    for e in t.iter().map_err(st)? {
        let (k, v) = e.map_err(st)?;
        let (fork, kind, child_id) = decode_id_map_key(k.value())?;
        out.push(MergeMapRow {
            fork,
            kind,
            child_id,
            parent_id: v.value(),
        });
    }
    Ok(out)
}

fn rebase_map_rows_all(t: &impl ReadableTable<&'static [u8], i64>) -> Result<Vec<RebaseMapRow>> {
    let mut out = Vec::new();
    for e in t.iter().map_err(st)? {
        let (k, v) = e.map_err(st)?;
        let (fork, kind, old_id) = decode_id_map_key(k.value())?;
        out.push(RebaseMapRow {
            fork,
            kind,
            old_id,
            new_id: v.value(),
        });
    }
    Ok(out)
}

fn merge_cursor_rows_all(t: &impl ReadableTable<&'static str, i64>) -> Result<Vec<(String, i64)>> {
    let mut out = Vec::new();
    for e in t.iter().map_err(st)? {
        let (k, v) = e.map_err(st)?;
        out.push((k.value().to_string(), v.value()));
    }
    Ok(out)
}

fn merge_source_key(row: &MergeSourceRow) -> Vec<u8> {
    let mut k = Vec::with_capacity(26 + row.fork.len());
    k.extend_from_slice(&enc(row.eid));
    k.extend_from_slice(&enc(row.merge_t));
    k.push(row.op as u8);
    k.extend_from_slice(row.fork.as_bytes());
    k.push(0);
    k.extend_from_slice(&enc(row.child_eid));
    k
}

fn merge_source_tx_key(row: &MergeSourceRow) -> Vec<u8> {
    let mut k = Vec::with_capacity(26 + row.fork.len());
    k.extend_from_slice(row.fork.as_bytes());
    k.push(0);
    k.extend_from_slice(&enc(row.merge_t));
    k.push(row.op as u8);
    k.extend_from_slice(&enc(row.eid));
    k.extend_from_slice(&enc(row.child_eid));
    k
}

fn merge_source_val(row: &MergeSourceRow) -> [u8; 16] {
    let mut v = [0u8; 16];
    v[..8].copy_from_slice(&enc(row.child_t));
    v[8..].copy_from_slice(&enc(row.child_instant));
    v
}

fn decode_merge_source(k: &[u8], v: &[u8; 16]) -> Result<MergeSourceRow> {
    if k.len() < 26 {
        return Err(Error::storage("merge_source: malformed key"));
    }
    let eid = dec(&k[0..8]);
    let merge_t = dec(&k[8..16]);
    let op = MergeSourceOp::from_i64(i64::from(k[16]))
        .ok_or_else(|| Error::storage("merge_source: malformed op"))?;
    let rest = &k[17..];
    let nul = rest
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| Error::storage("merge_source: malformed fork delimiter"))?;
    if rest.len() != nul + 9 {
        return Err(Error::storage("merge_source: malformed key tail"));
    }
    let fork = std::str::from_utf8(&rest[..nul])
        .map_err(|_| Error::storage("merge_source: malformed fork uuid"))?
        .to_string();
    let child_eid = dec(&rest[nul + 1..]);
    Ok(MergeSourceRow {
        eid,
        merge_t,
        op,
        fork,
        child_eid,
        child_t: dec(&v[..8]),
        child_instant: dec(&v[8..]),
    })
}

fn decode_merge_source_tx(k: &[u8], v: &[u8; 16]) -> Result<MergeSourceRow> {
    let nul = k
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| Error::storage("merge_source_tx: malformed key"))?;
    if k.len() != nul + 26 {
        return Err(Error::storage("merge_source_tx: malformed key length"));
    }
    let fork = std::str::from_utf8(&k[..nul])
        .map_err(|_| Error::storage("merge_source_tx: malformed fork uuid"))?
        .to_string();
    let tail = &k[nul + 1..];
    let merge_t = dec(&tail[0..8]);
    let op = MergeSourceOp::from_i64(i64::from(tail[8]))
        .ok_or_else(|| Error::storage("merge_source_tx: malformed op"))?;
    let eid = dec(&tail[9..17]);
    let child_eid = dec(&tail[17..25]);
    Ok(MergeSourceRow {
        eid,
        merge_t,
        op,
        fork,
        child_eid,
        child_t: dec(&v[..8]),
        child_instant: dec(&v[8..]),
    })
}

fn merge_source_rows_for_eid(
    t: &impl ReadableTable<&'static [u8], &'static [u8; 16]>,
    eid: i64,
) -> Result<Vec<MergeSourceRow>> {
    let pre = enc(eid);
    let end = prefix_end(&pre);
    let mut out = Vec::new();
    let iter = match end {
        Some(ref hi) => t.range(pre.as_slice()..hi.as_slice()).map_err(st)?,
        None => t.range(pre.as_slice()..).map_err(st)?,
    };
    for e in iter {
        let (k, v) = e.map_err(st)?;
        out.push(decode_merge_source(k.value(), v.value())?);
    }
    Ok(out)
}

fn merge_source_rows_for_tx(
    t: &impl ReadableTable<&'static [u8], &'static [u8; 16]>,
    fork: &str,
    merge_t: i64,
) -> Result<Vec<MergeSourceRow>> {
    let mut pre = Vec::with_capacity(fork.len() + 9);
    pre.extend_from_slice(fork.as_bytes());
    pre.push(0);
    pre.extend_from_slice(&enc(merge_t));
    let end = prefix_end(&pre).expect("fork+merge_t prefix ends");
    let mut out = Vec::new();
    for e in t.range(pre.as_slice()..end.as_slice()).map_err(st)? {
        let (k, v) = e.map_err(st)?;
        out.push(decode_merge_source_tx(k.value(), v.value())?);
    }
    Ok(out)
}

fn merge_source_rows_all(
    t: &impl ReadableTable<&'static [u8], &'static [u8; 16]>,
) -> Result<Vec<MergeSourceRow>> {
    let mut out = Vec::new();
    for e in t.iter().map_err(st)? {
        let (k, v) = e.map_err(st)?;
        out.push(decode_merge_source(k.value(), v.value())?);
    }
    Ok(out)
}

fn origin_value(r: &tm_core::sync::OriginRow) -> Vec<u8> {
    let label = r.label.as_deref().unwrap_or("");
    let mut v = Vec::with_capacity(11 + r.uuid.len() + label.len());
    v.extend_from_slice(&r.registered_t.to_be_bytes());
    v.push(u8::from(r.label.is_some()));
    v.extend_from_slice(&(r.uuid.len() as u16).to_be_bytes());
    v.extend_from_slice(r.uuid.as_bytes());
    v.extend_from_slice(label.as_bytes());
    v
}

fn origin_row(n: u16, v: &[u8]) -> Result<tm_core::sync::OriginRow> {
    let bad = || Error::storage("a corrupt origin row");
    if v.len() < 11 {
        return Err(bad());
    }
    let registered_t = i64::from_be_bytes(v[0..8].try_into().map_err(|_| bad())?);
    let has_label = v[8] != 0;
    let ulen = u16::from_be_bytes([v[9], v[10]]) as usize;
    let uuid = std::str::from_utf8(v.get(11..11 + ulen).ok_or_else(bad)?)
        .map_err(|_| bad())?
        .to_string();
    let label = std::str::from_utf8(&v[11 + ulen..]).map_err(|_| bad())?;
    Ok(tm_core::sync::OriginRow {
        n,
        uuid,
        label: has_label.then(|| label.to_string()),
        registered_t,
    })
}

fn origin_rows(
    t: &impl ReadableTable<u16, &'static [u8]>,
) -> Result<Vec<tm_core::sync::OriginRow>> {
    let mut out = Vec::new();
    for e in t.iter().map_err(st)? {
        let (k, v) = e.map_err(st)?;
        out.push(origin_row(k.value(), v.value())?);
    }
    Ok(out)
}

fn origin_range_key(r: &tm_core::sync::OriginRange) -> [u8; 9] {
    let mut k = [0u8; 9];
    k[0] = r.kind as u8;
    k[1..].copy_from_slice(&r.hi.to_be_bytes());
    k
}

fn origin_range_rows(
    t: &impl ReadableTable<&'static [u8], u16>,
) -> Result<Vec<tm_core::sync::OriginRange>> {
    use tm_core::sync::{IdKind, OriginRange};
    let mut out = Vec::new();
    for e in t.iter().map_err(st)? {
        let (k, v) = e.map_err(st)?;
        let k = k.value();
        if k.len() != 9 {
            return Err(Error::storage("a corrupt origin range key"));
        }
        out.push(OriginRange {
            kind: match k[0] {
                1 => IdKind::Node,
                2 => IdKind::BNode,
                _ => IdKind::Stmt,
            },
            hi: u64::from_be_bytes(k[1..9].try_into().expect("8 bytes")),
            origin: v.value(),
        });
    }
    Ok(out)
}

fn merged_from_all_rows(
    t: &impl ReadableTable<i64, (i64, i64, i64)>,
) -> Result<Vec<(i64, u16, i64, i64)>> {
    let mut out = Vec::new();
    for e in t.iter().map_err(st)? {
        let (k, v) = e.map_err(st)?;
        let (o, t, i) = v.value();
        out.push((k.value(), o as u16, t, i));
    }
    Ok(out)
}

fn sync_peer_rows(
    t: &impl ReadableTable<&'static str, (i64, i64)>,
) -> Result<Vec<(String, i64, i64)>> {
    let mut out = Vec::new();
    for e in t.iter().map_err(st)? {
        let (k, v) = e.map_err(st)?;
        let (r, s) = v.value();
        out.push((k.value().to_string(), r, s));
    }
    Ok(out)
}

/// A decoded `seal_key` row.
struct SealRow {
    created_t: i64,
    destroyed: bool,
    destroyed_t: Option<i64>,
    key: Option<Vec<u8>>,
    provider_ref: Option<String>,
}

fn seal_row_value(
    created_t: i64,
    destroyed_t: Option<i64>,
    key: Option<&[u8]>,
    provider_ref: Option<&str>,
) -> Vec<u8> {
    let key = key.unwrap_or(&[]);
    let mut v = Vec::with_capacity(19 + key.len());
    v.push(
        u8::from(destroyed_t.is_some())
            | (u8::from(!key.is_empty()) << 1)
            | (u8::from(provider_ref.is_some()) << 2),
    );
    v.extend_from_slice(&created_t.to_be_bytes());
    v.extend_from_slice(&destroyed_t.unwrap_or(0).to_be_bytes());
    v.extend_from_slice(&(key.len() as u16).to_be_bytes());
    v.extend_from_slice(key);
    v.extend_from_slice(provider_ref.unwrap_or("").as_bytes());
    v
}

fn seal_row_decode(v: &[u8]) -> Result<SealRow> {
    let bad = || Error::storage("a corrupt sealing key row");
    if v.len() < 19 {
        return Err(bad());
    }
    let flags = v[0];
    let created_t = i64::from_be_bytes(v[1..9].try_into().map_err(|_| bad())?);
    let destroyed_t = i64::from_be_bytes(v[9..17].try_into().map_err(|_| bad())?);
    let klen = u16::from_be_bytes([v[17], v[18]]) as usize;
    let key = v.get(19..19 + klen).ok_or_else(bad)?;
    let rest = std::str::from_utf8(&v[19 + klen..]).map_err(|_| bad())?;
    Ok(SealRow {
        created_t,
        destroyed: flags & 1 != 0,
        destroyed_t: (flags & 1 != 0).then_some(destroyed_t),
        key: (flags & 2 != 0).then(|| key.to_vec()),
        provider_ref: (flags & 4 != 0).then(|| rest.to_string()),
    })
}

fn seal_row_get(
    t: &impl ReadableTable<&'static [u8], &'static [u8]>,
    subject: i64,
    generation: i64,
) -> Result<Option<tm_core::seal::KeyRow>> {
    let k = key2(subject, generation);
    let Some(v) = t.get(k.as_slice()).map_err(st)? else {
        return Ok(None);
    };
    let r = seal_row_decode(v.value())?;
    Ok(Some(tm_core::seal::KeyRow {
        key: r.key,
        provider_ref: r.provider_ref,
        destroyed: r.destroyed,
    }))
}

/// The generations of `subject`, ascending: `(generation, created_t, destroyed_t, provider_ref)`.
#[allow(clippy::type_complexity)]
fn seal_generations(
    t: &impl ReadableTable<&'static [u8], &'static [u8]>,
    subject: i64,
) -> Result<Vec<(i64, i64, Option<i64>, Option<String>)>> {
    let lo = key2(subject, i64::MIN);
    let hi = key2(subject, i64::MAX);
    let mut out = Vec::new();
    for e in t.range(lo.as_slice()..=hi.as_slice()).map_err(st)? {
        let (k, v) = e.map_err(st)?;
        let g = dec(&k.value()[8..16]);
        let r = seal_row_decode(v.value())?;
        out.push((g, r.created_t, r.destroyed_t, r.provider_ref));
    }
    Ok(out)
}
