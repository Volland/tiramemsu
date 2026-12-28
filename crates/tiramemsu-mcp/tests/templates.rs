//! The coding-agent template's seed session, replayed through the server the
//! way an MCP client sends it (OpenSpec change `add-quickstart-templates`).
//!
//! `quickstarts/coding-agent/session.jsonl` holds one tool call per line with the
//! response it must give. A recorded response is partial: every key it has must
//! match, recursively, and keys it leaves out (instants, UUIDs, digests) are not
//! compared. The server starts with the arguments of the template's `.mcp.json`,
//! with the database moved into a temporary directory.

use serde_json::{json, Value as J};
use tiramemsu_mcp::{parse_args, Command, Server};

const MCP_JSON: &str = include_str!("../../../quickstarts/coding-agent/.mcp.json");
const SESSION: &str = include_str!("../../../quickstarts/coding-agent/session.jsonl");

/// The template's server, started with its `.mcp.json` arguments on a fresh file.
fn template_server(dir: &tempfile::TempDir) -> Server {
    let mcp: J = serde_json::from_str(MCP_JSON).unwrap();
    let server = &mcp["mcpServers"]["memory"];
    assert_eq!(server["command"], "tiramemsu-mcp");
    let args: Vec<String> = server["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_string())
        .collect();
    let Command::Serve(mut config) = parse_args(&args).unwrap() else {
        panic!(".mcp.json must start the server")
    };
    assert_eq!(config.db.to_str(), Some(".tiramemsu/memory.db"));
    config.db = dir.path().join("memory.db");
    Server::open(config).unwrap()
}

/// Every key of `expected` matches `actual`; arrays match element by element and
/// must have the same length. Returns the path of the first difference.
fn partial_match(expected: &J, actual: &J, path: &str) -> Result<(), String> {
    match (expected, actual) {
        (J::Object(e), J::Object(a)) => {
            for (k, ev) in e {
                let av = a.get(k).ok_or_else(|| format!("{path}.{k} is missing"))?;
                partial_match(ev, av, &format!("{path}.{k}"))?;
            }
            Ok(())
        }
        (J::Array(e), J::Array(a)) => {
            if e.len() != a.len() {
                return Err(format!(
                    "{path} has {} items, recorded {}",
                    a.len(),
                    e.len()
                ));
            }
            for (i, (ev, av)) in e.iter().zip(a).enumerate() {
                partial_match(ev, av, &format!("{path}[{i}]"))?;
            }
            Ok(())
        }
        _ if expected == actual => Ok(()),
        _ => Err(format!("{path} is {actual}, recorded {expected}")),
    }
}

/// Sends each recorded call and compares the result; returns the first mismatch.
fn replay(session: &str) -> Result<usize, String> {
    let dir = tempfile::tempdir().unwrap();
    let mut server = template_server(&dir);
    let mut n = 0;
    for (i, line) in session
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
    {
        let step: J = serde_json::from_str(line).map_err(|e| format!("line {}: {e}", i + 1))?;
        let note = step["note"].as_str().unwrap_or_default();
        let req = json!({ "jsonrpc": "2.0", "id": i + 1, "method": "tools/call",
                          "params": { "name": step["call"], "arguments": step["args"] } });
        let out: J = serde_json::from_str(&server.handle(&req.to_string()).unwrap()).unwrap();
        let result = &out["result"];
        eprintln!(
            "line {} {}: {}",
            i + 1,
            step["call"],
            result["structuredContent"]
        );
        if result["isError"] == true {
            return Err(format!(
                "line {} ({note}): the call failed: {result}",
                i + 1
            ));
        }
        partial_match(&step["expect"], &result["structuredContent"], "response")
            .map_err(|e| format!("line {} ({note}): {e}", i + 1))?;
        n += 1;
    }
    Ok(n)
}

// @tg: verifies:: [[openspec:quickstart-templates#Four use-case templates#Coding-agent memory over MCP]] {level: e2e}
// @tg: verifies:: [[openspec:quickstart-templates#Templates run in CI against workspace packages#Seed session replayed]] {level: integration}
#[test]
fn coding_agent_seed_session_replays() {
    assert_eq!(replay(SESSION), Ok(10));
}

#[test]
fn a_changed_recorded_value_fails_the_replay() {
    let changed = SESSION.replacen("\"eid\": 1", "\"eid\": 2", 1);
    assert_ne!(changed, SESSION, "the session records the decision's eid");
    let err = replay(&changed).unwrap_err();
    assert!(err.starts_with("line 1 (record a decision)"), "{err}");
}
