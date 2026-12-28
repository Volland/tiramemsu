//! Saved answers as MCP resources, and the change detection behind
//! `notifications/resources/*` (OpenSpec change `add-mcp-prompts-resources`,
//! design P1, P2 and P5).
//!
//! `tiramemsu://answers/<name>` is an answer of the configured database and
//! `tiramemsu://branches/<branch>/answers/<name>` one of a live fork. Detection
//! only reads: it never runs the saved-answer check.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value as J};
use tiramemsu_json::Database;

use crate::branches::Branches;
use crate::config::Config;
use crate::tools::ToolError;

/// The URI scheme of every resource this server serves.
const SCHEME: &str = "tiramemsu://";

/// The most subscriptions one session may hold (design, risks).
pub const MAX_SUBSCRIPTIONS: usize = 256;

/// JSON-RPC: the resource does not exist (MCP's "Resource not found").
pub const RESOURCE_NOT_FOUND: i64 = -32002;

/// A JSON-RPC error with the bridge code in `data`, so a client still sees
/// `UnknownFork`, `PathNotAllowed` or `ResultLimitExceeded`.
#[derive(Debug, Clone, PartialEq)]
pub struct RpcError {
    /// The JSON-RPC code.
    pub code: i64,
    /// A human-readable message.
    pub message: String,
    /// `{"code": ...}` and other details.
    pub data: Option<J>,
}

impl RpcError {
    pub(crate) fn new(code: i64, message: impl Into<String>) -> RpcError {
        RpcError {
            code,
            message: message.into(),
            data: None,
        }
    }

    /// An invalid-params error carrying a bridge code.
    pub(crate) fn coded(code: &str, message: impl Into<String>) -> RpcError {
        RpcError {
            code: crate::INVALID_PARAMS,
            message: message.into(),
            data: Some(json!({ "code": code })),
        }
    }
}

impl From<ToolError> for RpcError {
    fn from(e: ToolError) -> RpcError {
        let mut data = e.to_json();
        if let J::Object(m) = &mut data {
            m.remove("message");
        }
        RpcError {
            code: crate::INVALID_PARAMS,
            message: e.to_string(),
            data: Some(data),
        }
    }
}

/// A parsed answer URI.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct AnswerUri {
    /// The fork, a label or UUID; `None` is the configured database.
    pub branch: Option<String>,
    /// The saved answer's name.
    pub name: String,
}

impl AnswerUri {
    /// The canonical URI text.
    pub fn uri(&self) -> String {
        match &self.branch {
            None => format!("{SCHEME}answers/{}", encode(&self.name)),
            Some(b) => format!(
                "{SCHEME}branches/{}/answers/{}",
                encode(b),
                encode(&self.name)
            ),
        }
    }
}

/// Parses an answer URI strictly: the scheme `tiramemsu`, one of the two path
/// forms, percent-decoded segments, and no `.` or `..` segment.
///
/// # Errors
///
/// `PathNotAllowed` for another scheme or a dot segment, `InvalidArgument` for
/// any other form.
// @tg: implements:: [[openspec:mcp-memory-adapter#Resources and prompts follow the server policy]]
pub fn parse_uri(uri: &str) -> Result<AnswerUri, RpcError> {
    let Some(path) = uri.strip_prefix(SCHEME) else {
        return Err(RpcError::coded(
            "PathNotAllowed",
            format!("{uri:?} is not a tiramemsu:// resource; this server serves no files"),
        ));
    };
    let raw: Vec<&str> = path.split('/').collect();
    if raw.iter().any(|s| matches!(*s, "." | "..")) {
        return Err(RpcError::coded(
            "PathNotAllowed",
            format!("{uri:?} has a dot segment"),
        ));
    }
    let bad = || RpcError::coded("InvalidArgument", format!("{uri:?} is not an answer URI"));
    let seg = |s: &str| -> Result<String, RpcError> {
        let d = decode(s).ok_or_else(bad)?;
        if d.is_empty() || matches!(d.as_str(), "." | "..") || d.contains(['/', '\\']) {
            return Err(RpcError::coded(
                "PathNotAllowed",
                format!("{uri:?} names a path"),
            ));
        }
        Ok(d)
    };
    match raw.as_slice() {
        ["answers", name] => Ok(AnswerUri {
            branch: None,
            name: seg(name)?,
        }),
        ["branches", branch, "answers", name] => Ok(AnswerUri {
            branch: Some(seg(branch)?),
            name: seg(name)?,
        }),
        _ => Err(bad()),
    }
}

/// Percent-encodes everything but RFC 3986 unreserved characters.
fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Percent-decodes, or `None` for a malformed escape or invalid UTF-8.
fn decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The head transaction of `db`.
fn head(db: &Database) -> Result<i64, ToolError> {
    let r = db.call("resolve", &json!({ "ref": "now" }))?;
    Ok(r.get("t").and_then(J::as_i64).unwrap_or(0))
}

/// Whether a check could mark `answer`: a mutable-view answer whose cursor is
/// behind `head`, or an answer that reads the clock.
fn pending(answer: &J, head: i64) -> bool {
    let has = |reason: &str| {
        answer["coverage"]
            .as_array()
            .is_some_and(|c| c.iter().any(|r| r.as_str() == Some(reason)))
    };
    let cursor = answer["cursor"].as_i64().unwrap_or(0);
    has("clock") || (has("mutableView") && cursor < head)
}

/// The saved answers of `db`, each with `pending`.
fn answers(db: &Database) -> Result<Vec<J>, ToolError> {
    let head = head(db)?;
    let list = match db.call("savedAnswers", &J::Null)? {
        J::Array(a) => a,
        _ => Vec::new(),
    };
    Ok(list
        .into_iter()
        .map(|mut a| {
            let p = pending(&a, head);
            if let J::Object(m) = &mut a {
                m.insert("pending".into(), json!(p));
            }
            a
        })
        .collect())
}

/// Runs `f` on the database `branch` names: the configured one, or a live fork.
fn on<R>(
    db: &Database,
    branches: &Branches,
    config: &Config,
    branch: Option<&str>,
    f: impl FnOnce(&Database) -> Result<R, ToolError>,
) -> Result<R, ToolError> {
    match branch {
        None => f(db),
        Some(b) => branches.with(db, config, b, |child, _| f(child))?,
    }
}

/// `resources/list`: the configured database's answers.
pub(crate) fn list(db: &Database, titles: bool) -> Result<J, RpcError> {
    let resources: Vec<J> = answers(db)?
        .iter()
        .filter_map(|a| a["name"].as_str())
        .map(|name| {
            let uri = AnswerUri {
                branch: None,
                name: name.to_string(),
            };
            let mut r = json!({
                "uri": uri.uri(),
                "name": name,
                "description": format!("Saved answer {name:?}: query, result, cited statements and status"),
                "mimeType": "application/json",
            });
            if titles {
                r["title"] = json!(format!("Saved answer: {name}"));
            }
            r
        })
        .collect();
    Ok(json!({ "resources": resources }))
}

/// `resources/templates/list`: the answer and branch-answer templates.
pub(crate) fn templates(titles: bool) -> J {
    let mut out = vec![
        json!({
            "uriTemplate": "tiramemsu://answers/{name}",
            "name": "saved-answer",
            "description": "A saved answer of the memory, with `pending` when a check could mark it",
            "mimeType": "application/json",
        }),
        json!({
            "uriTemplate": "tiramemsu://branches/{branch}/answers/{name}",
            "name": "branch-saved-answer",
            "description": "A saved answer of a live fork, named by its label or UUID",
            "mimeType": "application/json",
        }),
    ];
    if titles {
        out[0]["title"] = json!("Saved answer");
        out[1]["title"] = json!("Saved answer on a branch");
    }
    json!({ "resourceTemplates": out })
}

/// One answer with `pending`, or `None` when there is no such name.
fn answer(db: &Database, name: &str) -> Result<Option<J>, ToolError> {
    let mut a = db.call("savedAnswer", &json!({ "name": name }))?;
    if a.is_null() {
        return Ok(None);
    }
    let p = pending(&a, head(db)?);
    if let J::Object(m) = &mut a {
        m.insert("pending".into(), json!(p));
    }
    Ok(Some(a))
}

/// `resources/read`.
// @tg: implements:: [[openspec:mcp-memory-adapter#Saved answers as resources]]
pub(crate) fn read(
    db: &Database,
    branches: &Branches,
    config: &Config,
    uri: &str,
) -> Result<J, RpcError> {
    let parsed = parse_uri(uri)?;
    let found = on(db, branches, config, parsed.branch.as_deref(), |d| {
        answer(d, &parsed.name)
    })?;
    let Some(a) = found else {
        let mut e = RpcError::new(RESOURCE_NOT_FOUND, format!("no saved answer at {uri}"));
        e.data = Some(json!({ "uri": uri }));
        return Err(e);
    };
    let text = a.to_string();
    if let Some(max) = config.budget.max_bytes {
        if text.len() as u64 > max {
            return Err(RpcError::coded(
                "ResultLimitExceeded",
                format!(
                    "the answer is {} bytes, more than --max-bytes {max}",
                    text.len()
                ),
            ));
        }
    }
    Ok(json!({
        "contents": [{ "uri": uri, "mimeType": "application/json", "text": text }]
    }))
}

/// What a subscriber was last told about an answer: `(status, revision,
/// pending)`, or `None` while the answer does not exist.
type Seen = Option<(String, i64, bool)>;

/// The change-detection state of one session (design P2).
#[derive(Debug, Default)]
pub(crate) struct Watch {
    /// The subscribed answers, with what was last reported for each.
    subscribed: BTreeMap<AnswerUri, Seen>,
    /// The configured database's answer names when last looked at.
    names: Option<BTreeSet<String>>,
    /// The head of each watched database (`None`: the configured one) at the
    /// last watch tick.
    heads: BTreeMap<Option<String>, i64>,
}

fn seen(a: Option<&J>) -> Seen {
    a.map(|a| {
        (
            a["status"].as_str().unwrap_or_default().to_string(),
            a["revision"].as_i64().unwrap_or(0),
            a["pending"].as_bool().unwrap_or(false),
        )
    })
}

impl Watch {
    /// `resources/subscribe`: remembers the answer's current state, so only a
    /// later change notifies.
    pub(crate) fn subscribe(
        &mut self,
        db: &Database,
        branches: &Branches,
        config: &Config,
        uri: &str,
    ) -> Result<(), RpcError> {
        let parsed = parse_uri(uri)?;
        if !self.subscribed.contains_key(&parsed) && self.subscribed.len() >= MAX_SUBSCRIPTIONS {
            return Err(RpcError::coded(
                "InvalidArgument",
                format!("at most {MAX_SUBSCRIPTIONS} subscriptions per session"),
            ));
        }
        let now = on(db, branches, config, parsed.branch.as_deref(), |d| {
            answer(d, &parsed.name)
        })?;
        self.subscribed.insert(parsed, seen(now.as_ref()));
        Ok(())
    }

    /// `resources/unsubscribe`.
    pub(crate) fn unsubscribe(&mut self, uri: &str) -> Result<(), RpcError> {
        let parsed = parse_uri(uri)?;
        self.subscribed.remove(&parsed);
        Ok(())
    }

    /// The watched databases whose head moved since the last tick; the first
    /// tick records the heads and reports nothing.
    fn heads_moved(&mut self, db: &Database, branches: &Branches, config: &Config) -> bool {
        let mut watched: BTreeSet<Option<String>> =
            self.subscribed.keys().map(|u| u.branch.clone()).collect();
        watched.insert(None);
        let mut moved = false;
        for b in watched {
            let Ok(h) = on(db, branches, config, b.as_deref(), head) else {
                continue;
            };
            if self.heads.insert(b, h).is_some_and(|old| old != h) {
                moved = true;
            }
        }
        moved
    }

    /// Looks for changes and returns the notifications to send. With `tick`, it
    /// reads the answers only when a watched head moved; after a request it
    /// always reads them, because saving, checking and refreshing an answer do
    /// not move the head.
    // @tg: implements:: [[openspec:mcp-memory-adapter#Resource change notifications]]
    pub(crate) fn detect(
        &mut self,
        db: &Database,
        branches: &Branches,
        config: &Config,
        tick: bool,
    ) -> Vec<J> {
        let moved = self.heads_moved(db, branches, config);
        if tick && !moved {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut by_db: BTreeMap<Option<String>, Option<Vec<J>>> = BTreeMap::new();
        by_db.insert(None, answers(db).ok());
        for u in self.subscribed.keys() {
            by_db
                .entry(u.branch.clone())
                .or_insert_with(|| on(db, branches, config, u.branch.as_deref(), answers).ok());
        }
        if let Some(Some(main)) = by_db.get(&None) {
            let names: BTreeSet<String> = main
                .iter()
                .filter_map(|a| a["name"].as_str().map(str::to_string))
                .collect();
            if self.names.as_ref().is_some_and(|old| *old != names) {
                out.push(notification(
                    "notifications/resources/list_changed",
                    J::Null,
                ));
            }
            self.names = Some(names);
        }
        for (u, last) in &mut self.subscribed {
            // a fork that cannot be read keeps its last state
            let Some(Some(list)) = by_db.get(&u.branch) else {
                continue;
            };
            let now = seen(
                list.iter()
                    .find(|a| a["name"].as_str() == Some(u.name.as_str())),
            );
            if now != *last {
                *last = now;
                out.push(notification(
                    "notifications/resources/updated",
                    json!({ "uri": u.uri() }),
                ));
            }
        }
        out
    }
}

fn notification(method: &str, params: J) -> J {
    let mut n = json!({ "jsonrpc": "2.0", "method": method });
    if !params.is_null() {
        n["params"] = params;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(e: RpcError) -> String {
        e.data
            .and_then(|d| d["code"].as_str().map(str::to_string))
            .unwrap_or_default()
    }

    #[test]
    fn answer_uris_parse_strictly() {
        assert_eq!(
            parse_uri("tiramemsu://answers/owner").unwrap(),
            AnswerUri {
                branch: None,
                name: "owner".into()
            }
        );
        assert_eq!(
            parse_uri("tiramemsu://branches/feature-x/answers/team%20lead").unwrap(),
            AnswerUri {
                branch: Some("feature-x".into()),
                name: "team lead".into()
            }
        );
        let round = AnswerUri {
            branch: Some("b/1".into()),
            name: "a b".into(),
        };
        assert_eq!(round.uri(), "tiramemsu://branches/b%2F1/answers/a%20b");
        for (uri, want) in [
            ("file:///etc/passwd", "PathNotAllowed"),
            ("tiramemsu://answers/../x", "PathNotAllowed"),
            ("tiramemsu://answers/%2E%2E", "PathNotAllowed"),
            ("tiramemsu://answers/a%2Fb", "PathNotAllowed"),
            ("tiramemsu://branches/../answers/x", "PathNotAllowed"),
            ("tiramemsu://answers/", "PathNotAllowed"),
            ("tiramemsu://answers", "InvalidArgument"),
            ("tiramemsu://answers/a/b", "InvalidArgument"),
            ("tiramemsu://statements/1", "InvalidArgument"),
            ("tiramemsu://answers/%zz", "InvalidArgument"),
        ] {
            assert_eq!(code(parse_uri(uri).unwrap_err()), want, "{uri}");
        }
    }

    #[test]
    fn pending_needs_a_mutable_view_behind_the_head_or_the_clock() {
        let a = |cov: J, cursor: i64| json!({ "coverage": cov, "cursor": cursor });
        assert!(pending(&a(json!(["mutableView"]), 3), 4));
        assert!(!pending(&a(json!(["mutableView"]), 4), 4));
        assert!(!pending(&a(json!([]), 1), 9));
        assert!(pending(&a(json!(["clock"]), 9), 9));
    }
}
