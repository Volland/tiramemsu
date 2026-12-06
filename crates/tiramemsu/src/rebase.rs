//! Rebase of a fork onto its parent's present state (OpenSpec change `add-memory-rebase`,
//! decisions D75–D77 and D87).
// @lat: [[branching#Rebase Re-Forks And Replays]]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tm_core::lineage::{MapKind, MergeMapRow, RebaseMapRow};
use tm_core::merge_back::{
    self, DerivedMode, ForkContext, MergeBackOptions, MergeConflict, MergedStatement, OnConflict,
    ReplayTarget, RetractedStatement, SkippedBookkeeping, TagBefore,
};
use tm_core::{Eid, Error, Result, TxOptions};

use crate::db::{Db, HeldGuard, OpenOptions};
use crate::fork::{check_label, CopyMethod, CopyMode, ForkEntry, ForkState};

/// Options of [`Db::rebase`] and [`Db::preview_rebase`].
#[derive(Clone, Debug)]
pub struct RebaseOptions {
    /// How `sys:one` and `sys:unique` conflicts are handled in the new fork (default: `KeepBoth`).
    pub on_conflict: OnConflict,
    /// How derived statements in the old fork are handled (default: `Reuse`).
    pub derived: DerivedMode,
    /// How the parent file is copied into the new fork.
    pub copy: CopyMode,
    /// How long to wait for a quiet SQLite file when cloning (default: 5 s).
    pub timeout: Duration,
    /// Allow rebasing an expired fork.
    pub allow_expired: bool,
    /// Optional label override; defaults to moving the old fork's label.
    pub label: Option<String>,
}

impl Default for RebaseOptions {
    fn default() -> Self {
        RebaseOptions {
            on_conflict: OnConflict::KeepBoth,
            derived: DerivedMode::default(),
            copy: CopyMode::Auto,
            timeout: Duration::from_secs(5),
            allow_expired: false,
            label: None,
        }
    }
}

/// The result of [`Db::rebase`] or [`Db::preview_rebase`].
#[derive(Clone, Debug)]
pub struct RebaseReport {
    /// The old fork UUID.
    pub old_fork: String,
    /// The new fork UUID (empty string on preview).
    pub new_fork: String,
    /// Destination path of the new fork (`None` on preview).
    pub path: Option<PathBuf>,
    /// Parent transaction the new fork starts from.
    pub fork_t: u64,
    /// Last transaction of the old fork that was replayed.
    pub old_through: u64,
    /// Whether the clone used copy-on-write or a full copy.
    pub copy_method: CopyMethod,
    /// True when committed; false on preview.
    pub applied: bool,
    /// Statements replayed as new insertions in the new fork.
    pub inserted: Vec<MergedStatement>,
    /// Statements matched to existing live statements in the new fork.
    pub existing: Vec<MergedStatement>,
    /// Inherited statements retracted in the new fork.
    pub retracted: Vec<RetractedStatement>,
    /// Inherited statements already retracted in the parent.
    pub already_retracted: Vec<Eid>,
    /// Statements cascaded during replay.
    pub cascaded: Vec<Eid>,
    /// Parent layers asserted after the old fork that were lost to a child retraction.
    pub layers_lost: Vec<Eid>,
    /// Late-arrival statements inserted and immediately cascaded.
    pub late_arrivals: Vec<MergedStatement>,
    /// Conflicts recorded in the new fork.
    pub conflicts: Vec<MergeConflict>,
    /// Schema/constraint failures captured during preview.
    pub failures: Vec<String>,
    /// Counts of skipped bookkeeping (tags, tx metadata, derivations, lineage).
    pub skipped: SkippedBookkeeping,
    /// Statements lacking an embedding for a model defined in the new fork.
    pub unembedded: Vec<(Eid, String)>,
    /// Rebase id map rows written for the replayed fork (and earlier rebased forks).
    pub id_map: Vec<RebaseMapRow>,
    /// Per-predicate counts across inserted and retracted statements.
    pub by_predicate: BTreeMap<String, usize>,
    /// Per-graph counts across inserted and retracted statements.
    pub by_graph: BTreeMap<String, usize>,
}

/// Returns true if an error is a check/schema failure captured on preview.
fn is_preview_failure(e: &Error) -> bool {
    matches!(
        e,
        Error::ConstraintViolated { .. }
            | Error::ValueTypeMismatch { .. }
            | Error::SubjectTypeMismatch { .. }
            | Error::UniqueViolation { .. }
            | Error::SchemaConflict { .. }
            | Error::NotLive(_)
            | Error::ReservedNamespace(_)
            | Error::InvalidInterval { .. }
            | Error::InvalidGraphName { .. }
            | Error::SelfReference(_)
    )
}

impl Db {
    /// Validates `old` for rebase, checks `ForkHasForks`, and returns
    /// `(ForkContext, ForkEntry, parent_merge_map_rows, parent_merge_cursor)`.
    // @tg: implements:: [[openspec:memory-rebase#Rebase strands nothing silently]]
    fn prepare_rebase(
        &self,
        old: &Db,
        opts: &RebaseOptions,
    ) -> Result<(ForkContext, ForkEntry, Vec<MergeMapRow>, Option<i64>)> {
        let me = self.identity()?;
        let theirs = old.identity()?;
        if theirs.uuid == me.uuid {
            return Err(Error::SameIdentity { uuid: me.uuid });
        }
        let unknown = || Error::UnknownFork {
            what: theirs.uuid.clone(),
        };
        let parent_rec = theirs.parent.clone().ok_or_else(unknown)?;
        if parent_rec.uuid != me.uuid {
            return Err(unknown());
        }
        let entry = self
            .forks()?
            .into_iter()
            .find(|f| f.uuid == theirs.uuid)
            .ok_or_else(unknown)?;
        if entry.state == ForkState::Rebased {
            return Err(Error::ForkRebased {
                uuid: entry.uuid,
                into: entry.rebased_into.unwrap_or_default(),
            });
        }
        if entry.state == ForkState::Discarded {
            return Err(unknown());
        }
        let now = self.now_ms();
        let expired_at = entry.expires.filter(|&e| e <= now);
        if let Some(exp) = expired_at {
            if !opts.allow_expired {
                return Err(Error::ForkExpired {
                    uuid: theirs.uuid,
                    expired_at: exp,
                });
            }
        }
        // R5: Refuse if the old fork has any fork of its own that is neither
        // merged, discarded, nor rebased.
        let blocking: Vec<String> = old
            .forks()?
            .into_iter()
            .filter(|f| {
                !matches!(
                    f.state,
                    ForkState::Merged | ForkState::Discarded | ForkState::Rebased
                )
            })
            .map(|f| f.label.unwrap_or(f.uuid))
            .collect();
        if !blocking.is_empty() {
            return Err(Error::ForkHasForks {
                uuid: theirs.uuid,
                children: blocking,
            });
        }
        let status = self.fork_status(old)?;
        let (parent_map, parent_cursor) = self.with_read_store(|r| {
            Ok((
                r.merge_map_for_fork(&theirs.uuid)?,
                r.merge_cursor(&theirs.uuid)?,
            ))
        })?;
        let ctx = ForkContext {
            fork_uuid: theirs.uuid,
            label: entry.label.clone(),
            fork_t: parent_rec.fork_t,
            base_t: parent_rec.base_t,
            hw: [parent_rec.hw_stmt, parent_rec.hw_node, parent_rec.hw_bnode],
            expired_at,
            parent_behind: status.behind,
        };
        Ok((ctx, entry, parent_map, parent_cursor))
    }

    /// Rebases `old` onto this parent's present state by cloning `self` to `dst`
    /// and replaying `old`'s net change into the new fork in one transaction.
    ///
    /// On failure, `dst` is removed and nothing is written to `self`.
    ///
    /// # Errors
    ///
    /// `SameIdentity`, `UnknownFork`, `ForkRebased`, `ForkExpired`, `ForkHasForks`,
    /// `MergeConflictUnresolved`, `ForkFailed`, `InvalidArgument`, or storage errors.
    // @tg: implements:: [[openspec:memory-rebase#Rebase re-forks and replays]]
    // @tg: implements:: [[openspec:memory-rebase#Conflicts land in the branch]]
    // @tg: implements:: [[openspec:memory-rebase#New ids are mapped and resolvable]]
    // @tg: implements:: [[openspec:memory-rebase#Provenance survives rebase]]
    pub fn rebase(
        &self,
        old: &Db,
        dst: impl AsRef<Path>,
        opts: &RebaseOptions,
    ) -> Result<RebaseReport> {
        drop(HeldGuard::acquire(self.id)?);
        let dst = dst.as_ref();
        if dst.exists() {
            return Err(Error::ForkFailed {
                reason: format!("{} already exists", dst.display()),
            });
        }
        let dir = dst
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        if !dir.is_dir() {
            return Err(Error::ForkFailed {
                reason: format!("directory {} does not exist", dir.display()),
            });
        }
        let (ctx, entry, parent_map, parent_cursor) = self.prepare_rebase(old, opts)?;
        let target_label = opts.label.clone().or_else(|| entry.label.clone());
        if let Some(l) = target_label.as_deref() {
            check_label(l)?;
            // If a different label override was given, check uniqueness among live forks.
            if opts.label.is_some()
                && opts.label.as_deref() != entry.label.as_deref()
                && self.forks()?.iter().any(|f| {
                    !matches!(f.state, ForkState::Discarded | ForkState::Rebased)
                        && f.label.as_deref() == Some(l)
                })
            {
                return Err(Error::LabelInUse {
                    label: l.to_string(),
                });
            }
        }

        // Stage the clone beside `dst` so a failed replay never leaves a partial file at `dst`.
        let mut tmp_name = std::ffi::OsString::from(".");
        tmp_name.push(dst.file_name().unwrap_or_default());
        tmp_name.push(".rebasing");
        let tmp = dst.with_file_name(tmp_name);

        let (new_uuid, fork_t, copy_method) =
            self.clone_unrecorded(&tmp, opts.copy, opts.timeout)?;

        let replay_res = (|| -> Result<(tm_core::MergeBackReport, Vec<RebaseMapRow>)> {
            let new_db = Db::open(
                &tmp,
                OpenOptions {
                    backend: self.backend(),
                    clock: self.clock_arc(),
                    ..OpenOptions::default()
                },
            )?;
            let mopts = MergeBackOptions {
                on_conflict: opts.on_conflict,
                derived: opts.derived,
                tag_before: TagBefore::None,
                allow_expired: true,
                preview: false,
                ..MergeBackOptions::default()
            };
            let mut mrep: Option<tm_core::MergeBackReport> = None;
            new_db.transact(TxOptions::default(), |tx| {
                // Seed parent's merge_cursor on `new_db`? Not needed: we pass parent_cursor via
                // a small temporary cursor or handle inside replay. Wait: replay reads cursor
                // from target (`tx`)! If `old` was previously merged back to `parent`, `parent_cursor`
                // tells us where to start! Let's ensure `replay_into_target` starts from `parent_cursor`!
                if let Some(c) = parent_cursor {
                    tx.set_merge_cursor(&ctx.fork_uuid, c)?;
                }
                let rep = old.with_read_store(|old_read| {
                    merge_back::replay_into_target(
                        tx,
                        old_read,
                        &ctx,
                        &mopts,
                        ReplayTarget::Rebase { new_fork_t: fork_t },
                        Some(&parent_map),
                    )
                })?;
                mrep = Some(rep);
                Ok(())
            })?;
            let id_map = new_db.with_read_store(|r| r.rebase_map_all())?;
            drop(new_db);
            Ok((mrep.expect("replay ran"), id_map))
        })();

        let (mrep, id_map) = match replay_res {
            Ok(v) => v,
            Err(e) => {
                Db::cleanup_db_file(&tmp);
                return Err(e);
            }
        };

        if let Err(e) = std::fs::rename(&tmp, dst) {
            Db::cleanup_db_file(&tmp);
            return Err(Error::ForkFailed {
                reason: format!("rename failed: {e}"),
            });
        }

        // Step 3 (R6): Record parent lineage (`sys:forkedTo`, `sys:rebasedFrom`, label, expiry,
        // and clear pending request on old fork) in one parent transaction.
        let old_through = mrep.through;
        let recorded = self.transact(TxOptions::default(), |tx| {
            tx.record_rebase(
                &new_uuid,
                &ctx.fork_uuid,
                old_through,
                target_label.as_deref(),
                entry.expires,
            )
            .map(|_| ())
        });
        if let Err(e) = recorded {
            Db::cleanup_db_file(dst);
            return Err(e);
        }

        Ok(build_rebase_report(
            ctx.fork_uuid,
            new_uuid,
            Some(dst.to_path_buf()),
            fork_t,
            copy_method,
            true,
            mrep,
            id_map,
        ))
    }

    /// Dry-run preview of rebasing `old` onto this parent's present state.
    /// Leaves no file and no parent lineage statement behind.
    ///
    /// # Errors
    ///
    /// `SameIdentity`, `UnknownFork`, `ForkRebased`, `ForkExpired`, `ForkHasForks`,
    /// `ForkFailed`, or storage errors.
    // @tg: implements:: [[openspec:memory-rebase#Rebase preview writes nothing]]
    pub fn preview_rebase(&self, old: &Db, opts: &RebaseOptions) -> Result<RebaseReport> {
        let (ctx, _entry, parent_map, parent_cursor) = self.prepare_rebase(old, opts)?;
        // Place the temporary clone in the parent's directory so copy-on-write clone works
        // on the same filesystem!
        let parent_dir = self
            .path()
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let nonce = self.now_ms();
        let tmp = parent_dir.join(format!(
            ".tm-rebase-preview-{}-{}-{nonce}.db",
            std::process::id(),
            &ctx.fork_uuid[..ctx.fork_uuid.len().min(8)]
        ));
        let (_tmp_uuid, fork_t, copy_method) =
            self.clone_unrecorded(&tmp, opts.copy, opts.timeout)?;

        let res = (|| -> Result<RebaseReport> {
            let new_db = Db::open(
                &tmp,
                OpenOptions {
                    backend: self.backend(),
                    clock: self.clock_arc(),
                    ..OpenOptions::default()
                },
            )?;
            let mopts = MergeBackOptions {
                on_conflict: opts.on_conflict,
                derived: opts.derived,
                tag_before: TagBefore::None,
                allow_expired: true,
                preview: true,
                ..MergeBackOptions::default()
            };
            let mut mrep: Option<tm_core::MergeBackReport> = None;
            let mut id_map: Vec<RebaseMapRow> = Vec::new();
            let tr = new_db.transact(
                TxOptions {
                    dry_run: true,
                    ..TxOptions::default()
                },
                |tx| {
                    if let Some(c) = parent_cursor {
                        tx.set_merge_cursor(&ctx.fork_uuid, c)?;
                    }
                    let rep = old.with_read_store(|old_read| {
                        merge_back::replay_into_target(
                            tx,
                            old_read,
                            &ctx,
                            &mopts,
                            ReplayTarget::Rebase { new_fork_t: fork_t },
                            Some(&parent_map),
                        )
                    })?;
                    for m in &rep.inserted {
                        id_map.push(RebaseMapRow {
                            fork: ctx.fork_uuid.clone(),
                            kind: MapKind::Stmt,
                            old_id: m.child_eid.oid().raw(),
                            new_id: m.parent_eid.oid().raw(),
                        });
                    }
                    mrep = Some(rep);
                    Ok(())
                },
            );
            drop(new_db);
            match tr {
                Ok(_) => Ok(build_rebase_report(
                    ctx.fork_uuid.clone(),
                    String::new(),
                    None,
                    fork_t,
                    copy_method,
                    false,
                    mrep.expect("preview ran"),
                    id_map,
                )),
                Err(e) if is_preview_failure(&e) => {
                    let mut rep = mrep.expect("preview ran before commit check");
                    rep.failures.push(e.to_string());
                    Ok(build_rebase_report(
                        ctx.fork_uuid.clone(),
                        String::new(),
                        None,
                        fork_t,
                        copy_method,
                        false,
                        rep,
                        id_map,
                    ))
                }
                Err(e) => Err(e),
            }
        })();
        Db::cleanup_db_file(&tmp);
        res
    }
}

#[allow(clippy::too_many_arguments)]
fn build_rebase_report(
    old_fork: String,
    new_fork: String,
    path: Option<PathBuf>,
    fork_t: u64,
    copy_method: CopyMethod,
    applied: bool,
    mrep: tm_core::MergeBackReport,
    id_map: Vec<RebaseMapRow>,
) -> RebaseReport {
    RebaseReport {
        old_fork,
        new_fork,
        path,
        fork_t,
        old_through: mrep.through,
        copy_method,
        applied,
        inserted: mrep.inserted,
        existing: mrep.existing,
        retracted: mrep.retracted,
        already_retracted: mrep.already_retracted,
        cascaded: mrep.cascaded,
        layers_lost: mrep.layers_lost,
        late_arrivals: mrep.late_arrivals,
        conflicts: mrep.conflicts,
        failures: mrep.failures,
        skipped: mrep.skipped,
        unembedded: mrep.unembedded,
        id_map,
        by_predicate: mrep.by_predicate,
        by_graph: mrep.by_graph,
    }
}
