//! `tm fork`, `tm forks` and `tm discard-fork` (OpenSpec change `add-memory-fork`).

use std::path::PathBuf;
use std::time::Duration;

use clap::{Args, ValueEnum};
use serde_json::json;
use tiramemsu::*;

/// How `tm fork` may copy the file.
#[derive(Copy, Clone, ValueEnum)]
pub enum CopyArg {
    /// Clone where the file system can, else copy in full.
    Auto,
    /// Clone or fail.
    Clone,
    /// Always copy in full.
    Full,
}

/// Arguments of `tm fork`.
#[derive(Args)]
pub struct ForkArgs {
    /// The database to fork.
    pub file: PathBuf,
    /// The new file; it must not exist.
    pub dst: PathBuf,
    /// A name for the fork (letters, digits, `.`, `_`, `-`).
    #[arg(long)]
    pub label: Option<String>,
    /// Start from this tag or transaction instead of the present.
    #[arg(long)]
    pub at: Option<String>,
    /// The fork is listed as expired after this many seconds.
    #[arg(long)]
    pub expires_in: Option<u64>,
    /// How to copy the file.
    #[arg(long, value_enum, default_value = "auto")]
    pub copy: CopyArg,
    /// Print JSON instead of text.
    #[arg(long)]
    pub json: bool,
}

/// Arguments of `tm discard-fork`.
#[derive(Args)]
pub struct DiscardArgs {
    /// The parent database.
    pub file: PathBuf,
    /// The fork's UUID (see `tm forks`).
    pub uuid: String,
    /// Also delete the fork's file, found here.
    #[arg(long, value_name = "PATH")]
    pub delete: Option<PathBuf>,
    /// Delete even with unmerged transactions, or when the file cannot be checked.
    #[arg(long)]
    pub force: bool,
}

/// Arguments of `tm prune-forks`.
#[derive(Args)]
pub struct PruneArgs {
    /// The parent database.
    pub file: PathBuf,
    /// The directory that holds its forks.
    pub dir: PathBuf,
    /// Delete files discarded or expired at least this many seconds ago.
    #[arg(long, default_value_t = 86_400)]
    pub grace: u64,
    /// Show what would be deleted and delete nothing.
    #[arg(long)]
    pub dry_run: bool,
}

/// `tm forks FILE --orphans DIR`: forks in `dir` the parent never recorded.
pub fn orphans(db: &Db, dir: &std::path::Path) -> Result<()> {
    let found: Vec<_> = db
        .scan_forks(dir)?
        .into_iter()
        .filter(|f| f.entry.is_none())
        .collect();
    if found.is_empty() {
        println!("no orphans");
    }
    for f in found {
        println!("{}  {}", f.uuid, f.path.display());
    }
    Ok(())
}

/// `tm prune-forks FILE DIR`: delete the files of this parent's forks that have
/// been discarded or expired for longer than the grace period, and no other file.
pub fn prune(db: &Db, a: &PruneArgs) -> Result<()> {
    let grace = i64::try_from(a.grace)
        .unwrap_or(i64::MAX)
        .saturating_mul(1000);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    let mut n = 0;
    for f in db.scan_forks(&a.dir)? {
        let Some(e) = f.entry else { continue };
        let since = match e.state {
            ForkState::Discarded => e.discarded_at,
            ForkState::Expired => e.expires,
            ForkState::Rebased => e.rebased_at,
            _ => None,
        };
        if since.is_none_or(|t| now.saturating_sub(t) < grace) {
            continue;
        }
        println!(
            "{} {}",
            if a.dry_run {
                "would delete"
            } else {
                "deleting"
            },
            f.path.display()
        );
        if !a.dry_run {
            db.discard_fork(
                &e.uuid,
                &DiscardOptions {
                    delete_file: true,
                    path: Some(f.path),
                    force: true,
                },
            )?;
        }
        n += 1;
    }
    println!("{n} fork file(s)");
    Ok(())
}

/// `tm fork FILE DST`.
pub fn fork(db: &Db, a: &ForkArgs) -> Result<()> {
    let info = db.fork(
        &a.dst,
        &ForkOptions {
            label: a.label.clone(),
            expires_in: a.expires_in.map(Duration::from_secs),
            at: a.at.as_deref().map(TxRef::parse),
            copy: match a.copy {
                CopyArg::Auto => CopyMode::Auto,
                CopyArg::Clone => CopyMode::Clone,
                CopyArg::Full => CopyMode::Full,
            },
            ..ForkOptions::default()
        },
    )?;
    let method = match info.copy_method {
        CopyMethod::Clone => "clone",
        CopyMethod::Full => "full copy",
    };
    if a.json {
        println!(
            "{}",
            json!({
                "uuid": info.uuid, "path": info.path.display().to_string(),
                "forkT": info.fork_t, "baseT": info.base_t,
                "recordedIn": info.recorded_in, "copyMethod": method,
            })
        );
    } else {
        println!(
            "forked {} at tx {} ({method}); fork {}",
            info.path.display(),
            info.fork_t,
            info.uuid
        );
    }
    Ok(())
}

/// `tm forks FILE`.
pub fn forks(db: &Db, as_json: bool) -> Result<()> {
    let list = db.forks()?;
    if as_json {
        let rows: Vec<_> = list
            .iter()
            .map(|f| {
                json!({
                    "uuid": f.uuid, "label": f.label, "recordedIn": f.recorded_in,
                    "at": f.at, "expires": f.expires, "mergedBack": f.merged_back,
                    "state": format!("{:?}", f.state).to_lowercase(),
                })
            })
            .collect();
        println!("{}", serde_json::Value::Array(rows));
        return Ok(());
    }
    if list.is_empty() {
        println!("no forks");
    }
    for f in list {
        println!(
            "{}  {:<10} {:<24} (tx {})",
            f.uuid,
            format!("{:?}", f.state).to_lowercase(),
            f.label.as_deref().unwrap_or("-"),
            f.recorded_in
        );
    }
    Ok(())
}

/// `tm discard-fork FILE UUID`.
pub fn discard(db: &Db, a: &DiscardArgs) -> Result<()> {
    db.discard_fork(
        &a.uuid,
        &DiscardOptions {
            delete_file: a.delete.is_some(),
            path: a.delete.clone(),
            force: a.force,
        },
    )?;
    println!(
        "discarded {}{}",
        a.uuid,
        if a.delete.is_some() {
            " and deleted its file"
        } else {
            ""
        }
    );
    Ok(())
}

/// Conflict preference for `tm merge-back`.
#[derive(Copy, Clone, ValueEnum)]
pub enum PreferArg {
    /// Keep parent's value.
    Parent,
    /// Prefer child's value.
    Child,
}

/// Arguments of `tm merge-back`.
#[derive(Args)]
pub struct MergeBackArgs {
    /// The parent database.
    pub parent: PathBuf,
    /// The child fork database.
    pub child: PathBuf,
    /// Preview without committing.
    #[arg(long)]
    pub dry_run: bool,
    /// Require the apply digest to equal this preview digest.
    #[arg(long)]
    pub expect: Option<String>,
    /// Conflict resolution preference (`parent` or `child`).
    #[arg(long, value_enum)]
    pub prefer: Option<PreferArg>,
    /// Merge only statements in these graph IRIs (repeatable).
    #[arg(long = "filter-graph")]
    pub filter_graph: Vec<String>,
    /// Merge only statements with these predicate IRIs (repeatable).
    #[arg(long = "filter-predicate")]
    pub filter_predicate: Vec<String>,
    /// Allow merging an expired fork.
    #[arg(long)]
    pub allow_expired: bool,
    /// Erase in the parent the data subjects the fork erased (destroy their keys).
    #[arg(long)]
    pub propagate_erasure: bool,
    /// Skip creating the automatic pre-merge tag.
    #[arg(long)]
    pub no_tag: bool,
    /// Read the child only up to this transaction.
    #[arg(long)]
    pub through: Option<u64>,
    /// Print JSON instead of text.
    #[arg(long)]
    pub json: bool,
}

/// Arguments of `tm decline-merge`.
#[derive(Args)]
pub struct DeclineMergeArgs {
    /// The parent database.
    pub parent: PathBuf,
    /// Fork UUID.
    pub fork: String,
    /// Reason for declining.
    pub reason: String,
}

/// Arguments of `tm undo-merge`.
#[derive(Args)]
pub struct UndoMergeArgs {
    /// The parent database.
    pub parent: PathBuf,
    /// Fork UUID.
    pub fork: String,
    /// Merge transaction number to undo.
    pub merge_t: u64,
    /// Preview without committing.
    #[arg(long)]
    pub dry_run: bool,
    /// Print JSON instead of text.
    #[arg(long)]
    pub json: bool,
}

/// `tm merge-back PARENT CHILD`.
pub fn merge_back(parent: &Db, child: &Db, a: &MergeBackArgs) -> Result<()> {
    let mut opts = MergeBackOptions {
        on_conflict: match a.prefer {
            None => OnConflict::KeepBoth,
            Some(PreferArg::Parent) => OnConflict::PreferParent,
            Some(PreferArg::Child) => OnConflict::PreferChild,
        },
        tag_before: if a.no_tag {
            TagBefore::None
        } else {
            TagBefore::Auto
        },
        through: a.through,
        expect: a.expect.clone(),
        allow_expired: a.allow_expired,
        propagate_erasure: a.propagate_erasure,
        ..MergeBackOptions::default()
    };
    if !a.filter_graph.is_empty() || !a.filter_predicate.is_empty() {
        opts.filter = Some(MergeFilter {
            graphs: a.filter_graph.clone(),
            predicates: a.filter_predicate.clone(),
        });
    }
    let rep = if a.dry_run {
        parent.preview_merge_back(child, &opts)?
    } else {
        parent.merge_back(child, &opts)?
    };
    if a.json {
        println!("{}", tiramemsu_json::fork::merge_report_json(&rep, None));
    } else {
        let mode = if a.dry_run { "preview" } else { "merged" };
        println!(
            "{mode} fork {} (tx {}..={}): +{} inserted, ={} existing, -{} retracted, {} cascaded, {} layers_lost, {} conflicts, clean={}",
            rep.fork,
            rep.from,
            rep.through,
            rep.inserted.len(),
            rep.existing.len(),
            rep.retracted.len(),
            rep.cascaded.len(),
            rep.layers_lost.len(),
            rep.conflicts.len(),
            rep.clean,
        );
        println!("digest: {}", rep.digest);
        if let Some(t) = rep.merge_t {
            println!("merge_t: {t}");
        }
        if let Some(tag) = &rep.tag {
            println!("tag: {tag}");
        }
        for s in &rep.erased_in_child {
            let done = rep.erasures_propagated.contains(s);
            println!(
                "erased in the fork: {s}{}",
                if done {
                    " (erased here too)"
                } else {
                    " (still readable here; use --propagate-erasure)"
                }
            );
        }
        if rep.erased_skipped > 0 {
            println!(
                "{} erased value(s) of the fork were left out",
                rep.erased_skipped
            );
        }
    }
    Ok(())
}

/// `tm merge-requests PARENT`.
pub fn merge_requests(parent: &Db, as_json: bool) -> Result<()> {
    let list = parent.merge_requests()?;
    if as_json {
        let arr: Vec<_> = list
            .iter()
            .map(tiramemsu_json::fork::merge_request_json)
            .collect();
        println!("{}", serde_json::Value::Array(arr));
        return Ok(());
    }
    if list.is_empty() {
        println!("no pending merge requests");
    }
    for r in list {
        println!(
            "{}  {:<20} through={}  digest={}  {}",
            r.fork,
            r.label.as_deref().unwrap_or("-"),
            r.through,
            &r.digest[..r.digest.len().min(12)],
            r.note.as_deref().unwrap_or("")
        );
    }
    Ok(())
}

/// `tm decline-merge PARENT FORK REASON`.
pub fn decline_merge(parent: &Db, a: &DeclineMergeArgs) -> Result<()> {
    parent.decline_merge_back(&a.fork, &a.reason)?;
    println!("declined merge request for {}: {}", a.fork, a.reason);
    Ok(())
}

/// `tm undo-merge PARENT FORK MERGE_T`.
pub fn undo_merge(parent: &Db, a: &UndoMergeArgs) -> Result<()> {
    let rep = if a.dry_run {
        parent.preview_undo_merge_back(&a.fork, a.merge_t)?
    } else {
        parent.undo_merge_back(&a.fork, a.merge_t)?
    };
    if a.json {
        println!("{}", tiramemsu_json::fork::undo_report_json(&rep, None));
    } else {
        let mode = if a.dry_run { "preview undo" } else { "undid" };
        println!(
            "{mode} merge tx {} of fork {}: -{} retracted, {} cascaded, +{} restored, {} not_restored",
            rep.merge_t,
            rep.fork,
            rep.retracted.len(),
            rep.cascaded.len(),
            rep.restored.len(),
            rep.not_restored.len(),
        );
    }
    Ok(())
}

/// Arguments of `tm rebase`.
#[derive(Args)]
pub struct RebaseArgs {
    /// The parent database.
    pub parent: PathBuf,
    /// The old fork database to rebase.
    pub old: PathBuf,
    /// The new fork file to create (required unless `--dry-run`).
    pub dst: Option<PathBuf>,
    /// Preview the rebase without writing any file or lineage.
    #[arg(long)]
    pub dry_run: bool,
    /// Conflict resolution (`keep-both`, `prefer-parent`, `prefer-child`).
    #[arg(long, value_name = "MODE")]
    pub prefer: Option<String>,
    /// How to handle derived statements (`carry` or `skip`).
    #[arg(long, default_value = "carry")]
    pub derived: String,
    /// How to copy the parent file.
    #[arg(long, value_enum, default_value = "auto")]
    pub copy: CopyArg,
    /// Allow rebasing an expired fork.
    #[arg(long)]
    pub allow_expired: bool,
    /// Override the label on the new fork (default: move the old fork's label).
    #[arg(long)]
    pub label: Option<String>,
    /// Print JSON instead of text.
    #[arg(long)]
    pub json: bool,
}

/// `tm rebase PARENT OLD [DST]`.
pub fn rebase(parent: &Db, old: &Db, a: &RebaseArgs) -> Result<()> {
    let on_conflict = match a.prefer.as_deref() {
        None => OnConflict::KeepBoth,
        Some("parent") | Some("prefer-parent") => OnConflict::PreferParent,
        Some("child") | Some("prefer-child") => OnConflict::PreferChild,
        Some("keep-both") => OnConflict::KeepBoth,
        Some(other) => {
            return Err(Error::InvalidArgument(format!(
                "unknown --prefer value {other:?} (expected parent, child, or keep-both)"
            )))
        }
    };
    let derived = DerivedMode::parse(&a.derived)
        .ok_or_else(|| Error::InvalidArgument(format!("unknown --derived mode {:?}", a.derived)))?;
    let opts = RebaseOptions {
        on_conflict,
        derived,
        copy: match a.copy {
            CopyArg::Auto => CopyMode::Auto,
            CopyArg::Clone => CopyMode::Clone,
            CopyArg::Full => CopyMode::Full,
        },
        allow_expired: a.allow_expired,
        label: a.label.clone(),
        ..RebaseOptions::default()
    };
    let rep = if a.dry_run {
        parent.preview_rebase(old, &opts)?
    } else {
        let dst = a.dst.as_ref().ok_or_else(|| {
            Error::InvalidArgument("destination path DST is required unless --dry-run".to_string())
        })?;
        parent.rebase(old, dst, &opts)?
    };
    if a.json {
        println!("{}", tiramemsu_json::fork::rebase_report_json(&rep, None));
    } else {
        let mode = if a.dry_run {
            "preview rebase"
        } else {
            "rebased"
        };
        println!(
            "{mode} fork {} -> {} (at parent tx {}, copy={:?}): +{} inserted, ={} existing, -{} retracted, {} cascaded, {} conflicts",
            rep.old_fork,
            if rep.new_fork.is_empty() { "-" } else { &rep.new_fork },
            rep.fork_t,
            rep.copy_method,
            rep.inserted.len(),
            rep.existing.len(),
            rep.retracted.len(),
            rep.cascaded.len(),
            rep.conflicts.len(),
        );
    }
    Ok(())
}

/// Arguments of `tm erase`.
#[derive(Args)]
pub struct EraseArgs {
    /// The database.
    pub file: PathBuf,
    /// The data subject (an IRI) whose sealing key is destroyed.
    pub subject: String,
    /// Also erase it in every fork of the database found in DIR that opens.
    #[arg(long, value_name = "DIR")]
    pub with_forks: Option<PathBuf>,
}

/// `tm erase FILE SUBJECT [--with-forks DIR]`: crypto-shred a data subject and the
/// copies of its key that forks hold. Fails (after doing what it can) when a fork
/// that holds the key could not be erased, naming it.
// @tg: implements:: [[openspec:memory-fork#Erasure reports forks holding a key]]
pub fn erase(db: &Db, a: &EraseArgs) -> Result<()> {
    let subject = Value::iri(a.subject.clone());
    let report = db.transact(TxOptions::default(), |tx| {
        tx.erase_subject(subject.clone()).map(|_| ())
    })?;
    println!(
        "{} in {}",
        if report.erased.is_empty() {
            "no key to destroy"
        } else {
            "destroyed the key"
        },
        a.file.display()
    );
    let mut holding: Vec<String> = report.forks_holding_key.clone();
    if let Some(dir) = &a.with_forks {
        for f in db.scan_forks(dir)? {
            if !holding.contains(&f.uuid) {
                continue;
            }
            let done = Db::open(&f.path, OpenOptions::default()).and_then(|child| {
                child.transact(TxOptions::default(), |tx| {
                    tx.erase_subject(subject.clone()).map(|_| ())
                })
            });
            match done {
                Ok(_) => {
                    println!("erased in fork {} ({})", f.uuid, f.path.display());
                    holding.retain(|u| u != &f.uuid);
                }
                Err(e) => println!(
                    "could not erase in fork {} ({}): {e}",
                    f.uuid,
                    f.path.display()
                ),
            }
        }
    }
    if holding.is_empty() {
        return Ok(());
    }
    for u in &holding {
        println!("fork {u} still holds the key");
    }
    Err(Error::unsupported(format!(
        "{} fork(s) still hold the key; erase them too",
        holding.len()
    )))
}
