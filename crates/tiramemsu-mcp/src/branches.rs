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

pub(crate) fn now_ms() -> i64 {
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
    Ok(Database::open(
        p,
        &json!({ "textIndex": config.text_index }),
    )?)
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
    pub(crate) fn resolve(db: &Database, branch: &str) -> Result<J, ToolError> {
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
            .filter(|f| matches!(str_of(f, "state"), Some("active" | "pending" | "merged")))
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
                Some("rebased") => f.get("rebasedAt").and_then(J::as_i64),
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
        _ => {
            return Err(ToolError::new(
                "InvalidArgument",
                "tool arguments must be an object",
            ))
        }
    };
    for k in o.keys() {
        if PATH_KEYS.contains(&k.as_str()) {
            return Err(ToolError::new(
                "PathNotAllowed",
                format!(
                    "argument {k:?} would select a file; forks live in the server's fork directory"
                ),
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
        "preview_merge_back" => preview_merge_back(db, config, args),
        "merge_requests" => merge_requests(db, args),
        "request_merge_back" => match read_only(name) {
            Some(e) => Err(e),
            None => request_merge_back(db, config, args),
        },
        "preview_rebase" => match read_only(name) {
            Some(e) => Err(e),
            None => preview_rebase(db, config, args),
        },
        "rebase" => match read_only(name) {
            Some(e) => Err(e),
            None => rebase(branches, db, config, args),
        },
        "merge_back" => {
            if !config.allow_merge {
                return None;
            }
            match read_only(name) {
                Some(e) => Err(e),
                None => merge_back(db, config, args),
            }
        }
        "undo_merge_back" => {
            if !config.allow_revert {
                return None;
            }
            match read_only(name) {
                Some(e) => Err(e),
                None => undo_merge_back(db, args),
            }
        }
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
        .filter(|f| matches!(str_of(f, "state"), Some("active" | "pending" | "expired")))
        .count();
    if live >= config.max_forks {
        return Err(ToolError::new(
            "ForkLimit",
            format!(
                "{live} forks are open and the limit is {}",
                config.max_forks
            ),
        ));
    }
    let ttl = match a.get("expiresInSeconds") {
        None | Some(J::Null) => config.fork_ttl_secs,
        Some(v) => v
            .as_u64()
            .ok_or_else(|| {
                ToolError::new(
                    "InvalidArgument",
                    "expiresInSeconds must be a non-negative integer",
                )
            })?
            .min(config.fork_ttl_secs),
    };
    let dir = fork_dir(config);
    std::fs::create_dir_all(&dir).map_err(|e| {
        ToolError::new(
            "ForkFailed",
            format!("cannot create the fork directory: {e}"),
        )
    })?;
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
        return Err(ToolError::new(
            "ForkFailed",
            format!("cannot place the fork: {e}"),
        ));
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

const DEFAULT_REPORT_LIMIT: u64 = 50;

fn parse_limit(a: &Map<String, J>) -> Result<u64, ToolError> {
    match a.get("limit") {
        None | Some(J::Null) => Ok(DEFAULT_REPORT_LIMIT),
        Some(v) => v.as_u64().ok_or_else(|| {
            ToolError::new("InvalidArgument", "limit must be a non-negative integer")
        }),
    }
}

fn resolve_branch_path(
    db: &Database,
    config: &Config,
    branch: &str,
) -> Result<(String, PathBuf), ToolError> {
    let entry = Branches::resolve(db, branch)?;
    let uuid = str_of(&entry, "uuid").unwrap_or_default().to_string();
    let label = str_of(&entry, "label").map(str::to_string);
    let path = file_of(config, label.as_deref(), &uuid);
    if !path.is_file() {
        return Err(ToolError::new(
            "UnknownFork",
            format!("the file of fork {branch:?} is not in the fork directory"),
        ));
    }
    Ok((uuid, path))
}

fn server_policy_json(config: &Config) -> J {
    match &config.merge_policy {
        Some(J::Object(o)) => {
            let mut m = o.clone();
            if !m.contains_key("autoApply") {
                m.insert("autoApply".into(), json!(config.allow_merge));
            }
            J::Object(m)
        }
        _ => json!({ "autoApply": config.allow_merge }),
    }
}

// @tg: implements:: [[openspec:memory-merge-back#Agent-facing reports are bounded]]
fn preview_merge_back(db: &Database, config: &Config, args: &J) -> Result<J, ToolError> {
    let a = check_keys("preview_merge_back", args, &["branch", "through", "limit"])?;
    let branch = a
        .get("branch")
        .and_then(J::as_str)
        .ok_or_else(|| ToolError::new("InvalidArgument", "preview_merge_back needs a branch"))?;
    let limit = parse_limit(&a)?;
    let (_, path) = resolve_branch_path(db, config, branch)?;
    let mut call = json!({
        "path": path.display().to_string(),
        "policy": server_policy_json(config),
        "limit": limit,
    });
    if let Some(t) = a.get("through").filter(|v| !v.is_null()) {
        call["through"] = t.clone();
    }
    Ok(db.call("previewMergeBack", &call)?)
}

fn merge_requests(db: &Database, args: &J) -> Result<J, ToolError> {
    let a = check_keys("merge_requests", args, &["limit"])?;
    let limit = parse_limit(&a)? as usize;
    let all = match db.call("mergeRequests", &J::Null)? {
        J::Array(v) => v,
        _ => Vec::new(),
    };
    let total = all.len();
    let bounded: Vec<J> = all.into_iter().take(limit).collect();
    Ok(json!({ "requests": bounded, "total": total }))
}

fn request_merge_back(db: &Database, config: &Config, args: &J) -> Result<J, ToolError> {
    let a = check_keys("request_merge_back", args, &["branch", "note"])?;
    let branch = a
        .get("branch")
        .and_then(J::as_str)
        .ok_or_else(|| ToolError::new("InvalidArgument", "request_merge_back needs a branch"))?;
    let (_, path) = resolve_branch_path(db, config, branch)?;
    let mut call = json!({
        "path": path.display().to_string(),
        "policy": server_policy_json(config),
    });
    if let Some(n) = a.get("note").filter(|v| !v.is_null()) {
        call["note"] = n.clone();
    }
    Ok(db.call("requestMergeBack", &call)?)
}

// @tg: implements:: [[openspec:memory-merge-back#Agents apply merges only by opt-in]]
// @tg: implements:: [[openspec:memory-merge-back#Agents cannot choose the policy]]
fn merge_back(db: &Database, config: &Config, args: &J) -> Result<J, ToolError> {
    let a = check_keys("merge_back", args, &["branch", "limit"])?;
    let branch = a
        .get("branch")
        .and_then(J::as_str)
        .ok_or_else(|| ToolError::new("InvalidArgument", "merge_back needs a branch"))?;
    let limit = parse_limit(&a)?;
    let (_, path) = resolve_branch_path(db, config, branch)?;
    let policy = server_policy_json(config);
    let rep = db.call(
        "mergeBackIfClean",
        &json!({
            "path": path.display().to_string(),
            "policy": policy,
            "limit": limit,
        }),
    )?;
    if rep.get("needsReview").and_then(J::as_bool) == Some(true) {
        let _ = db.call(
            "requestMergeBack",
            &json!({ "path": path.display().to_string(), "policy": policy }),
        )?;
    }
    Ok(rep)
}

fn undo_merge_back(db: &Database, args: &J) -> Result<J, ToolError> {
    let a = check_keys(
        "undo_merge_back",
        args,
        &["branch", "mergeT", "preview", "limit"],
    )?;
    let branch = a
        .get("branch")
        .and_then(J::as_str)
        .ok_or_else(|| ToolError::new("InvalidArgument", "undo_merge_back needs a branch"))?;
    let merge_t = a
        .get("mergeT")
        .and_then(J::as_u64)
        .ok_or_else(|| ToolError::new("InvalidArgument", "undo_merge_back needs mergeT"))?;
    let preview = a.get("preview").and_then(J::as_bool).unwrap_or(false);
    let limit = parse_limit(&a)?;
    let entry = Branches::list(db)?
        .into_iter()
        .find(|f| str_of(f, "label") == Some(branch) || str_of(f, "uuid") == Some(branch))
        .ok_or_else(|| {
            ToolError::new(
                "UnknownFork",
                format!("{branch:?} is not the label or UUID of a fork of this database"),
            )
        })?;
    let uuid = str_of(&entry, "uuid").unwrap_or_default().to_string();
    let op = if preview {
        "previewUndoMergeBack"
    } else {
        "undoMergeBack"
    };
    Ok(db.call(
        op,
        &json!({ "fork": uuid, "mergeT": merge_t, "limit": limit }),
    )?)
}

// @tg: implements:: [[openspec:memory-rebase#Agents rebase with fork permission]]
fn preview_rebase(db: &Database, config: &Config, args: &J) -> Result<J, ToolError> {
    let a = check_keys("preview_rebase", args, &["branch", "limit"])?;
    let branch = a
        .get("branch")
        .and_then(J::as_str)
        .ok_or_else(|| ToolError::new("InvalidArgument", "preview_rebase needs a branch"))?;
    let limit = parse_limit(&a)?;
    let (_, old_path) = resolve_branch_path(db, config, branch)?;
    Ok(db.call(
        "previewRebase",
        &json!({ "oldPath": old_path.display().to_string(), "limit": limit }),
    )?)
}

// @tg: implements:: [[openspec:memory-rebase#Agents rebase with fork permission]]
fn rebase(branches: &Branches, db: &Database, config: &Config, args: &J) -> Result<J, ToolError> {
    let a = check_keys("rebase", args, &["branch", "limit"])?;
    let branch = a
        .get("branch")
        .and_then(J::as_str)
        .ok_or_else(|| ToolError::new("InvalidArgument", "rebase needs a branch"))?;
    let limit = parse_limit(&a)?;
    branches.prune(db, config)?;
    let entry = Branches::resolve(db, branch)?;
    let old_uuid = str_of(&entry, "uuid").unwrap_or_default().to_string();
    let label = str_of(&entry, "label").map(str::to_string);
    let old_path = file_of(config, label.as_deref(), &old_uuid);
    if !old_path.is_file() {
        return Err(ToolError::new(
            "UnknownFork",
            format!("the file of fork {branch:?} is not in the fork directory"),
        ));
    }
    let dir = fork_dir(config);
    std::fs::create_dir_all(&dir).map_err(|e| {
        ToolError::new(
            "ForkFailed",
            format!("cannot create the fork directory: {e}"),
        )
    })?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let staging = dir.join(format!(".{nanos}.rebase"));
    // Close cached handle to the old fork while rebasing (it stays untouched on disk).
    branches.close(&old_uuid);
    let mut rep = db.call(
        "rebase",
        &json!({
            "oldPath": old_path.display().to_string(),
            "dst": staging.display().to_string(),
            "limit": limit,
        }),
    )?;
    let new_uuid = str_of(&rep, "newFork").unwrap_or_default().to_string();
    let final_path = file_of(config, label.as_deref(), &new_uuid);
    if let Err(e) = std::fs::rename(&staging, &final_path) {
        let _ = std::fs::remove_file(&staging);
        let _ = db.call("discardFork", &json!({ "uuid": new_uuid }));
        return Err(ToolError::new(
            "ForkFailed",
            format!("cannot place the rebased fork: {e}"),
        ));
    }
    // Strip host filesystem path from MCP response.
    if let J::Object(m) = &mut rep {
        m.remove("path");
        if let Some(l) = label {
            m.insert("label".into(), json!(l));
        }
    }
    Ok(rep)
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
    let mut out = vec![
        tool(
            "forks",
            "List forks",
            "List this memory's forks (branches) with label, state and expiry. Pass a label as \
             `branch` to any other tool to work in that fork.",
            json!({}),
            json!([]),
            false,
        ),
        tool(
            "preview_merge_back",
            "Preview merge-back",
            "Dry-run merging a branch back into the main memory. Reports bounded insertions, \
             retractions, cascades, conflicts, review reasons, per-predicate/graph counts and a digest.",
            json!({
                "branch": { "type": "string", "description": "The fork's label or UUID." },
                "through": { "type": "integer", "minimum": 0, "description": "Read the branch only up to this transaction." },
                "limit": { "type": "integer", "minimum": 1, "description": "Maximum items per list in the report (default 50)." },
            }),
            json!(["branch"]),
            false,
        ),
        tool(
            "merge_requests",
            "List merge requests",
            "List pending merge-back requests waiting for review.",
            json!({
                "limit": { "type": "integer", "minimum": 1, "description": "Maximum requests to return (default 50)." },
            }),
            json!([]),
            false,
        ),
    ];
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
        out.push(tool(
            "request_merge_back",
            "Request merge-back",
            "Record a merge-back request for a branch in lineage so a reviewer can inspect and approve it.",
            json!({
                "branch": { "type": "string", "description": "The fork's label or UUID." },
                "note": { "type": "string", "description": "Optional note for the reviewer." },
            }),
            json!(["branch"]),
            true,
        ));
        out.push(tool(
            "preview_rebase",
            "Preview rebase",
            "Dry-run rebasing a branch onto the main memory's present state without writing any file or lineage.",
            json!({
                "branch": { "type": "string", "description": "The fork's label or UUID." },
                "limit": { "type": "integer", "minimum": 1, "description": "Maximum items per list in the report (default 50)." },
            }),
            json!(["branch"]),
            false,
        ));
        out.push(tool(
            "rebase",
            "Rebase branch",
            "Rebase a branch onto the main memory's present state by re-forking and replaying its net change. \
             Moves the branch label to the new fork; conflicts stay live in the branch to resolve.",
            json!({
                "branch": { "type": "string", "description": "The fork's label or UUID." },
                "limit": { "type": "integer", "minimum": 1, "description": "Maximum items per list in the report (default 50)." },
            }),
            json!(["branch"]),
            true,
        ));
        if config.allow_merge {
            out.push(tool(
                "merge_back",
                "Merge branch back",
                "Apply a branch's net change into the main memory when clean under the server's \
                 merge policy; otherwise record a pending merge request and return `needsReview`.",
                json!({
                    "branch": { "type": "string", "description": "The fork's label or UUID." },
                    "limit": { "type": "integer", "minimum": 1, "description": "Maximum items per list in the report (default 50)." },
                }),
                json!(["branch"]),
                true,
            ));
        }
        if config.allow_revert {
            out.push(tool(
                "undo_merge_back",
                "Undo a merge-back",
                "Undo one merge-back transaction (retract what it inserted, restore what it retracted).",
                json!({
                    "branch": { "type": "string", "description": "The fork's label or UUID." },
                    "mergeT": { "type": "integer", "minimum": 1, "description": "Parent transaction number of the merge-back." },
                    "preview": { "type": "boolean", "description": "Dry-run preview without committing." },
                    "limit": { "type": "integer", "minimum": 1, "description": "Maximum items per list in the report (default 50)." },
                }),
                json!(["branch", "mergeT"]),
                true,
            ));
        }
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
