//! Peers and origin numbers (OpenSpec change `add-memory-merge`): a file keeps
//! origin 0 for its own ids forever and becomes a peer when it receives a number
//! from its parent ([`Db::make_peer`]) or from the operator ([`Db::set_origin`]).
//! SQLite only; a key-value file answers `Unsupported`.

use tm_core::merge::{self, ChangeSet, ExportOptions, MergeOptions, MergeReport};
use tm_core::sync::{self, IdKind, OriginRange, OriginRow};
use tm_core::{SqlValue, TxId, TxReport};

use crate::review::PreviewScope;
use tm_core::{Error, Executor, Result};

use crate::db::{Db, Writer};
use crate::fork::ForkState;

/// What [`Db::make_peer`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerAssignment {
    /// The fork's UUID.
    pub uuid: String,
    /// The origin number it now holds.
    pub origin: u16,
    /// False when the fork already was a peer and nothing changed.
    pub new: bool,
}

/// The cursors kept for one peer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncPeer {
    /// The peer's lineage UUID.
    pub uuid: String,
    /// The peer's transactions applied here so far.
    pub received_to_t: u64,
    /// This file's transactions exported to the peer so far.
    pub sent_to_t: u64,
}

/// The result of [`Db::preview_merge`]: what merging a change set now would do,
/// computed with the real merge in a dry-run transaction and discarded.
#[derive(Debug)]
pub struct MergePreview {
    /// What the merge would insert, retract and cascade; `None` on failure.
    pub merge: Option<MergeReport>,
    /// The dry-run transaction report, with the commit-time check violations.
    pub report: Option<TxReport>,
    /// Why the merge would fail (`MergeConflict`, `MergeRefused`, `OriginConflict`, ...).
    pub failure: Option<Error>,
    /// The state the preview was computed in.
    pub scope: PreviewScope,
}

impl MergePreview {
    /// True when the merge would commit if nothing changed first.
    pub fn would_commit(&self) -> bool {
        self.failure.is_none()
            && self
                .report
                .as_ref()
                .is_none_or(|r| r.constraint_violations.is_empty())
    }
}

fn no_redb() -> Error {
    Error::Unsupported {
        feature: "peer sync on a redb file".to_string(),
    }
}

impl Db {
    /// Runs `f` in one write transaction on this file's SQLite connection.
    fn sync_write<R>(&self, f: impl FnOnce(&mut dyn Executor) -> Result<R>) -> Result<R> {
        let mut w = self.lock()?;
        match &mut *w {
            Writer::Sql(store) => {
                let ex = store.executor();
                ex.begin_immediate()?;
                match f(&mut *ex) {
                    Ok(r) => ex.commit().map(|()| r),
                    Err(e) => {
                        let _ = ex.rollback();
                        Err(e)
                    }
                }
            }
            Writer::Kv(_) => Err(no_redb()),
        }
    }

    /// Clears what a copied file must not keep of its source: its own origin number
    /// and its sync cursors. The registry and inherited ranges stay (they describe
    /// shared history). A no-op on redb.
    pub(crate) fn reset_peer_state(&self) -> Result<()> {
        if self.kv().is_some() {
            return Ok(());
        }
        self.sync_write(|e| {
            e.execute("UPDATE meta SET value = 0 WHERE key = 'origin'", &[])?;
            e.execute("DELETE FROM sync_peer", &[])?;
            Ok(())
        })?;
        self.refresh_origin_context()
    }

    /// This file's origin number: 0 until it becomes a peer.
    ///
    /// # Errors
    ///
    /// `Unsupported` on a redb file, or a storage error.
    pub fn origin(&self) -> Result<u16> {
        if self.kv().is_some() {
            return Err(no_redb());
        }
        self.read_committed(|e| sync::own_origin(e))
    }

    /// The origin registry of this file: the numbers it knows, with their UUIDs.
    ///
    /// # Errors
    ///
    /// `Unsupported` on a redb file, or a storage error.
    pub fn origins(&self) -> Result<Vec<OriginRow>> {
        if self.kv().is_some() {
            return Err(no_redb());
        }
        self.read_committed(|e| sync::origins(e))
    }

    /// Gives a file that has no lineage parent the origin number `n`, once. Calling
    /// it again with the same number does nothing.
    ///
    /// # Errors
    ///
    /// `OriginConflict` when the file already has another number, when it is a fork
    /// (a fork takes its number from its parent, [`Db::make_peer`]) or when `n` is
    /// outside 1 to 4095; `Unsupported` on a redb file.
    // @tg: implements:: [[openspec:memory-merge#Origin registry]]
    pub fn set_origin(&self, n: u16) -> Result<()> {
        if n == 0 || n > sync::MAX_ORIGIN {
            return Err(Error::OriginConflict {
                origin: n,
                reason: "origin numbers run from 1 to 4095".to_string(),
            });
        }
        let id = self.identity()?;
        if id.parent.is_some() {
            return Err(Error::OriginConflict {
                origin: n,
                reason: "a fork takes its number from its parent (make_peer)".to_string(),
            });
        }
        self.sync_write(|e| {
            let own = sync::own_origin(e)?;
            if own == n {
                return Ok(());
            }
            if own != 0 {
                return Err(Error::OriginConflict {
                    origin: n,
                    reason: format!("this file already has origin {own}"),
                });
            }
            sync::register(
                e,
                &OriginRow {
                    n,
                    uuid: id.uuid.clone(),
                    label: None,
                    registered_t: 0,
                },
            )?;
            sync::set_own_origin(e, n)
        })?;
        self.refresh_origin_context()
    }

    /// Makes `child`, a fork of this file, a peer: it takes the next free origin
    /// number from this file's registry, this file records it as history
    /// (`sys:peerOrigin`), and the child receives the registry and the ranges of ids
    /// it inherited, so every id has one canonical name in both files. A root file
    /// without a number takes 1 first. Calling it again for the same fork finishes
    /// an interrupted assignment and changes nothing otherwise.
    ///
    /// # Errors
    ///
    /// `SameIdentity`, `UnknownFork`, `ForkRebased`, `Unsupported` (merged back,
    /// made at a checkpoint or discarded),
    /// `OriginUnset` (this file is itself a fork without a number),
    /// `OriginsExhausted`; `Unsupported` also on a redb file.
    // @tg: implements:: [[openspec:memory-merge#Peers take origin numbers from their parent]]
    pub fn make_peer(&self, child: &Db) -> Result<PeerAssignment> {
        let me = self.identity()?;
        let theirs = child.identity()?;
        if theirs.uuid == me.uuid {
            return Err(Error::SameIdentity { uuid: me.uuid });
        }
        let unknown = || Error::UnknownFork {
            what: theirs.uuid.clone(),
        };
        let record = theirs.parent.clone().ok_or_else(unknown)?;
        if record.uuid != me.uuid {
            return Err(unknown());
        }
        let entry = self
            .forks()?
            .into_iter()
            .find(|f| f.uuid == theirs.uuid)
            .ok_or_else(unknown)?;
        let refuse = |reason: &str| Error::unsupported(format!("make_peer for a fork that {reason}"));
        match entry.state {
            ForkState::Rebased => {
                return Err(Error::ForkRebased {
                    uuid: entry.uuid,
                    into: entry.rebased_into.unwrap_or_default(),
                })
            }
            ForkState::Discarded => return Err(refuse("was discarded")),
            _ => {}
        }
        if entry.merged_back.is_some() {
            return Err(refuse("was merged back (its merged statements carry ids this file minted)"));
        }
        if entry.at.is_some() {
            return Err(refuse("was made at a checkpoint (it begins with a revert it would export)"));
        }
        let child_uuid = theirs.uuid.clone();
        let label = entry.label.clone();
        let parent_is_fork = me.parent.is_some();
        let my_uuid = me.uuid.clone();
        // 1. this file: its own number, the child's number, the history statement
        let (n, new, parent_origin, registry) = {
            let mut out = None;
            self.transact(Default::default(), |tx| {
                let t = tx.t().0 as i64;
                let (n, new, po, reg) = tx.read_with(|e| {
                    let mut po = sync::own_origin(e)?;
                    if po == 0 {
                        if parent_is_fork {
                            return Err(Error::OriginUnset);
                        }
                        let row = OriginRow {
                            n: sync::next_free(e)?,
                            uuid: my_uuid.clone(),
                            label: None,
                            registered_t: t,
                        };
                        sync::register(e, &row)?;
                        sync::set_own_origin(e, row.n)?;
                        po = row.n;
                    }
                    let held = sync::origins(e)?
                        .into_iter()
                        .find(|o| o.uuid == child_uuid);
                    let (n, new) = match held {
                        Some(o) => (o.n, false),
                        None => {
                            let n = sync::next_free(e)?;
                            sync::register(
                                e,
                                &OriginRow {
                                    n,
                                    uuid: child_uuid.clone(),
                                    label: label.clone(),
                                    registered_t: t,
                                },
                            )?;
                            (n, true)
                        }
                    };
                    Ok((n, new, po, sync::origins(e)?))
                })?;
                if new {
                    tx.record_peer_origin(&child_uuid, n)?;
                }
                out = Some((n, new, po, reg));
                Ok(())
            })?;
            out.expect("transaction body ran")
        };
        // 2. the child: the registry, its number, the ranges it inherited
        let parent_ranges = self.read_committed(|e| sync::ranges(e))?;
        child.sync_write(|e| {
            let own = sync::own_origin(e)?;
            if own != 0 && own != n {
                return Err(Error::OriginConflict {
                    origin: n,
                    reason: format!("the fork already has origin {own}"),
                });
            }
            for row in &registry {
                sync::register(e, row)?;
            }
            sync::set_own_origin(e, n)?;
            for r in &parent_ranges {
                sync::add_range(e, r)?;
            }
            for (kind, hi) in [
                (IdKind::Stmt, record.hw_stmt),
                (IdKind::Node, record.hw_node),
                (IdKind::BNode, record.hw_bnode),
            ] {
                if hi > 0 {
                    sync::add_range(
                        e,
                        &OriginRange {
                            kind,
                            hi,
                            origin: parent_origin,
                        },
                    )?;
                }
            }
            Ok(())
        })?;
        self.refresh_origin_context()?;
        child.refresh_origin_context()?;
        Ok(PeerAssignment {
            uuid: child_uuid,
            origin: n,
            new,
        })
    }

    /// The sync cursors of every peer this file has exchanged changes with.
    ///
    /// # Errors
    ///
    /// `Unsupported` on a redb file, or a storage error.
    pub fn sync_peers(&self) -> Result<Vec<SyncPeer>> {
        if self.kv().is_some() {
            return Err(no_redb());
        }
        self.read_committed(|e| {
            let mut out = Vec::new();
            e.query(
                "SELECT uuid, received_to_t, sent_to_t FROM sync_peer ORDER BY uuid",
                &[],
                &mut |r| {
                    out.push(SyncPeer {
                        uuid: r[0].as_str().unwrap_or_default().to_string(),
                        received_to_t: r[1].as_i64().unwrap_or(0).max(0) as u64,
                        sent_to_t: r[2].as_i64().unwrap_or(0).max(0) as u64,
                    });
                    Ok(())
                },
            )?;
            Ok(out)
        })
    }

    /// The changes of this file's transactions after `since_t`, for a peer to merge.
    /// See [`tm_core::merge::export_changes`] for what travels.
    ///
    /// # Errors
    ///
    /// `OriginUnset` when this file has no origin number, `Unsupported` on a redb
    /// file, or a storage error.
    // @tg: implements:: [[openspec:memory-merge#Incremental change sets]]
    pub fn export_changes(&self, since_t: u64, opts: &ExportOptions) -> Result<ChangeSet> {
        if self.kv().is_some() {
            return Err(no_redb());
        }
        self.read_committed(|e| merge::export_changes(e, since_t, opts))
    }

    /// The changes for the peer `uuid` since the last export to it, without its own
    /// assertions (design D6), recording what was sent in the peer's cursor.
    ///
    /// # Errors
    ///
    /// As [`Db::export_changes`], and `Unsupported` for an unknown peer.
    // @tg: implements:: [[openspec:memory-merge#A peer is not sent its own assertions]]
    pub fn export_changes_for(&self, uuid: &str, opts: &ExportOptions) -> Result<ChangeSet> {
        let since = self
            .sync_peers()?
            .into_iter()
            .find(|p| p.uuid == uuid)
            .map_or(0, |p| p.sent_to_t);
        let opts = ExportOptions {
            peer: Some(uuid.to_string()),
            ..opts.clone()
        };
        let cs = self.export_changes(since, &opts)?;
        self.sync_write(|e| {
            e.execute(
                "INSERT INTO sync_peer(uuid, received_to_t, sent_to_t) VALUES (?1, 0, ?2) \
                 ON CONFLICT(uuid) DO UPDATE SET sent_to_t = max(sent_to_t, excluded.sent_to_t)",
                &[SqlValue::from(uuid), SqlValue::Integer(cs.to_t as i64)],
            )?;
            Ok(())
        })?;
        Ok(cs)
    }

    /// Merges `cs` in one transaction: the union of its statements with this file,
    /// the earliest retraction of each, and the peer's cursor advanced. A refusal
    /// (a constraint, `MergeConflict`, `MergeRefused`) writes nothing.
    ///
    /// # Errors
    ///
    /// See `Tx::merge` and the commit-time check errors.
    // @tg: implements:: [[openspec:memory-merge#Merge is union with earliest retraction]]
    pub fn merge(&self, cs: &ChangeSet, opts: &MergeOptions) -> Result<MergeReport> {
        let mut out = None;
        self.transact(Default::default(), |tx| {
            out = Some(tx.merge(cs, opts)?);
            Ok(())
        })?;
        let r = out.expect("the merge body ran");
        if !r.registered.is_empty() {
            self.refresh_origin_context()?;
        }
        Ok(r)
    }

    /// Runs the merge as a dry run and reports what it would do, committing nothing.
    ///
    /// # Errors
    ///
    /// A host or budget error; a refusal of the merge is reported in
    /// [`MergePreview::failure`].
    // @tg: implements:: [[openspec:memory-merge#Merge preview]]
    pub fn preview_merge(&self, cs: &ChangeSet, opts: &MergeOptions) -> Result<MergePreview> {
        let mut outcome: Option<(Result<MergeReport>, TxId, i64)> = None;
        let report = self.transact(
            tiramemsu_dry_run(),
            |tx| {
                let (t, instant) = (tx.t(), tx.instant());
                outcome = Some((tx.merge(cs, opts), t, instant));
                Ok(())
            },
        )?;
        let (r, t, instant) = outcome.expect("the dry run ran its body");
        let scope = PreviewScope {
            basis: TxId(t.0 - 1),
            t,
            instant,
        };
        Ok(match r {
            Ok(m) => MergePreview {
                merge: Some(m),
                report: Some(report),
                failure: None,
                scope,
            },
            Err(e) => MergePreview {
                merge: None,
                report: None,
                failure: Some(e),
                scope,
            },
        })
    }
}

fn tiramemsu_dry_run() -> tm_core::TxOptions {
    tm_core::TxOptions {
        dry_run: true,
        ..Default::default()
    }
}
