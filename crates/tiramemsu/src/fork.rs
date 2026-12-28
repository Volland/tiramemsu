//! File identity and forks (OpenSpec change `add-memory-fork`): [`Db::identity`],
//! [`Db::fork`], the listing of a parent's forks and discarding a fork.

// @lat: [[branching#Files Have An Identity And A Lineage]]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tm_core::lineage::uuid_v4;
use tm_core::store::{ReadStore, WriteStore};
use tm_core::{
    vocab, Error, LineageRow, Result, RevertOptions, Role, TxId, TxOptions, TxRef, Value,
};

use crate::backend::Backend;
use crate::db::{HeldGuard, Writer};
use crate::{Db, OpenOptions};

/// The record of the file a fork was made from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParentRecord {
    /// The parent's UUID.
    pub uuid: String,
    /// The parent's last transaction at the fork.
    pub fork_t: u64,
    /// The fork's transaction after which its own work starts: `fork_t` for an
    /// ordinary fork, the revert transaction for a fork made at a checkpoint.
    pub base_t: u64,
    /// The parent's highest allocated statement counter at the fork.
    pub hw_stmt: u64,
    /// The parent's highest allocated node counter at the fork.
    pub hw_node: u64,
    /// The parent's highest allocated blank-node counter at the fork.
    pub hw_bnode: u64,
}

/// Who a file is and, for a fork, where it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    /// The file's UUID (version 4), created when the file was created or migrated.
    pub uuid: String,
    /// Epoch milliseconds at which the identity was written.
    pub created_instant: i64,
    /// The parent record, present only in a fork.
    pub parent: Option<ParentRecord>,
}

fn counter(v: Option<i64>) -> u64 {
    u64::try_from(v.unwrap_or(0)).unwrap_or(0)
}

impl ParentRecord {
    fn from_row(r: &LineageRow) -> ParentRecord {
        ParentRecord {
            uuid: r.uuid.clone(),
            fork_t: counter(r.fork_t),
            base_t: counter(r.base_t),
            hw_stmt: counter(r.hw_stmt),
            hw_node: counter(r.hw_node),
            hw_bnode: counter(r.hw_bnode),
        }
    }
}

fn identity_of(read: &dyn ReadStore) -> Result<Identity> {
    let me = read.lineage(Role::SelfRow)?.ok_or_else(|| {
        tm_core::Error::storage("the file has no identity (no `self` lineage row)")
    })?;
    let parent = read.lineage(Role::Parent)?;
    Ok(Identity {
        uuid: me.uuid,
        created_instant: me.created_instant,
        parent: parent.as_ref().map(ParentRecord::from_row),
    })
}

impl Db {
    /// The file's identity: its UUID and, in a fork, the parent record.
    ///
    /// Two files with the same UUID are copies of each other; merge-back, rebase
    /// and sync refuse to combine them (`SameIdentity`).
    ///
    /// # Errors
    ///
    /// A storage error.
    // @tg: implements:: [[openspec:memory-fork#Every file has an identity]]
    pub fn identity(&self) -> Result<Identity> {
        match self.kv() {
            Some(k) => identity_of(&*k.store.read()?),
            None => self.read_committed(|e| identity_of(&tm_core::sqlstore::SqlStore::new(e))),
        }
    }
}

/// How [`ForkOptions::copy`] may copy the file.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum CopyMode {
    /// Clone the file where the file system can, else copy it in full.
    #[default]
    Auto,
    /// Clone or fail with `ForkFailed`; never copy in full.
    Clone,
    /// Always copy in full.
    Full,
}

/// How a fork's file was actually made.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CopyMethod {
    /// A copy-on-write clone (`clonefile` on macOS, `FICLONE` on Linux): the file
    /// system shares the blocks until either file changes them.
    Clone,
    /// A byte-for-byte copy, flushed to disk.
    Full,
}

/// Copies `src` to the new file `dst` as `mode` allows and reports how.
///
/// `dst` must not exist. On failure nothing is left at `dst`.
///
/// # Errors
///
/// `ForkFailed` when `dst` exists, when `Clone` is asked for and the file system
/// cannot clone, or when the copy fails.
// @tg: implements:: [[openspec:memory-fork#Fork clones where it can]]
pub(crate) fn clone_file(src: &Path, dst: &Path, mode: CopyMode) -> Result<CopyMethod> {
    let fail = |reason: String| Error::ForkFailed { reason };
    if dst.exists() {
        return Err(fail(format!("{} already exists", dst.display())));
    }
    if mode != CopyMode::Full {
        match reflink_copy::reflink(src, dst) {
            Ok(()) => return Ok(CopyMethod::Clone),
            Err(e) => {
                // a failed clone may leave an empty destination
                let _ = std::fs::remove_file(dst);
                if mode == CopyMode::Clone {
                    return Err(fail(format!("clone unsupported: {e}")));
                }
            }
        }
    }
    let copied = std::fs::copy(src, dst)
        // opened for writing: on Windows `sync_all` (`FlushFileBuffers`) needs write
        // access, and a read-only handle fails with "Access is denied"
        .and_then(|_| {
            std::fs::OpenOptions::new()
                .write(true)
                .open(dst)?
                .sync_all()
        })
        .map_err(|e| fail(format!("copy failed: {e}")));
    if let Err(e) = copied {
        let _ = std::fs::remove_file(dst);
        return Err(e);
    }
    Ok(CopyMethod::Full)
}

/// Options of [`Db::fork`].
#[derive(Clone, Debug)]
pub struct ForkOptions {
    /// A name for the fork: 1 to 64 characters of letters, digits, `.`, `_` and
    /// `-`, not starting with a dot, unique among the live forks.
    pub label: Option<String>,
    /// How long the fork lives before it is listed as `expired`.
    pub expires_in: Option<Duration>,
    /// Start from this tag or transaction instead of the present. The fork's
    /// first transaction reverts to it and its own work starts after that.
    pub at: Option<TxRef>,
    /// How the file may be copied.
    pub copy: CopyMode,
    /// How long to wait for a quiet moment on a busy SQLite file (default 5 s).
    pub timeout: Duration,
}

impl Default for ForkOptions {
    fn default() -> ForkOptions {
        ForkOptions {
            label: None,
            expires_in: None,
            at: None,
            copy: CopyMode::Auto,
            timeout: Duration::from_secs(5),
        }
    }
}

/// What [`Db::fork`] made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForkInfo {
    /// The fork's own UUID.
    pub uuid: String,
    /// Where the fork's file is.
    pub path: PathBuf,
    /// The parent's last transaction at the fork.
    pub fork_t: u64,
    /// The fork's transaction after which its own work starts.
    pub base_t: u64,
    /// The parent's transaction that recorded the fork.
    pub recorded_in: u64,
    /// How the file was copied.
    pub copy_method: CopyMethod,
}

/// Where a fork stands, as the parent knows it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ForkState {
    /// Open for work.
    Active,
    /// Has a pending merge-back request waiting for a reviewer.
    Pending,
    /// Merged back, with no newer child transaction known to the parent.
    Merged,
    /// Rebased into a newer fork (active again if the new fork is discarded).
    Rebased,
    /// Past its expiry and never discarded.
    Expired,
    /// Thrown away.
    Discarded,
}

/// One fork in the parent's listing ([`Db::forks`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForkEntry {
    /// The fork's UUID.
    pub uuid: String,
    /// Its label, if it has one.
    pub label: Option<String>,
    /// The parent transaction that recorded the fork.
    pub recorded_in: u64,
    /// The transaction it started from, for a fork made at a checkpoint.
    pub at: Option<u64>,
    /// When it expires (epoch milliseconds).
    pub expires: Option<i64>,
    /// The parent transaction of the last merge-back.
    pub merged_back: Option<u64>,
    /// When it was discarded (epoch milliseconds of the discarding transaction).
    pub discarded_at: Option<i64>,
    /// The newer fork UUID this fork was rebased into (when currently `Rebased`).
    pub rebased_into: Option<String>,
    /// The transaction of this fork that was replayed on rebase.
    pub rebased_t: Option<u64>,
    /// When it was rebased (epoch milliseconds of the rebasing transaction).
    pub rebased_at: Option<i64>,
    /// Derived state.
    pub state: ForkState,
}

/// A database file found by [`Db::scan_forks`] that is a fork of this database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForkFile {
    /// The file.
    pub path: PathBuf,
    /// The fork's UUID, read from the file.
    pub uuid: String,
    /// The parent's record of it, or `None` for an orphan: a fork whose parent
    /// never recorded it (an interrupted fork).
    pub entry: Option<ForkEntry>,
}

/// How far a fork and its parent have moved apart ([`Db::fork_status`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForkStatus {
    /// Child transactions after the base transaction and the last merge-back.
    pub ahead: u64,
    /// Parent transactions after the fork, lineage transactions excluded.
    pub behind: u64,
    /// Reason of the latest declined merge-back request, if any.
    pub declined: Option<String>,
    /// Transactions committed to a rebased fork after the transaction that was replayed.
    pub stranded: u64,
}

/// Options of [`Db::discard_fork`].
#[derive(Clone, Debug, Default)]
pub struct DiscardOptions {
    /// Also delete the fork's file, found at `path`.
    pub delete_file: bool,
    /// Where the fork's file is; required with `delete_file`.
    pub path: Option<PathBuf>,
    /// Delete even when the fork has unmerged transactions or cannot be opened
    /// to check.
    pub force: bool,
}

/// Checks a fork label: 1 to 64 characters of letters, digits, `.`, `_` and `-`,
/// not starting with a dot. The label goes into file and tag names, so this is a
/// security rule.
///
/// # Errors
///
/// `InvalidArgument`.
// @tg: implements:: [[openspec:memory-fork#Fork labels are safe names]]
pub fn check_label(label: &str) -> Result<()> {
    let ok = !label.is_empty()
        && label.len() <= 64
        && !label.starts_with('.')
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(Error::InvalidArgument(format!(
            "fork label {label:?}: use 1-64 of letters, digits, '.', '_' and '-', not starting with '.'"
        )))
    }
}

fn int(v: Option<i64>) -> i64 {
    v.unwrap_or(0)
}

/// The parent's `last_t` and the high-water marks of its id counters.
fn marks(r: &dyn ReadStore) -> Result<(i64, [i64; 3])> {
    let hw = |k: &str| int(r.meta(k).ok().flatten()) - 1;
    Ok((
        int(r.meta("last_t")?),
        [hw("next_stmt"), hw("next_node"), hw("next_bnode")],
    ))
}

fn wal_len(path: &Path) -> u64 {
    let mut name = path.as_os_str().to_os_string();
    name.push("-wal");
    std::fs::metadata(PathBuf::from(name)).map_or(0, |m| m.len())
}

fn random_uuid() -> Result<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| Error::ForkFailed {
        reason: format!("no random bytes: {e}"),
    })?;
    Ok(uuid_v4(b))
}

/// Rolls a SQLite writer transaction back when dropped.
struct Rollback<'a>(&'a mut dyn tm_core::Executor);

impl Drop for Rollback<'_> {
    fn drop(&mut self) {
        let _ = self.0.rollback();
    }
}

impl Db {
    /// Makes the copy of this file at `tmp` and returns the parent's marks.
    ///
    /// The writer lock is held while the file is cloned. On SQLite the WAL is
    /// checkpointed first and must be empty once the lock is taken, so the main
    /// file alone is the whole committed state.
    // @tg: implements:: [[openspec:memory-fork#Fork creates a copy with a new identity]]
    fn copy_for_fork(
        &self,
        tmp: &Path,
        copy: CopyMode,
        timeout: Duration,
    ) -> Result<((i64, [i64; 3]), CopyMethod)> {
        let deadline = Instant::now() + timeout;
        let busy = || Error::ForkFailed {
            reason: "busy: the file never went quiet".to_string(),
        };
        let mut w = self.lock()?;
        match &mut *w {
            Writer::Sql(store) => {
                let ex = store.executor();
                loop {
                    // outside any transaction; a reader on an old snapshot makes
                    // the truncating checkpoint stop short
                    ex.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
                    ex.begin_immediate()?;
                    if wal_len(self.path()) == 0 {
                        break;
                    }
                    ex.rollback()?;
                    if Instant::now() >= deadline {
                        return Err(busy());
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                let guard = Rollback(ex);
                let m = marks(&tm_core::sqlstore::SqlStore::new(&mut *guard.0))?;
                let method = clone_file(self.path(), tmp, copy)?;
                Ok((m, method))
            }
            Writer::Kv(_) => {
                #[cfg(feature = "redb")]
                if let Some(kv) = self.kv() {
                    let m = marks(&*kv.store.read()?)?;
                    // closed while it is cloned, so the copy needs no repair
                    let method = kv.redb.with_closed(|p| clone_file(p, tmp, copy))?;
                    return Ok((m, method));
                }
                Err(Error::ForkFailed {
                    reason: "no key-value store".to_string(),
                })
            }
        }
    }

    /// Writes the child's identity: a fresh `self` row and the `parent` record.
    fn write_lineage(&self, rows: &[(Role, LineageRow)]) -> Result<()> {
        let mut w = self.lock()?;
        match &mut *w {
            Writer::Sql(store) => {
                let ex = store.executor();
                ex.begin_immediate()?;
                let done = (|| {
                    let mut st = tm_core::sqlstore::SqlStore::new(&mut *ex);
                    for (role, row) in rows {
                        st.put_lineage(*role, row)?;
                    }
                    Ok::<(), Error>(())
                })();
                match done {
                    Ok(()) => ex.commit(),
                    Err(e) => {
                        let _ = ex.rollback();
                        Err(e)
                    }
                }
            }
            Writer::Kv(_) => {
                let kv = self
                    .kv()
                    .ok_or_else(|| Error::storage("no key-value store"))?;
                let mut t = kv.store.write()?;
                for (role, row) in rows {
                    t.put_lineage(*role, row)?;
                }
                t.commit()
            }
        }
    }

    /// Forks this database into the new file `dst`: a copy of its committed
    /// state with a fresh identity and a record of where it came from. The
    /// parent then records the fork as history (`sys:forkedTo`).
    ///
    /// The copy is a copy-on-write clone where the file system can clone, else a
    /// full copy ([`ForkOptions::copy`]). The writer lock is held only while the
    /// file is copied. A file appears at `dst` only with its new identity.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` and `LabelInUse` for the label, `ForkFailed` when the
    /// copy cannot be made, `AlreadyExists` for `dst`, `Reentrant` inside a
    /// transaction, and the errors of the reads and writes involved.
    ///
    /// ```
    /// # use tiramemsu::*;
    /// # let dir = tempfile::tempdir().unwrap();
    /// let db = Db::open(dir.path().join("parent.db"), OpenOptions::default())?;
    /// let info = db.fork(dir.path().join("plan-a.db"), &ForkOptions {
    ///     label: Some("plan-a".into()),
    ///     ..ForkOptions::default()
    /// })?;
    /// let child = Db::open(&info.path, OpenOptions::default())?;
    /// assert_ne!(child.identity()?.uuid, db.identity()?.uuid);
    /// assert_eq!(child.identity()?.parent.unwrap().uuid, db.identity()?.uuid);
    /// # Ok::<(), Error>(())
    /// ```
    // @tg: implements:: [[openspec:memory-fork#Fork creates a copy with a new identity]]
    // @tg: implements:: [[openspec:memory-fork#A fork can start from a checkpoint]]
    pub fn fork(&self, dst: impl AsRef<Path>, opts: &ForkOptions) -> Result<ForkInfo> {
        let dst = dst.as_ref();
        // refuses a call from inside a transaction of this thread
        drop(HeldGuard::acquire(self.id)?);
        if dst.exists() {
            return Err(Error::AlreadyExists(dst.to_path_buf()));
        }
        if let Some(l) = &opts.label {
            check_label(l)?;
            if self
                .live_forks()?
                .iter()
                .any(|f| f.label.as_deref() == Some(l))
            {
                return Err(Error::LabelInUse { label: l.clone() });
            }
        }
        // a checkpoint is resolved against the parent, before anything is copied
        let at = opts.at.as_ref().map(|r| self.resolve(r)).transpose()?;
        let parent = identity_pair(self)?;

        let name = dst
            .file_name()
            .ok_or_else(|| Error::InvalidArgument(format!("{} has no file name", dst.display())))?;
        let mut tmp_name = std::ffi::OsString::from(".");
        tmp_name.push(name);
        tmp_name.push(".forking");
        let tmp = dst.with_file_name(tmp_name);
        let _ = std::fs::remove_file(&tmp); // a leftover of an interrupted fork
        let cleanup = |tmp: &Path| {
            let _ = std::fs::remove_file(tmp);
            for ext in ["-wal", "-shm"] {
                let mut n = tmp.as_os_str().to_os_string();
                n.push(ext);
                let _ = std::fs::remove_file(PathBuf::from(n));
            }
        };

        let ((fork_t, hw), method) = self.copy_for_fork(&tmp, opts.copy, opts.timeout)?;
        let made = (|| -> Result<(String, u64)> {
            let child = Db::open(
                &tmp,
                OpenOptions {
                    backend: self.backend(),
                    clock: self.clock_arc(),
                    ..OpenOptions::default()
                },
            )?;
            let mut base_t = fork_t as u64;
            if let Some(r) = at {
                if r.0 < base_t {
                    child.revert_to(&TxRef::Tx(r.0), &RevertOptions::default())?;
                    base_t = child.last_t()?;
                }
            }
            let uuid = random_uuid()?;
            let now = self.now_ms();
            child.write_lineage(&[
                (Role::SelfRow, LineageRow::identity(uuid.clone(), now)),
                (
                    Role::Parent,
                    LineageRow {
                        uuid: parent.clone(),
                        created_instant: now,
                        fork_t: Some(fork_t),
                        base_t: Some(base_t as i64),
                        hw_stmt: Some(hw[0]),
                        hw_node: Some(hw[1]),
                        hw_bnode: Some(hw[2]),
                    },
                ),
            ])?;
            // a copy of a peer is a new file: it has no origin number and no cursors
            child.reset_peer_state()?;
            drop(child);
            Ok((uuid, base_t))
        })();
        let (uuid, base_t) = match made {
            Ok(v) => v,
            Err(e) => {
                cleanup(&tmp);
                return Err(e);
            }
        };
        if let Err(e) = std::fs::rename(&tmp, dst) {
            cleanup(&tmp);
            return Err(Error::ForkFailed {
                reason: format!("rename failed: {e}"),
            });
        }
        let expires = opts.expires_in.map(|d| {
            self.now_ms()
                .saturating_add(i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        });
        let recorded = self.transact(TxOptions::default(), |tx| {
            tx.record_fork(&uuid, opts.label.as_deref(), expires, at)
                .map(|_| ())
        });
        let report = match recorded {
            Ok(r) => r,
            Err(e) => {
                cleanup(dst);
                return Err(e);
            }
        };
        Ok(ForkInfo {
            uuid,
            path: dst.to_path_buf(),
            fork_t: fork_t as u64,
            base_t,
            recorded_in: report.t.0,
            copy_method: method,
        })
    }

    /// The forks of this database with their state.
    ///
    /// The listing is a read over the parent's lineage statements, so it is
    /// history: [`Db::as_of`] shows the forks that existed then.
    ///
    /// # Errors
    ///
    /// A storage error.
    // @tg: implements:: [[openspec:memory-fork#Forks are listed with their state]]
    pub fn forks(&self) -> Result<Vec<ForkEntry>> {
        self.read_forks()
    }

    /// Removes a database file and any SQLite sidecar files (`-wal`, `-shm`).
    pub(crate) fn cleanup_db_file(path: &Path) {
        let _ = std::fs::remove_file(path);
        for ext in ["-wal", "-shm"] {
            let mut n = path.as_os_str().to_os_string();
            n.push(ext);
            let _ = std::fs::remove_file(PathBuf::from(n));
        }
    }

    /// Clones this database to `tmp_dst`, assigns a fresh UUID and parent record
    /// at the present transaction (`base_t = fork_t`), and returns
    /// `(new_uuid, fork_t, copy_method)` without writing anything to `self`.
    pub(crate) fn clone_unrecorded(
        &self,
        tmp_dst: &Path,
        copy: CopyMode,
        timeout: Duration,
    ) -> Result<(String, u64, CopyMethod)> {
        let parent = self.identity()?.uuid;
        Self::cleanup_db_file(tmp_dst);
        let ((fork_t, hw), method) = self.copy_for_fork(tmp_dst, copy, timeout)?;
        let made = (|| -> Result<String> {
            let child = Db::open(
                tmp_dst,
                OpenOptions {
                    backend: self.backend(),
                    clock: self.clock_arc(),
                    ..OpenOptions::default()
                },
            )?;
            let uuid = random_uuid()?;
            let now = self.now_ms();
            child.write_lineage(&[
                (Role::SelfRow, LineageRow::identity(uuid.clone(), now)),
                (
                    Role::Parent,
                    LineageRow {
                        uuid: parent,
                        created_instant: now,
                        fork_t: Some(fork_t),
                        base_t: Some(fork_t),
                        hw_stmt: Some(hw[0]),
                        hw_node: Some(hw[1]),
                        hw_bnode: Some(hw[2]),
                    },
                ),
            ])?;
            // a copy of a peer is a new file: it has no origin number and no cursors
            child.reset_peer_state()?;
            drop(child);
            Ok(uuid)
        })();
        match made {
            Ok(uuid) => Ok((uuid, fork_t as u64, method)),
            Err(e) => {
                Self::cleanup_db_file(tmp_dst);
                Err(e)
            }
        }
    }

    /// The UUIDs of the forks recorded before transaction `t` that are not
    /// discarded: each holds a copy of every sealing key the parent had then. A
    /// failure to read the listing gives an empty list (the erasure has committed).
    // @tg: implements:: [[openspec:memory-fork#Erasure reports forks holding a key]]
    pub(crate) fn forks_holding_key_before(&self, t: u64) -> Vec<String> {
        self.read_forks()
            .unwrap_or_default()
            .into_iter()
            .filter(|f| f.state != ForkState::Discarded && f.recorded_in < t)
            .map(|f| f.uuid)
            .collect()
    }

    /// The forks that are neither discarded nor rebased (those holding a live label).
    fn live_forks(&self) -> Result<Vec<ForkEntry>> {
        Ok(self
            .read_forks()?
            .into_iter()
            .filter(|f| !matches!(f.state, ForkState::Discarded | ForkState::Rebased))
            .collect())
    }

    fn read_forks(&self) -> Result<Vec<ForkEntry>> {
        let now = self.now_ms();
        // A fork inherits its parent's `sys:forkedTo` statements up to `fork_t`;
        // only forks recorded *after* `fork_t` belong to this database.
        let inherited_fork_t = self.identity()?.parent.map_or(0, |p| p.fork_t);
        let view = self.now();
        let pred = |iri: &str| view.encode(&Value::iri(iri));
        let Some(forked_to) = pred(vocab::SYS_FORKED_TO)? else {
            return Ok(Vec::new());
        };
        let (label_p, exp_p, at_p, merged_p, disc_p, req_p, rebased_p) = (
            pred(vocab::SYS_FORK_LABEL)?,
            pred(vocab::SYS_FORK_EXPIRES)?,
            pred(vocab::SYS_FORKED_AT)?,
            pred(vocab::SYS_MERGED_BACK)?,
            pred(vocab::SYS_DISCARDED)?,
            pred(vocab::SYS_MERGE_REQUESTED)?,
            pred(vocab::SYS_REBASED_FROM)?,
        );
        // First pass: collect discarded forks so we know which `sys:rebasedFrom`
        // links still come from a non-discarded new fork (R5).
        let mut discarded_set = std::collections::HashSet::new();
        if let Some(dp) = disc_p {
            for tr in view.triples(None, Some(dp), None)? {
                if let Value::Iri(iri) = view.decode(tr.s)? {
                    if let Some(u) = tm_core::lineage::fork_uuid(&iri) {
                        discarded_set.insert(u.to_string());
                    }
                }
            }
        }
        // Map old_uuid -> (new_uuid, old_t, rebased_at_ms) for non-discarded successors.
        let mut rebased_by_old: std::collections::HashMap<String, (String, u64, i64)> =
            std::collections::HashMap::new();
        if let Some(rp) = rebased_p {
            for tr in view.triples(None, Some(rp), None)? {
                let (Value::Iri(new_iri), Value::Iri(old_iri)) =
                    (view.decode(tr.s)?, view.decode(tr.o)?)
                else {
                    continue;
                };
                let (Some(new_u), Some(old_u)) = (
                    tm_core::lineage::fork_uuid(&new_iri),
                    tm_core::lineage::fork_uuid(&old_iri),
                ) else {
                    continue;
                };
                if discarded_set.contains(new_u) {
                    continue;
                }
                let mut old_t = 0u64;
                if let Some(ap) = at_p {
                    for ann in view.triples(Some(tr.eid.oid()), Some(ap), None)? {
                        if let Value::Int(n) = view.decode(ann.o)? {
                            old_t = n.max(0) as u64;
                        }
                    }
                }
                let at_ms = self.tx_instant(tr.t_add.0)?.unwrap_or(0);
                rebased_by_old.insert(old_u.to_string(), (new_u.to_string(), old_t, at_ms));
            }
        }

        let mut out = Vec::new();
        for tr in view.triples(None, Some(forked_to), None)? {
            if tr.t_add.0 <= inherited_fork_t {
                continue;
            }
            let Value::Iri(iri) = view.decode(tr.o)? else {
                continue;
            };
            let Some(uuid) = tm_core::lineage::fork_uuid(&iri) else {
                continue;
            };
            let about = |p: Option<tm_core::ObjectId>| -> Result<Vec<tm_core::ObjectId>> {
                let Some(p) = p else { return Ok(Vec::new()) };
                Ok(view
                    .triples(Some(tr.o), Some(p), None)?
                    .into_iter()
                    .map(|t| t.o)
                    .collect())
            };
            let label = about(label_p)?
                .first()
                .map(|o| view.decode(*o))
                .transpose()?
                .and_then(|v| match v {
                    Value::Str(s) => Some(s),
                    _ => None,
                });
            let expires = about(exp_p)?
                .first()
                .map(|o| view.decode(*o))
                .transpose()?
                .and_then(|v| match v {
                    Value::DateTime { ms, .. } => Some(ms),
                    _ => None,
                });
            let tx_of = |objs: Vec<tm_core::ObjectId>| -> Result<Option<u64>> {
                let mut best = None;
                for o in objs {
                    if let Value::Tx(TxId(t)) = view.decode(o)? {
                        best = best.max(Some(t));
                    }
                }
                Ok(best)
            };
            let at = tx_of(about(at_p)?)?;
            let merged_back = tx_of(about(merged_p)?)?;
            let discarded_in = match disc_p {
                Some(p) => view
                    .triples(Some(tr.o), Some(p), None)?
                    .iter()
                    .map(|t| t.t_add.0)
                    .min(),
                None => None,
            };
            let discarded = discarded_in.is_some();
            let discarded_at = match discarded_in {
                Some(t) => self.tx_instant(t)?,
                None => None,
            };
            let (rebased_into, rebased_t, rebased_at) = if discarded {
                (None, None, None)
            } else if let Some((nu, rt, rms)) = rebased_by_old.get(uuid) {
                (Some(nu.clone()), Some(*rt), Some(*rms))
            } else {
                (None, None, None)
            };
            let pending = !about(req_p)?.is_empty();
            let state = if discarded {
                ForkState::Discarded
            } else if rebased_into.is_some() {
                ForkState::Rebased
            } else if expires.is_some_and(|e| e <= now) {
                ForkState::Expired
            } else if pending {
                ForkState::Pending
            } else if merged_back.is_some() {
                ForkState::Merged
            } else {
                ForkState::Active
            };
            out.push(ForkEntry {
                uuid: uuid.to_string(),
                label,
                recorded_in: tr.t_add.0,
                at,
                expires,
                merged_back,
                discarded_at,
                rebased_into,
                rebased_t,
                rebased_at,
                state,
            });
        }
        out.sort_by_key(|f| f.recorded_in);
        Ok(out)
    }

    /// Finds the forks of this database among the files directly inside `dir`.
    /// Files that are not databases, and databases of other parents, are skipped.
    ///
    /// # Errors
    ///
    /// An I/O error reading `dir`, or a storage error reading this database.
    // @tg: implements:: [[openspec:memory-fork#Fork creates a copy with a new identity]] {note: "orphans are reported, never merged"}
    pub fn scan_forks(&self, dir: &Path) -> Result<Vec<ForkFile>> {
        let me = self.identity()?.uuid;
        let listed = self.read_forks()?;
        let mut out = Vec::new();
        let rd = std::fs::read_dir(dir).map_err(|e| Error::ForkFailed {
            reason: format!("cannot read {}: {e}", dir.display()),
        })?;
        let mut paths: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
        paths.sort();
        for path in paths {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
            if !path.is_file()
                || name.is_some_and(|n| {
                    n.starts_with('.') || n.ends_with("-wal") || n.ends_with("-shm")
                })
            {
                continue;
            }
            let Ok(child) = Db::open(
                &path,
                OpenOptions {
                    backend: Backend::Auto,
                    ..OpenOptions::default()
                },
            ) else {
                continue;
            };
            let Ok(id) = child.identity() else { continue };
            if id.parent.as_ref().map(|p| p.uuid.as_str()) != Some(me.as_str()) {
                continue;
            }
            let entry = listed.iter().find(|f| f.uuid == id.uuid).cloned();
            out.push(ForkFile {
                path,
                uuid: id.uuid,
                entry,
            });
        }
        Ok(out)
    }

    /// How far the open fork `child` and this database have moved apart.
    ///
    /// # Errors
    ///
    /// `SameIdentity` when `child` is a copy of this file, `UnknownFork` when it
    /// is not a fork this database recorded.
    // @tg: implements:: [[openspec:memory-fork#Forks are listed with their state]]
    // @tg: implements:: [[openspec:memory-fork#Same identity is refused]]
    pub fn fork_status(&self, child: &Db) -> Result<ForkStatus> {
        let me = self.identity()?;
        let theirs = child.identity()?;
        if theirs.uuid == me.uuid {
            return Err(Error::SameIdentity { uuid: me.uuid });
        }
        let unknown = || Error::UnknownFork {
            what: theirs.uuid.clone(),
        };
        let parent = theirs.parent.clone().ok_or_else(unknown)?;
        let Some(entry) = self
            .read_forks()?
            .into_iter()
            .find(|f| f.uuid == theirs.uuid)
        else {
            return Err(unknown());
        };
        if parent.uuid != me.uuid {
            return Err(unknown());
        }
        let cursor = self
            .with_read_store(|r| r.merge_cursor(&theirs.uuid))?
            .map(|t| t.max(0) as u64)
            .unwrap_or(0);
        let merged_floor = parent.base_t.max(cursor);
        let child_last = child.last_t()?;
        let ahead = child_last.saturating_sub(merged_floor);
        let stranded = if entry.state == ForkState::Rebased {
            entry
                .rebased_t
                .map_or(0, |rt| child_last.saturating_sub(rt))
        } else {
            0
        };
        // parent transactions after the fork, minus those that only record lineage
        let view = self.now();
        let mut lineage_txs = std::collections::BTreeSet::new();
        for iri in vocab::SYS_LINEAGE {
            if let Some(p) = view.encode(&Value::iri(iri))? {
                for t in view.triples(None, Some(p), None)? {
                    lineage_txs.insert(t.t_add.0);
                }
            }
        }
        let last = self.last_t()?;
        let behind = (parent.fork_t + 1..=last)
            .filter(|t| !lineage_txs.contains(t))
            .count() as u64;
        let declined = match (
            view.encode(&Value::iri(tm_core::lineage::fork_iri(&theirs.uuid)))?,
            view.encode(&Value::iri(vocab::SYS_MERGE_DECLINED))?,
        ) {
            (Some(f_id), Some(dec_p)) => view
                .triples(Some(f_id), Some(dec_p), None)?
                .last()
                .map(|tr| view.decode(tr.o))
                .transpose()?
                .and_then(|v| match v {
                    Value::Str(s) => Some(s),
                    _ => None,
                }),
            _ => None,
        };
        Ok(ForkStatus {
            ahead,
            behind,
            declined,
            stranded,
        })
    }

    /// Records that the fork `uuid` was thrown away and, with
    /// [`DiscardOptions::delete_file`], deletes its file.
    ///
    /// Deleting refuses a fork with transactions nobody merged back, and one that
    /// cannot be opened to check, unless `force` is set; nothing is written then.
    ///
    /// # Errors
    ///
    /// `UnknownFork`, `ForkHasUnmergedWork`, `InvalidArgument` (`delete_file`
    /// without a path) and storage errors.
    // @tg: implements:: [[openspec:memory-fork#Discard protects unmerged work]]
    pub fn discard_fork(&self, uuid: &str, opts: &DiscardOptions) -> Result<()> {
        // refuses a call from inside a transaction of this thread
        drop(HeldGuard::acquire(self.id)?);
        let entry = self
            .read_forks()?
            .into_iter()
            .find(|f| f.uuid == uuid)
            .ok_or_else(|| Error::UnknownFork {
                what: uuid.to_string(),
            })?;
        let path = match (opts.delete_file, &opts.path) {
            (true, Some(p)) => Some(p),
            (true, None) => {
                return Err(Error::InvalidArgument(
                    "delete_file needs the path of the fork's file".to_string(),
                ))
            }
            _ => None,
        };
        if let Some(path) = path.filter(|_| !opts.force) {
            let checked = Db::open(
                path,
                OpenOptions {
                    backend: self.backend(),
                    ..OpenOptions::default()
                },
            )
            .and_then(|child| {
                let id = child.identity()?;
                if id.uuid != uuid {
                    return Err(Error::UnknownFork {
                        what: path.display().to_string(),
                    });
                }
                self.fork_status(&child).map(|s| s.ahead)
            });
            match checked {
                Ok(0) => {}
                Ok(ahead) => {
                    return Err(Error::ForkHasUnmergedWork {
                        uuid: uuid.to_string(),
                        ahead,
                    })
                }
                Err(e @ Error::UnknownFork { .. }) => return Err(e),
                // cannot be opened to check: deleting needs force
                Err(_) => {
                    return Err(Error::ForkHasUnmergedWork {
                        uuid: uuid.to_string(),
                        ahead: u64::MAX,
                    })
                }
            }
        }
        if entry.state != ForkState::Discarded {
            self.transact(TxOptions::default(), |tx| tx.record_discard(uuid))?;
        }
        if let Some(path) = path {
            std::fs::remove_file(path).map_err(|e| Error::ForkFailed {
                reason: format!("cannot delete {}: {e}", path.display()),
            })?;
            for ext in ["-wal", "-shm"] {
                let mut n = path.as_os_str().to_os_string();
                n.push(ext);
                let _ = std::fs::remove_file(PathBuf::from(n));
            }
        }
        Ok(())
    }
}

/// The UUID of `db`'s own identity.
fn identity_pair(db: &Db) -> Result<String> {
    Ok(db.identity()?.uuid)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn full_copy_is_exact_and_reported() {
        let d = tempfile::tempdir().unwrap();
        let src = file(d.path(), "a", b"hello");
        let dst = d.path().join("b");
        assert_eq!(
            clone_file(&src, &dst, CopyMode::Full).unwrap(),
            CopyMethod::Full
        );
        assert_eq!(std::fs::read(&dst).unwrap(), b"hello");
    }

    #[test]
    fn auto_copies_whichever_way_the_file_system_allows() {
        let d = tempfile::tempdir().unwrap();
        let src = file(d.path(), "a", &[7u8; 10_000]);
        let dst = d.path().join("b");
        clone_file(&src, &dst, CopyMode::Auto).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), std::fs::read(&src).unwrap());
        // the copies are independent
        std::fs::write(&dst, b"changed").unwrap();
        assert_eq!(std::fs::read(&src).unwrap(), vec![7u8; 10_000]);
    }

    #[test]
    fn clone_mode_never_falls_back_and_leaves_nothing_on_failure() {
        let d = tempfile::tempdir().unwrap();
        let src = file(d.path(), "a", b"x");
        let dst = d.path().join("b");
        match clone_file(&src, &dst, CopyMode::Clone) {
            Ok(m) => assert_eq!(m, CopyMethod::Clone),
            Err(Error::ForkFailed { reason }) => {
                assert!(reason.contains("clone unsupported"), "{reason}");
                assert!(!dst.exists());
            }
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn existing_destination_is_refused_untouched() {
        let d = tempfile::tempdir().unwrap();
        let src = file(d.path(), "a", b"x");
        let dst = file(d.path(), "b", b"keep");
        for mode in [CopyMode::Auto, CopyMode::Clone, CopyMode::Full] {
            assert!(matches!(
                clone_file(&src, &dst, mode),
                Err(Error::ForkFailed { .. })
            ));
            assert_eq!(std::fs::read(&dst).unwrap(), b"keep");
        }
    }

    #[test]
    fn a_missing_source_leaves_no_destination() {
        let d = tempfile::tempdir().unwrap();
        let dst = d.path().join("b");
        assert!(clone_file(&d.path().join("nope"), &dst, CopyMode::Auto).is_err());
        assert!(!dst.exists());
    }
}
