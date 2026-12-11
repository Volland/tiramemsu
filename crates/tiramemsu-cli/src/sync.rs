//! `tm make-peer`, `tm set-origin` and `tm sync export|preview|apply` (OpenSpec change
//! `add-memory-merge`). Change sets are `tiramemsu-changeset/1` JSON files that the
//! host moves; there is no transport.

use std::path::PathBuf;

use clap::{Args, Subcommand};
use tiramemsu::*;

/// Arguments of `tm make-peer`.
#[derive(Args)]
pub struct MakePeerArgs {
    /// The parent database.
    pub parent: PathBuf,
    /// Its fork, which becomes a peer.
    pub child: PathBuf,
}

/// Arguments of `tm set-origin`.
#[derive(Args)]
pub struct SetOriginArgs {
    /// A database without a lineage parent.
    pub file: PathBuf,
    /// Its origin number (1 to 4095), set once.
    pub origin: u16,
}

/// `tm sync`: exchange change sets with a peer.
#[derive(Subcommand)]
pub enum SyncCmd {
    /// Write the changes of a database since a transaction as a change set.
    Export {
        file: PathBuf,
        /// Export transactions after this one (default: since the last export to
        /// `--peer`, else everything).
        #[arg(long)]
        since: Option<u64>,
        /// The receiving peer's UUID: its own assertions are left out.
        #[arg(long)]
        peer: Option<String>,
        /// Keep only statements in these graphs (whole closures; repeatable).
        #[arg(long = "graph")]
        graphs: Vec<String>,
        /// Keep only statements with these predicates (whole closures; repeatable).
        #[arg(long = "predicate")]
        predicates: Vec<String>,
        /// Leave out the metadata of the origin transactions.
        #[arg(long)]
        no_metadata: bool,
        /// Write to this file instead of standard output.
        #[arg(long, short)]
        out: Option<PathBuf>,
    },
    /// Show what merging a change set would do, and write nothing.
    Preview {
        file: PathBuf,
        /// The change set (a JSON file).
        changeset: PathBuf,
        /// Fail when more of this file's own statements would be retracted.
        #[arg(long)]
        max_retracts_local: Option<usize>,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Merge a change set. Refuses any retraction of this file's own statements
    /// unless `--accept-retractions` is given.
    Apply {
        file: PathBuf,
        /// The change set (a JSON file).
        changeset: PathBuf,
        /// Allow the merge to retract statements this file originated.
        #[arg(long)]
        accept_retractions: bool,
        /// With `--accept-retractions`, allow at most this many.
        #[arg(long)]
        max_retracts_local: Option<usize>,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
}

/// `tm make-peer PARENT CHILD`.
pub fn make_peer(parent: &Db, child: &Db) -> Result<()> {
    let a = parent.make_peer(child)?;
    println!(
        "{} is origin {}{}",
        a.uuid,
        a.origin,
        if a.new { "" } else { " (already)" }
    );
    Ok(())
}

/// `tm set-origin FILE N`.
pub fn set_origin(db: &Db, n: u16) -> Result<()> {
    db.set_origin(n)?;
    println!("origin {n}");
    Ok(())
}

fn read_changeset(path: &PathBuf) -> Result<ChangeSet> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| Error::storage(format!("{}: {e}", path.display())))?;
    let j: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| Error::InvalidArgument(format!("{}: not JSON: {e}", path.display())))?;
    ChangeSet::from_json(&j)
}

fn summary(r: &MergeReport) -> String {
    format!(
        "{} inserted, {} unchanged, {} retracted, {} cascaded, {} late arrivals, {} retractions of own statements",
        r.inserted.len(),
        r.unchanged,
        r.retracted.len(),
        r.cascaded.len(),
        r.late_arrivals.len(),
        r.retracts_local.len(),
    )
}

/// Runs a `tm sync` subcommand; `open` opens a database file.
pub fn sync(cmd: SyncCmd, open: impl Fn(&PathBuf) -> Result<Db>) -> Result<()> {
    match cmd {
        SyncCmd::Export {
            file,
            since,
            peer,
            graphs,
            predicates,
            no_metadata,
            out,
        } => {
            let db = open(&file)?;
            let opts = ExportOptions {
                filter: (!graphs.is_empty() || !predicates.is_empty())
                    .then_some(ExportFilter { graphs, predicates }),
                peer: peer.clone(),
                metadata: !no_metadata,
            };
            let cs = match (&peer, since) {
                (Some(uuid), None) => db.export_changes_for(uuid, &opts)?,
                (_, since) => db.export_changes(since.unwrap_or(0), &opts)?,
            };
            let text = serde_json::to_string_pretty(&cs.to_json()).expect("JSON");
            match out {
                Some(p) => std::fs::write(&p, text)
                    .map_err(|e| Error::storage(format!("{}: {e}", p.display())))?,
                None => println!("{text}"),
            }
            Ok(())
        }
        SyncCmd::Preview {
            file,
            changeset,
            max_retracts_local,
            json,
        } => {
            let db = open(&file)?;
            let cs = read_changeset(&changeset)?;
            let p = db.preview_merge(&cs, &MergeOptions { max_retracts_local })?;
            if json {
                println!(
                    "{}",
                    serde_json::json!({
                        "wouldCommit": p.would_commit(),
                        "failure": p.failure.as_ref().map(|e| e.to_string()),
                        "violations": p.report.as_ref().map_or(0, |r| r.constraint_violations.len()),
                        "merge": p.merge.as_ref().map(|m| tiramemsu_json::sync::merge_report_json(m)),
                    })
                );
            } else if let Some(e) = &p.failure {
                println!("would fail: {e}");
            } else if let Some(m) = &p.merge {
                println!("would merge: {}", summary(m));
                for e in &m.retracts_local {
                    println!("  retracts own statement {}", Value::Stmt(*e).lexical());
                }
                if let Some(r) = &p.report {
                    for v in &r.constraint_violations {
                        println!("  constraint violation: {v:?}");
                    }
                }
            }
            Ok(())
        }
        SyncCmd::Apply {
            file,
            changeset,
            accept_retractions,
            max_retracts_local,
            json,
        } => {
            let db = open(&file)?;
            let cs = read_changeset(&changeset)?;
            let max = if accept_retractions {
                max_retracts_local
            } else {
                Some(0)
            };
            let r = db.merge(
                &cs,
                &MergeOptions {
                    max_retracts_local: max,
                },
            )?;
            if json {
                println!("{}", tiramemsu_json::sync::merge_report_json(&r));
            } else {
                println!("merged: {}", summary(&r));
            }
            Ok(())
        }
    }
}
