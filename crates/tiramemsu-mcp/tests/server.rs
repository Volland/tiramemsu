//! The memory tools in process: every scenario of `mcp-memory-adapter`, through
//! `Server::handle` (the JSON-RPC layer) and `Server::call_tool`.

use serde_json::{json, Value as J};
use tiramemsu_mcp::{Budget, Config, Server};

fn v(s: &str) -> J {
    json!({ "iri": format!("urn:tiramemsu:v:{s}") })
}

fn config(dir: &tempfile::TempDir) -> Config {
    Config::new(dir.path().join("memory.db"))
}

fn open(dir: &tempfile::TempDir) -> Server {
    Server::open(config(dir)).unwrap()
}

/// A `tools/call` request through the JSON-RPC layer; returns the tool result.
fn rpc_call(server: &mut Server, name: &str, args: J) -> J {
    let req = json!({ "jsonrpc": "2.0", "id": 9, "method": "tools/call",
                      "params": { "name": name, "arguments": args } });
    let out: J = serde_json::from_str(&server.handle(&req.to_string()).unwrap()).unwrap();
    assert_eq!(out["id"], 9);
    out["result"].clone()
}

/// The error code of a failed call, checking that it is a tool result with
/// `isError` and the same `{code, message}` as text and structured content.
fn tool_error(result: &J) -> String {
    assert_eq!(result["isError"], true, "{result}");
    let text: J = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text, result["structuredContent"]);
    assert!(text["message"].as_str().is_some_and(|m| !m.is_empty()));
    text["code"].as_str().unwrap().to_string()
}

/// The event count and the last transaction: what a refused write must not move.
fn counters(server: &Server) -> (usize, J) {
    let r = server
        .call_tool(
            "query",
            &json!({ "language": "sparql", "view": { "kind": "history" },
                     "text": "SELECT ?s ?p ?o WHERE { ?s ?p ?o }", "provenance": false }),
        )
        .unwrap();
    let rows = r["result"]["rows"].as_array().unwrap().len();
    let t = server
        .call_tool(
            "query",
            &json!({ "language": "sparql", "provenance": false,
                     "text": "SELECT (MAX(?t) AS ?last) WHERE { ?e tm:txAdded ?t }",
                     "view": { "kind": "history" } }),
        )
        .unwrap();
    (rows, t["result"]["rows"].clone())
}

fn seed(server: &Server) -> u64 {
    let r = server
        .call_tool(
            "assert",
            &json!({ "s": v("alice"), "p": v("worksAt"), "o": v("acme") }),
        )
        .unwrap();
    r["eid"].as_u64().unwrap()
}

// mcp-memory-adapter "Read-only mutation"
// @tg: verifies:: [[tests#MCP Adapter#Read Only Refuses Writes Before A Transaction]] {since: "2026-10-03", level: unit}
#[test]
fn read_only_refuses_writes_before_a_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let eid = seed(&open(&dir));
    let mut ro = Server::open(Config {
        read_only: true,
        ..config(&dir)
    })
    .unwrap();
    let before = counters(&ro);
    let r = rpc_call(
        &mut ro,
        "supersede",
        json!({ "eid": eid, "patch": { "o": v("globex") } }),
    );
    assert_eq!(tool_error(&r), "ReadOnly");
    // refused before the arguments are even looked at
    for (name, args) in [
        ("assert", json!({ "s": "x" })),
        ("confirm", json!({ "eid": eid })),
        ("import_bundle", json!({ "bundle": 1 })),
        ("derive", json!({ "s": "x" })),
    ] {
        assert_eq!(tool_error(&rpc_call(&mut ro, name, args)), "ReadOnly");
    }
    assert_eq!(counters(&ro), before);
    // the write tools are not offered, the reads still work
    let names: Vec<String> = ro
        .tools()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    let mut expected = vec![
        "query",
        "dependents",
        "export_bundle",
        "conflicts",
        "preview_bundle",
        "checkpoints",
        "diff",
        "text_search",
        "vector_search",
        "recall",
        "unembedded",
        "saved_answers",
    ];
    if cfg!(feature = "n3") {
        expected.push("reason");
    }
    if cfg!(feature = "datalog") {
        expected.extend(["datalog_query", "check_constraints"]);
    }
    if cfg!(feature = "elpi") {
        expected.extend(["elpi_query", "elpi_check"]);
    }
    expected.push("leases");
    // the fork and merge-back read surfaces (OpenSpec `add-memory-fork`, `add-memory-merge-back`)
    expected.extend(["forks", "preview_merge_back", "merge_requests"]);
    assert_eq!(names, expected);
    for name in ["save_answer", "check_answers", "refresh_answer"] {
        assert_eq!(tool_error(&rpc_call(&mut ro, name, json!({}))), "ReadOnly");
    }
    let r = ro.call_tool("dependents", &json!({ "eid": eid })).unwrap();
    // a statement stands on itself: retracting it retracts it
    assert_eq!(r["dependents"], json!([eid]));
}

// mcp-memory-adapter "Path injection"
// @tg: verifies:: [[tests#MCP Adapter#Requests Cannot Name Another Database]] {since: "2026-10-03", level: unit}
#[test]
fn requests_cannot_name_another_database() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    let other = dir.path().join("other.db");
    let other_s = other.to_str().unwrap();
    for (name, args) in [
        (
            "query",
            json!({ "language": "sparql", "text": "ASK {}", "path": other_s }),
        ),
        (
            "assert",
            json!({ "s": v("a"), "p": v("p"), "o": v("b"), "db": other_s }),
        ),
        ("text_search", json!({ "text": "x", "database": other_s })),
        ("export_bundle", json!({ "eid": 1, "file": other_s })),
    ] {
        assert_eq!(
            tool_error(&rpc_call(&mut server, name, args)),
            "PathNotAllowed",
            "{name}"
        );
    }
    // any undeclared argument is refused too, and so is SQL
    let r = rpc_call(
        &mut server,
        "query",
        json!({ "language": "sparql", "text": "ASK {}", "budget": { "maxRows": 0 } }),
    );
    assert_eq!(tool_error(&r), "InvalidArgument");
    let r = rpc_call(
        &mut server,
        "query",
        json!({ "language": "sql", "text": "SELECT * FROM triple" }),
    );
    assert_eq!(tool_error(&r), "InvalidArgument");
    assert!(!other.exists());
    // the configured file holds nothing from the refused calls
    assert_eq!(counters(&server).0, 0);
}

// mcp-memory-adapter "Repeated assertion"
// @tg: verifies:: [[tests#MCP Adapter#Repeated Assert Returns The Existing Statement]] {since: "2026-10-03", level: unit}
#[test]
fn repeated_assert_returns_the_existing_statement() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    let fact = json!({ "s": v("alice"), "p": v("worksAt"), "o": v("acme"),
                       "validFrom": "2020-01-01" });
    let first = rpc_call(&mut server, "assert", fact.clone());
    assert_eq!(first["isError"], false);
    let first = first["structuredContent"].clone();
    assert_eq!(first["new"], true);
    // the same fact with overlapping valid time
    let mut again = fact.clone();
    again["validFrom"] = json!("2021-06-01");
    let second = rpc_call(&mut server, "assert", again)["structuredContent"].clone();
    assert_eq!(second["eid"], first["eid"]);
    assert_eq!(second["new"], false);
    // confirm and supersede use the existing semantics
    let c = server
        .call_tool("confirm", &json!({ "eid": first["eid"] }))
        .unwrap();
    assert_eq!(c["eid"], first["eid"]);
    assert!(c["confirmation"].as_u64().is_some());
    let s = server
        .call_tool(
            "supersede",
            &json!({ "eid": { "stmt": first["eid"] }, "patch": { "o": v("globex") } }),
        )
        .unwrap();
    assert_ne!(s["eid"], first["eid"]);
    let r = server
        .call_tool(
            "query",
            &json!({ "language": "cypher",
                     "text": "MATCH (:Resource {iri: 'urn:tiramemsu:v:alice'})-[r:worksAt]->(o) RETURN o.iri AS o" }),
        )
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(r["provenance"]["coverage"], "unavailable");
    // the old statement is gone from now but not forgotten
    let e = server
        .call_tool(
            "supersede",
            &json!({ "eid": first["eid"], "patch": { "o": v("x") } }),
        )
        .unwrap_err();
    assert_eq!(e.code, "NotLive");
    let then = json!({ "kind": "asOf", "tx": c["t"] });
    let old = server
        .call_tool("dependents", &json!({ "eid": first["eid"], "view": then }))
        .unwrap();
    assert_eq!(old["view"], then);
    // the statement and its confirmation
    assert_eq!(old["dependents"], json!([first["eid"], c["confirmation"]]));
    // a graph adds a membership in the same transaction
    let g = server
        .call_tool(
            "assert",
            &json!({ "s": v("bob"), "p": v("knows"), "o": v("alice"), "graph": v("chat1") }),
        )
        .unwrap();
    assert_eq!(g["membership"]["new"], true);
}

// mcp-memory-adapter "Invalid bundle"
// @tg: verifies:: [[tests#MCP Adapter#Malformed Bundle Commits Nothing]] {since: "2026-10-03", level: unit}
#[test]
fn malformed_bundle_commits_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    let eid = seed(&server);
    server
        .call_tool(
            "assert",
            &json!({ "s": { "stmt": eid }, "p": v("source"), "o": "chat-1" }),
        )
        .unwrap();
    let bundle = server
        .call_tool("export_bundle", &json!({ "eid": eid }))
        .unwrap()["bundle"]
        .clone();
    assert_eq!(bundle["format"], "tiramemsu-bundle/1");
    let before = counters(&server);
    let mut broken = bundle.clone();
    broken["statements"][0]["s"] = json!(null);
    for bad in [json!({ "format": "other/1" }), json!("text"), broken] {
        let r = rpc_call(&mut server, "import_bundle", json!({ "bundle": bad }));
        assert_eq!(tool_error(&r), "InvalidArgument");
    }
    assert_eq!(counters(&server), before);
    // the bundle itself imports into a fresh memory
    let dir2 = tempfile::tempdir().unwrap();
    let fresh = open(&dir2);
    let r = fresh
        .call_tool("import_bundle", &json!({ "bundle": bundle }))
        .unwrap();
    assert_eq!(r["statements"].as_array().unwrap().len(), 2);
    assert_eq!(r["t"], 1);
}

// mcp-memory-adapter "Incomplete provenance"
// @tg: verifies:: [[tests#MCP Adapter#Query Reports View And Provenance Coverage]] {since: "2026-10-03", level: unit}
#[test]
fn query_reports_view_and_provenance_coverage() {
    let dir = tempfile::tempdir().unwrap();
    let server = open(&dir);
    for (a, b) in [("a", "b"), ("b", "c")] {
        server
            .call_tool("assert", &json!({ "s": v(a), "p": v("knows"), "o": v(b) }))
            .unwrap();
    }
    let q = |text: &str, extra: J| {
        let mut args = json!({ "language": "sparql", "text": text });
        for (k, val) in extra.as_object().unwrap() {
            args[k] = val.clone();
        }
        server.call_tool("query", &args).unwrap()
    };
    let r = q("SELECT ?x WHERE { v:a v:knows+ ?x }", json!({}));
    assert_eq!(r["result"]["rows"].as_array().unwrap().len(), 2);
    assert_eq!(r["result"]["provenance"], json!([[], []]));
    assert_eq!(r["provenance"]["coverage"], "incomplete");
    assert_eq!(r["provenance"]["gaps"], json!(["recursivePath"]));
    assert_eq!(r["view"], json!({ "kind": "now" }));
    let r = q(
        "PREFIX ex: <http://example.org/#>\nSELECT ?x WHERE { v:a v:knows ?x }",
        json!({ "view": { "kind": "asOf", "tx": 1 } }),
    );
    assert_eq!(r["result"]["provenance"], json!([[{ "stmt": 1 }]]));
    assert_eq!(
        r["provenance"],
        json!({ "coverage": "complete", "gaps": [] })
    );
    assert_eq!(r["view"], json!({ "kind": "asOf", "tx": 1 }));
    let r = q("ASK { v:a v:knows v:b }", json!({}));
    assert_eq!(r["result"]["value"], true);
    assert_eq!(r["provenance"]["coverage"], "unavailable");
    let r = q(
        "SELECT ?x WHERE { v:a v:knows ?x }",
        json!({ "provenance": false }),
    );
    assert_eq!(r["provenance"]["coverage"], "unavailable");
    assert!(r["result"].get("provenance").is_none());
    // an unsupported combination is an error, not retried as something else
    let e = server
        .call_tool(
            "query",
            &json!({ "language": "sparql", "text": "ASK {}", "provenance": true }),
        )
        .unwrap_err();
    assert_eq!(e.code, "Unsupported");
    let e = server
        .call_tool(
            "query",
            &json!({ "language": "cypher", "text": "MATCH (n) RETURN n", "provenance": true }),
        )
        .unwrap_err();
    assert_eq!(e.code, "InvalidArgument");
}

// queries only read: a SPARQL update or a Cypher write is refused
// @tg: verifies:: [[tests#MCP Adapter#Queries Cannot Write]] {since: "2026-10-03", level: unit}
#[test]
fn queries_cannot_write() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    for (language, text) in [
        ("sparql", "INSERT DATA { v:a v:p v:b }"),
        ("sparql", "PREFIX ex: <http://x/> DELETE WHERE { ?s ?p ?o }"),
        ("cypher", "CREATE (:Person {name: 'Eve'})"),
    ] {
        let r = rpc_call(
            &mut server,
            "query",
            json!({ "language": language, "text": text }),
        );
        assert_eq!(tool_error(&r), "Unsupported", "{text}");
    }
    assert_eq!(counters(&server).0, 0);
}

// mcp-memory-adapter "Limit exceeded"
// @tg: verifies:: [[tests#MCP Adapter#Budget Errors Leave The Server Serving]] {since: "2026-10-03", level: unit}
#[test]
fn budget_errors_leave_the_server_serving() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = Server::open(Config {
        budget: Budget {
            max_rows: Some(3),
            ..Budget::default()
        },
        ..config(&dir)
    })
    .unwrap();
    for o in ["a", "b", "c", "d", "e"] {
        server
            .call_tool("assert", &json!({ "s": v("x"), "p": v("p"), "o": v(o) }))
            .unwrap();
    }
    let all = json!({ "language": "sparql", "text": "SELECT ?o WHERE { v:x v:p ?o }" });
    let r = rpc_call(&mut server, "query", all);
    assert_eq!(tool_error(&r), "ResultLimitExceeded");
    // the next request runs
    let r = rpc_call(
        &mut server,
        "query",
        json!({ "language": "sparql", "text": "SELECT ?o WHERE { v:x v:p ?o } LIMIT 2",
                "provenance": false }),
    );
    assert_eq!(r["isError"], false);
    assert_eq!(
        r["structuredContent"]["result"]["rows"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    // an expired deadline is structured too
    let slow = Server::open(Config {
        budget: Budget {
            timeout_ms: Some(1),
            ..Budget::default()
        },
        ..config(&dir)
    })
    .unwrap();
    let deep = "SELECT (COUNT(*) AS ?n) WHERE { ?a ?p ?b . ?c ?q ?d . ?e ?r ?f . ?g ?s ?h . ?i ?t ?j . ?k ?u ?l }";
    let mut hit = false;
    for _ in 0..20 {
        match slow.call_tool(
            "query",
            &json!({ "language": "sparql", "text": deep, "provenance": false }),
        ) {
            Err(e) => {
                assert_eq!(e.code, "DeadlineExceeded");
                hit = true;
                break;
            }
            Ok(_) => continue,
        }
    }
    assert!(hit, "a 1 ms deadline never expired");
    assert!(slow.call_tool("dependents", &json!({ "eid": 1 })).is_ok());
    // text search without the index is a structured error as well
    let e = server
        .call_tool("text_search", &json!({ "text": "acme" }))
        .unwrap_err();
    assert_eq!(e.code, "TextIndexUnavailable");
}

// text recall through the adapter, on a server that builds the index at open
#[test]
fn text_search_returns_ranked_hits_with_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::open(Config {
        text_index: true,
        ..config(&dir)
    })
    .unwrap();
    server
        .call_tool(
            "assert",
            &json!({ "s": v("trip"), "p": v("note"), "o": "Lisbon offsite in May" }),
        )
        .unwrap();
    let r = server
        .call_tool("text_search", &json!({ "text": "lisbon", "limit": 5 }))
        .unwrap();
    assert_eq!(r["view"], json!({ "kind": "now" }));
    let hits = r["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["rank"], 1);
    assert_eq!(hits[0]["o"], "Lisbon offsite in May");
    assert!(hits[0]["evidence"].is_object());
    // the write tool's graph adds a membership; the search tool's graphs filter by it
    server
        .call_tool(
            "assert",
            &json!({ "s": v("call"), "p": v("note"), "o": "Lisbon flights booked", "graph": v("chat1") }),
        )
        .unwrap();
    let all = server
        .call_tool("text_search", &json!({ "text": "lisbon" }))
        .unwrap();
    assert_eq!(all["hits"].as_array().unwrap().len(), 2);
    let scoped = server
        .call_tool(
            "text_search",
            &json!({ "text": "lisbon", "graphs": [v("chat1")] }),
        )
        .unwrap();
    let scoped = scoped["hits"].as_array().unwrap();
    assert_eq!(scoped.len(), 1);
    assert_eq!(scoped[0]["o"], "Lisbon flights booked");
}

// the JSON-RPC layer: handshake, negotiation, ping, listing and protocol errors
// @tg: verifies:: [[tests#MCP Adapter#Protocol Handshake And Errors]] {since: "2026-10-03", level: unit}
#[test]
fn protocol_handshake_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    let send = |server: &mut Server, msg: J| -> Option<J> {
        server
            .handle(&msg.to_string())
            .map(|s| serde_json::from_str(&s).unwrap())
    };
    // an older revision is accepted, an unknown one gets the newest
    let init = |v: &str| {
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": { "protocolVersion": v, "capabilities": {},
                    "clientInfo": { "name": "t", "version": "0" } } })
    };
    let r = send(&mut server, init("2024-11-05")).unwrap();
    assert_eq!(r["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(r["result"]["serverInfo"]["name"], "tiramemsu-mcp");
    assert_eq!(r["result"]["capabilities"]["tools"]["listChanged"], false);
    assert_eq!(r["result"]["capabilities"]["resources"]["subscribe"], true);
    assert_eq!(r["result"]["capabilities"]["prompts"]["listChanged"], false);
    // before 2025-06-18 results carry text content only
    let call = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": { "name": "dependents", "arguments": { "eid": 1 } } });
    let r = send(&mut server, call.clone()).unwrap();
    assert!(r["result"].get("structuredContent").is_none());
    assert_eq!(r["result"]["content"][0]["type"], "text");
    let r = send(&mut server, init("1999-01-01")).unwrap();
    assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
    let r = send(&mut server, call).unwrap();
    assert_eq!(r["result"]["structuredContent"]["dependents"], json!([]));
    // notifications and client responses get no answer
    assert!(send(
        &mut server,
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
    )
    .is_none());
    assert!(send(
        &mut server,
        json!({ "jsonrpc": "2.0", "id": 5, "result": {} })
    )
    .is_none());
    assert!(server.handle("   ").is_none());
    let r = send(
        &mut server,
        json!({ "jsonrpc": "2.0", "id": "p", "method": "ping" }),
    )
    .unwrap();
    assert_eq!(r, json!({ "jsonrpc": "2.0", "id": "p", "result": {} }));
    let r = send(
        &mut server,
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
    )
    .unwrap();
    let n3_tools = if cfg!(feature = "n3") { 3 } else { 0 };
    let datalog_tools = if cfg!(feature = "datalog") { 5 } else { 0 };
    let elpi_tools = if cfg!(feature = "elpi") { 5 } else { 0 };
    assert_eq!(
        r["result"]["tools"].as_array().unwrap().len(),
        // + checkpoint, checkpoints and diff (`revert` needs --allow-revert),
        // + drop_embedding_model,
        // + forks, fork, discard_fork,
        // + preview_merge_back, merge_requests, request_merge_back,
        // + preview_rebase, rebase
        // + set_volatile, clear_volatile, claim_lease, release_lease, prune_leases, leases
        // (`merge_back` needs --allow-merge, `undo_merge_back` needs --allow-revert)
        38 + n3_tools + datalog_tools + elpi_tools
    );
    // protocol errors
    let code = |r: Option<J>| r.unwrap()["error"]["code"].as_i64().unwrap();
    let raw: J = serde_json::from_str(&server.handle("{not json").unwrap()).unwrap();
    assert_eq!(raw["error"]["code"], -32700);
    assert_eq!(raw["id"], J::Null);
    assert_eq!(
        code(send(
            &mut server,
            json!({ "jsonrpc": "2.0", "id": 4, "method": "completion/complete" })
        )),
        -32601
    );
    assert_eq!(
        code(send(
            &mut server,
            json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": { "name": "drop_everything" } })
        )),
        -32602
    );
    assert_eq!(
        code(send(&mut server, json!({ "id": 4, "method": "ping" }))),
        -32600
    );
    assert_eq!(code(send(&mut server, json!([]))), -32600);
    // a batch answers each request, and the server goes on
    let r = send(
        &mut server,
        json!([{ "jsonrpc": "2.0", "id": 7, "method": "ping" },
               { "jsonrpc": "2.0", "method": "notifications/initialized" },
               { "jsonrpc": "2.0", "id": 8, "method": "nope" }]),
    )
    .unwrap();
    assert_eq!(r.as_array().unwrap().len(), 2);
    assert_eq!(r[1]["error"]["code"], -32601);
    assert_eq!(
        server.call_tool("nope", &J::Null).unwrap_err().code,
        "UnknownTool"
    );
}

// @tg: verifies:: [[tests#Saved Answers#MCP Saved Answer Tools]] {since: "2026-10-03", level: unit}
#[test]
fn saved_answer_tools_mark_and_refresh() {
    let dir = tempfile::tempdir().unwrap();
    let server = open(&dir);
    let eid = seed(&server);
    let saved = server
        .call_tool(
            "save_answer",
            &json!({ "name": "employer", "language": "sparql",
                     "text": "SELECT ?o WHERE { v:alice v:worksAt ?o }" }),
        )
        .unwrap();
    assert_eq!(saved["answer"]["status"], "fresh");
    assert_eq!(saved["answer"]["dependencies"], json!([eid]));
    // an update is not an answer
    let r = server.call_tool(
        "save_answer",
        &json!({ "name": "w", "language": "sparql", "text": "INSERT DATA { v:a v:p v:b }" }),
    );
    assert_eq!(r.unwrap_err().code, "Unsupported");
    server
        .call_tool(
            "supersede",
            &json!({ "eid": eid, "patch": { "o": v("globex") } }),
        )
        .unwrap();
    let marks = server.call_tool("check_answers", &json!({})).unwrap();
    assert_eq!(marks["invalidations"][0]["status"], "stale");
    assert_eq!(marks["invalidations"][0]["cause"], "supportRetracted");
    let again = server.call_tool("check_answers", &json!({})).unwrap();
    assert_eq!(again["invalidations"], json!([]));
    let read = server
        .call_tool("saved_answers", &json!({ "name": "employer" }))
        .unwrap();
    assert_eq!(read["answers"][0]["status"], "stale");
    let fresh = server
        .call_tool("refresh_answer", &json!({ "name": "employer" }))
        .unwrap();
    assert_eq!(fresh["answer"]["status"], "fresh");
    assert_eq!(fresh["answer"]["result"]["rows"][0]["o"], v("globex"));
    let all = server.call_tool("saved_answers", &json!({})).unwrap();
    assert_eq!(all["answers"].as_array().unwrap().len(), 1);
    let missing = server.call_tool("refresh_answer", &json!({ "name": "nope" }));
    assert_eq!(missing.unwrap_err().code, "SavedAnswerNotFound");
}

// @tg: verifies:: [[tests#Memory Conflict Review#MCP Conflict And Preview Tools]] {since: "2026-10-03", level: unit}
#[test]
fn conflict_and_preview_tools_read_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let server = open(&dir);
    seed(&server);
    server
        .call_tool(
            "assert",
            &json!({ "s": v("alice"), "p": v("worksAt"), "o": v("initech"), "validFrom": 5 }),
        )
        .unwrap();
    let src_dir = tempfile::tempdir().unwrap();
    let src = open(&src_dir);
    let b = src
        .call_tool(
            "assert",
            &json!({ "s": v("bob"), "p": v("worksAt"), "o": v("globex") }),
        )
        .unwrap();
    let bundle = src
        .call_tool("export_bundle", &json!({ "eid": b["eid"] }))
        .unwrap()["bundle"]
        .clone();
    drop(server);
    // both tools are read tools, offered in read-only mode
    let ro = Server::open(Config {
        read_only: true,
        ..config(&dir)
    })
    .unwrap();
    let before = counters(&ro);
    let c = ro.call_tool("conflicts", &json!({})).unwrap();
    assert_eq!(c["view"], json!({ "kind": "now" }));
    let list = c["conflicts"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["s"], v("alice"));
    assert_eq!(
        list[0]["overlaps"],
        json!([{ "validFrom": 5, "validTo": null }])
    );
    assert_eq!(list[0]["values"].as_array().unwrap().len(), 2);
    let filtered = ro
        .call_tool("conflicts", &json!({ "s": v("bob"), "p": v("worksAt") }))
        .unwrap();
    assert_eq!(filtered["conflicts"], json!([]));
    let p = ro
        .call_tool("preview_bundle", &json!({ "bundle": bundle }))
        .unwrap();
    assert_eq!(p["preview"]["wouldCommit"], true, "{p}");
    assert_eq!(p["preview"]["statements"][0]["new"], true);
    assert_eq!(counters(&ro), before);
    // the arguments are checked like every tool's
    let e = ro
        .call_tool("preview_bundle", &json!({ "bundle": { "format": "nope" } }))
        .unwrap_err();
    assert_eq!(e.code, "InvalidArgument");
    let e = ro
        .call_tool("conflicts", &json!({ "path": "/tmp/other.db" }))
        .unwrap_err();
    assert_eq!(e.code, "PathNotAllowed");
    let e = ro
        .call_tool("conflicts", &json!({ "view": { "kind": "history" } }))
        .unwrap_err();
    assert_eq!(e.code, "Unsupported");
    // applying stays an explicit write tool, refused here
    let e = ro
        .call_tool("import_bundle", &json!({ "bundle": bundle }))
        .unwrap_err();
    assert_eq!(e.code, "ReadOnly");
    assert_eq!(counters(&ro), before);
}

// @tg: verifies:: [[tests#Vector Recall#MCP Vector Tools]] {since: "2026-10-11", level: unit}
#[test]
fn vector_tools_store_and_recall_embeddings() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = open(&dir);
    let model = "urn:example:models:toy";
    let r = rpc_call(
        &mut s,
        "define_embedding_model",
        json!({ "model": model, "dimensions": 2 }),
    );
    assert_eq!(r["structuredContent"]["new"], json!(true), "{r}");
    let fact = |s: &mut Server, o: &str| {
        let r = rpc_call(
            s,
            "assert",
            json!({ "s": v("trip"), "p": v("note"), "o": o }),
        );
        r["structuredContent"]["eid"].clone()
    };
    let lisbon = fact(&mut s, "lisbon offsite");
    let tram = fact(&mut s, "tram tickets");
    for (eid, vec) in [(&lisbon, json!([1.0, 0.0])), (&tram, json!([0.0, 1.0]))] {
        let r = rpc_call(
            &mut s,
            "set_embedding",
            json!({ "eid": eid, "model": model, "vector": vec }),
        );
        assert_eq!(r["structuredContent"]["new"], json!(true), "{r}");
    }
    let r = rpc_call(
        &mut s,
        "vector_search",
        json!({ "model": model, "vector": [0.8, 0.2], "limit": 1 }),
    );
    let out = &r["structuredContent"];
    assert_eq!(out["exact"], json!(true), "{r}");
    assert_eq!(out["hits"][0]["eid"], lisbon);
    let r = rpc_call(
        &mut s,
        "recall",
        json!({ "model": model, "vector": [0.0, 1.0], "limit": 2 }),
    );
    assert_eq!(r["structuredContent"]["hits"][0]["eid"], tram, "{r}");
    let r = rpc_call(
        &mut s,
        "set_embedding",
        json!({ "eid": lisbon, "model": model, "vector": [0.0, 1.0] }),
    );
    assert_eq!(tool_error(&r), "EmbeddingConflict");
    // the backlog tool lists statements without a vector
    let other = fact(&mut s, "unembedded note");
    let r = rpc_call(&mut s, "unembedded", json!({ "model": model }));
    let eids = r["structuredContent"]["eids"].as_array().unwrap().clone();
    assert!(eids.contains(&other), "{r}");
    assert!(!eids.contains(&lisbon));
    // drop retracts the live definition; second drop is a no-op; now search fails
    let d1 = rpc_call(&mut s, "drop_embedding_model", json!({ "model": model }));
    assert_eq!(d1["structuredContent"]["dropped"], json!(true), "{d1}");
    let d2 = rpc_call(&mut s, "drop_embedding_model", json!({ "model": model }));
    assert_eq!(d2["structuredContent"]["dropped"], json!(false), "{d2}");
    let r = rpc_call(
        &mut s,
        "vector_search",
        json!({ "model": model, "vector": [0.8, 0.2], "limit": 1 }),
    );
    assert_eq!(tool_error(&r), "InvalidQuery");
}

// @tg: verifies:: [[tests#Vector Recall#MCP Tools Agree With Queries]] {since: "2026-10-11", level: unit}
#[test]
fn vector_tool_agrees_with_a_sparql_query() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = open(&dir);
    let model = "urn:tiramemsu:v:toy";
    rpc_call(
        &mut s,
        "define_embedding_model",
        json!({ "model": model, "dimensions": 2 }),
    );
    for (i, x) in [[1.0, 0.0], [0.6, 0.8], [0.0, 1.0]].iter().enumerate() {
        let r = rpc_call(
            &mut s,
            "assert",
            json!({ "s": v("trip"), "p": v("note"), "o": format!("n{i}") }),
        );
        let eid = r["structuredContent"]["eid"].clone();
        rpc_call(
            &mut s,
            "set_embedding",
            json!({ "eid": eid, "model": model, "vector": x }),
        );
    }
    let tool = rpc_call(
        &mut s,
        "vector_search",
        json!({ "model": model, "vector": [1.0, 0.3] }),
    );
    let hits: Vec<J> = tool["structuredContent"]["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["eid"].clone())
        .collect();
    let q = rpc_call(
        &mut s,
        "query",
        json!({ "language": "sparql",
                "text": "SELECT ?e WHERE { ?e tm:vectorMatch \"[1.0, 0.3]\" ; tm:vectorModel v:toy ; tm:vectorRank ?r } ORDER BY ?r" }),
    );
    let rows = q["structuredContent"]["result"]["rows"]
        .as_array()
        .unwrap_or_else(|| panic!("{q}"))
        .clone();
    let from_query: Vec<J> = rows.iter().map(|r| r["e"]["stmt"].clone()).collect();
    assert_eq!(hits, from_query, "{q}");
}

// derived-beliefs "MCP read-only mode", and the write tool itself
// @tg: verifies:: [[openspec:derived-beliefs#Derive on every surface#MCP read-only mode]] {since: "2026-10-28", level: integration}
#[test]
fn derive_is_a_write_tool_hidden_in_read_only_mode() {
    let dir = tempfile::tempdir().unwrap();
    let server = open(&dir);
    let e1 = server
        .call_tool(
            "assert",
            &json!({ "s": v("alice"), "p": v("ordered"), "o": v("tea") }),
        )
        .unwrap()["eid"]
        .clone();
    let args = json!({ "s": v("alice"), "p": v("prefers"), "o": v("tea"), "support": [e1] });
    let d = server.call_tool("derive", &args).unwrap();
    assert_eq!(d["new"], true);
    let again = server.call_tool("derive", &args).unwrap();
    assert_eq!(
        (again["eid"].clone(), again["new"].clone()),
        (d["eid"].clone(), json!(false))
    );
    let deps = server
        .call_tool("dependents", &json!({ "eid": e1 }))
        .unwrap();
    assert!(deps["dependents"].as_array().unwrap().contains(&d["eid"]));
    // unknown arguments are refused, as for every tool
    let e = server
        .call_tool(
            "derive",
            &json!({ "s": v("a"), "p": v("b"), "o": 1, "support": [e1], "graph": v("g") }),
        )
        .unwrap_err();
    assert_eq!(e.code, "InvalidArgument");
    drop(server);
    let mut ro = Server::open(Config {
        read_only: true,
        ..config(&dir)
    })
    .unwrap();
    assert!(ro.tools().iter().all(|t| t["name"] != "derive"));
    assert_eq!(tool_error(&rpc_call(&mut ro, "derive", args)), "ReadOnly");
}

#[cfg(feature = "n3")]
const SOCRATES: &str = "{ ?x a v:Human } => { ?x a v:Mortal }.";

#[cfg(feature = "n3")]
fn human(server: &Server, who: &str) -> J {
    server
        .call_tool(
            "assert",
            &json!({ "s": v(who), "p": { "iri": "http://www.w3.org/1999/02/22-rdf-syntax-ns#type" },
                     "o": v("Human") }),
        )
        .unwrap()["eid"]
        .clone()
}

// n3-rule-sets "MCP read-only mode hides rule writes"
// @tg: verifies:: [[openspec:n3-rule-sets#Rule-set surfaces#MCP read-only mode hides rule writes]] {since: "2026-10-28", level: integration}
#[cfg(feature = "n3")]
#[test]
fn mcp_read_only_mode_hides_rule_writes() {
    let dir = tempfile::tempdir().unwrap();
    {
        let server = open(&dir);
        human(&server, "socrates");
        server
            .call_tool(
                "store_rules",
                &json!({ "ruleSet": "urn:tiramemsu:v:mortality", "n3": SOCRATES }),
            )
            .unwrap();
    }
    let mut ro = Server::open(Config {
        read_only: true,
        ..config(&dir)
    })
    .unwrap();
    let names: Vec<String> = ro
        .tools()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    assert!(names.iter().any(|n| n == "reason"));
    assert!(names
        .iter()
        .all(|n| n != "store_rules" && n != "materialize"));
    let before = counters(&ro);
    for (name, args) in [
        ("store_rules", json!({ "ruleSet": "urn:x", "n3": SOCRATES })),
        (
            "materialize",
            json!({ "ruleSet": "urn:tiramemsu:v:mortality" }),
        ),
    ] {
        assert_eq!(tool_error(&rpc_call(&mut ro, name, args)), "ReadOnly");
    }
    assert_eq!(counters(&ro), before);
    // reasoning reads, so it runs in read-only mode
    let r = ro
        .call_tool("reason", &json!({ "ruleSet": "urn:tiramemsu:v:mortality" }))
        .unwrap();
    assert_eq!(r["conclusions"].as_array().unwrap().len(), 1);
    assert_eq!(r["view"], json!({ "kind": "now" }));
}

// The N3 tools: store_rules (idempotent for equal text), reason with text and
// with the stored rule set, strict arguments and typed errors.
// @tg: verifies:: [[openspec:n3-reasoning#Reasoning surfaces]] {since: "2026-10-28", level: integration}
#[cfg(feature = "n3")]
#[test]
fn reason_and_store_rules_tools() {
    let dir = tempfile::tempdir().unwrap();
    let server = open(&dir);
    let e1 = human(&server, "socrates");
    let r = server
        .call_tool("reason", &json!({ "rules": SOCRATES }))
        .unwrap();
    assert_eq!(r["conclusions"][0]["o"], v("Mortal"), "{r}");
    assert_eq!(
        r["conclusions"][0]["proof"]["premises"],
        json!([{ "eid": e1 }])
    );
    let args = json!({ "ruleSet": "urn:tiramemsu:v:mortality", "n3": SOCRATES });
    let s1 = server.call_tool("store_rules", &args).unwrap();
    assert_eq!(s1["changed"], true);
    let s2 = server.call_tool("store_rules", &args).unwrap();
    assert_eq!(
        (s2["eid"].clone(), s2["changed"].clone()),
        (s1["eid"].clone(), json!(false))
    );
    let stored = server
        .call_tool(
            "reason",
            &json!({ "ruleSet": v("mortality"), "view": { "kind": "now" }, "time": "atemporal" }),
        )
        .unwrap();
    assert_eq!(stored["ruleSetStatement"], s1["eid"]);
    assert_eq!(stored["conclusions"][0]["proof"]["ruleSet"], v("mortality"));
    let err = |name: &str, args: J| server.call_tool(name, &args).unwrap_err().code;
    assert_eq!(err("reason", json!({ "rules": "{ ?x a" })), "N3Parse");
    assert_eq!(
        err("reason", json!({ "ruleSet": "urn:tiramemsu:v:none" })),
        "UnknownRuleSet"
    );
    assert_eq!(
        err("store_rules", json!({ "ruleSet": "urn:x", "n3": "{ ?x a" })),
        "N3Parse"
    );
    assert_eq!(
        err("reason", json!({ "rules": SOCRATES, "dryRun": true })),
        "InvalidArgument"
    );
    assert_eq!(
        err("store_rules", json!({ "n3": SOCRATES })),
        "InvalidArgument"
    );
    assert_eq!(
        err(
            "materialize",
            json!({ "ruleSet": "urn:x", "file": "/tmp/x" })
        ),
        "PathNotAllowed"
    );
}

// n3-materialization surfaces: the MCP write tool, with a dry run first.
// @tg: verifies:: [[openspec:n3-materialization#Materialization surfaces]] {since: "2026-10-28", level: integration}
#[cfg(feature = "n3")]
#[test]
fn materialize_tool() {
    let dir = tempfile::tempdir().unwrap();
    let server = open(&dir);
    human(&server, "socrates");
    server
        .call_tool(
            "store_rules",
            &json!({ "ruleSet": "urn:tiramemsu:v:mortality", "n3": SOCRATES }),
        )
        .unwrap();
    let before = counters(&server);
    let dry = server
        .call_tool(
            "materialize",
            &json!({ "ruleSet": "urn:tiramemsu:v:mortality", "dryRun": true }),
        )
        .unwrap();
    assert_eq!(dry["dryRun"], true);
    assert_eq!(dry["derived"].as_array().unwrap().len(), 1);
    assert_eq!(counters(&server), before);
    let r = server
        .call_tool(
            "materialize",
            &json!({ "ruleSet": "urn:tiramemsu:v:mortality", "requireComplete": true }),
        )
        .unwrap();
    assert_eq!(r["derived"].as_array().unwrap().len(), 1);
    assert_eq!(r["status"], "complete");
}

#[cfg(feature = "datalog")]
const REPORTS: &str =
    "reports(X, Y) :- v:manager(X, Y).\nreports(X, Z) :- reports(X, Y), v:manager(Y, Z).\n";

#[cfg(feature = "datalog")]
const POLICIES: &str = "constraint no_self error :- reports(X, X).\n\
constraint flat warn :- reports(X, Y), reports(Y, Z).\n";

/// `alice -manager-> bob -manager-> carol`; returns the two statement ids.
#[cfg(feature = "datalog")]
fn chain(server: &Server) -> (J, J) {
    let fact = |s: &str, o: &str| {
        server
            .call_tool(
                "assert",
                &json!({ "s": v(s), "p": v("manager"), "o": v(o) }),
            )
            .unwrap()["eid"]
            .clone()
    };
    (fact("alice", "bob"), fact("bob", "carol"))
}

// datalog-programs "Read-only MCP hides writes"
// @tg: verifies:: [[openspec:datalog-programs#Datalog read surfaces#Read-only MCP hides writes]] {level: integration}
#[cfg(feature = "datalog")]
#[test]
fn read_only_mcp_hides_datalog_writes() {
    let dir = tempfile::tempdir().unwrap();
    {
        let server = open(&dir);
        chain(&server);
        server
            .call_tool(
                "store_program",
                &json!({ "program": "urn:tiramemsu:v:reporting", "text": REPORTS }),
            )
            .unwrap();
    }
    let mut ro = Server::open(Config {
        read_only: true,
        ..config(&dir)
    })
    .unwrap();
    let names: Vec<String> = ro
        .tools()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    assert!(names.iter().any(|n| n == "datalog_query"));
    assert!(names.iter().any(|n| n == "check_constraints"));
    assert!(names
        .iter()
        .all(|n| n != "store_program" && n != "materialize_program"));
    let before = counters(&ro);
    let r = rpc_call(
        &mut ro,
        "store_program",
        json!({ "program": "urn:x", "text": REPORTS }),
    );
    assert_eq!(tool_error(&r), "ReadOnly");
    assert_eq!(counters(&ro), before);
    let r = rpc_call(
        &mut ro,
        "materialize_program",
        json!({ "program": "urn:tiramemsu:v:reporting" }),
    );
    assert_eq!(tool_error(&r), "ReadOnly");
    assert_eq!(counters(&ro), before);
    // Datalog reads, so it runs in read-only mode
    let r = ro
        .call_tool(
            "datalog_query",
            &json!({ "stored": "urn:tiramemsu:v:reporting", "goal": "reports(v:alice, X)" }),
        )
        .unwrap();
    assert_eq!(r["rows"].as_array().unwrap().len(), 2);
    assert_eq!(r["view"], json!({ "kind": "now" }));
    let c = ro
        .call_tool(
            "check_constraints",
            &json!({ "program": format!("{REPORTS}{POLICIES}") }),
        )
        .unwrap();
    assert_eq!(c["status"], "complete");
    assert_eq!(c["violated"][0]["name"], "flat");
}

// The Datalog tools: datalog_query with text and with a stored program,
// store_program (idempotent for equal text), check_constraints, strict
// arguments and typed errors.
// @tg: verifies:: [[openspec:datalog-programs#Datalog read surfaces]] {level: integration}
#[cfg(feature = "datalog")]
#[test]
fn datalog_query_store_program_and_check_tools() {
    let dir = tempfile::tempdir().unwrap();
    let server = open(&dir);
    let (e1, e2) = chain(&server);
    let r = server
        .call_tool(
            "datalog_query",
            &json!({ "program": REPORTS, "goal": "reports(v:alice, X)", "proof": true }),
        )
        .unwrap();
    assert_eq!(r["status"], "complete", "{r}");
    assert_eq!(r["columns"], json!(["X"]));
    assert_eq!(r["rows"][0]["values"], json!([v("bob")]));
    assert_eq!(r["rows"][1]["values"], json!([v("carol")]));
    assert_eq!(r["rows"][0]["valid"], json!([{ "from": null, "to": null }]));
    assert!(r["rows"][0]["proof"].is_array(), "{r}");
    let args =
        json!({ "program": "urn:tiramemsu:v:reporting", "text": format!("{REPORTS}{POLICIES}") });
    let s1 = server.call_tool("store_program", &args).unwrap();
    assert_eq!(s1["changed"], true);
    let s2 = server.call_tool("store_program", &args).unwrap();
    assert_eq!(
        (s2["eid"].clone(), s2["changed"].clone()),
        (s1["eid"].clone(), json!(false))
    );
    let stored = server
        .call_tool(
            "datalog_query",
            &json!({ "stored": v("reporting"), "goal": "reports(X, v:carol)",
                     "view": { "kind": "now" }, "time": "atemporal" }),
        )
        .unwrap();
    assert_eq!(stored["programStatement"], s1["eid"]);
    assert_eq!(stored["rows"].as_array().unwrap().len(), 2);
    // alice -> bob -> carol is two levels deep: `flat` is violated, `no_self` is not
    let c = server
        .call_tool(
            "check_constraints",
            &json!({ "stored": "urn:tiramemsu:v:reporting" }),
        )
        .unwrap();
    assert_eq!(c["checked"], json!(["no_self", "flat"]));
    assert_eq!(c["violated"].as_array().unwrap().len(), 1, "{c}");
    assert_eq!(c["violated"][0]["name"], "flat");
    assert_eq!(c["violated"][0]["severity"], "warn");
    assert_eq!(c["violated"][0]["violations"][0]["eids"], json!([e1, e2]));
    let only = server
        .call_tool(
            "check_constraints",
            &json!({ "stored": "urn:tiramemsu:v:reporting", "only": ["no_self"] }),
        )
        .unwrap();
    assert_eq!(only["checked"], json!(["no_self"]));
    assert_eq!(only["violated"], json!([]));
    let err = |name: &str, args: J| server.call_tool(name, &args).unwrap_err().code;
    assert_eq!(
        err("datalog_query", json!({ "program": "p(X) :- v:q(X, Y" })),
        "DatalogParse"
    );
    assert_eq!(
        err(
            "datalog_query",
            json!({ "stored": "urn:tiramemsu:v:none", "goal": "p(X)" })
        ),
        "UnknownProgram"
    );
    assert_eq!(
        err(
            "store_program",
            json!({ "program": "urn:x", "text": "p(X) :- v:q(X, Y" })
        ),
        "DatalogParse"
    );
    assert_eq!(
        err(
            "datalog_query",
            json!({ "program": REPORTS, "stored": "urn:x" })
        ),
        "InvalidArgument"
    );
    assert_eq!(
        err(
            "check_constraints",
            json!({ "program": POLICIES, "goal": "p(X)" })
        ),
        "InvalidArgument"
    );
    assert_eq!(
        err("store_program", json!({ "text": REPORTS })),
        "InvalidArgument"
    );
    assert_eq!(
        err(
            "datalog_query",
            json!({ "program": REPORTS, "file": "/tmp/x" })
        ),
        "PathNotAllowed"
    );
}

// materialize_program writes a stored program's conclusions as derived beliefs:
// dryRun writes nothing, a run derives them, a re-run finds them existing, and an
// unknown program or a stray argument is refused.
// @tg: verifies:: [[openspec:datalog-materialization#Materialization surfaces]] {level: integration}
#[cfg(feature = "datalog")]
#[test]
fn materialize_program_tool() {
    let dir = tempfile::tempdir().unwrap();
    let server = open(&dir);
    chain(&server);
    server
        .call_tool(
            "store_program",
            &json!({
                "program": "urn:tiramemsu:v:chain",
                "text": "v:reportsTo(X, Y) :- v:manager(X, Y).\n\
                         v:reportsTo(X, Z) :- v:reportsTo(X, Y), v:manager(Y, Z).\n",
            }),
        )
        .unwrap();
    let before = counters(&server);
    let dry = server
        .call_tool(
            "materialize_program",
            &json!({ "program": "urn:tiramemsu:v:chain", "dryRun": true }),
        )
        .unwrap();
    assert_eq!(dry["dryRun"], true);
    assert_eq!(dry["derived"].as_array().unwrap().len(), 3, "{dry}");
    assert_eq!(counters(&server), before);
    let r = server
        .call_tool(
            "materialize_program",
            &json!({ "program": "urn:tiramemsu:v:chain", "requireComplete": true }),
        )
        .unwrap();
    assert_eq!(r["derived"].as_array().unwrap().len(), 3);
    assert_eq!(r["status"], "complete");
    let again = server
        .call_tool(
            "materialize_program",
            &json!({ "program": "urn:tiramemsu:v:chain" }),
        )
        .unwrap();
    assert!(again["derived"].as_array().unwrap().is_empty());
    assert_eq!(again["existing"].as_array().unwrap().len(), 3);
    let err = |args: J| {
        server
            .call_tool("materialize_program", &args)
            .unwrap_err()
            .code
    };
    assert_eq!(
        err(json!({ "program": "urn:tiramemsu:v:none" })),
        "UnknownProgram"
    );
    assert_eq!(err(json!({})), "InvalidArgument");
    assert_eq!(
        err(json!({ "program": "urn:tiramemsu:v:chain", "text": "x" })),
        "InvalidArgument"
    );
}

#[cfg(feature = "datalog")]
const ONE_CEO: &str = "constraint one_ceo error :- v:role(X, v:CEO), v:role(Y, v:CEO), X != Y.\n";

// enforce_program turns a stored program's error constraints on; a violating
// write through the ordinary write tools is then refused with
// ConstraintViolated and its violations, and writes nothing.
// @tg: verifies:: [[openspec:datalog-constraints#Constraint surfaces]] {level: integration}
#[cfg(feature = "datalog")]
#[test]
fn enforce_program_refuses_violating_writes() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    let ceo = |who: &str| json!({ "s": v(who), "p": v("role"), "o": v("CEO") });
    server.call_tool("assert", &ceo("a")).unwrap();
    server
        .call_tool(
            "store_program",
            &json!({ "program": "urn:tiramemsu:v:policies", "text": ONE_CEO }),
        )
        .unwrap();
    let on = server
        .call_tool(
            "enforce_program",
            &json!({ "program": "urn:tiramemsu:v:policies" }),
        )
        .unwrap();
    assert!(on["eid"].as_u64().is_some(), "{on}");
    assert_eq!(on["on"], true);
    assert!(on["t"].as_u64().is_some());
    let before = counters(&server);
    let r = rpc_call(&mut server, "assert", ceo("b"));
    assert_eq!(tool_error(&r), "ConstraintViolated");
    let e = &r["structuredContent"];
    assert_eq!(e["constraint"], "one_ceo");
    let vs = e["violations"].as_array().unwrap();
    assert_eq!(vs.len(), 2, "{e}");
    assert_eq!(vs[0]["severity"], "error");
    assert_eq!(vs[0]["eids"].as_array().unwrap().len(), 2);
    assert_eq!(vs[0]["valid"], json!([{ "from": null, "to": null }]));
    assert_eq!(counters(&server), before);
    // strict arguments
    let err = |name: &str, args: J| server.call_tool(name, &args).unwrap_err().code;
    assert_eq!(
        err("enforce_program", json!({ "on": true })),
        "InvalidArgument"
    );
    assert_eq!(
        err(
            "enforce_program",
            json!({ "program": "urn:tiramemsu:v:policies", "text": ONE_CEO })
        ),
        "InvalidArgument"
    );
    assert_eq!(
        err(
            "enforce_program",
            json!({ "program": "urn:tiramemsu:v:none" })
        ),
        "UnknownProgram"
    );
    // turned off, the write goes through
    let off = server
        .call_tool(
            "enforce_program",
            &json!({ "program": "urn:tiramemsu:v:policies", "on": false }),
        )
        .unwrap();
    assert_eq!(off["eid"], J::Null);
    assert_eq!(off["on"], false);
    server.call_tool("assert", &ceo("b")).unwrap();
}

// @tg: verifies:: [[openspec:datalog-constraints#Constraint surfaces]] {level: integration}
#[cfg(feature = "datalog")]
#[test]
fn read_only_mcp_hides_enforce_program() {
    let dir = tempfile::tempdir().unwrap();
    {
        let server = open(&dir);
        server
            .call_tool(
                "store_program",
                &json!({ "program": "urn:tiramemsu:v:policies", "text": ONE_CEO }),
            )
            .unwrap();
    }
    let mut ro = Server::open(Config {
        read_only: true,
        ..config(&dir)
    })
    .unwrap();
    assert!(ro.tools().iter().all(|t| t["name"] != "enforce_program"));
    let before = counters(&ro);
    let r = rpc_call(
        &mut ro,
        "enforce_program",
        json!({ "program": "urn:tiramemsu:v:policies" }),
    );
    assert_eq!(tool_error(&r), "ReadOnly");
    assert_eq!(counters(&ro), before);
}

// The ELPI tools end to end: store, query, check, enforce and materialize.
// @tg: verifies:: [[openspec:elpi-query-calls#ELPI bridge operations#MCP tools]] {level: integration}
#[test]
#[cfg(feature = "elpi")]
fn elpi_tools() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::open(Config::new(dir.path().join("m.db"))).unwrap();
    let iri = |s: &str| json!({ "iri": format!("urn:tiramemsu:v:{s}") });
    server
        .call_tool(
            "assert",
            &json!({ "s": iri("a"), "p": iri("parent"), "o": iri("b") }),
        )
        .unwrap();
    server
        .call_tool(
            "assert",
            &json!({ "s": iri("b"), "p": iri("parent"), "o": iri("c") }),
        )
        .unwrap();
    let text = "tm.conclude (triple X (iri \"urn:tiramemsu:v:grandparent\") Z) [E1, E2] :-\n  tm.triple X (iri \"urn:tiramemsu:v:parent\") Y E1,\n  tm.triple Y (iri \"urn:tiramemsu:v:parent\") Z E2.\n";
    let s = server
        .call_tool(
            "store_elpi_program",
            &json!({ "program": "urn:tiramemsu:v:g", "text": text }),
        )
        .unwrap();
    assert_eq!(s["changed"], json!(true));
    let q = server
        .call_tool(
            "elpi_query",
            &json!({ "stored": "urn:tiramemsu:v:g", "goal": "tm.triple (iri \"urn:tiramemsu:v:a\") _ Y _" }),
        )
        .unwrap();
    assert_eq!(q["rows"].as_array().unwrap().len(), 1);
    let m = server
        .call_tool(
            "materialize_elpi",
            &json!({ "program": "urn:tiramemsu:v:g" }),
        )
        .unwrap();
    assert_eq!(m["derived"].as_array().unwrap().len(), 1);
    let c = server
        .call_tool("elpi_check", &json!({ "stored": "urn:tiramemsu:v:g" }))
        .unwrap();
    assert_eq!(c["violations"], json!([]));
    let e = server
        .call_tool("enforce_elpi", &json!({ "program": "urn:tiramemsu:v:g" }))
        .unwrap();
    assert!(e["eid"].as_u64().is_some(), "{e}");
}

fn tool_names(server: &Server) -> Vec<String> {
    server
        .tools()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

// @tg: verifies:: [[openspec:memory-checkpoints#Agent access to revert is opt-in#Revert hidden by default]] {level: integration}
#[test]
fn revert_hidden_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let server = open(&dir);
    let names = tool_names(&server);
    for t in ["checkpoint", "checkpoints", "diff"] {
        assert!(names.iter().any(|n| n == t), "{t} missing");
    }
    assert!(!names.iter().any(|n| n == "revert"));
    let e = server
        .call_tool("revert", &json!({ "target": "1" }))
        .unwrap_err();
    assert_eq!(e.code, "UnknownTool");
    let with = Server::open(Config {
        allow_revert: true,
        ..config(&dir)
    })
    .unwrap();
    let def = with
        .tools()
        .into_iter()
        .find(|t| t["name"] == "revert")
        .expect("listed with --allow-revert");
    assert_eq!(def["annotations"]["destructiveHint"], true);
}

// @tg: verifies:: [[openspec:memory-checkpoints#Agent access to revert is opt-in#Read-only refuses writes]] {level: integration}
#[test]
fn checkpoint_read_only_refuses_writes() {
    let dir = tempfile::tempdir().unwrap();
    seed(&open(&dir));
    let mut ro = Server::open(Config {
        read_only: true,
        allow_revert: true,
        ..config(&dir)
    })
    .unwrap();
    let before = counters(&ro);
    let r = rpc_call(&mut ro, "checkpoint", json!({ "name": "start" }));
    assert_eq!(tool_error(&r), "ReadOnly");
    let r = rpc_call(&mut ro, "revert", json!({ "target": "1" }));
    assert_eq!(tool_error(&r), "ReadOnly");
    assert_eq!(counters(&ro), before);
    let names = tool_names(&ro);
    assert!(names.iter().any(|n| n == "diff"));
    assert!(!names.iter().any(|n| n == "checkpoint" || n == "revert"));
}

// @tg: verifies:: [[openspec:memory-checkpoints#Agent access to revert is opt-in#Agent rolls back]] {level: integration}
#[test]
fn agent_rolls_back() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::open(Config {
        allow_revert: true,
        ..config(&dir)
    })
    .unwrap();
    seed(&server);
    let c = server
        .call_tool("checkpoint", &json!({ "name": "start" }))
        .unwrap();
    assert_eq!(c["name"], "start");
    let a = server
        .call_tool(
            "assert",
            &json!({ "s": v("mallory"), "p": v("worksAt"), "o": v("acme") }),
        )
        .unwrap();
    let list = server.call_tool("checkpoints", &json!({})).unwrap();
    assert_eq!(list["checkpoints"][0]["name"], "start");
    let d = server
        .call_tool("diff", &json!({ "from": "start" }))
        .unwrap();
    assert_eq!(d["added"][0]["eid"], a["eid"]);
    let p = server
        .call_tool("revert", &json!({ "target": "start", "preview": true }))
        .unwrap();
    assert_eq!(p["preview"]["wouldCommit"], true);
    let r = server
        .call_tool("revert", &json!({ "target": "start" }))
        .unwrap();
    assert_eq!(r["revert"]["retracted"], json!([a["eid"]]));
    let d = server
        .call_tool("diff", &json!({ "from": "start", "byContent": true }))
        .unwrap();
    assert!(d["added"].as_array().unwrap().is_empty());
}

// ---------------------------------------------------------------- branches

fn count_alice(server: &Server, branch: Option<&str>) -> usize {
    let mut args = json!({ "language": "sparql", "provenance": false,
                           "text": "SELECT ?o WHERE { v:alice v:knows ?o }" });
    if let Some(b) = branch {
        args["branch"] = json!(b);
    }
    server.call_tool("query", &args).unwrap()["result"]["rows"]
        .as_array()
        .unwrap()
        .len()
}

fn assert_knows(server: &Server, who: &str, branch: Option<&str>) -> J {
    let mut args = json!({ "s": v("alice"), "p": v("knows"), "o": v(who) });
    if let Some(b) = branch {
        args["branch"] = json!(b);
    }
    server.call_tool("assert", &args).unwrap()
}

fn forked(server: &Server, label: &str) -> J {
    server
        .call_tool("fork", &json!({ "label": label }))
        .unwrap()
}

// @tg: verifies:: [[openspec:memory-fork#Agents work in a branch through the server#Write in the branch, not in the parent]] {level: integration}
// @tg: verifies:: [[openspec:mcp-memory-adapter#Explicit local configuration#Branch selects a fork]] {level: integration}
#[test]
fn a_write_in_a_branch_stays_in_the_branch() {
    let dir = tempfile::tempdir().unwrap();
    let server = open(&dir);
    assert_knows(&server, "bob", None);
    forked(&server, "plan-a");
    let r = assert_knows(&server, "carol", Some("plan-a"));
    assert_eq!(r["branch"], "plan-a");
    assert_eq!(count_alice(&server, Some("plan-a")), 2);
    assert_eq!(count_alice(&server, None), 1);
}

// @tg: verifies:: [[openspec:memory-fork#Agents work in a branch through the server#Two branches side by side]] {level: integration}
#[test]
fn two_branches_hold_only_their_own_statements() {
    let dir = tempfile::tempdir().unwrap();
    let server = open(&dir);
    forked(&server, "plan-a");
    forked(&server, "plan-b");
    assert_knows(&server, "bob", Some("plan-a"));
    assert_knows(&server, "carol", Some("plan-b"));
    assert_knows(&server, "dave", Some("plan-b"));
    assert_eq!(count_alice(&server, Some("plan-a")), 1);
    assert_eq!(count_alice(&server, Some("plan-b")), 2);
}

// @tg: verifies:: [[openspec:memory-fork#Agents work in a branch through the server#Branch is not a path]] {level: integration}
// @tg: verifies:: [[openspec:mcp-memory-adapter#Explicit local configuration#Branch outside the fork directory]] {level: integration}
#[test]
fn a_branch_is_never_a_path() {
    let dir = tempfile::tempdir().unwrap();
    let server = open(&dir);
    forked(&server, "plan-a");
    let other = dir.path().join("other.tm");
    for b in [other.to_str().unwrap(), "../memory.db", "nope", ""] {
        let e = server
            .call_tool("query", &json!({ "language": "sparql", "text": "SELECT * WHERE { ?s ?p ?o }", "branch": b }))
            .unwrap_err();
        assert_eq!(e.code, "UnknownFork", "{b:?}");
    }
    assert!(!other.exists());
    let e = server
        .call_tool("fork", &json!({ "label": "x", "path": "/tmp/x.tm" }))
        .unwrap_err();
    assert_eq!(e.code, "PathNotAllowed");
}

// @tg: verifies:: [[openspec:memory-fork#Agents fork only into the fork directory#Read-only server]] {level: integration}
#[test]
fn a_read_only_server_refuses_fork_and_branch_writes() {
    let dir = tempfile::tempdir().unwrap();
    {
        let server = open(&dir);
        forked(&server, "plan-a");
    }
    let mut c = config(&dir);
    c.read_only = true;
    let server = Server::open(c).unwrap();
    let e = server
        .call_tool("fork", &json!({ "label": "b" }))
        .unwrap_err();
    assert_eq!(e.code, "ReadOnly");
    let e = server
        .call_tool(
            "assert",
            &json!({ "s": v("a"), "p": v("p"), "o": v("b"), "branch": "plan-a" }),
        )
        .unwrap_err();
    assert_eq!(e.code, "ReadOnly");
    assert!(server.call_tool("forks", &J::Null).is_ok());
    assert!(!dir.path().join("forks").read_dir().unwrap().any(|f| f
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with('.')));
}

// @tg: verifies:: [[openspec:memory-fork#Agent forks are bounded and reclaimed#Limit reached]] {level: integration}
#[test]
fn the_fork_limit_refuses_one_more_and_creates_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = config(&dir);
    c.max_forks = 2;
    let server = Server::open(c).unwrap();
    forked(&server, "a");
    forked(&server, "b");
    let before = dir.path().join("forks").read_dir().unwrap().count();
    let e = server
        .call_tool("fork", &json!({ "label": "c" }))
        .unwrap_err();
    assert_eq!(e.code, "ForkLimit");
    assert_eq!(dir.path().join("forks").read_dir().unwrap().count(), before);
}

// @tg: verifies:: [[openspec:memory-fork#Agent forks are bounded and reclaimed#Agent throws a sandbox away]] {level: integration}
#[test]
fn a_discarded_fork_frees_a_slot_and_keeps_its_file_for_the_grace_period() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = config(&dir);
    c.max_forks = 1;
    let server = Server::open(c).unwrap();
    forked(&server, "a");
    server
        .call_tool("discard_fork", &json!({ "branch": "a" }))
        .unwrap();
    let list = server.call_tool("forks", &J::Null).unwrap();
    assert_eq!(list["forks"][0]["state"], "discarded");
    forked(&server, "b");
    let files = dir.path().join("forks").read_dir().unwrap().count();
    assert_eq!(files, 2, "the discarded fork's file is still there");
    let e = server
        .call_tool(
            "query",
            &json!({ "language": "sparql", "text": "SELECT * WHERE { ?s ?p ?o }", "branch": "a" }),
        )
        .unwrap_err();
    assert_eq!(e.code, "UnknownFork", "a discarded fork is not live");
}

// @tg: verifies:: [[openspec:memory-fork#Agent forks are bounded and reclaimed#Expiry cannot be extended by the agent]] {level: integration}
#[test]
fn an_agent_cannot_ask_for_a_longer_life_than_the_server_allows() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = config(&dir);
    c.fork_ttl_secs = 7 * 86_400;
    let server = Server::open(c).unwrap();
    let r = server
        .call_tool(
            "fork",
            &json!({ "label": "long", "expiresInSeconds": 30 * 86_400 }),
        )
        .unwrap();
    assert_eq!(r["ttlSeconds"], 7 * 86_400);
    let r = server
        .call_tool("fork", &json!({ "label": "short", "expiresInSeconds": 60 }))
        .unwrap();
    assert_eq!(r["ttlSeconds"], 60);
}

// Pruning deletes the files of this parent's discarded forks after the grace period, and no other file.
// @tg: verifies:: [[openspec:memory-fork#Agent forks are bounded and reclaimed#Agent throws a sandbox away]] {level: integration}
#[test]
fn pruning_deletes_only_this_parents_expired_fork_files() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = config(&dir);
    c.fork_grace_secs = 0;
    {
        let server = Server::open(c.clone()).unwrap();
        forked(&server, "gone");
        forked(&server, "kept");
        server
            .call_tool("discard_fork", &json!({ "branch": "gone" }))
            .unwrap();
    }
    let stranger = dir.path().join("forks").join("stranger-00000000.tm");
    std::fs::write(&stranger, b"not ours").unwrap();
    // opening the server prunes
    let server = Server::open(c).unwrap();
    let names: Vec<String> = dir
        .path()
        .join("forks")
        .read_dir()
        .unwrap()
        .map(|f| f.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(!names.iter().any(|n| n.starts_with("gone-")), "{names:?}");
    assert!(names.iter().any(|n| n.starts_with("kept-")), "{names:?}");
    assert!(stranger.exists());
    assert_eq!(
        server.call_tool("forks", &J::Null).unwrap()["forks"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

// =========================================================================
// Merge-back MCP tools (OpenSpec `add-memory-merge-back`)
// =========================================================================

// @tg: verifies:: [[openspec:memory-merge-back#Agents apply merges only by opt-in#Default server]] {level: integration}
#[test]
fn mcp_default_server_hides_merge_back_and_lists_preview_and_request() {
    let dir = tempfile::tempdir().unwrap();
    let server = open(&dir);
    let names: Vec<String> = server
        .tools()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    assert!(!names.iter().any(|n| n == "merge_back"));
    assert!(!names.iter().any(|n| n == "undo_merge_back"));
    assert!(names.iter().any(|n| n == "preview_merge_back"));
    assert!(names.iter().any(|n| n == "merge_requests"));
    assert!(names.iter().any(|n| n == "request_merge_back"));
    let e = server
        .call_tool("merge_back", &json!({ "branch": "x" }))
        .unwrap_err();
    assert_eq!(e.code, "UnknownTool");

    // Read-only mode refuses merge_back even with --allow-merge
    let mut c = config(&dir);
    c.allow_merge = true;
    c.read_only = true;
    let ro = Server::open(c).unwrap();
    let ro_names: Vec<String> = ro
        .tools()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    assert!(!ro_names.iter().any(|n| n == "merge_back"));
    assert!(!ro_names.iter().any(|n| n == "request_merge_back"));
    assert_eq!(
        ro.call_tool("merge_back", &json!({ "branch": "x" }))
            .unwrap_err()
            .code,
        "ReadOnly"
    );
}

// @tg: verifies:: [[openspec:memory-merge-back#Agents apply merges only by opt-in#Not clean becomes a request]] {level: integration}
#[test]
fn mcp_merge_back_not_clean_becomes_pending_request() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = config(&dir);
    c.allow_merge = true;
    c.allow_revert = true;
    let server = Server::open(c).unwrap();
    // Mark v:age as single-valued (`sys:one`) so concurrent different values conflict.
    server
        .call_tool(
            "assert",
            &json!({
                "s": v("age"),
                "p": { "iri": "urn:tiramemsu:sys:cardinality" },
                "o": { "iri": "urn:tiramemsu:sys:one" }
            }),
        )
        .unwrap();
    forked(&server, "work");
    // Parent sets age=30, child sets age=31.
    server
        .call_tool(
            "assert",
            &json!({ "s": v("alice"), "p": v("age"), "o": 30 }),
        )
        .unwrap();
    server
        .call_tool(
            "assert",
            &json!({ "s": v("alice"), "p": v("age"), "o": 31, "branch": "work" }),
        )
        .unwrap();

    let rep = server
        .call_tool("merge_back", &json!({ "branch": "work" }))
        .unwrap();
    assert_eq!(rep["applied"], false, "{rep}");
    assert_eq!(rep["needsReview"], true, "{rep}");
    assert!(
        !rep["reviewReasons"].as_array().unwrap().is_empty(),
        "expected review reasons: {rep}"
    );
    // Parent still only has age=30 (nothing merged).
    let q = server
        .call_tool(
            "query",
            &json!({
                "language": "sparql",
                "text": "SELECT ?o WHERE { v:alice v:age ?o }"
            }),
        )
        .unwrap();
    assert_eq!(q["result"]["rows"].as_array().unwrap().len(), 1);
    // Fork is listed as pending and merge_requests shows it.
    let forks = server.call_tool("forks", &J::Null).unwrap();
    assert_eq!(forks["forks"][0]["state"], "pending");
    let reqs = server.call_tool("merge_requests", &J::Null).unwrap();
    assert_eq!(reqs["total"], 1);
    assert_eq!(reqs["requests"][0]["label"], "work");
}

// @tg: verifies:: [[openspec:memory-merge-back#Agents cannot choose the policy#Policy as an argument]] {level: integration}
#[test]
fn mcp_merge_back_rejects_policy_and_conflict_preference_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = config(&dir);
    c.allow_merge = true;
    let server = Server::open(c).unwrap();
    forked(&server, "p1");
    server
        .call_tool(
            "assert",
            &json!({ "s": v("a"), "p": v("note"), "o": "hi", "branch": "p1" }),
        )
        .unwrap();
    let before = counters(&server);
    for bad in [
        json!({ "branch": "p1", "onConflict": "prefer-child" }),
        json!({ "branch": "p1", "policy": { "autoApply": true } }),
        json!({ "branch": "p1", "allowExpired": true }),
        json!({ "branch": "p1", "expect": "deadbeef" }),
    ] {
        let e = server.call_tool("merge_back", &bad).unwrap_err();
        assert_eq!(e.code, "InvalidArgument", "{bad}");
    }
    assert_eq!(counters(&server), before, "nothing written on invalid args");
}

// @tg: verifies:: [[openspec:memory-merge-back#Agent-facing reports are bounded#Large merge]] {level: integration}
#[test]
fn mcp_preview_merge_back_bounds_large_report_and_keeps_full_digest() {
    let dir = tempfile::tempdir().unwrap();
    let server = open(&dir);
    let f = forked(&server, "bulk");
    let uuid = f["uuid"].as_str().unwrap().to_string();
    let child_path = dir
        .path()
        .join("forks")
        .join(format!("bulk-{}.tm", &uuid[..8]));
    // Insert 20,000 statements in one child transaction directly via Rust Db for speed.
    {
        let child = tiramemsu::Db::open(&child_path, tiramemsu::OpenOptions::default()).unwrap();
        child
            .transact(tiramemsu::TxOptions::default(), |tx| {
                let p = tiramemsu::Value::iri("urn:tiramemsu:v:item");
                for i in 0..20_000u32 {
                    let s = format!("urn:tiramemsu:v:e{i}");
                    tx.assert(
                        tiramemsu::Value::iri(&s),
                        &p,
                        tiramemsu::Value::Int(i64::from(i)),
                        tiramemsu::Valid::default(),
                    )?;
                }
                Ok(())
            })
            .unwrap();
    }
    let bounded = server
        .call_tool("preview_merge_back", &json!({ "branch": "bulk" }))
        .unwrap();
    assert_eq!(bounded["inserted"].as_array().unwrap().len(), 50);
    assert_eq!(bounded["insertedTotal"], 20_000);
    assert_eq!(bounded["byPredicate"]["urn:tiramemsu:v:item"], 20_000);
    // Digest must match the full unbounded preview.
    let parent = tiramemsu::Db::open(&config(&dir).db, tiramemsu::OpenOptions::default()).unwrap();
    let child = tiramemsu::Db::open(&child_path, tiramemsu::OpenOptions::default()).unwrap();
    let full = parent
        .preview_merge_back(&child, &tiramemsu::MergeBackOptions::default())
        .unwrap();
    assert_eq!(bounded["digest"], full.digest);
}

// =========================================================================
// Rebase MCP tools (OpenSpec `add-memory-rebase`)
// =========================================================================

// @tg: verifies:: [[openspec:memory-rebase#Agents rebase with fork permission#Read-only server]] {level: integration}
#[test]
fn mcp_read_only_server_refuses_rebase_and_creates_no_file() {
    let dir = tempfile::tempdir().unwrap();
    {
        let server = open(&dir);
        forked(&server, "ro-plan");
    }
    let before = dir.path().join("forks").read_dir().unwrap().count();
    let mut c = config(&dir);
    c.read_only = true;
    let ro = Server::open(c).unwrap();
    let names: Vec<String> = ro
        .tools()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    assert!(!names.iter().any(|n| n == "rebase" || n == "preview_rebase"));
    assert_eq!(
        ro.call_tool("rebase", &json!({ "branch": "ro-plan" }))
            .unwrap_err()
            .code,
        "ReadOnly"
    );
    assert_eq!(dir.path().join("forks").read_dir().unwrap().count(), before);
}

// @tg: verifies:: [[openspec:memory-rebase#Agents rebase with fork permission#Rebase at the fork limit]] {level: integration}
// @tg: verifies:: [[openspec:memory-rebase#Lineage records the rebase#The label follows the work]] {level: integration}
#[test]
fn mcp_rebase_at_fork_limit_moves_label_and_keeps_count() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = config(&dir);
    c.max_forks = 1;
    let server = Server::open(c).unwrap();
    let orig = forked(&server, "plan-a");
    let old_uuid = orig["uuid"].as_str().unwrap().to_string();

    server
        .call_tool(
            "assert",
            &json!({ "s": v("alice"), "p": v("likes"), "o": v("tea"), "branch": "plan-a" }),
        )
        .unwrap();
    server
        .call_tool(
            "assert",
            &json!({ "s": v("bob"), "p": v("likes"), "o": v("coffee") }),
        )
        .unwrap();

    // Preview rebase writes nothing
    let prev = server
        .call_tool("preview_rebase", &json!({ "branch": "plan-a" }))
        .unwrap();
    assert_eq!(prev["applied"], false);
    assert_eq!(prev["insertedTotal"], 1);

    // Rebase succeeds even though max_forks == 1 is already reached
    let rep = server
        .call_tool("rebase", &json!({ "branch": "plan-a" }))
        .unwrap();
    assert_eq!(rep["applied"], true, "{rep}");
    let new_uuid = rep["newFork"].as_str().unwrap().to_string();
    assert_ne!(new_uuid, old_uuid);
    assert!(rep.get("path").is_none(), "MCP never leaks host file paths");

    // `forks()` lists the new fork active with label `plan-a` and the old fork as `rebased`.
    let forks = server.call_tool("forks", &J::Null).unwrap();
    let arr = forks["forks"].as_array().unwrap();
    let active: Vec<_> = arr.iter().filter(|f| f["state"] == "active").collect();
    let rebased: Vec<_> = arr.iter().filter(|f| f["state"] == "rebased").collect();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0]["uuid"], new_uuid);
    assert_eq!(active[0]["label"], "plan-a");
    assert_eq!(rebased.len(), 1);
    assert_eq!(rebased[0]["uuid"], old_uuid);

    // Calling a memory tool with `branch: "plan-a"` runs on the new fork and sees BOTH facts!
    let q = server
        .call_tool(
            "query",
            &json!({
                "language": "sparql",
                "text": "SELECT ?s ?o WHERE { ?s v:likes ?o } ORDER BY ?s",
                "branch": "plan-a"
            }),
        )
        .unwrap();
    assert_eq!(q["result"]["rows"].as_array().unwrap().len(), 2, "{q}");
}

// @tg: verifies:: [[openspec:crypto-shredding#Erase transaction#Erased value]] {level: integration}
#[test]
fn no_erase_tool_is_offered_and_an_erased_value_reads_as_the_marker() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("memory.db");
    {
        let db = tiramemsu::Db::open(&path, tiramemsu::OpenOptions::default()).unwrap();
        let v = |s: &str| tiramemsu::Value::iri(format!("urn:tiramemsu:v:{s}"));
        db.transact(tiramemsu::TxOptions::default(), |tx| {
            tx.assert(
                v("email"),
                tiramemsu::Value::iri("urn:tiramemsu:sys:sensitive"),
                tiramemsu::Value::Bool(true),
                tiramemsu::Valid::ALWAYS,
            )?;
            tx.assert(
                v("alice"),
                v("email"),
                tiramemsu::Value::str("a@x.org"),
                tiramemsu::Valid::ALWAYS,
            )?;
            tx.erase_subject(v("alice"))?;
            Ok(())
        })
        .unwrap();
    }
    let server = Server::open(Config {
        allow_revert: true,
        ..config(&dir)
    })
    .unwrap();
    // erasure is an operator action: no tool for it, whatever else is switched on
    assert!(!tool_names(&server).iter().any(|n| n.contains("erase")));
    let r = server
        .call_tool(
            "query",
            &json!({ "language": "sparql", "provenance": false,
                     "text": "SELECT ?e WHERE { <urn:tiramemsu:v:alice> <urn:tiramemsu:v:email> ?e }" }),
        )
        .map(|j| j.to_string());
    let text = r.expect("the query tool runs");
    assert!(
        text.contains("urn:tiramemsu:sys:Erased") && !text.contains("a@x.org"),
        "{text}"
    );
}

fn b64url(bytes: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..=c.len() {
            out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

// add-signed-bundles "Trust policy": the server's flags decide, the agent cannot relax them
// @tg: verifies:: [[openspec:signed-bundles#Import under a trust policy]] {level: integration}
#[test]
fn the_server_applies_its_trust_policy_to_bundles() {
    use tiramemsu::{Bundle, BundleFormat, SignedBundle, SigningKey};
    let dir = tempfile::tempdir().unwrap();
    let source = open(&dir);
    source
        .call_tool(
            "assert",
            &json!({ "s": v("alice"), "p": v("worksAt"), "o": v("acme") }),
        )
        .unwrap();
    let exported = source
        .call_tool("export_bundle", &json!({ "eid": 1 }))
        .unwrap()["bundle"]
        .clone();
    let bundle = Bundle::from_json(&exported).unwrap();
    let good = SigningKey::from_bytes(&[1u8; 32]);
    let other = SigningKey::from_bytes(&[2u8; 32]);
    let sign = |k: &SigningKey| SignedBundle::sign(&bundle, k, 7).unwrap().to_json();

    let dir2 = tempfile::tempdir().unwrap();
    let mut cfg = config(&dir2);
    cfg.trusted_keys = vec![b64url(&good.verifying_key().to_bytes())];
    cfg.require_signed_bundles = true;
    let mut strict = Server::open(cfg).unwrap();
    let before = counters(&strict);
    for (bundle, code) in [
        (exported.clone(), "SignatureRequired"),
        (sign(&other), "UntrustedSigner"),
    ] {
        let r = rpc_call(
            &mut strict,
            "import_bundle",
            json!({ "bundle": bundle.clone() }),
        );
        assert_eq!(tool_error(&r), code);
        let r = rpc_call(&mut strict, "preview_bundle", json!({ "bundle": bundle }));
        assert_eq!(tool_error(&r), code);
    }
    let mut forged = sign(&good);
    forged["signature"]["signedAt"] = json!(8);
    let r = rpc_call(&mut strict, "import_bundle", json!({ "bundle": forged }));
    assert_eq!(tool_error(&r), "SignatureInvalid");
    assert_eq!(counters(&strict), before, "a refused bundle writes nothing");
    let p = strict
        .call_tool("preview_bundle", &json!({ "bundle": sign(&good) }))
        .unwrap();
    assert!(p["preview"]["signer"]
        .as_str()
        .unwrap()
        .starts_with("urn:tiramemsu:key:ed25519:"));
    let r = strict
        .call_tool("import_bundle", &json!({ "bundle": sign(&good) }))
        .unwrap();
    assert!(!r["statements"].as_array().unwrap().is_empty());
}

// ---------------------------------------------------------------- leases

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

// @tg: verifies:: [[openspec:volatile-state#MCP tools claim and release leases#Agent claims without a clock]] {level: integration}
// @tg: verifies:: [[openspec:volatile-state#MCP tools claim and release leases#Held claim over MCP writes nothing]] {level: integration}
#[test]
fn an_agent_claims_a_lease_without_a_clock() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    let before = now_ms();
    let r = rpc_call(
        &mut server,
        "claim_lease",
        json!({ "s": v("task7"), "key": v("lease"), "holder": v("agent-a"), "ttlMs": 30_000 }),
    );
    let r = &r["structuredContent"];
    assert_eq!(r["granted"], true, "{r}");
    let at = r["at"].as_i64().unwrap();
    assert!(at >= before && at <= now_ms(), "{r}");
    assert_eq!(r["lease"]["expiresAt"].as_i64(), Some(at + 30_000));
    assert_eq!(r["capped"], false);
    // a second agent is refused and nothing is written; with require the refusal is an error
    let before = counters(&server);
    let held = server
        .call_tool(
            "claim_lease",
            &json!({ "s": v("task7"), "key": v("lease"), "holder": v("agent-b"), "ttlMs": 30_000 }),
        )
        .unwrap();
    assert_eq!(held["granted"], false);
    assert_eq!(held["lease"]["holder"], v("agent-a"));
    assert_eq!(held["lease"]["expiresAt"].as_i64(), Some(at + 30_000));
    assert_eq!(counters(&server), before, "a held claim wrote");
    let e = server
        .call_tool(
            "claim_lease",
            &json!({ "s": v("task7"), "key": v("lease"), "holder": v("agent-b"), "ttlMs": 30_000,
                     "require": true }),
        )
        .unwrap_err();
    assert_eq!(e.code, "LeaseHeld");
    // listing, filtering, releasing and pruning
    let l = server.call_tool("leases", &json!({})).unwrap();
    assert_eq!(l["leases"].as_array().unwrap().len(), 1, "{l}");
    let one = server
        .call_tool("leases", &json!({ "s": v("task7"), "key": v("lease") }))
        .unwrap();
    assert_eq!(one["leases"][0]["holder"], v("agent-a"), "{one}");
    let none = server
        .call_tool("leases", &json!({ "s": v("other") }))
        .unwrap();
    assert_eq!(none["leases"], json!([]));
    let rel = server
        .call_tool(
            "release_lease",
            &json!({ "s": v("task7"), "key": v("lease"), "holder": v("agent-a") }),
        )
        .unwrap();
    assert_eq!(rel["released"], true);
    let p = server.call_tool("prune_leases", &json!({})).unwrap();
    assert_eq!(p["pruned"], 0);
    // a claim longer than the server's maximum is cut to it
    let long = server
        .call_tool(
            "claim_lease",
            &json!({ "s": v("task8"), "key": v("lease"), "holder": v("agent-a"), "at": 1_000,
                     "until": 1_000 + 10 * 86_400_000_i64 }),
        )
        .unwrap();
    assert_eq!(long["capped"], true);
    assert_eq!(long["lease"]["expiresAt"], json!(1_000 + 86_400_000_i64));
    // volatile values: a property of a node the graph already has
    seed(&server);
    server
        .call_tool(
            "set_volatile",
            &json!({ "s": v("alice"), "key": v("lastSeen"), "value": 7 }),
        )
        .unwrap();
    let q = server
        .call_tool(
            "query",
            &json!({ "language": "cypher", "provenance": false,
                     "text": "MATCH (n) WHERE n.lastSeen = 7 RETURN count(n) AS c" }),
        )
        .unwrap();
    assert_eq!(q["result"]["rows"][0][0], json!(1), "{q}");
    server
        .call_tool(
            "clear_volatile",
            &json!({ "s": v("alice"), "key": v("lastSeen") }),
        )
        .unwrap();
}

// @tg: verifies:: [[openspec:volatile-state#MCP tools claim and release leases#Read-only server]] {level: integration}
#[test]
fn a_read_only_server_lists_leases_but_no_lease_writes() {
    let dir = tempfile::tempdir().unwrap();
    seed(&open(&dir));
    let mut ro = Server::open(Config {
        read_only: true,
        ..config(&dir)
    })
    .unwrap();
    let out: J = serde_json::from_str(
        &ro.handle(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string())
            .unwrap(),
    )
    .unwrap();
    let names: Vec<&str> = out["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"leases"));
    for w in [
        "set_volatile",
        "clear_volatile",
        "claim_lease",
        "release_lease",
        "prune_leases",
    ] {
        assert!(!names.contains(&w), "{w} listed in read-only mode");
    }
    let e = ro
        .call_tool(
            "claim_lease",
            &json!({ "s": v("t"), "key": v("lease"), "holder": v("a"), "ttlMs": 1_000 }),
        )
        .unwrap_err();
    assert_eq!(e.code, "ReadOnly");
}

#[test]
fn a_lease_claimed_in_a_branch_stays_in_the_branch() {
    let dir = tempfile::tempdir().unwrap();
    let server = open(&dir);
    forked(&server, "plan-a");
    let r = server
        .call_tool(
            "claim_lease",
            &json!({ "s": v("task7"), "key": v("lease"), "holder": v("a"), "ttlMs": 60_000,
                     "branch": "plan-a" }),
        )
        .unwrap();
    assert_eq!(
        (r["granted"].clone(), r["branch"].clone()),
        (json!(true), json!("plan-a"))
    );
    let in_branch = server
        .call_tool("leases", &json!({ "branch": "plan-a" }))
        .unwrap();
    assert_eq!(in_branch["leases"].as_array().unwrap().len(), 1);
    let in_parent = server.call_tool("leases", &json!({})).unwrap();
    assert_eq!(in_parent["leases"], json!([]));
}

// ---------------------------------------------------------------------------
// Resources, change notifications and prompts (OpenSpec change
// `add-mcp-prompts-resources`).

/// Sends one JSON-RPC message and returns the parsed response, if any.
fn send(server: &mut Server, msg: J) -> Option<J> {
    server
        .handle(&msg.to_string())
        .map(|s| serde_json::from_str(&s).unwrap())
}

/// A request with `params`; returns the whole response.
fn rpc(server: &mut Server, method: &str, params: J) -> J {
    send(
        server,
        json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }),
    )
    .unwrap()
}

/// Initializes the session at `revision` and sends `notifications/initialized`.
fn initialized(server: &mut Server, revision: &str) -> J {
    let r = rpc(
        server,
        "initialize",
        json!({ "protocolVersion": revision, "capabilities": {},
                "clientInfo": { "name": "t", "version": "0" } }),
    );
    assert!(send(
        server,
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
    )
    .is_none());
    r["result"].clone()
}

/// Saves the answer `name` (who alice works at) through the JSON-RPC layer.
fn save_employer(server: &mut Server, name: &str, view: Option<J>) -> J {
    let mut args = json!({ "name": name, "language": "sparql",
                           "text": "SELECT ?o WHERE { v:alice v:worksAt ?o }" });
    if let Some(v) = view {
        args["view"] = v;
    }
    let r = rpc_call(server, "save_answer", args);
    assert_eq!(r["isError"], false, "{r}");
    r
}

/// The answer a `resources/read` returns.
fn read_answer(server: &mut Server, uri: &str) -> J {
    let r = rpc(server, "resources/read", json!({ "uri": uri }));
    let c = &r["result"]["contents"][0];
    assert_eq!(c["uri"], uri, "{r}");
    assert_eq!(c["mimeType"], "application/json");
    serde_json::from_str(c["text"].as_str().unwrap()).unwrap()
}

/// The `{"code"}` in a JSON-RPC error's data, with its JSON-RPC code.
fn rpc_error(r: &J) -> (i64, String) {
    let e = &r["error"];
    (
        e["code"]
            .as_i64()
            .unwrap_or_else(|| panic!("not an error: {r}")),
        e["data"]["code"].as_str().unwrap_or_default().to_string(),
    )
}

/// The URIs of the `updated` notifications in `ns`, and whether the list changed.
fn notified(ns: &[J]) -> (Vec<String>, bool) {
    let updated = ns
        .iter()
        .filter(|n| n["method"] == "notifications/resources/updated")
        .map(|n| n["params"]["uri"].as_str().unwrap().to_string())
        .collect();
    let listed = ns
        .iter()
        .any(|n| n["method"] == "notifications/resources/list_changed");
    (updated, listed)
}

// every negotiated revision advertises resources and prompts; titles only from 2025-06-18
// @tg: verifies:: [[tests#MCP Adapter#Resources And Prompts Are Advertised]] {since: "2026-12-26", level: integration}
#[test]
fn resources_and_prompts_are_advertised_for_every_revision() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    for rev in tiramemsu_mcp::SUPPORTED_PROTOCOL_VERSIONS {
        let r = initialized(&mut server, rev);
        assert_eq!(r["protocolVersion"], *rev);
        assert_eq!(
            r["capabilities"]["resources"],
            json!({ "subscribe": true, "listChanged": true })
        );
        assert_eq!(
            r["capabilities"]["prompts"],
            json!({ "listChanged": false })
        );
        let p = rpc(&mut server, "prompts/list", json!({}));
        let t = rpc(&mut server, "resources/templates/list", json!({}));
        let titled = *rev >= "2025-06-18";
        assert_eq!(
            p["result"]["prompts"][0].get("title").is_some(),
            titled,
            "{rev}"
        );
        assert_eq!(
            t["result"]["resourceTemplates"][0].get("title").is_some(),
            titled,
            "{rev}"
        );
    }
}

// notifications follow the response that caused them, and none goes out before `initialized`
// @tg: verifies:: [[tests#MCP Adapter#Notifications Follow The Response]] {since: "2026-12-26", level: integration}
#[test]
fn notifications_follow_the_response_and_wait_for_initialized() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    seed(&server);
    let save = |id: u64, name: &str| {
        json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": { "name": "save_answer", "arguments": {
                    "name": name, "language": "sparql",
                    "text": "SELECT ?o WHERE { v:alice v:worksAt ?o }" } } })
        .to_string()
    };
    let input = [
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "protocolVersion": "2025-06-18", "capabilities": {},
                            "clientInfo": { "name": "t", "version": "0" } } })
        .to_string(),
        save(2, "before"),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string(),
        save(3, "after"),
    ]
    .join("\n");
    let mut out = Vec::new();
    server
        .serve(std::io::Cursor::new(input.into_bytes()), &mut out)
        .unwrap();
    let lines: Vec<J> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    // initialize, save "before" (no notification yet), save "after", list_changed
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert_eq!(lines[1]["id"], 2);
    assert_eq!(lines[2]["id"], 3);
    assert_eq!(lines[3]["method"], "notifications/resources/list_changed");
    assert!(lines[3].get("id").is_none());
    assert!(server.take_notifications().is_empty());
}

// @tg: verifies:: [[openspec:mcp-memory-adapter#Saved answers as resources#List saved answers]] {level: integration}
#[test]
fn resources_list_names_every_saved_answer() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    seed(&server);
    initialized(&mut server, "2025-06-18");
    save_employer(&mut server, "owner", None);
    save_employer(&mut server, "team", None);
    let r = rpc(&mut server, "resources/list", json!({}));
    let uris: Vec<&str> = r["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["uri"].as_str().unwrap())
        .collect();
    assert_eq!(
        uris,
        ["tiramemsu://answers/owner", "tiramemsu://answers/team"]
    );
    assert_eq!(r["result"]["resources"][0]["mimeType"], "application/json");
    let t = rpc(&mut server, "resources/templates/list", json!({}));
    let templates: Vec<&str> = t["result"]["resourceTemplates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["uriTemplate"].as_str().unwrap())
        .collect();
    assert_eq!(
        templates,
        [
            "tiramemsu://answers/{name}",
            "tiramemsu://branches/{branch}/answers/{name}"
        ]
    );
}

// @tg: verifies:: [[openspec:mcp-memory-adapter#Saved answers as resources#Read an answer]] {level: integration}
#[test]
fn reading_an_answer_returns_its_record_and_pending() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    let eid = seed(&server);
    initialized(&mut server, "2025-06-18");
    save_employer(&mut server, "owner", None);
    let a = read_answer(&mut server, "tiramemsu://answers/owner");
    let tool = server
        .call_tool("saved_answers", &json!({ "name": "owner" }))
        .unwrap();
    let mut expected = tool["answers"][0].clone();
    expected["pending"] = json!(false);
    assert_eq!(a, expected);
    for k in [
        "text",
        "view",
        "result",
        "dependencies",
        "coverage",
        "checkpoint",
        "status",
    ] {
        assert!(a.get(k).is_some(), "{k} missing from {a}");
    }
    assert_eq!(a["dependencies"], json!([eid]));
    assert_eq!(a["status"], "fresh");
    // the same answer on a live fork, through the branch URI
    forked(&server, "plan-a");
    let args = json!({ "name": "owner", "language": "sparql",
                       "text": "SELECT ?o WHERE { v:alice v:worksAt ?o }", "branch": "plan-a" });
    server.call_tool("save_answer", &args).unwrap();
    let b = read_answer(&mut server, "tiramemsu://branches/plan-a/answers/owner");
    assert_eq!(b["name"], "owner");
}

// @tg: verifies:: [[openspec:mcp-memory-adapter#Saved answers as resources#Pending after a write]] {level: integration}
#[test]
fn an_answer_is_pending_after_a_write_until_checked() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    seed(&server);
    initialized(&mut server, "2025-06-18");
    save_employer(&mut server, "owner", None);
    assert_eq!(
        read_answer(&mut server, "tiramemsu://answers/owner")["pending"],
        false
    );
    assert_knows(&server, "bob", None);
    let a = read_answer(&mut server, "tiramemsu://answers/owner");
    assert_eq!(a["status"], "fresh");
    assert_eq!(a["pending"], true);
    rpc_call(&mut server, "check_answers", json!({}));
    assert_eq!(
        read_answer(&mut server, "tiramemsu://answers/owner")["pending"],
        false
    );
}

// @tg: verifies:: [[openspec:mcp-memory-adapter#Saved answers as resources#Fixed historical view is never pending]] {level: integration}
#[test]
fn an_answer_on_a_past_view_is_never_pending() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    seed(&server);
    initialized(&mut server, "2025-06-18");
    save_employer(
        &mut server,
        "then",
        Some(json!({ "kind": "asOf", "tx": 1 })),
    );
    assert_knows(&server, "bob", None);
    assert_knows(&server, "carol", None);
    let a = read_answer(&mut server, "tiramemsu://answers/then");
    assert_eq!(a["pending"], false, "{a}");
}

// @tg: verifies:: [[openspec:mcp-memory-adapter#Saved answers as resources#Unknown answer]] {level: integration}
#[test]
fn reading_an_unknown_answer_is_resource_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    initialized(&mut server, "2025-06-18");
    let r = rpc(
        &mut server,
        "resources/read",
        json!({ "uri": "tiramemsu://answers/missing" }),
    );
    assert_eq!(r["error"]["code"], tiramemsu_mcp::RESOURCE_NOT_FOUND);
    assert_eq!(r["error"]["code"], -32002);
    // the server keeps serving
    let p = rpc(&mut server, "ping", json!({}));
    assert_eq!(p["result"], json!({}));
}

// @tg: verifies:: [[openspec:mcp-memory-adapter#Resource change notifications#Subscribed answer turns pending]] {level: integration}
#[test]
fn a_subscribed_answer_notifies_when_it_turns_pending() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    seed(&server);
    initialized(&mut server, "2025-06-18");
    save_employer(&mut server, "owner", None);
    server.take_notifications();
    let r = rpc(
        &mut server,
        "resources/subscribe",
        json!({ "uri": "tiramemsu://answers/owner" }),
    );
    assert_eq!(r["result"], json!({}));
    assert!(server.take_notifications().is_empty());
    let r = rpc_call(
        &mut server,
        "assert",
        json!({ "s": v("alice"), "p": v("knows"), "o": v("bob") }),
    );
    assert_eq!(r["isError"], false);
    let (updated, listed) = notified(&server.take_notifications());
    assert_eq!(updated, ["tiramemsu://answers/owner"]);
    assert!(!listed);
    // a second write keeps it pending: no new notification
    rpc_call(
        &mut server,
        "assert",
        json!({ "s": v("alice"), "p": v("knows"), "o": v("carol") }),
    );
    assert!(server.take_notifications().is_empty());
    // after unsubscribing, nothing more
    rpc(
        &mut server,
        "resources/unsubscribe",
        json!({ "uri": "tiramemsu://answers/owner" }),
    );
    rpc_call(&mut server, "check_answers", json!({}));
    assert!(notified(&server.take_notifications()).0.is_empty());
}

// @tg: verifies:: [[openspec:mcp-memory-adapter#Resource change notifications#Status change after a check]] {level: integration}
#[test]
fn a_check_that_marks_an_answer_notifies_its_subscriber() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    let eid = seed(&server);
    initialized(&mut server, "2025-06-18");
    save_employer(&mut server, "owner", None);
    rpc(
        &mut server,
        "resources/subscribe",
        json!({ "uri": "tiramemsu://answers/owner" }),
    );
    rpc_call(
        &mut server,
        "supersede",
        json!({ "eid": eid, "patch": { "o": v("globex") } }),
    );
    server.take_notifications(); // it turned pending
    rpc_call(&mut server, "check_answers", json!({}));
    let (updated, _) = notified(&server.take_notifications());
    assert_eq!(updated, ["tiramemsu://answers/owner"]);
    let a = read_answer(&mut server, "tiramemsu://answers/owner");
    assert_eq!(a["status"], "stale");
    // refreshing is a change too
    rpc_call(&mut server, "refresh_answer", json!({ "name": "owner" }));
    assert_eq!(notified(&server.take_notifications()).0.len(), 1);
}

// @tg: verifies:: [[openspec:mcp-memory-adapter#Resource change notifications#New answer name]] {level: integration}
#[test]
fn saving_a_new_name_changes_the_resource_list() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    seed(&server);
    initialized(&mut server, "2025-06-18");
    save_employer(&mut server, "owner", None);
    assert!(notified(&server.take_notifications()).1);
    // saving the same name again is not a list change
    save_employer(&mut server, "owner", None);
    assert!(!notified(&server.take_notifications()).1);
}

// @tg: verifies:: [[openspec:mcp-memory-adapter#Resource change notifications#No subscription]] {level: integration}
#[test]
fn an_answer_without_a_subscriber_sends_no_update() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    seed(&server);
    initialized(&mut server, "2025-06-18");
    save_employer(&mut server, "owner", None);
    server.take_notifications();
    rpc_call(
        &mut server,
        "assert",
        json!({ "s": v("alice"), "p": v("knows"), "o": v("bob") }),
    );
    assert_eq!(
        read_answer(&mut server, "tiramemsu://answers/owner")["pending"],
        true
    );
    assert!(server.take_notifications().is_empty());
}

// the subscription cap, and a subscription to a branch answer
// @tg: verifies:: [[tests#MCP Adapter#Subscriptions Are Capped And Follow Branches]] {since: "2026-12-26", level: integration}
#[test]
fn subscriptions_are_capped_and_follow_branches() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    seed(&server);
    initialized(&mut server, "2025-06-18");
    for i in 0..tiramemsu_mcp::MAX_SUBSCRIPTIONS {
        let r = rpc(
            &mut server,
            "resources/subscribe",
            json!({ "uri": format!("tiramemsu://answers/a{i}") }),
        );
        assert!(r.get("result").is_some(), "{r}");
    }
    let r = rpc(
        &mut server,
        "resources/subscribe",
        json!({ "uri": "tiramemsu://answers/one-more" }),
    );
    assert_eq!(rpc_error(&r).0, -32602);
    // subscribing to one already held is not a new subscription
    let r = rpc(
        &mut server,
        "resources/subscribe",
        json!({ "uri": "tiramemsu://answers/a0" }),
    );
    assert!(r.get("result").is_some());

    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    seed(&server);
    initialized(&mut server, "2025-06-18");
    forked(&server, "plan-a");
    server
        .call_tool(
            "save_answer",
            &json!({ "name": "owner", "language": "sparql", "branch": "plan-a",
                     "text": "SELECT ?o WHERE { v:alice v:worksAt ?o }" }),
        )
        .unwrap();
    let uri = "tiramemsu://branches/plan-a/answers/owner";
    rpc(&mut server, "resources/subscribe", json!({ "uri": uri }));
    assert_knows(&server, "bob", None); // the main memory: not this answer
    rpc_call(&mut server, "saved_answers", json!({}));
    assert!(notified(&server.take_notifications()).0.is_empty());
    rpc_call(
        &mut server,
        "assert",
        json!({ "s": v("alice"), "p": v("knows"), "o": v("bob"), "branch": "plan-a" }),
    );
    assert_eq!(notified(&server.take_notifications()).0, [uri]);
}

/// The text of a `prompts/get`, checking it is one user text message.
fn prompt_text(server: &mut Server, name: &str, args: J) -> String {
    let r = rpc(
        server,
        "prompts/get",
        json!({ "name": name, "arguments": args }),
    );
    let m = &r["result"]["messages"];
    assert_eq!(m.as_array().map(Vec::len), Some(1), "{r}");
    assert_eq!(m[0]["role"], "user");
    assert_eq!(m[0]["content"]["type"], "text");
    m[0]["content"]["text"].as_str().unwrap().to_string()
}

fn prompt_names(server: &mut Server) -> Vec<String> {
    rpc(server, "prompts/list", json!({}))["result"]["prompts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_string())
        .collect()
}

// @tg: verifies:: [[openspec:mcp-memory-adapter#Memory prompts#List prompts]] {level: integration}
#[test]
fn a_read_write_server_lists_four_prompts() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    initialized(&mut server, "2025-06-18");
    assert_eq!(
        prompt_names(&mut server),
        [
            "record-what-you-learned",
            "check-before-you-answer",
            "work-on-a-branch",
            "review-a-merge"
        ]
    );
    let r = rpc(&mut server, "prompts/list", json!({}));
    let check = &r["result"]["prompts"][1];
    assert_eq!(
        check["arguments"][0],
        json!({ "name": "question", "required": true,
        "description": "The question to answer." })
    );
    assert_eq!(check["arguments"][1]["name"], "branch");
}

// @tg: verifies:: [[openspec:mcp-memory-adapter#Memory prompts#Get a prompt]] {level: integration}
#[test]
fn check_before_you_answer_teaches_recall_conflicts_and_citations() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    initialized(&mut server, "2025-06-18");
    let t = prompt_text(
        &mut server,
        "check-before-you-answer",
        json!({ "question": "Where does alice work?" }),
    );
    assert!(t.contains("Where does alice work?"), "{t}");
    for tool in [
        "`saved_answers`",
        "`check_answers`",
        "`conflicts`",
        "`query`",
    ] {
        assert!(t.contains(tool), "{tool} missing: {t}");
    }
    // recall, or text search when recall is not listed
    assert!(t.contains("`recall`") || t.contains("`text_search`"), "{t}");
    assert!(t.contains("eid"), "{t}");
}

// @tg: verifies:: [[openspec:mcp-memory-adapter#Memory prompts#Prompt on a branch]] {level: integration}
#[test]
fn a_prompt_on_a_branch_passes_it_in_every_step() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    initialized(&mut server, "2025-06-18");
    let t = prompt_text(
        &mut server,
        "record-what-you-learned",
        json!({ "branch": "feature-x", "topic": "billing" }),
    );
    let steps: Vec<&str> = t
        .lines()
        .filter(|l| l.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .collect();
    assert!(steps.len() >= 5, "{t}");
    for s in &steps {
        assert!(s.contains("feature-x"), "step without the branch: {s}");
        let fork_step = s.contains("`forks`") || s.contains("`fork`");
        assert!(fork_step || s.contains(r#""branch":"feature-x""#), "{s}");
    }
}

// @tg: verifies:: [[openspec:mcp-memory-adapter#Memory prompts#Merge tool not listed]] {level: integration}
#[test]
fn without_allow_merge_the_branch_prompt_requests_a_merge_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    initialized(&mut server, "2025-06-18");
    let t = prompt_text(
        &mut server,
        "work-on-a-branch",
        json!({ "label": "feature-x" }),
    );
    assert!(
        t.contains("`preview_merge_back`") && t.contains("`request_merge_back`"),
        "{t}"
    );
    assert!(!t.contains("`merge_back`"), "{t}");
    // with --allow-merge it names merge_back
    let dir = tempfile::tempdir().unwrap();
    let mut c = config(&dir);
    c.allow_merge = true;
    let mut server = Server::open(c).unwrap();
    initialized(&mut server, "2025-06-18");
    let t = prompt_text(
        &mut server,
        "work-on-a-branch",
        json!({ "label": "feature-x" }),
    );
    assert!(t.contains("`merge_back`"), "{t}");
}

// @tg: verifies:: [[openspec:mcp-memory-adapter#Memory prompts#Missing required argument]] {level: integration}
#[test]
fn a_missing_required_prompt_argument_is_invalid_params() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    initialized(&mut server, "2025-06-18");
    let r = rpc(
        &mut server,
        "prompts/get",
        json!({ "name": "check-before-you-answer" }),
    );
    assert_eq!(r["error"]["code"], -32602);
    let r = rpc(&mut server, "prompts/get", json!({ "name": "nope" }));
    assert_eq!(r["error"]["code"], -32602);
    let r = rpc(
        &mut server,
        "prompts/get",
        json!({ "name": "check-before-you-answer", "arguments": { "question": 3 } }),
    );
    assert_eq!(r["error"]["code"], -32602);
}

// every tool a prompt names is in that configuration's tools/list
// @tg: verifies:: [[tests#MCP Adapter#Prompts Name Only Listed Tools]] {since: "2026-12-26", level: integration}
#[test]
fn prompts_name_only_listed_tools() {
    let configs: [fn(&mut Config); 4] = [
        |_| {},
        |c| c.read_only = true,
        |c| c.allow_merge = true,
        |c| c.allow_revert = true,
    ];
    for set in configs {
        let dir = tempfile::tempdir().unwrap();
        forked(&open(&dir), "x");
        let mut c = config(&dir);
        set(&mut c);
        let mut server = Server::open(c).unwrap();
        initialized(&mut server, "2025-06-18");
        let listed: std::collections::BTreeSet<String> = server
            .tools()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        for name in prompt_names(&mut server) {
            let args = json!({ "question": "q", "label": "x", "branch": "x", "topic": "t", "source": "s" });
            let r = rpc(
                &mut server,
                "prompts/get",
                json!({ "name": name, "arguments": args }),
            );
            let text = r["result"]["messages"][0]["content"]["text"]
                .as_str()
                .unwrap_or_else(|| panic!("{name}: {r}"))
                .to_string();
            for (i, part) in text.split('`').enumerate() {
                if i % 2 == 1 && part.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
                    assert!(listed.contains(part), "{name} names unlisted `{part}`");
                }
            }
            assert!(!text.contains("`revert`") || listed.contains("revert"));
            // every step passes the arguments its tool requires
            for line in text.lines() {
                let Some((_, rest)) = line.split_once(". Call `") else {
                    continue;
                };
                let (tool, rest) = rest.split_once("` with ").unwrap();
                let step: J = serde_json::Deserializer::from_str(rest)
                    .into_iter()
                    .next()
                    .unwrap()
                    .unwrap();
                let schema = server
                    .tools()
                    .into_iter()
                    .find(|t| t["name"] == tool)
                    .unwrap();
                for req in schema["inputSchema"]["required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    let req = req.as_str().unwrap();
                    assert!(
                        step.get(req).is_some(),
                        "{name}: `{tool}` step lacks {req:?}: {line}"
                    );
                }
            }
        }
    }
}

// @tg: verifies:: [[openspec:mcp-memory-adapter#Resources and prompts follow the server policy#Read-only prompts]] {level: integration}
#[test]
fn read_only_offers_only_the_reading_prompts() {
    let dir = tempfile::tempdir().unwrap();
    {
        let server = open(&dir);
        seed(&server);
        forked(&server, "plan-a");
    }
    let mut c = config(&dir);
    c.read_only = true;
    let mut server = Server::open(c).unwrap();
    initialized(&mut server, "2025-06-18");
    assert_eq!(
        prompt_names(&mut server),
        ["check-before-you-answer", "review-a-merge"]
    );
    let before = counters(&server);
    let t = prompt_text(
        &mut server,
        "check-before-you-answer",
        json!({ "question": "q" }),
    );
    assert!(
        !t.contains("`check_answers`") && !t.contains("`save_answer`"),
        "{t}"
    );
    let t = prompt_text(&mut server, "review-a-merge", json!({ "branch": "plan-a" }));
    assert!(t.contains("`preview_merge_back`"), "{t}");
    let r = rpc(
        &mut server,
        "prompts/get",
        json!({ "name": "record-what-you-learned", "arguments": {} }),
    );
    assert_eq!(r["error"]["code"], -32602);
    assert_eq!(counters(&server), before);
}

// @tg: verifies:: [[openspec:mcp-memory-adapter#Resources and prompts follow the server policy#Read-only resources]] {level: integration}
#[test]
fn read_only_resources_read_and_subscribe_without_committing() {
    let dir = tempfile::tempdir().unwrap();
    {
        let mut server = open(&dir);
        seed(&server);
        save_employer(&mut server, "owner", None);
        assert_knows(&server, "bob", None);
    }
    let mut c = config(&dir);
    c.read_only = true;
    let mut server = Server::open(c).unwrap();
    initialized(&mut server, "2025-06-18");
    let before = counters(&server);
    let a = read_answer(&mut server, "tiramemsu://answers/owner");
    assert_eq!(a["pending"], true);
    let r = rpc(
        &mut server,
        "resources/subscribe",
        json!({ "uri": "tiramemsu://answers/owner" }),
    );
    assert_eq!(r["result"], json!({}));
    rpc(&mut server, "resources/list", json!({}));
    server.tick();
    rpc_call(&mut server, "saved_answers", json!({}));
    assert_eq!(counters(&server), before);
    assert_eq!(
        read_answer(&mut server, "tiramemsu://answers/owner")["status"],
        "fresh"
    );
}

// @tg: verifies:: [[openspec:mcp-memory-adapter#Resources and prompts follow the server policy#Unknown branch in a URI]] {level: integration}
#[test]
fn an_unknown_branch_in_a_uri_is_unknown_fork() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    initialized(&mut server, "2025-06-18");
    let files = || std::fs::read_dir(dir.path()).unwrap().count();
    let n = files();
    for method in ["resources/read", "resources/subscribe"] {
        let r = rpc(
            &mut server,
            method,
            json!({ "uri": "tiramemsu://branches/nope/answers/owner" }),
        );
        assert_eq!(rpc_error(&r), (-32602, "UnknownFork".to_string()), "{r}");
    }
    let r = rpc(
        &mut server,
        "prompts/get",
        json!({ "name": "check-before-you-answer", "arguments": { "question": "q", "branch": "nope" } }),
    );
    assert_eq!(rpc_error(&r).1, "UnknownFork");
    assert_eq!(files(), n, "no file was opened or made");
    assert!(!dir.path().join("forks").exists());
}

// @tg: verifies:: [[openspec:mcp-memory-adapter#Resources and prompts follow the server policy#Path in a URI]] {level: integration}
#[test]
fn a_path_in_a_uri_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = open(&dir);
    initialized(&mut server, "2025-06-18");
    for uri in [
        "file:///etc/passwd",
        "tiramemsu://answers/../x",
        "tiramemsu://branches/../../etc/answers/x",
        "tiramemsu://answers/%2E%2E",
    ] {
        let r = rpc(&mut server, "resources/read", json!({ "uri": uri }));
        assert_eq!(
            rpc_error(&r),
            (-32602, "PathNotAllowed".to_string()),
            "{uri}: {r}"
        );
    }
    let r = rpc(
        &mut server,
        "prompts/get",
        json!({ "name": "work-on-a-branch", "arguments": { "label": "../other" } }),
    );
    assert_eq!(rpc_error(&r).1, "PathNotAllowed");
    let others: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| !n.starts_with("memory.db"))
        .collect();
    assert!(others.is_empty(), "no other file: {others:?}");
}

// @tg: verifies:: [[openspec:mcp-memory-adapter#Resources and prompts follow the server policy#Oversized answer]] {level: integration}
#[test]
fn an_answer_larger_than_max_bytes_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    {
        let mut server = open(&dir);
        seed(&server);
        save_employer(&mut server, "owner", None);
    }
    let mut c = config(&dir);
    c.budget = Budget {
        max_bytes: Some(64),
        ..Budget::default()
    };
    let mut server = Server::open(c).unwrap();
    initialized(&mut server, "2025-06-18");
    let r = rpc(
        &mut server,
        "resources/read",
        json!({ "uri": "tiramemsu://answers/owner" }),
    );
    assert_eq!(
        rpc_error(&r),
        (-32602, "ResultLimitExceeded".to_string()),
        "{r}"
    );
    assert_eq!(rpc(&mut server, "ping", json!({}))["result"], json!({}));
}

// The Claude Code plugin's route hook keeps its own lists of write tools and
// fork-managing tools (plugins/claude-code/scripts/route); they must agree with
// the server, or a write could slip into the main memory on a branch.
#[test]
fn plugin_route_lists_agree_with_the_server() {
    let route = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../plugins/claude-code/scripts/route"
    ))
    .unwrap();
    let list = |var: &str| -> std::collections::BTreeSet<String> {
        let line = route
            .lines()
            .find(|l| l.starts_with(&format!("{var}='")))
            .unwrap_or_else(|| panic!("no {var} in route"));
        line[var.len() + 2..line.len() - 1]
            .split_whitespace()
            .map(str::to_string)
            .collect()
    };
    let (writes, fork_tools) = (list("WRITE_TOOLS"), list("FORK_TOOLS"));
    let dir = tempfile::tempdir().unwrap();
    let mut c = config(&dir);
    c.allow_merge = true;
    c.allow_revert = true;
    let memory: std::collections::BTreeSet<String> = tiramemsu_mcp::tools::definitions(&c)
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    let server = Server::open(c).unwrap();
    for t in server.tools() {
        let name = t["name"].as_str().unwrap();
        if memory.contains(name) {
            // a memory tool takes `branch`: route must know whether it writes
            assert!(
                !fork_tools.contains(name),
                "{name} takes branch but route passes it"
            );
            assert_eq!(
                writes.contains(name),
                tiramemsu_mcp::tools::is_write_tool(name),
                "route's WRITE_TOOLS is wrong about {name}"
            );
        } else {
            assert!(
                fork_tools.contains(name),
                "route does not know fork tool {name}"
            );
        }
    }
    // every listed write tool is a write tool of some build (feature-gated ones may be absent here)
    for w in &writes {
        assert!(
            !memory.contains(w) || tiramemsu_mcp::tools::is_write_tool(w),
            "{w} in WRITE_TOOLS is not a write tool"
        );
    }
}
