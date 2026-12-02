//! `tm tag`, `tm untag`, `tm tags`, `tm diff` and `tm revert` (OpenSpec change
//! `add-memory-checkpoints`). Text output is for people; `--json` prints the
//! JSON bridge forms, the same the Node and Python wrappers receive.

use std::path::Path;

use clap::Args;
use serde_json::{json, Value as J};
use tiramemsu::*;

/// Arguments of `tm diff`.
#[derive(Args)]
pub struct DiffArgs {
    pub file: std::path::PathBuf,
    /// Start: a transaction number, `now`, or a tag.
    pub from: String,
    /// End (default: now).
    #[arg(default_value = "now")]
    pub to: String,
    /// Compare by content: a revert then shows as no change.
    #[arg(long)]
    pub by_content: bool,
    /// Also list statements asserted and retracted inside the range.
    #[arg(long)]
    pub transient: bool,
    /// Also list tags, transaction metadata and restored-from links.
    #[arg(long)]
    pub bookkeeping: bool,
    /// At most this many statements.
    #[arg(long)]
    pub limit: Option<usize>,
    /// Print JSON instead of text.
    #[arg(long)]
    pub json: bool,
}

/// Arguments of `tm revert`.
#[derive(Args)]
pub struct RevertArgs {
    pub file: std::path::PathBuf,
    /// The moment to return to: a transaction number or a tag.
    pub target: String,
    /// Tag the state before the revert with this name, so it can be undone.
    #[arg(long)]
    pub tag_before: Option<String>,
    /// Show what the revert would do and write nothing.
    #[arg(long)]
    pub dry_run: bool,
    /// Print JSON instead of text.
    #[arg(long)]
    pub json: bool,
}

fn bridge(file: &Path, op: &str, args: &J) -> Result<J> {
    let db = tiramemsu_json::Database::open(&file.to_string_lossy(), &J::Null)
        .map_err(|e| Error::storage(e.to_string()))?;
    db.call(op, args).map_err(|e| Error::storage(e.to_string()))
}

fn ref_json(s: &str) -> J {
    match s.parse::<u64>() {
        Ok(n) => json!(n),
        Err(_) => json!(s),
    }
}

/// `tm tag FILE NAME [AT]`.
// @tg: implements:: [[openspec:memory-checkpoints#Checkpoint surfaces]] {confidence: partial, note: "tm CLI"}
pub fn tag(db: &Db, name: &str, at: Option<&str>) -> Result<()> {
    let at = at.map_or(TxRef::Now, TxRef::parse);
    let r = db.transact(TxOptions::default(), |tx| tx.tag(name, &at).map(|_| ()))?;
    println!(
        "tagged {} as {name:?} (in tx {})",
        db.resolve(&TxRef::parse(name))?.0,
        r.t.0
    );
    Ok(())
}

/// `tm untag FILE NAME`.
pub fn untag(db: &Db, name: &str) -> Result<()> {
    let mut t = None;
    db.transact(TxOptions::default(), |tx| {
        t = Some(tx.untag(name)?);
        Ok(())
    })?;
    println!("untagged {name:?} (was tx {})", t.expect("ran").0);
    Ok(())
}

/// `tm tags FILE`.
pub fn tags(open: impl FnOnce() -> Result<Db>, file: &Path, as_json: bool) -> Result<()> {
    if as_json {
        println!("{}", bridge(file, "tags", &json!({}))?);
        return Ok(());
    }
    let tags = open()?.tags()?;
    if tags.is_empty() {
        println!("no tags");
    }
    for t in tags {
        println!(
            "{:<24} tx {:<8} (tagged in tx {})",
            t.name, t.t.0, t.tagged_in.0
        );
    }
    Ok(())
}

fn line(sign: &str, e: &DiffEntry) -> String {
    let valid = match (e.valid.from, e.valid.to) {
        (None, None) => String::new(),
        (f, t) => format!(
            "  valid [{}, {})",
            f.map_or("-∞".into(), |x| x.to_string()),
            t.map_or("∞".into(), |x| x.to_string())
        ),
    };
    let kind = e.kind.map_or(String::new(), |k| format!("  ({k:?})"));
    format!(
        "{sign} e{:<6} {} {} {}{valid}{kind}",
        e.eid.n(),
        e.s,
        e.p,
        e.o
    )
}

/// `tm diff FILE FROM [TO]`.
pub fn diff(open: impl FnOnce() -> Result<Db>, a: &DiffArgs) -> Result<()> {
    if a.json {
        let mut args = json!({
            "from": ref_json(&a.from), "to": ref_json(&a.to),
            "byContent": a.by_content, "includeTransient": a.transient,
            "includeBookkeeping": a.bookkeeping,
        });
        if let Some(l) = a.limit {
            args["limit"] = json!(l);
        }
        println!("{}", bridge(&a.file, "diff", &args)?);
        return Ok(());
    }
    let opts = DiffOptions {
        by_content: a.by_content,
        include_transient: a.transient,
        include_bookkeeping: a.bookkeeping,
        limit: a.limit,
    };
    let d = open()?.diff(&TxRef::parse(&a.from), &TxRef::parse(&a.to), &opts)?;
    println!(
        "diff tx {} → tx {}: {} added, {} removed, {} superseded",
        d.from.0,
        d.to.0,
        d.added.len(),
        d.removed.len(),
        d.superseded.len()
    );
    for e in &d.removed {
        println!("{}", line("-", e));
    }
    for e in &d.added {
        println!("{}", line("+", e));
    }
    for e in &d.transient {
        println!("{}", line("~", e));
    }
    if !d.complete {
        println!("(cut at the limit)");
    }
    Ok(())
}

/// `tm revert FILE TARGET [--dry-run]`.
pub fn revert(open: impl FnOnce() -> Result<Db>, a: &RevertArgs) -> Result<()> {
    let target = TxRef::parse(&a.target);
    let opts = RevertOptions {
        tag_before: a.tag_before.clone(),
    };
    if a.dry_run {
        if a.json {
            let mut args = json!({ "target": ref_json(&a.target) });
            if let Some(t) = &a.tag_before {
                args["tagBefore"] = json!(t);
            }
            println!("{}", bridge(&a.file, "previewRevert", &args)?);
            return Ok(());
        }
        let p = open()?.preview_revert(&target, &opts)?;
        match (&p.report, &p.failure) {
            (Some(r), _) => println!(
                "dry run: reverting to tx {} would retract {} and restore {} statement(s); nothing written",
                r.target.0,
                r.retracted.len(),
                r.restored.len()
            ),
            (None, Some(e)) => println!("dry run: the revert would fail: {e}"),
            (None, None) => {}
        }
        return Ok(());
    }
    let r = open()?.revert_to(&target, &opts)?;
    if a.json {
        println!(
            "{}",
            json!({
                "t": r.t.0, "target": r.target.0,
                "retracted": r.retracted.iter().map(|e| e.n()).collect::<Vec<_>>(),
                "restored": r.restored.iter().map(|(x, y)| json!({"from": x.n(), "to": y.n()})).collect::<Vec<_>>(),
                "erased": r.erased.iter().map(|e| e.n()).collect::<Vec<_>>(),
            })
        );
    } else {
        println!(
            "reverted to tx {} in tx {}: retracted {}, restored {}",
            r.target.0,
            r.t.0,
            r.retracted.len(),
            r.restored.len()
        );
    }
    Ok(())
}
