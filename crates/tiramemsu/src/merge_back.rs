//! Merge-back facade: preview, apply, policy-gated apply, merge requests,
//! decline, undo, and provenance/id resolution on [`View`] (OpenSpec change
//! `add-memory-merge-back`).

// @lat: [[branching#Squash Keeps Inherited Ids And Maps New Ones]]

use tm_core::lineage::{fork_uuid, MergeSourceRow};
use tm_core::merge_back::{
    self, ForkContext, MergeBackOptions, MergeBackReport, MergePolicy, MergeRequest, ReplayTarget,
    ReviewReason, ReviewReasonKind, UndoMergeReport,
};
use tm_core::store::ReadStore;
use tm_core::{vocab, Eid, Error, ObjectId, Result, TxHandle, TxOptions, Value};

use crate::db::HeldGuard;
use crate::{Db, ForkState, View};

/// Extension methods for merge-back and undo inside an open [`crate::Tx`].
pub trait TxMergeBack {
    /// Applies `child`'s net change into this parent transaction using `opts`.
    ///
    /// # Errors
    ///
    /// `SameIdentity`, `UnknownFork`, `ForkExpired`, `MergeConflictUnresolved`,
    /// `PreviewStale`, or write/constraint errors.
    fn merge_back(
        &mut self,
        parent: &Db,
        child: &Db,
        opts: &MergeBackOptions,
    ) -> Result<MergeBackReport>;

    /// Undoes one merge-back transaction `(fork, merge_t)` inside this transaction.
    fn undo_merge_back(&mut self, fork: &str, merge_t: u64) -> Result<UndoMergeReport>;
}

impl TxMergeBack for TxHandle<'_> {
    fn merge_back(
        &mut self,
        parent: &Db,
        child: &Db,
        opts: &MergeBackOptions,
    ) -> Result<MergeBackReport> {
        let ctx = parent.build_fork_context(child)?;
        child.with_read_store(|child_read| {
            merge_back::replay_into_target(
                self,
                child_read,
                &ctx,
                opts,
                ReplayTarget::MergeBack,
                None,
            )
        })
    }

    fn undo_merge_back(&mut self, fork: &str, merge_t: u64) -> Result<UndoMergeReport> {
        merge_back::undo_merge_back_in_tx(self, fork, merge_t, false)
    }
}

/// Sentinel custom error text used internally by `merge_back_if_clean` to roll
/// back a transaction cleanly when the preview is not clean under the policy.
const ROLLBACK_NEEDS_REVIEW: &str = "__tiramemsu_merge_back_needs_review__";

fn is_preview_check_failure(e: &Error) -> bool {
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
    /// Runs `f` on one committed `ReadStore` snapshot of this database without
    /// blocking any concurrent writer.
    pub(crate) fn with_read_store<R>(
        &self,
        f: impl FnOnce(&dyn ReadStore) -> Result<R>,
    ) -> Result<R> {
        let _origins = self
            .origin_context()
            .and_then(tm_core::sync::OriginScope::enter_if_none);
        match self.kv() {
            Some(k) => f(&*k.store.read()?),
            None => {
                let keys = self.term_reader().keys().clone();
                self.read_committed(|e| f(&tm_core::sqlstore::SqlStore::new(e).with_keys(keys)))
            }
        }
    }

    /// Validates `child` against this database and collects its [`ForkContext`].
    pub(crate) fn build_fork_context(&self, child: &Db) -> Result<ForkContext> {
        let me = self.identity()?;
        let theirs = child.identity()?;
        if theirs.uuid == me.uuid {
            return Err(Error::SameIdentity { uuid: me.uuid });
        }
        // a peer's ids are canonical across files; merge-back would re-mint them
        if child.kv().is_none() && child.origin()? != 0 {
            return Err(Error::unsupported(
                "merge-back of a peer (peers exchange change sets instead)",
            ));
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
        let now = self.now_ms();
        let expired_at = entry.expires.filter(|&e| e <= now);
        let status = self.fork_status(child)?;
        Ok(ForkContext {
            fork_uuid: theirs.uuid,
            label: entry.label,
            fork_t: parent_rec.fork_t,
            base_t: parent_rec.base_t,
            hw: [parent_rec.hw_stmt, parent_rec.hw_node, parent_rec.hw_bnode],
            expired_at,
            parent_behind: status.behind,
        })
    }

    /// Runs merge-back of `child` as a dry-run transaction and returns the full
    /// report (including commit-time schema, Datalog, and ELPI check failures,
    /// `digest`, `review_reasons`, and `clean`). Commits nothing.
    ///
    /// # Errors
    ///
    /// `SameIdentity`, `UnknownFork`, `InvalidTx`, or storage errors.
    // @tg: implements:: [[openspec:memory-merge-back#Preview equals apply]]
    pub fn preview_merge_back(
        &self,
        child: &Db,
        opts: &MergeBackOptions,
    ) -> Result<MergeBackReport> {
        let ctx = self.build_fork_context(child)?;
        let mut preview_opts = opts.clone();
        preview_opts.preview = true;
        preview_opts.expect = None;
        let mut out: Option<MergeBackReport> = None;
        let r = self.transact(
            TxOptions {
                dry_run: true,
                ..TxOptions::default()
            },
            |tx| {
                let rep = child.with_read_store(|child_read| {
                    merge_back::replay_into_target(
                        tx,
                        child_read,
                        &ctx,
                        &preview_opts,
                        ReplayTarget::MergeBack,
                        None,
                    )
                })?;
                out = Some(rep);
                Ok(())
            },
        );
        match r {
            Ok(_) => {
                let mut rep = out.expect("preview body ran");
                rep.applied = false;
                rep.merge_t = None;
                Ok(rep)
            }
            Err(e) if is_preview_check_failure(&e) => {
                let mut rep = out.unwrap_or_else(|| MergeBackReport {
                    fork: ctx.fork_uuid.clone(),
                    ..Default::default()
                });
                rep.failures.push(e.to_string());
                rep.digest = merge_back::recompute_digest_with_failures(&rep.digest, &rep.failures);
                if let Some(rr) = rep
                    .review_reasons
                    .iter_mut()
                    .find(|r| r.kind == ReviewReasonKind::CheckFailure)
                {
                    rr.count = rep.failures.len();
                } else {
                    rep.review_reasons.push(ReviewReason {
                        kind: ReviewReasonKind::CheckFailure,
                        count: rep.failures.len(),
                    });
                }
                rep.clean = false;
                rep.applied = false;
                rep.merge_t = None;
                Ok(rep)
            }
            Err(e) => Err(e),
        }
    }

    /// Applies `child`'s net change to this parent database in one transaction.
    ///
    /// # Errors
    ///
    /// `SameIdentity`, `UnknownFork`, `ForkExpired`, `MergeConflictUnresolved`,
    /// `PreviewStale`, constraint/schema errors, or storage errors.
    pub fn merge_back(&self, child: &Db, opts: &MergeBackOptions) -> Result<MergeBackReport> {
        drop(HeldGuard::acquire(self.id)?);
        let ctx = self.build_fork_context(child)?;
        let mut apply_opts = opts.clone();
        apply_opts.preview = false;
        let mut out: Option<MergeBackReport> = None;
        self.transact(TxOptions::default(), |tx| {
            let rep = child.with_read_store(|child_read| {
                merge_back::replay_into_target(
                    tx,
                    child_read,
                    &ctx,
                    &apply_opts,
                    ReplayTarget::MergeBack,
                    None,
                )
            })?;
            // Spec: "A preview that is not clean under the policy SHALL be applied
            // only with `expect`."
            if apply_opts.policy.is_some() && !rep.clean && apply_opts.expect.is_none() {
                return Err(Error::PreviewStale {
                    expected: String::new(),
                    actual: rep.digest,
                });
            }
            out = Some(rep);
            Ok(())
        })?;
        Ok(out.expect("merge_back body ran"))
    }

    /// Evaluates `child` under `policy` and commits in the same writer
    /// transaction ONLY when the preview is clean and `policy.auto_apply` is
    /// true. Otherwise rolls back, writes nothing, and returns the report with
    /// `needs_review = true`.
    ///
    /// # Errors
    ///
    /// `SameIdentity`, `UnknownFork`, or storage errors.
    // @tg: implements:: [[openspec:memory-merge-back#Only a clean preview applies without review]]
    pub fn merge_back_if_clean(&self, child: &Db, policy: &MergePolicy) -> Result<MergeBackReport> {
        drop(HeldGuard::acquire(self.id)?);
        let ctx = self.build_fork_context(child)?;
        let opts = MergeBackOptions {
            policy: Some(policy.clone()),
            approval: Some("auto".to_string()),
            preview: true, // capture unique/schema failures into report before deciding
            ..MergeBackOptions::default()
        };
        let mut out: Option<MergeBackReport> = None;
        let r = self.transact(TxOptions::default(), |tx| {
            let mut rep = child.with_read_store(|child_read| {
                merge_back::replay_into_target(
                    tx,
                    child_read,
                    &ctx,
                    &opts,
                    ReplayTarget::MergeBack,
                    None,
                )
            })?;
            if rep.clean && policy.auto_apply {
                if !rep.inserted.is_empty() || !rep.retracted.is_empty() || !rep.existing.is_empty()
                {
                    rep.merge_t = Some(tx.t().0);
                    rep.applied = true;
                }
                rep.needs_review = false;
                out = Some(rep);
                Ok(())
            } else {
                rep.applied = false;
                rep.merge_t = None;
                rep.needs_review = true;
                out = Some(rep);
                Err(Error::custom(ROLLBACK_NEEDS_REVIEW))
            }
        });
        match r {
            Ok(_) => Ok(out.expect("merge_back_if_clean body ran")),
            Err(Error::Custom(ref m)) if m.to_string() == ROLLBACK_NEEDS_REVIEW => {
                Ok(out.expect("rollback report captured"))
            }
            Err(e) if is_preview_check_failure(&e) => {
                let mut rep = out.unwrap_or_else(|| MergeBackReport {
                    fork: ctx.fork_uuid.clone(),
                    ..Default::default()
                });
                rep.failures.push(e.to_string());
                rep.digest = merge_back::recompute_digest_with_failures(&rep.digest, &rep.failures);
                if let Some(rr) = rep
                    .review_reasons
                    .iter_mut()
                    .find(|r| r.kind == ReviewReasonKind::CheckFailure)
                {
                    rr.count = rep.failures.len();
                } else {
                    rep.review_reasons.push(ReviewReason {
                        kind: ReviewReasonKind::CheckFailure,
                        count: rep.failures.len(),
                    });
                }
                rep.clean = false;
                rep.applied = false;
                rep.merge_t = None;
                rep.needs_review = true;
                Ok(rep)
            }
            Err(e) => Err(e),
        }
    }

    /// Records a merge-back request for `child` as lineage in this parent,
    /// without writing any belief (D80). Replaces any earlier pending request
    /// for the same fork.
    ///
    /// # Errors
    ///
    /// `SameIdentity`, `UnknownFork`, or storage errors.
    // @tg: implements:: [[openspec:memory-merge-back#A merge request waits for a reviewer]]
    pub fn request_merge_back(&self, child: &Db, note: Option<&str>) -> Result<MergeRequest> {
        self.request_merge_back_with_opts(child, note, &MergeBackOptions::default())
    }

    /// [`Db::request_merge_back`] with explicit preview options (such as a policy).
    pub fn request_merge_back_with_opts(
        &self,
        child: &Db,
        note: Option<&str>,
        opts: &MergeBackOptions,
    ) -> Result<MergeRequest> {
        drop(HeldGuard::acquire(self.id)?);
        let preview = self.preview_merge_back(child, opts)?;
        let payload = encode_request_payload(
            &preview.digest,
            preview.through,
            note,
            &preview.review_reasons,
        );
        let mut req_t = 0u64;
        let mut req_at = 0i64;
        self.transact(TxOptions::default(), |tx| {
            tx.record_merge_request(&preview.fork, &payload)?;
            req_t = tx.t().0;
            req_at = tx.instant();
            Ok(())
        })?;
        let label = self
            .forks()?
            .into_iter()
            .find(|f| f.uuid == preview.fork)
            .and_then(|f| f.label);
        Ok(MergeRequest {
            fork: preview.fork,
            label,
            digest: preview.digest,
            through: preview.through,
            note: note.map(str::to_string),
            review_reasons: preview.review_reasons,
            requested_in: req_t,
            requested_at: req_at,
            stale: false,
        })
    }

    /// Lists pending merge-back requests recorded in this parent, oldest first (D80).
    // @tg: implements:: [[openspec:memory-merge-back#A merge request waits for a reviewer]]
    pub fn merge_requests(&self) -> Result<Vec<MergeRequest>> {
        let view = self.now();
        let Some(req_p) = view.encode(&Value::iri(vocab::SYS_MERGE_REQUESTED))? else {
            return Ok(Vec::new());
        };
        let forks = self.forks()?;
        let mut out = Vec::new();
        for tr in view.triples(None, Some(req_p), None)? {
            let Value::Iri(iri) = view.decode(tr.s)? else {
                continue;
            };
            let Some(uuid) = fork_uuid(&iri) else {
                continue;
            };
            let Value::Str(payload) = view.decode(tr.o)? else {
                continue;
            };
            let Some((digest, through, note, review_reasons)) = decode_request_payload(&payload)
            else {
                continue;
            };
            let label = forks
                .iter()
                .find(|f| f.uuid == uuid)
                .and_then(|f| f.label.clone());
            let requested_at = self.tx_instant(tr.t_add.0)?.unwrap_or(0);
            out.push(MergeRequest {
                fork: uuid.to_string(),
                label,
                digest,
                through,
                note,
                review_reasons,
                requested_in: tr.t_add.0,
                requested_at,
                stale: false,
            });
        }
        out.sort_by_key(|r| r.requested_in);
        Ok(out)
    }

    /// Declines a pending merge-back request for `fork_uuid`, recording the
    /// reason as lineage and clearing the pending request (D80).
    ///
    /// # Errors
    ///
    /// `UnknownFork` or storage errors.
    // @tg: implements:: [[openspec:memory-merge-back#A refusal reaches the agent]]
    pub fn decline_merge_back(&self, fork_uuid: &str, reason: &str) -> Result<()> {
        drop(HeldGuard::acquire(self.id)?);
        let entry = self
            .forks()?
            .into_iter()
            .find(|f| f.uuid == fork_uuid)
            .ok_or_else(|| Error::UnknownFork {
                what: fork_uuid.to_string(),
            })?;
        if entry.state == ForkState::Discarded {
            return Err(Error::UnknownFork {
                what: fork_uuid.to_string(),
            });
        }
        self.transact(TxOptions::default(), |tx| {
            tx.record_merge_decline(fork_uuid, reason)
        })?;
        Ok(())
    }

    /// Undoes one merge-back transaction `(fork_uuid, merge_t)` (D85).
    ///
    /// # Errors
    ///
    /// `UnknownFork`, `InvalidTx`, or storage errors.
    // @tg: implements:: [[openspec:memory-merge-back#One merge-back can be undone]]
    pub fn undo_merge_back(&self, fork_uuid: &str, merge_t: u64) -> Result<UndoMergeReport> {
        drop(HeldGuard::acquire(self.id)?);
        if !self.forks()?.iter().any(|f| f.uuid == fork_uuid) {
            return Err(Error::UnknownFork {
                what: fork_uuid.to_string(),
            });
        }
        let last = self.last_t()?;
        if merge_t == 0 || merge_t > last {
            return Err(Error::InvalidTx { t: merge_t, last });
        }
        let mut out = None;
        self.transact(TxOptions::default(), |tx| {
            out = Some(merge_back::undo_merge_back_in_tx(
                tx, fork_uuid, merge_t, false,
            )?);
            Ok(())
        })?;
        Ok(out.expect("undo body ran"))
    }

    /// Previews undoing `(fork_uuid, merge_t)` without committing anything (D85).
    // @tg: implements:: [[openspec:memory-merge-back#An undone merge-back stays undone]]
    pub fn preview_undo_merge_back(
        &self,
        fork_uuid: &str,
        merge_t: u64,
    ) -> Result<UndoMergeReport> {
        if !self.forks()?.iter().any(|f| f.uuid == fork_uuid) {
            return Err(Error::UnknownFork {
                what: fork_uuid.to_string(),
            });
        }
        let last = self.last_t()?;
        if merge_t == 0 || merge_t > last {
            return Err(Error::InvalidTx { t: merge_t, last });
        }
        let mut out = None;
        self.transact(
            TxOptions {
                dry_run: true,
                ..TxOptions::default()
            },
            |tx| {
                out = Some(merge_back::undo_merge_back_in_tx(
                    tx, fork_uuid, merge_t, true,
                )?);
                Ok(())
            },
        )?;
        Ok(out.expect("undo preview body ran"))
    }
}

impl View<'_> {
    /// Returns the merge provenance rows of statement `eid`, following
    /// `sys:supersedes` and `sys:restoredFrom` chains back to a merged statement
    /// when `eid` itself was corrected or restored in the parent (B6).
    // @tg: implements:: [[openspec:memory-merge-back#Bookkeeping stays and provenance is recorded]]
    pub fn merge_source(&self, eid: Eid) -> Result<Vec<MergeSourceRow>> {
        self.op(|| {
            self.either(
                |e, _| {
                    merge_back::merge_sources_following_lineage(
                        &tm_core::sqlstore::SqlStore::new(e),
                        eid,
                    )
                },
                |r, _, _| merge_back::merge_sources_following_lineage(r, eid),
            )
        })
    }

    /// Maps a skolem IRI (`urn:tiramemsu:stmt:N`, `node:N`, `bnode:N`) created
    /// in `fork` (or in an earlier fork before a rebase) to its mapped parent
    /// [`ObjectId`] through `merge_map` (B2).
    // @tg: implements:: [[openspec:memory-merge-back#Child ids resolve in the parent]]
    pub fn resolve_merged(&self, fork: &str, iri: &str) -> Result<Option<ObjectId>> {
        self.op(|| {
            self.either(
                |e, _| {
                    merge_back::resolve_merged_iri(&tm_core::sqlstore::SqlStore::new(e), fork, iri)
                },
                |r, _, _| merge_back::resolve_merged_iri(r, fork, iri),
            )
        })
    }

    /// Maps a skolem IRI created in an earlier `old_fork` to its id in this
    /// rebased fork through `rebase_map` (R4).
    pub fn resolve_rebased(&self, old_fork: &str, iri: &str) -> Result<Option<ObjectId>> {
        self.op(|| {
            self.either(
                |e, _| {
                    merge_back::resolve_rebased_iri(
                        &tm_core::sqlstore::SqlStore::new(e),
                        old_fork,
                        iri,
                    )
                },
                |r, _, _| merge_back::resolve_rebased_iri(r, old_fork, iri),
            )
        })
    }
}

fn encode_request_payload(
    digest: &str,
    through: u64,
    note: Option<&str>,
    reasons: &[ReviewReason],
) -> String {
    let rs: Vec<serde_json::Value> = reasons
        .iter()
        .map(|r| serde_json::json!([r.kind.as_str(), r.count]))
        .collect();
    serde_json::json!({
        "digest": digest,
        "through": through,
        "note": note,
        "reasons": rs,
    })
    .to_string()
}

fn decode_request_payload(
    payload: &str,
) -> Option<(String, u64, Option<String>, Vec<ReviewReason>)> {
    let v: serde_json::Value = serde_json::from_str(payload).ok()?;
    let digest = v.get("digest")?.as_str()?.to_string();
    let through = v.get("through")?.as_u64()?;
    let note = v.get("note").and_then(|n| n.as_str()).map(str::to_string);
    let mut reasons = Vec::new();
    if let Some(arr) = v.get("reasons").and_then(|r| r.as_array()) {
        for item in arr {
            if let Some(pair) = item.as_array() {
                if pair.len() == 2 {
                    if let (Some(k), Some(c)) = (
                        pair[0].as_str().and_then(ReviewReasonKind::parse),
                        pair[1].as_u64(),
                    ) {
                        reasons.push(ReviewReason {
                            kind: k,
                            count: c as usize,
                        });
                    }
                }
            }
        }
    }
    Some((digest, through, note, reasons))
}
