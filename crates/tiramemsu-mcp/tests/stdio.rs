//! The `tiramemsu-mcp` binary over stdio, as an MCP client starts it.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{json, Value as J};

const BIN: &str = env!("CARGO_BIN_EXE_tiramemsu-mcp");

// a whole session: handshake, write, read, an error, and a clean exit at EOF
// @tg: verifies:: [[tests#MCP Adapter#Stdio Session End To End]] {since: "2026-10-03", level: unit}
#[test]
fn stdio_session_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("memory.db");
    let mut child = Command::new(BIN)
        .args(["--db", db.to_str().unwrap(), "--text-index"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    // writes one message (a JSON string is sent as raw text) and reads the
    // answer when one is due
    let mut ask = move |msg: J| -> Option<J> {
        let (text, answered) = match &msg {
            J::String(raw) => (raw.clone(), true),
            m => (m.to_string(), m.get("id").is_some()),
        };
        writeln!(stdin, "{text}").unwrap();
        stdin.flush().unwrap();
        if !answered {
            return None;
        }
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        Some(serde_json::from_str(&line).unwrap())
    };
    let r = ask(json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": { "protocolVersion": "2025-06-18", "capabilities": {},
                    "clientInfo": { "name": "test", "version": "1" } } }))
    .unwrap();
    assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
    assert!(ask(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).is_none());
    let r = ask(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).unwrap();
    let names: Vec<&str> = r["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    let mut expected = vec![
        "assert",
        "confirm",
        "supersede",
        "derive",
        "query",
        "dependents",
        "export_bundle",
        "import_bundle",
        "conflicts",
        "preview_bundle",
        "checkpoint",
        "checkpoints",
        "diff",
        "text_search",
        "define_embedding_model",
        "drop_embedding_model",
        "set_embedding",
        "vector_search",
        "recall",
        "unembedded",
        "save_answer",
        "saved_answers",
        "check_answers",
        "refresh_answer",
    ];
    if cfg!(feature = "n3") {
        expected.extend(["reason", "store_rules", "materialize"]);
    }
    if cfg!(feature = "datalog") {
        expected.extend([
            "datalog_query",
            "check_constraints",
            "store_program",
            "enforce_program",
            "materialize_program",
        ]);
    }
    if cfg!(feature = "elpi") {
        expected.extend([
            "elpi_query",
            "elpi_check",
            "store_elpi_program",
            "enforce_elpi",
            "materialize_elpi",
        ]);
    }
    expected.extend([
        "set_volatile",
        "clear_volatile",
        "claim_lease",
        "release_lease",
        "prune_leases",
        "leases",
    ]);
    expected.extend([
        "forks",
        "preview_merge_back",
        "merge_requests",
        "fork",
        "discard_fork",
        "request_merge_back",
        "preview_rebase",
        "rebase",
    ]);
    assert_eq!(names, expected);
    let call = |id: u64, name: &str, args: J| {
        json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": { "name": name, "arguments": args } })
    };
    let alice = json!({ "iri": "urn:tiramemsu:v:alice" });
    let r = ask(call(
        3,
        "assert",
        json!({ "s": alice, "p": { "iri": "urn:tiramemsu:v:note" }, "o": "met at the Lisbon offsite" }),
    ))
    .unwrap();
    assert_eq!(r["result"]["structuredContent"]["new"], true);
    // a malformed request is answered, and the server keeps serving
    let err = ask(json!("{oops")).unwrap();
    assert_eq!(err["error"]["code"], -32700);
    let r = ask(call(
        4,
        "query",
        json!({ "language": "sparql", "text": "SELECT ?" }),
    ))
    .unwrap();
    assert_eq!(r["result"]["isError"], true);
    assert_eq!(r["result"]["structuredContent"]["code"], "Parse");
    let r = ask(call(
        5,
        "query",
        json!({ "language": "sparql", "text": "SELECT ?o WHERE { v:alice v:note ?o }" }),
    ))
    .unwrap();
    let out = &r["result"]["structuredContent"];
    assert_eq!(
        out["result"]["rows"],
        json!([{ "o": "met at the Lisbon offsite" }])
    );
    assert_eq!(out["provenance"]["coverage"], "complete");
    let r = ask(call(6, "text_search", json!({ "text": "lisbon" }))).unwrap();
    assert_eq!(r["result"]["structuredContent"]["hits"][0]["s"], alice);
    drop(ask); // closes stdin
    let status = child.wait().unwrap();
    assert!(status.success());
}

// the binary refuses to start without --db, and explains itself on stderr
#[test]
fn the_binary_needs_a_database() {
    let out = Command::new(BIN).arg("--read-only").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--db"));
    let help = Command::new(BIN).arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("claude mcp add"));
}

// another process commits to the same file; the watch timer notices without a request
// @tg: verifies:: [[openspec:mcp-memory-adapter#Resource change notifications#Write by another process]] {level: integration}
#[test]
fn watch_notices_a_write_by_another_process() {
    use std::sync::mpsc;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("memory.db");
    let path = db.to_str().unwrap().to_string();
    let mut child = Command::new(BIN)
        .args(["--db", &path, "--watch-ms", "200"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = BufReader::new(child.stdout.take().unwrap());
    let (tx, rx) = mpsc::channel::<J>();
    std::thread::spawn(move || {
        for line in stdout.lines() {
            let Ok(line) = line else { return };
            if tx.send(serde_json::from_str(&line).unwrap()).is_err() {
                return;
            }
        }
    });
    let mut say = move |msg: J| {
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
    };
    let next = |what: &str| {
        rx.recv_timeout(Duration::from_secs(20))
            .unwrap_or_else(|_| panic!("no {what} within 20s"))
    };
    say(json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": { "protocolVersion": "2025-06-18", "capabilities": {},
                    "clientInfo": { "name": "test", "version": "1" } } }));
    assert_eq!(next("initialize")["id"], 1);
    say(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    let alice = json!({ "iri": "urn:tiramemsu:v:alice" });
    say(
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "assert",
        "arguments": { "s": alice, "p": { "iri": "urn:tiramemsu:v:worksAt" }, "o": "acme" } } }),
    );
    assert_eq!(next("assert")["id"], 2);
    say(
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "save_answer",
        "arguments": { "name": "owner", "language": "sparql",
                       "text": "SELECT ?o WHERE { v:alice v:worksAt ?o }" } } }),
    );
    assert_eq!(next("save_answer")["id"], 3);
    assert_eq!(
        next("list_changed")["method"],
        "notifications/resources/list_changed"
    );
    say(
        json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/subscribe",
        "params": { "uri": "tiramemsu://answers/owner" } }),
    );
    assert_eq!(next("subscribe")["id"], 4);

    // a second handle on the same file, as another process would hold
    let other = tiramemsu_json::Database::open(&path, &json!({})).unwrap();
    other
        .call(
            "transact",
            &json!({ "ops": [{ "op": "assert", "s": alice,
                               "p": { "iri": "urn:tiramemsu:v:knows" }, "o": "bob" }] }),
        )
        .unwrap();
    let n = next("updated");
    assert_eq!(n["method"], "notifications/resources/updated", "{n}");
    assert_eq!(n["params"]["uri"], "tiramemsu://answers/owner");
    drop(say);
    assert!(child.wait().unwrap().success());
}
