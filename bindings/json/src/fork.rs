//! Forks on the bridge (OpenSpec change `add-memory-fork`): the reads `identity`,
//! `forks` and `forkStatus`, and the operations `fork` and `discardFork`.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{json, Value as J};
use tiramemsu::{
    CopyMethod, CopyMode, Db, DiscardOptions, ForkEntry, ForkOptions, ForkState, OpenOptions,
};

use crate::checkpoint::tx_ref;
use crate::{arg, Res};

fn string(args: &J, key: &str) -> Res<Option<String>> {
    match args.get(key) {
        None | Some(J::Null) => Ok(None),
        Some(J::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(arg(format!("`{key}` must be a string"))),
    }
}

fn required(args: &J, key: &str) -> Res<String> {
    string(args, key)?.ok_or_else(|| arg(format!("`{key}` is required")))
}

fn millis(args: &J, key: &str) -> Res<Option<Duration>> {
    match args.get(key) {
        None | Some(J::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .map(|n| Some(Duration::from_millis(n)))
            .ok_or_else(|| arg(format!("`{key}` must be a non-negative integer"))),
    }
}

fn flag(args: &J, key: &str) -> Res<bool> {
    match args.get(key) {
        None | Some(J::Null) => Ok(false),
        Some(J::Bool(b)) => Ok(*b),
        Some(_) => Err(arg(format!("`{key}` must be a boolean"))),
    }
}

fn state_name(s: ForkState) -> &'static str {
    match s {
        ForkState::Active => "active",
        ForkState::Merged => "merged",
        ForkState::Expired => "expired",
        ForkState::Discarded => "discarded",
    }
}

fn entry_json(f: &ForkEntry) -> J {
    json!({
        "uuid": f.uuid,
        "label": f.label,
        "recordedIn": f.recorded_in,
        "at": f.at,
        "expires": f.expires,
        "mergedBack": f.merged_back,
        "discardedAt": f.discarded_at,
        "state": state_name(f.state),
    })
}

/// Runs one fork operation.
pub fn run(db: &Db, op: &str, args: &J) -> Res<J> {
    match op {
        "identity" => {
            let i = db.identity()?;
            Ok(json!({
                "uuid": i.uuid,
                "createdInstant": i.created_instant,
                "parent": i.parent.map(|p| json!({
                    "uuid": p.uuid,
                    "forkT": p.fork_t,
                    "baseT": p.base_t,
                    "hwStmt": p.hw_stmt,
                    "hwNode": p.hw_node,
                    "hwBnode": p.hw_bnode,
                })),
            }))
        }
        "forks" => Ok(J::Array(db.forks()?.iter().map(entry_json).collect())),
        "forkStatus" => {
            let child = Db::open(required(args, "path")?, OpenOptions::default())?;
            let s = db.fork_status(&child)?;
            Ok(json!({ "ahead": s.ahead, "behind": s.behind }))
        }
        "fork" => {
            let mut o = ForkOptions {
                label: string(args, "label")?,
                expires_in: millis(args, "expiresInMs")?,
                ..ForkOptions::default()
            };
            if !matches!(args.get("at"), None | Some(J::Null)) {
                o.at = Some(tx_ref(args, "at")?);
            }
            if let Some(t) = millis(args, "timeoutMs")? {
                o.timeout = t;
            }
            o.copy = match string(args, "copy")?.as_deref() {
                None | Some("auto") => CopyMode::Auto,
                Some("clone") => CopyMode::Clone,
                Some("full") => CopyMode::Full,
                Some(other) => return Err(arg(format!("unknown copy mode {other:?}"))),
            };
            let i = db.fork(required(args, "path")?, &o)?;
            Ok(json!({
                "uuid": i.uuid,
                "path": i.path.display().to_string(),
                "forkT": i.fork_t,
                "baseT": i.base_t,
                "recordedIn": i.recorded_in,
                "copyMethod": match i.copy_method {
                    CopyMethod::Clone => "clone",
                    CopyMethod::Full => "full",
                },
            }))
        }
        "discardFork" => {
            let uuid = required(args, "uuid")?;
            db.discard_fork(
                &uuid,
                &DiscardOptions {
                    delete_file: flag(args, "deleteFile")?,
                    path: string(args, "path")?.map(PathBuf::from),
                    force: flag(args, "force")?,
                },
            )?;
            Ok(J::Null)
        }
        other => Err(arg(format!("unknown operation {other:?}"))),
    }
}
