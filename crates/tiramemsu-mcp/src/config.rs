//! The server configuration, from command-line arguments.

use std::path::PathBuf;

use serde_json::{json, Map, Value as J};

/// The default deadline of one tool call, in milliseconds.
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;
/// The default cap on the rows one tool call may decode.
pub const DEFAULT_MAX_ROWS: u64 = 10_000;
/// The default cap on the decoded bytes of one tool call (8 MiB).
pub const DEFAULT_MAX_BYTES: u64 = 8 << 20;

/// What the server opens and allows. Tool requests cannot change any of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The database file: the only file the server opens.
    pub db: PathBuf,
    /// Refuse every write tool before a transaction starts, and leave the write
    /// tools out of `tools/list`.
    pub read_only: bool,
    /// The bounds applied to every tool call.
    pub budget: Budget,
    /// Build the derived text index at open, so `text_search` works on a file
    /// that has never had it.
    pub text_index: bool,
    /// List and allow the `revert` and `undo_merge_back` tools; without it agents
    /// can checkpoint and diff but not revert. Read-only mode refuses them even with it.
    pub allow_revert: bool,
    /// List and allow the `merge_back` tool (OpenSpec change `add-memory-merge-back`);
    /// applies only clean previews under the server's merge policy, recording a
    /// request otherwise. Read-only mode refuses `merge_back` even with it.
    pub allow_merge: bool,
    /// Path to a JSON merge-policy file (`--merge-policy <file>`).
    pub merge_policy_file: Option<PathBuf>,
    /// Parsed JSON merge policy (from `--merge-policy` or set directly in tests).
    pub merge_policy: Option<J>,
    /// Where forks made through the `fork` tool live (default: a `forks`
    /// directory beside the database). Agents never name a path.
    pub fork_dir: Option<PathBuf>,
    /// The most forks that are neither discarded nor merged; one more is refused
    /// with `ForkLimit` (default 16).
    pub max_forks: usize,
    /// Seconds after which a fork made through MCP expires (default 7 days). An
    /// agent may ask for less, never for more.
    pub fork_ttl_secs: u64,
    /// Seconds a discarded or expired fork's file is kept before the server
    /// deletes it (default 24 hours).
    pub fork_grace_secs: u64,
    /// Public keys (base64url) whose signed bundles `import_bundle` and
    /// `preview_bundle` accept (`--trusted-key`, repeatable). Empty accepts any valid
    /// signature. An agent cannot change it.
    pub trusted_keys: Vec<String>,
    /// Refuse an unsigned bundle (`--require-signed-bundles`).
    pub require_signed_bundles: bool,
    /// The longest lease `claim_lease` grants, in milliseconds (`--max-lease-ttl`,
    /// default 24 hours). A claim asking for more is cut to it, and the result says so.
    pub max_lease_ttl_ms: u64,
    /// Look for writes by other processes every this many milliseconds and
    /// notify resource subscribers (`--watch-ms`, default 0: off). In-process
    /// writes notify without it.
    pub watch_ms: u64,
}

/// The default fork limit.
pub const DEFAULT_MAX_FORKS: usize = 16;
/// The default fork lifetime: 7 days, in seconds.
pub const DEFAULT_FORK_TTL_SECS: u64 = 7 * 86_400;
/// The default grace period before a fork's file is deleted: 24 hours, in seconds.
pub const DEFAULT_FORK_GRACE_SECS: u64 = 86_400;
/// The default longest lease a claim through MCP gets: 24 hours, in milliseconds.
pub const DEFAULT_MAX_LEASE_TTL_MS: u64 = 86_400_000;

impl Config {
    /// A configuration for `db` with the default budget, read-write and without
    /// building the text index.
    pub fn new(db: impl Into<PathBuf>) -> Config {
        Config {
            db: db.into(),
            read_only: false,
            budget: Budget::default(),
            text_index: false,
            allow_revert: false,
            allow_merge: false,
            merge_policy_file: None,
            merge_policy: None,
            fork_dir: None,
            max_forks: DEFAULT_MAX_FORKS,
            fork_ttl_secs: DEFAULT_FORK_TTL_SECS,
            fork_grace_secs: DEFAULT_FORK_GRACE_SECS,
            trusted_keys: Vec::new(),
            require_signed_bundles: false,
            max_lease_ttl_ms: DEFAULT_MAX_LEASE_TTL_MS,
            watch_ms: 0,
        }
    }
}

/// The bounds of one tool call, mapped to a `tiramemsu::QueryBudget`. `None` is
/// unbounded; on the command line `0` means `None`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    /// The longest one call may take, in milliseconds.
    pub timeout_ms: Option<u64>,
    /// The longest one call may wait for a read connection, in milliseconds.
    pub reader_timeout_ms: Option<u64>,
    /// The most rows one call may decode.
    pub max_rows: Option<u64>,
    /// The most decoded bytes one call may produce.
    pub max_bytes: Option<u64>,
}

impl Default for Budget {
    fn default() -> Budget {
        Budget {
            timeout_ms: Some(DEFAULT_TIMEOUT_MS),
            reader_timeout_ms: None,
            max_rows: Some(DEFAULT_MAX_ROWS),
            max_bytes: Some(DEFAULT_MAX_BYTES),
        }
    }
}

impl Budget {
    /// The JSON bridge's budget object (`timeoutMs`, `readerTimeoutMs`, `maxRows`,
    /// `maxBytes`), or `null` when nothing is bounded.
    pub fn to_json(&self) -> J {
        let mut o = Map::new();
        for (k, v) in [
            ("timeoutMs", self.timeout_ms),
            ("readerTimeoutMs", self.reader_timeout_ms),
            ("maxRows", self.max_rows),
            ("maxBytes", self.max_bytes),
        ] {
            if let Some(n) = v {
                o.insert(k.into(), json!(n));
            }
        }
        if o.is_empty() {
            J::Null
        } else {
            J::Object(o)
        }
    }
}

/// What the command line asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)] // one value per process, built once
pub enum Command {
    /// Serve the configured database on stdin and stdout.
    Serve(Config),
    /// Print the usage text.
    Help,
    /// Print the version.
    Version,
}

/// The usage text of the `tiramemsu-mcp` binary.
pub const USAGE: &str = "\
tiramemsu-mcp: a local MCP server (stdio, JSON-RPC 2.0) over one tiramemsu memory file

USAGE:
    tiramemsu-mcp --db <path> [options]

OPTIONS:
    --db <path>               The database file (created if missing). Required.
    --read-only               Refuse assert, confirm, supersede and import_bundle.
    --timeout-ms <n>          Deadline of one tool call (default 30000; 0: none).
    --reader-timeout-ms <n>   Wait for a read connection (default: unbounded).
    --max-rows <n>            Rows one call may decode (default 10000; 0: none).
    --max-bytes <n>           Decoded bytes one call may produce (default 8388608; 0: none).
    --text-index              Build the text index at open, for text_search.
    --allow-revert            List and allow the revert and undo_merge_back tools.
    --allow-merge             List and allow the merge_back tool (clean previews only).
    --merge-policy <path>     JSON file configuring the server's merge policy.
    --fork-dir <path>         Where the fork tool puts forks (default: forks/ beside the database).
    --max-forks <n>           Forks neither discarded nor merged (default 16).
    --fork-ttl <seconds>      Lifetime of a fork made through MCP (default 604800).
    --fork-grace <seconds>    Keep discarded and expired fork files this long (default 86400).
    --trusted-key <key>       Accept signed bundles only from this base64url Ed25519 public key (repeatable).
    --require-signed-bundles  Refuse a bundle that is not signed (import_bundle, preview_bundle).
    --max-lease-ttl <ms>      Longest lease claim_lease grants (default 86400000).
    --watch-ms <n>            Check for other processes' writes every n ms and notify
                              resource subscribers (default 0: off).
    -h, --help                Print this text.
    -V, --version             Print the version.

REGISTER:
    claude mcp add tiramemsu -- tiramemsu-mcp --db ./memory.db
";

/// Parses the arguments after the program name.
///
/// # Errors
///
/// A message naming the bad argument: an unknown flag, a missing or
/// non-numeric value, a repeated `--db`, or no `--db` at all.
///
/// ```
/// use tiramemsu_mcp::{parse_args, Command};
///
/// let Command::Serve(c) = parse_args(["--db", "m.db", "--read-only", "--max-rows", "0"])? else {
///     unreachable!()
/// };
/// assert!(c.read_only);
/// assert_eq!(c.budget.max_rows, None); // 0 is unbounded
/// assert_eq!(c.watch_ms, 0); // no watch timer unless asked for
/// assert!(parse_args(["--read-only"]).is_err()); // --db is required
/// # Ok::<(), String>(())
/// ```
pub fn parse_args<I, S>(args: I) -> Result<Command, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut db: Option<PathBuf> = None;
    let mut config = Config::new("");
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let a = a.as_ref();
        // `--flag=value` and `--flag value` are the same
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (a, None),
        };
        let mut value = |name: &str| -> Result<String, String> {
            match &inline {
                Some(v) => Ok(v.clone()),
                None => it
                    .next()
                    .map(|v| v.as_ref().to_string())
                    .ok_or_else(|| format!("{name} needs a value")),
            }
        };
        let number = |name: &str, v: String| -> Result<Option<u64>, String> {
            let n: u64 = v
                .parse()
                .map_err(|_| format!("{name} must be a non-negative integer, not {v:?}"))?;
            Ok((n > 0).then_some(n))
        };
        let count = |name: &str, v: String| -> Result<u64, String> {
            v.parse()
                .map_err(|_| format!("{name} must be a non-negative integer, not {v:?}"))
        };
        match flag {
            "-h" | "--help" => return Ok(Command::Help),
            "-V" | "--version" => return Ok(Command::Version),
            "--db" => {
                if db.is_some() {
                    return Err("--db is given twice".into());
                }
                let v = value(flag)?;
                if v.is_empty() {
                    return Err("--db needs a path".into());
                }
                db = Some(PathBuf::from(v));
            }
            "--read-only" => config.read_only = true,
            "--text-index" => config.text_index = true,
            "--allow-revert" => config.allow_revert = true,
            "--allow-merge" => config.allow_merge = true,
            "--merge-policy" => {
                let p = PathBuf::from(value(flag)?);
                let text = std::fs::read_to_string(&p)
                    .map_err(|e| format!("cannot read --merge-policy {}: {e}", p.display()))?;
                let parsed: J = serde_json::from_str(&text)
                    .map_err(|e| format!("invalid JSON in --merge-policy {}: {e}", p.display()))?;
                config.merge_policy_file = Some(p);
                config.merge_policy = Some(parsed);
            }
            "--timeout-ms" => config.budget.timeout_ms = number(flag, value(flag)?)?,
            "--reader-timeout-ms" => config.budget.reader_timeout_ms = number(flag, value(flag)?)?,
            "--max-rows" => config.budget.max_rows = number(flag, value(flag)?)?,
            "--max-bytes" => config.budget.max_bytes = number(flag, value(flag)?)?,
            "--fork-dir" => config.fork_dir = Some(PathBuf::from(value(flag)?)),
            "--max-forks" => config.max_forks = count(flag, value(flag)?)? as usize,
            "--fork-ttl" => config.fork_ttl_secs = count(flag, value(flag)?)?,
            "--fork-grace" => config.fork_grace_secs = count(flag, value(flag)?)?,
            "--trusted-key" => config.trusted_keys.push(value(flag)?),
            "--require-signed-bundles" => config.require_signed_bundles = true,
            "--max-lease-ttl" => config.max_lease_ttl_ms = count(flag, value(flag)?)?,
            "--watch-ms" => config.watch_ms = count(flag, value(flag)?)?,
            other => return Err(format!("unknown argument {other:?}")),
        }
        if inline.is_some()
            && matches!(
                flag,
                "--read-only"
                    | "--text-index"
                    | "--allow-revert"
                    | "--allow-merge"
                    | "--require-signed-bundles"
            )
        {
            return Err(format!("{flag} takes no value"));
        }
    }
    config.db = db.ok_or("--db <path> is required")?;
    Ok(Command::Serve(config))
}

#[cfg(test)]
mod tests {
    use super::*;

    // add-mcp-adapter "Explicit local configuration": flags map to the config
    // @tg: verifies:: [[tests#MCP Adapter#Command Line Configures The Server]] {since: "2026-10-03", level: unit}
    #[test]
    fn flags_map_to_the_config() {
        let Command::Serve(c) = parse_args([
            "--db",
            "/tmp/m.db",
            "--read-only",
            "--timeout-ms=250",
            "--reader-timeout-ms",
            "40",
            "--max-rows",
            "5",
            "--max-bytes",
            "0",
            "--text-index",
            "--watch-ms",
            "500",
        ])
        .unwrap() else {
            panic!("not serve")
        };
        assert_eq!(c.db, PathBuf::from("/tmp/m.db"));
        assert!(c.read_only && c.text_index);
        assert_eq!(c.watch_ms, 500);
        assert_eq!(
            c.budget,
            Budget {
                timeout_ms: Some(250),
                reader_timeout_ms: Some(40),
                max_rows: Some(5),
                max_bytes: None,
            }
        );
        assert_eq!(
            c.budget.to_json(),
            json!({ "timeoutMs": 250, "readerTimeoutMs": 40, "maxRows": 5 })
        );
        // defaults bound every call
        let Command::Serve(d) = parse_args(["--db", "m.db"]).unwrap() else {
            panic!("not serve")
        };
        assert!(!d.read_only && !d.text_index);
        assert_eq!(d.watch_ms, 0, "watching is off by default");
        assert_eq!(d.budget, Budget::default());
        let none = Budget {
            timeout_ms: None,
            reader_timeout_ms: None,
            max_rows: None,
            max_bytes: None,
        };
        assert_eq!(none.to_json(), J::Null);
        assert_eq!(parse_args(["-h"]).unwrap(), Command::Help);
        assert_eq!(parse_args(["--version"]).unwrap(), Command::Version);
        for bad in [
            &["--db"][..],
            &[],
            &["--db", "a", "--db", "b"],
            &["--db", "a", "--max-rows", "-1"],
            &["--db", "a", "--frobnicate"],
            &["--db", "a", "--read-only=yes"],
            &["--db", "a", "--watch-ms", "soon"],
        ] {
            assert!(parse_args(bad.iter().copied()).is_err(), "{bad:?}");
        }
    }
}
