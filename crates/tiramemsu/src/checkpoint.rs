//! Memory checkpoints on the facade (OpenSpec change `add-memory-checkpoints`):
//! listing tags, resolving references, views at a tag, the decoded net diff and
//! revert previews. Writes (`tag`, `untag`, `revert_to`) are methods of the
//! transaction handle ([`Tx`](crate::Tx)).

use tm_core::checkpoint::{self, CheckpointIds};
use tm_core::store::StmtRow;
use tm_core::{
    vocab, Diff, DiffOptions, Eid, Error, ObjectId, Result, RetKind, RevertOptions, RevertReport,
    TimeRef, TxId, TxOptions, TxRef, Valid, Value,
};

use crate::db::Db;
use crate::view::View;

/// A live tag: `name` names transaction `t`; it was written by `tagged_in`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagInfo {
    /// The name.
    pub name: String,
    /// The tagged transaction.
    pub t: TxId,
    /// The transaction that wrote the tag.
    pub tagged_in: TxId,
    /// The tag statement.
    pub eid: Eid,
}

/// One statement of a [`DiffReport`], decoded.
#[derive(Clone, Debug, PartialEq)]
pub struct DiffEntry {
    /// The statement.
    pub eid: Eid,
    /// Subject.
    pub s: Value,
    /// Predicate.
    pub p: Value,
    /// Object.
    pub o: Value,
    /// Valid time.
    pub valid: Valid,
    /// The asserting transaction.
    pub t_add: TxId,
    /// The retracting transaction, when retracted.
    pub t_ret: Option<TxId>,
    /// Why it was retracted.
    pub kind: Option<RetKind>,
}

/// The net change between two moments, decoded ([`Db::diff`]).
#[derive(Clone, Debug, PartialEq)]
pub struct DiffReport {
    /// The resolved start.
    pub from: TxId,
    /// The resolved end.
    pub to: TxId,
    /// Live at `to` and not at `from`.
    pub added: Vec<DiffEntry>,
    /// Live at `from` and not at `to`.
    pub removed: Vec<DiffEntry>,
    /// `(removed, added)` pairs linked by a supersede.
    pub superseded: Vec<(Eid, Eid)>,
    /// Asserted and retracted inside the range (with `include_transient`).
    pub transient: Vec<DiffEntry>,
    /// False when the limit cut the lists.
    pub complete: bool,
}

impl DiffReport {
    /// True when nothing was added or removed.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty()
    }
}

/// The result of [`Db::preview_revert`]: what reverting now would do,
/// computed with the full write semantics and discarded.
#[derive(Debug)]
pub struct RevertPreview {
    /// The report the revert would produce; `None` on failure. Its restored eids
    /// are burned and will differ from those of the real revert.
    pub report: Option<RevertReport>,
    /// The failure the revert would hit (schema, unique, cascade limit,
    /// constraint, taken `tag_before` name).
    pub failure: Option<Error>,
}

impl RevertPreview {
    /// True when the revert would commit if the database did not change first.
    pub fn would_commit(&self) -> bool {
        self.failure.is_none()
    }
}

/// Errors a revert preview reports as its outcome rather than raising.
fn is_revert_failure(e: &Error) -> bool {
    matches!(
        e,
        Error::UniqueViolation { .. }
            | Error::ValueTypeMismatch { .. }
            | Error::SubjectTypeMismatch { .. }
            | Error::SchemaConflict { .. }
            | Error::CascadeLimitExceeded { .. }
            | Error::ConstraintViolated { .. }
            | Error::TagExists { .. }
            | Error::InvalidTag { .. }
            | Error::NotLive(_)
    )
}

impl View<'_> {
    fn sys_raw(&self, iri: &str) -> Result<Option<i64>> {
        Ok(self.encode(&Value::iri(iri))?.map(ObjectId::raw))
    }

    fn checkpoint_ids(&self) -> Result<CheckpointIds> {
        Ok(CheckpointIds {
            tag: self.sys_raw(vocab::SYS_TAG)?,
            restored_from: self.sys_raw(vocab::SYS_RESTORED_FROM)?,
            supersedes: self.sys_raw(vocab::SYS_SUPERSEDES)?,
            lineage: {
                let mut out = [None; vocab::SYS_LINEAGE.len()];
                for (slot, iri) in out.iter_mut().zip(vocab::SYS_LINEAGE) {
                    *slot = self.sys_raw(iri)?;
                }
                out
            },
        })
    }

    /// The tags live in this view, by name. On an as-of view these are the tags
    /// that existed then.
    // @tg: implements:: [[openspec:memory-checkpoints#Tags name committed transactions]] {confidence: partial}
    pub fn tags(&self) -> Result<Vec<TagInfo>> {
        let Some(tp) = self.encode(&Value::iri(vocab::SYS_TAG))? else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for tr in self.triples(None, Some(tp), None)? {
            let Value::Str(name) = self.decode(tr.o)? else {
                continue;
            };
            out.push(TagInfo {
                name,
                t: TxId(tr.s.counter().unwrap_or(0)),
                tagged_in: tr.t_add,
                eid: tr.eid,
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    /// The last transaction this view sees: the last committed one for the now
    /// view, `t` for `asOf(t)`.
    pub fn last_t(&self) -> Result<TxId> {
        let last = self.either(
            |e, _| tm_core::read::last_t(e),
            |r, _, _| tm_store::read::last_t(r),
        )?;
        Ok(match self.spec().tx {
            tm_core::TxSel::AsOf(TimeRef::Tx(t)) => TxId(t.min(last)),
            _ => TxId(last),
        })
    }

    /// Resolves a reference in this view: `Now` is [`View::last_t`], a number
    /// must be committed, a tag must be live here.
    ///
    /// # Errors
    ///
    /// `InvalidTx`, `TagNotFound`.
    // @tg: implements:: [[openspec:memory-checkpoints#References resolve to transactions]]
    pub fn resolve(&self, r: &TxRef) -> Result<TxId> {
        let last = self.last_t()?;
        match r {
            TxRef::Now => Ok(last),
            TxRef::Tx(n) if *n >= 1 && *n <= last.0 => Ok(TxId(*n)),
            TxRef::Tx(n) => Err(Error::InvalidTx {
                t: *n,
                last: last.0,
            }),
            TxRef::Tag(name) => self
                .tags()?
                .into_iter()
                .find(|t| &t.name == name)
                .map(|t| t.t)
                .ok_or_else(|| Error::TagNotFound { name: name.clone() }),
        }
    }

    fn entry(&self, r: &StmtRow) -> Result<DiffEntry> {
        Ok(DiffEntry {
            eid: Eid::from_oid(ObjectId::from_raw(r.eid)).unwrap_or(Eid::new(0)),
            s: self.decode(ObjectId::from_raw(r.s))?,
            p: self.decode(ObjectId::from_raw(r.p))?,
            o: self.decode(ObjectId::from_raw(r.o))?,
            valid: Valid {
                from: r.v_from,
                to: r.v_to,
            },
            t_add: TxId(r.t_add as u64),
            t_ret: r.t_ret.map(|t| TxId(t as u64)),
            kind: r.kind(),
        })
    }
}

impl Db {
    /// The live tags, by name.
    pub fn tags(&self) -> Result<Vec<TagInfo>> {
        self.now().tags()
    }

    /// Resolves a reference against the committed state.
    pub fn resolve(&self, r: &TxRef) -> Result<TxId> {
        self.now().resolve(r)
    }

    /// The as-of view of the transaction tag `name` names now.
    ///
    /// # Errors
    ///
    /// `TagNotFound`.
    pub fn at_tag(&self, name: &str) -> Result<View<'_>> {
        let t = self.resolve(&TxRef::Tag(name.to_string()))?;
        Ok(self.as_of(TimeRef::Tx(t.0)))
    }

    /// The net change between `asOf(from)` and `asOf(to)`: statements added,
    /// statements removed (with their retraction kind and transaction), and
    /// supersede pairs. Read from the rows with an event in the range, so its
    /// cost follows the size of the change, not of the database. Bookkeeping
    /// (tags, transaction metadata, `sys:restoredFrom` links) is left out
    /// unless asked for; see [`DiffOptions`].
    ///
    /// # Errors
    ///
    /// `InvalidTx`, `TagNotFound`, the budget errors, `Sqlite`.
    ///
    /// ```
    /// # use tiramemsu::*;
    /// # let dir = tempfile::tempdir().unwrap();
    /// # let db = Db::open(dir.path().join("m.db"), OpenOptions::default())?;
    /// let v = |s: &str| Value::iri(format!("urn:tiramemsu:v:{s}"));
    /// db.transact(TxOptions::default(), |tx| {
    ///     tx.assert(v("alice"), v("worksAt"), v("acme"), Valid::ALWAYS).map(|_| ())
    /// })?;
    /// db.transact(TxOptions::default(), |tx| tx.tag("start", &TxRef::Now).map(|_| ()))?;
    /// db.transact(TxOptions::default(), |tx| {
    ///     tx.assert(v("bob"), v("worksAt"), v("acme"), Valid::ALWAYS).map(|_| ())
    /// })?;
    /// let d = db.diff(&TxRef::parse("start"), &TxRef::Now, &DiffOptions::default())?;
    /// assert_eq!(d.added.len(), 1);
    /// assert_eq!(d.added[0].s, v("bob"));
    /// # Ok::<(), Error>(())
    /// ```
    // @lat: [[time-model#Checkpoints]]
    pub fn diff(&self, from: &TxRef, to: &TxRef, opts: &DiffOptions) -> Result<DiffReport> {
        let view = self.now();
        let (a, b) = (view.resolve(from)?, view.resolve(to)?);
        let ids = view.checkpoint_ids()?;
        let d: Diff = view.op(|| {
            view.either(
                |e, _| checkpoint::diff(&tm_core::sqlstore::SqlStore::new(e), a.0, b.0, &ids, opts),
                |r, _, _| checkpoint::diff(r, a.0, b.0, &ids, opts),
            )
        })?;
        let decode = |rows: &[StmtRow]| -> Result<Vec<DiffEntry>> {
            rows.iter().map(|r| view.entry(r)).collect()
        };
        Ok(DiffReport {
            from: d.from,
            to: d.to,
            added: decode(&d.added)?,
            removed: decode(&d.removed)?,
            superseded: d.superseded,
            transient: decode(&d.transient)?,
            complete: d.complete,
        })
    }

    /// Reverts the memory to `target` in one transaction (see
    /// [`Tx::revert_to`](crate::Tx::revert_to)) and returns its report.
    ///
    /// ```
    /// # use tiramemsu::*;
    /// # let dir = tempfile::tempdir().unwrap();
    /// # let db = Db::open(dir.path().join("m.db"), OpenOptions::default())?;
    /// let v = |s: &str| Value::iri(format!("urn:tiramemsu:v:{s}"));
    /// db.transact(TxOptions::default(), |tx| {
    ///     tx.assert(v("alice"), v("worksAt"), v("acme"), Valid::ALWAYS).map(|_| ())
    /// })?;
    /// db.transact(TxOptions::default(), |tx| tx.tag("clean", &TxRef::Now).map(|_| ()))?;
    /// db.transact(TxOptions::default(), |tx| {
    ///     tx.assert(v("mallory"), v("worksAt"), v("acme"), Valid::ALWAYS).map(|_| ())
    /// })?;
    /// let r = db.revert_to(&TxRef::parse("clean"), &RevertOptions::default())?;
    /// assert_eq!(r.retracted.len(), 1);
    /// // alice, the tag, and the revert's own record (tx sys:revertedTo tx1)
    /// assert_eq!(db.now().triples(None, None, None)?.len(), 3);
    /// # Ok::<(), Error>(())
    /// ```
    pub fn revert_to(&self, target: &TxRef, opts: &RevertOptions) -> Result<RevertReport> {
        let mut out = None;
        self.transact(TxOptions::default(), |tx| {
            out = Some(tx.revert_to(target, opts)?);
            Ok(())
        })?;
        Ok(out.expect("the body ran"))
    }

    /// Previews a revert to `target`: runs it as a dry run with every check a
    /// real revert runs, commit-time constraints included, and discards it.
    /// Nothing is written and no transaction number is consumed; allocated ids
    /// are burned.
    ///
    /// # Errors
    ///
    /// `InvalidTx` and `TagNotFound` for the target, `Reentrant`,
    /// `ImportInProgress`, budget errors and `Sqlite`. Write and constraint
    /// failures are the preview's [`RevertPreview::failure`].
    // @tg: implements:: [[openspec:memory-checkpoints#Revert preview]]
    pub fn preview_revert(&self, target: &TxRef, opts: &RevertOptions) -> Result<RevertPreview> {
        // an unknown target is an error, not a preview outcome
        self.resolve(target)?;
        let mut out = None;
        let r = self.transact(
            TxOptions {
                dry_run: true,
                ..TxOptions::default()
            },
            |tx| {
                out = Some(tx.revert_to(target, opts)?);
                Ok(())
            },
        );
        match r {
            Ok(_) => Ok(RevertPreview {
                report: out,
                failure: None,
            }),
            Err(e) if is_revert_failure(&e) => Ok(RevertPreview {
                report: None,
                failure: Some(e),
            }),
            Err(e) => Err(e),
        }
    }
}
