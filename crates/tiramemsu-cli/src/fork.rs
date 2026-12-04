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
        if a.delete.is_some() { " and deleted its file" } else { "" }
    );
    Ok(())
}
