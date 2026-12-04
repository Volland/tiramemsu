//! Branches: forks of the configured database that agents make and work in
//! through the server (OpenSpec change `add-memory-fork`, D81).
//!
//! An agent never names a path. The `fork` tool puts a fork in the fork
//! directory under a generated name, every other tool takes an optional
//! `branch` (a fork label or UUID) and runs on that fork, and discarded or
//! expired forks are deleted after a grace period.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{json, Map, Value as J};
use tiramemsu_json::Database;

use crate::config::Config;
use crate::tools::{ToolError, PATH_KEYS};

/// The open forks, by UUID.
#[derive(Debug, Default)]
pub(crate) struct Branches {
    open: Mutex<HashMap<String, Database>>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// The fork directory of `config`.
pub(crate) fn fork_dir(config: &Config) -> PathBuf {
    config.fork_dir.clone().unwrap_or_else(|| {
        config
            .db
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .join("forks")
    })
}

/// The generated file name of a fork: `<label>-<first 8 of the uuid>.tm`.
fn file_of(config: &Config, label: Option<&str>, uuid: &str) -> PathBuf {
    let short: String = uuid.chars().take(8).collect();
    fork_dir(config).join(format!("{}-{short}.tm", label.unwrap_or("fork")))
}

fn str_of<'a>(j: &'a J, k: &str) -> Option<&'a str> {
    j.get(k).and_then(J::as_str)
}

fn open_db(config: &Config, path: &Path) -> Result<Database, ToolError> {
    let p = path
        .to_str()
        .ok_or_else(|| ToolError::new("InvalidArgument", "the fork path is not UTF-8"))?;
    Ok(Database::open(p, &json!({ "textIndex": config.text_index }))?)
}

impl Branches {
    fn list(db: &Database) -> Result<Vec<J>, ToolError> {
        match db.call("forks", &J::Null)? {
            J::Array(a) => Ok(a),
            _ => Ok(Vec::new()),
        }
    }

    /// Finds the live fork named by `branch`, a label or UUID. Discarded and
    /// expired forks are not live.
    fn resolve(db: &Database, branch: &str) -> Result<J, ToolError> {
        let unknown = || {
            ToolError::new(
                "UnknownFork",
                format!("{branch:?} is not the label or UUID of a live fork of this database"),
            )
        };
        if branch.is_empty() {
            return Err(unknown());
        }
        Branches::list(db)?
            .into_iter()
            .filter(|f| matches!(str_of(f, "state"), Some("active" | "merged")))
            .find(|f| str_of(f, "label") == Some(branch) || str_of(f, "uuid") == Some(branch))
            .ok_or_else(unknown)
    }

    /// Runs `f` on the fork named `branch`, opening its file if needed.
    // @tg: implements:: [[openspec:memory-fork#Agents work in a branch through the server]]
    // @tg: implements:: [[openspec:mcp-memory-adapter#Explicit local configuration]]
    pub(crate) fn with<R>(
        &self,
        db: &Database,
        config: &Config,
        branch: &str,
        f: impl FnOnce(&Database, &str) -> R,
    ) -> Result<R, ToolError> {
        let entry = Branches::resolve(db, branch)?;
        let uuid = str_of(&entry, "uuid").unwrap_or_default().to_string();
        let label = str_of(&entry, "label").map(str::to_string);
        let mut open = self.open.lock().unwrap_or_else(|p| p.into_inner());
        if !open.contains_key(&uuid) {
            let path = file_of(config, label.as_deref(), &uuid);
            if !path.is_file() {
                return Err(ToolError::new(
                    "UnknownFork",
                    format!("the file of fork {branch:?} is not in the fork directory"),
                ));
            }
            let child = open_db(config, &path)?;
            let id = child.call("identity", &J::Null)?;
            if str_of(&id, "uuid") != Some(uuid.as_str()) {
                return Err(ToolError::new(
                    "UnknownFork",
                    format!("the file of fork {branch:?} has another identity"),
                ));
            }
            open.insert(uuid.clone(), child);
        }
        let child = open.get(&uuid).expect("just opened");
        Ok(f(child, label.as_deref().unwrap_or(&uuid)))
    }

    fn close(&self, uuid: &str) {
        self.open
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(uuid);
    }

    /// Deletes the files of forks discarded or expired for longer than the grace
    /// period, and records the discard of expired ones. Touches only files this
    /// database's forks have in the fork directory.
    pub(crate) fn prune(&self, db: &Database, config: &Config) -> Result<usize, ToolError> {
        let grace = i64::try_from(config.fork_grace_secs)
            .unwrap_or(i64::MAX)
            .saturating_mul(1000);
        let now = now_ms();
        let mut removed = 0;
        for f in Branches::list(db)? {
            let uuid = str_of(&f, "uuid").unwrap_or_default().to_string();
            let since = match str_of(&f, "state") {
                Some("discarded") => f.get("discardedAt").and_then(J::as_i64),
                Some("expired") => f.get("expires").and_then(J::as_i64),
                _ => None,
            };
            let Some(since) = since else { continue };
            if now.saturating_sub(since) < grace {
                continue;
            }
            self.close(&uuid);
            let path = file_of(config, str_of(&f, "label"), &uuid);
            if path.is_file() {
                let _ = std::fs::remove_file(&path);
                for ext in ["-wal", "-shm"] {
                    let mut n = path.as_os_str().to_os_string();
                    n.push(ext);
                    let _ = std::fs::remove_file(PathBuf::from(n));
                }
                removed += 1;
            }
            if str_of(&f, "state") == Some("expired") {
                db.call("discardFork", &json!({ "uuid": uuid }))?;
            }
        }
        Ok(removed)
    }
}

fn check_keys(tool: &str, args: &J, allowed: &[&str]) -> Result<Map<String, J>, ToolError> {
    let o = match args {
        J::Null => Map::new(),
        J::Object(o) => o.clone(),
        _ => return Err(ToolError::new("InvalidArgument", "tool arguments must be an object")),
    };
    for k in o.keys() {
        if PATH_KEYS.contains(&k.as_str()) {
            return Err(ToolError::new(
                "PathNotAllowed",
                format!("argument {k:?} would select a file; forks live in the server's fork directory"),
            ));
        }
        if !allowed.contains(&k.as_str()) {
            return Err(ToolError::new(
                "InvalidArgument",
                format!("{tool} takes no argument {k:?}"),
            ));
        }
    }
    Ok(o)
}

/// The fork tools: `fork`, `forks`, `discard_fork`. `None` for any other name.
pub(crate) fn call(
    branches: &Branches,
    db: &Database,
    config: &Config,
    name: &str,
    args: &J,
) -> Option<Result<J, ToolError>> {
    let read_only = |what: &str| {
        config.read_only.then(|| {
            ToolError::new(
                "ReadOnly",
                format!("{what} writes, and this server is read-only"),
            )
        })
    };
    Some(match name {
        "forks" => check_keys(name, args, &[]).and_then(|_| {
            let list: Vec<J> = Branches::list(db)?
                .into_iter()
                .map(|f| {
                    json!({
                        "uuid": f["uuid"], "label": f["label"], "state": f["state"],
                        "expires": f["expires"], "at": f["at"], "mergedBack": f["mergedBack"],
                    })
                })
                .collect();
            Ok(json!({ "forks": list }))
        }),
        "fork" => match read_only(name) {
            Some(e) => Err(e),
            None => fork(branches, db, config, args),
        },
        "discard_fork" => match read_only(name) {
            Some(e) => Err(e),
            None => discard(branches, db, config, args),
        },
        _ => return None,
    })
}

// @tg: implements:: [[openspec:memory-fork#Agents fork only into the fork directory]]
// @tg: implements:: [[openspec:memory-fork#Agent forks are bounded and reclaimed]]
fn fork(branches: &Branches, db: &Database, config: &Config, args: &J) -> Result<J, ToolError> {
    let a = check_keys("fork", args, &["label", "expiresInSeconds", "at"])?;
    let label = a
        .get("label")
        .and_then(J::as_str)
        .ok_or_else(|| ToolError::new("InvalidArgument", "fork needs a label"))?;
    branches.prune(db, config)?;
    let live = Branches::list(db)?
        .iter()
        .filter(|f| matches!(str_of(f, "state"), Some("active" | "expired")))
        .count();
    if live >= config.max_forks {
        return Err(ToolError::new(
            "ForkLimit",
            format!("{live} forks are open and the limit is {}", config.max_forks),
        ));
    }
    let ttl = match a.get("expiresInSeconds") {
        None | Some(J::Null) => config.fork_ttl_secs,
        Some(v) => v
            .as_u64()
            .ok_or_else(|| ToolError::new("InvalidArgument", "expiresInSeconds must be a non-negative integer"))?
            .min(config.fork_ttl_secs),
    };
    let dir = fork_dir(config);
    std::fs::create_dir_all(&dir)
        .map_err(|e| ToolError::new("ForkFailed", format!("cannot create the fork directory: {e}")))?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let staging = dir.join(format!(".{nanos}.new"));
    let mut call = json!({
        "path": staging.display().to_string(),
        "label": label,
        "expiresInMs": ttl.saturating_mul(1000),
    });
    if let Some(at) = a.get("at").filter(|v| !v.is_null()) {
        call["at"] = at.clone();
    }
    let info = db.call("fork", &call)?;
    let uuid = str_of(&info, "uuid").unwrap_or_default().to_string();
    let final_path = file_of(config, Some(label), &uuid);
    if let Err(e) = std::fs::rename(&staging, &final_path) {
        let _ = std::fs::remove_file(&staging);
        let _ = db.call("discardFork", &json!({ "uuid": uuid }));
        return Err(ToolError::new("ForkFailed", format!("cannot place the fork: {e}")));
    }
    Ok(json!({
        "uuid": uuid,
        "label": label,
        "forkT": info["forkT"],
        "baseT": info["baseT"],
        "ttlSeconds": ttl,
    }))
}

fn discard(branches: &Branches, db: &Database, config: &Config, args: &J) -> Result<J, ToolError> {
    let a = check_keys("discard_fork", args, &["branch"])?;
    let branch = a
        .get("branch")
        .and_then(J::as_str)
        .ok_or_else(|| ToolError::new("InvalidArgument", "discard_fork needs a branch"))?;
    let entry = Branches::list(db)?
        .into_iter()
        .filter(|f| str_of(f, "state") != Some("discarded"))
        .find(|f| str_of(f, "label") == Some(branch) || str_of(f, "uuid") == Some(branch))
        .ok_or_else(|| {
            ToolError::new(
                "UnknownFork",
                format!("{branch:?} is not the label or UUID of a live fork of this database"),
            )
        })?;
    let uuid = str_of(&entry, "uuid").unwrap_or_default().to_string();
    branches.close(&uuid);
    // records the discard; the file stays until the grace period ends
    db.call("discardFork", &json!({ "uuid": uuid }))?;
    let _ = config;
    Ok(json!({ "uuid": uuid, "label": entry["label"], "state": "discarded" }))
}

/// The MCP definitions of the fork tools offered under `config`.
pub(crate) fn definitions(config: &Config) -> Vec<J> {
    let tool = |name: &str, title: &str, description: &str, props: J, required: J, writes: bool| {
        json!({
            "name": name,
            "title": title,
            "description": description,
            "inputSchema": {
                "type": "object", "properties": props, "required": required,
                "additionalProperties": false,
            },
            "annotations": {
                "title": title, "readOnlyHint": !writes, "destructiveHint": false,
                "idempotentHint": false, "openWorldHint": false,
            },
        })
    };
    let mut out = vec![tool(
        "forks",
        "List forks",
        "List this memory's forks (branches) with label, state and expiry. Pass a label as \
         `branch` to any other tool to work in that fork.",
        json!({}),
        json!([]),
        false,
    )];
    if !config.read_only {
        out.push(tool(
            "fork",
            "Fork memory",
            "Make a branch: a copy of this memory you can read and write with `branch: <label>` \
             without touching the original. The label is required (letters, digits, '.', '_', '-'). \
             `at` starts from a tag or transaction. A fork expires; discard it when done.",
            json!({
                "label": { "type": "string", "description": "1-64 of letters, digits, '.', '_', '-'." },
                "expiresInSeconds": { "type": "integer", "minimum": 0, "description": "Lifetime; the server's limit applies." },
                "at": { "type": ["string", "integer"], "description": "A tag or transaction to start from." },
            }),
            json!(["label"]),
            true,
        ));
        out.push(tool(
            "discard_fork",
            "Discard a fork",
            "Throw a branch away. Nothing is deleted at once; the server removes the file after its grace period.",
            json!({ "branch": { "type": "string", "description": "The fork's label or UUID." } }),
            json!(["branch"]),
            true,
        ));
    }
    out
}

/// Splits the optional `branch` argument off a tool's arguments.
pub(crate) fn split_branch(args: &J) -> Result<(Option<String>, J), ToolError> {
    let Some(o) = args.as_object() else {
        return Ok((None, args.clone()));
    };
    match o.get("branch") {
        None | Some(J::Null) => Ok((None, args.clone())),
        Some(J::String(b)) => {
            let mut rest = o.clone();
            rest.remove("branch");
            Ok((Some(b.clone()), J::Object(rest)))
        }
        Some(_) => Err(ToolError::new("InvalidArgument", "branch must be a string")),
    }
}

/// The schema of the `branch` argument every memory tool takes.
pub(crate) fn branch_schema() -> J {
    json!({
        "type": "string",
        "description": "Run on this fork (label or UUID from `forks`) instead of the main memory. Never a path.",
    })
}
