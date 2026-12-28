# tiramemsu-mcp

**A local MCP server that gives an agent a tiramemsu memory file as typed tools.**

[Tiramemsu](https://github.com/Volland/tiramemsu) is a bitemporal, never-forget triple store on one SQLite file: every fact is a statement with its own id, layers (sources, confidence, beliefs) are statements about statements, and corrections keep the old version visible in time. `tiramemsu-mcp` serves one such file to an MCP client (Claude Code, Claude Desktop, or any client that speaks MCP over stdio) as typed tools, with saved answers as resources and four prompts. It is a separate, opt-in package: the database crates carry no protocol code.

## Install

```sh
cargo install tiramemsu-mcp
```

MSRV 1.90. SQLite is bundled, so the binary has no system dependencies.

## Register it

Claude Code:

```sh
claude mcp add tiramemsu -- tiramemsu-mcp --db ./memory.db
# read-only, with text search:
claude mcp add tiramemsu-ro -- tiramemsu-mcp --db ./memory.db --read-only --text-index
```

Claude Desktop (`claude_desktop_config.json`; use an absolute path, since the working directory is not yours):

```json
{
  "mcpServers": {
    "tiramemsu": {
      "command": "tiramemsu-mcp",
      "args": ["--db", "/Users/me/memory.db", "--text-index"]
    }
  }
}
```

In Claude Code you can also install the plugin, which starts this server per project with one memory per repository and a fork per git branch ([plugins/claude-code](https://github.com/Volland/tiramemsu/tree/main/plugins/claude-code)):

```text
/plugin marketplace add Volland/tiramemsu
/plugin install tiramemsu@tiramemsu
```

## Options

| Flag | Meaning | Default |
|---|---|---|
| `--db <path>` | The database file, created if missing. The only file the server opens. | required |
| `--read-only` | Hide and refuse the write tools; no transaction is started. | off |
| `--timeout-ms <n>` | Deadline of one tool call (`DeadlineExceeded`). | 30000 |
| `--reader-timeout-ms <n>` | Wait for a read connection (`PoolTimeout`). | unbounded |
| `--max-rows <n>` | Rows one call may decode (`ResultLimitExceeded`). | 10000 |
| `--max-bytes <n>` | Decoded bytes one call may produce (`ResultLimitExceeded`). | 8388608 |
| `--text-index` | Build the derived text index at open, for `text_search`. | off |
| `--allow-revert` | List and allow the `revert` and `undo_merge_back` tools (refused in read-only mode even then). | off |
| `--allow-merge` | List and allow the `merge_back` tool, which applies clean previews only and records a merge request otherwise. | off |
| `--merge-policy <path>` | JSON file with the server's merge policy, used by `preview_merge_back`, `merge_back` and `request_merge_back`. | none |
| `--fork-dir <path>` | Where the `fork` tool puts fork files. | `forks/` beside the database |
| `--max-forks <n>` | Forks neither discarded nor merged that the server allows at once. | 16 |
| `--fork-ttl <seconds>` | Lifetime of a fork made through MCP. | 604800 (7 days) |
| `--fork-grace <seconds>` | How long discarded and expired fork files are kept. | 86400 (1 day) |
| `--trusted-key <key>` | Accept signed bundles only from this base64url Ed25519 public key; repeatable. | none |
| `--require-signed-bundles` | Refuse an unsigned bundle in `import_bundle` and `preview_bundle`. | off |
| `--max-lease-ttl <ms>` | Longest lease `claim_lease` grants. | 86400000 |
| `--watch-ms <n>` | Check every `n` ms for writes by another process (a second session, `tm`) and notify resource subscribers. In-process writes notify without it. | 0 (off) |

`0` turns a bound off. The bounds apply to every tool call as one `QueryBudget`; a call past one fails with a structured error, commits nothing, and the server goes on serving.

## Tools

Arguments use the JSON forms of the tiramemsu bindings. A term is a string (a plain string literal), a number, a boolean, or an object: `{"iri": "urn:tiramemsu:v:alice"}` (which SPARQL and Cypher write `v:alice`), `{"stmt": 7}`, `{"node": 3}`, `{"lex": "2024-01-01", "datatype": "http://www.w3.org/2001/XMLSchema#date"}`. A view is `{"kind": "now" | "asOf" | "history", "tx": n, "instant": time, "validAt": time}` and defaults to now.

| Tool | Writes | Arguments | Returns |
|---|---|---|---|
| `assert` | yes | `s`, `p`, `o`, `validFrom`, `validTo`, `onExisting` (`return` or `confirm`), `graph` | `{eid, new, t}`; a repeated fact returns the existing eid with `new: false` |
| `confirm` | yes | `eid` | `{eid, confirmation, t}` |
| `supersede` | yes | `eid`, `patch` (`o`, `validFrom`, `validTo`) | `{old, eid, t, retracted}` |
| `derive` | yes | `s`, `p`, `o`, `support` (statement ids), `validFrom`, `validTo` | `{eid, new, t}`; the belief is retracted when any support is retracted or corrected |
| `import_bundle` | yes | `bundle` (`tiramemsu-bundle/1`) | `{root, statements, t}` |
| `query` | no | `language` (`sparql` or `cypher`), `text`, `params` (Cypher), `view`, `provenance` | `{language, view, result, provenance}` |
| `dependents` | no | `eid`, `view` | `{eid, view, dependents}` |
| `export_bundle` | no | `eid`, `view` | `{view, bundle}` |
| `conflicts` | no | `s`, `p`, `limit`, `confidence`, `source`, `view` | `{view, conflicts}`: overlapping distinct values, each statement with its evidence |
| `preview_bundle` | no | `bundle` | `{preview}`: proposed and reused statements, dependency changes, `failure`, burned ids, `scope` |
| `checkpoint` | yes | `name`, `at` (a number, `now` or a tag) | `{name, tx, eid, t}` |
| `checkpoints` | no | `view` | `{view, checkpoints}`: `[{name, t, taggedIn, eid}]` |
| `diff` | no | `from`, `to` (default `now`), `byContent`, `includeTransient`, `limit` | `{from, to, added, removed, superseded, transient, complete}` |
| `revert` | yes, only with `--allow-revert` | `target`, `tagBefore`, `preview` | `{revert: {t, target, retracted, restored, erased}, t}`, or `{preview}` with `preview: true` |
| `text_search` | no | `text`, `mode`, `graphs`, `predicates`, `limit`, `confidence`, `view` | `{view, hits}` with evidence per hit |
| `save_answer` | answer record | `name`, `language`, `text`, `params`, `view` | `{answer}`: result, cited statements, coverage, status |
| `saved_answers` | no | `name` (optional) | `{answers}` |
| `check_answers` | answer records | none | `{invalidations}`: each `stale` or `recheck` mark once, with its event |
| `refresh_answer` | answer records | `name` | `{answer}`; only success makes it fresh again |
| `reason` | no | `rules` (N3 text) or `ruleSet`, `scope`, `window`, `time`, `maxSegments`, `proofN3`, `limits`, `view` | `{conclusions, loaded, pruned, segments, status, contradiction, …, view}`: what follows, each conclusion with its valid time and proof |
| `store_rules` | yes | `ruleSet`, `n3` | `{eid, changed, superseded, t}`; equal text changes nothing |
| `materialize` | yes | `ruleSet`, `scope`, `window`, `maxSegments`, `limits`, `requireComplete`, `dryRun` | `{derived, existing, widened, skolems, staleSupport, unstorable, status, report, …}` |
| `datalog_query` | no | `program` (Datalog text) or `stored`, `goal`, `scope`, `window`, `time`, `limits`, `demand`, `proof`, `access`, `parallelThreshold`, `requireComplete`, `view` | `{columns, rows, facts, strata, derived, demand, status, limits, programStatement, …, view}`: each row with its values and valid-time intervals |
| `check_constraints` | no | `program` or `stored`, `only` (constraint names), `scope`, `window`, `time`, `limits`, `access`, `parallelThreshold`, `requireComplete`, `view` | `{violated, checked, status, limits, t, now, view}`: each violated constraint with its severity and violations (bindings, eids, valid) |
| `store_program` | yes | `program` (the program node), `text` | `{eid, changed, superseded, t}`; equal text changes nothing |
| `enforce_program` | yes | `program` (a stored program), `on` (default `true`) | `{eid, on, t}`; from then on a write that would violate one of its `error` constraints is refused with `ConstraintViolated`; `eid` is `null` when turned off |
| `materialize_program` | yes | `program` (the stored program node), `scope`, `window`, `limits`, `requireComplete`, `dryRun` | `{derived, existing, widened, reconciled, skolems, staleSupport, unstorable, needsRerunAfterWrites, status, report, …}`; `dryRun` writes nothing |

- **Queries only read.** A SPARQL update or a Cypher write clause is refused with `Unsupported` before anything runs; there is no raw SQL.
- **Provenance coverage.** A SPARQL `SELECT` lists the statements behind each row unless `provenance` is `false`. `provenance.coverage` is `complete`, `incomplete` (with `gaps`, e.g. `["recursivePath"]` for a `+` or `*` path, whose endpoints carry no statement ids) or `unavailable` (Cypher, `ASK`, `CONSTRUCT`, or not requested).
- **Saved answers.** `save_answer`, `check_answers` and `refresh_answer` write only the derived answer records, never facts, but are left out in read-only mode with the other writing tools.
- **Conflict review.** `conflicts` never retracts, supersedes or confirms, and refuses the history view. `preview_bundle` runs the import as a dry run on the writer: graph, history and event log stay unchanged and only the ids it allocated are burned, so it is offered in read-only mode. Applying is `import_bundle`, which validates again.
- **N3 reasoning.** `reason`, `store_rules` and `materialize` come with the cargo feature `n3`, on by default. `reason` only reads and is offered in read-only mode; the other two write. eyeron comes from crates.io, so a build with `n3` publishes like any other.
- **Datalog.** `datalog_query`, `check_constraints`, `store_program`, `enforce_program` and `materialize_program` come with the cargo feature `datalog`, on by default. The two reads are offered in read-only mode; `store_program`, `enforce_program` and `materialize_program` write and are left out. `enforce_program` first checks the program's `error` constraints over all of memory (`ConstraintViolated` when memory already violates one, `ConstraintNotEnforceable` when one cannot be checked from a write's changes); after it, every write tool refuses a write that would introduce a violation. A program is given as text (`program`) or as a node stored with `store_program` (`stored`), exactly one; errors carry the engine's codes (`DatalogParse`, `DatalogUnsafe`, `DatalogUnstratifiable`, `UnknownProgram`, `RuleLanguageConflict`, `DatalogIncomplete`, ...).
- **No other file.** An argument such as `path`, `db` or `database` is refused with `PathNotAllowed`, and any argument a tool does not declare with `InvalidArgument`.

## Resources

Every saved answer is also an MCP resource of type `application/json`, so a client can watch it instead of asking the agent to call `check_answers`:

- `tiramemsu://answers/<name>`: an answer of the configured database. `resources/list` lists these.
- `tiramemsu://branches/<branch>/answers/<name>`: an answer of a live fork, named by its label or UUID exactly like the `branch` argument of a tool. `resources/templates/list` gives both templates.

`resources/read` returns the record `saved_answers` returns, plus `pending`: `true` when a check could mark the answer, that is, an answer on a moving view whose cursor is behind the head, or one that reads the clock. `pending` only reads; only `check_answers` says whether the answer is `recheck` or `stale`. Segments are percent-encoded; another scheme, a dot segment or a slash inside a segment is `PathNotAllowed`, an unknown fork `UnknownFork`, an answer larger than `--max-bytes` `ResultLimitExceeded` (each a `-32602` error with the code in `data.code`), and an unknown answer `-32002` (resource not found).

## Notifications

The server advertises `"resources": {"subscribe": true, "listChanged": true}`. After the client's `notifications/initialized`:

- `notifications/resources/list_changed` when the set of answer names of the configured database changes;
- `notifications/resources/updated` for a subscribed answer when it turns pending, when its status changes and when it is saved again or refreshed.

Notifications are written after the response to the request that caused them. Detection only reads (the head with `resolve`, the answers with `savedAnswers`) and never runs the check, so it works in read-only mode and leaves every invalidation for the agent's own `check_answers`. One session holds at most 256 subscriptions. Writes by other processes are seen only with `--watch-ms`.

## Prompts

`prompts/list` and `prompts/get` offer four prompts that teach the memory verbs. Each is built from the tools the server lists under its flags, so a prompt never names a tool the agent cannot call:

| Prompt | Arguments | Teaches | Read-only |
|---|---|---|---|
| `record-what-you-learned` | `topic`, `source`, `branch` | `assert` with a source layer, `onExisting: "confirm"` for repeats, `supersede`, `derive` with `support`, `checkpoint` | left out |
| `check-before-you-answer` | `question` (required), `branch` | `saved_answers` and `check_answers`, `recall` (or `text_search`), `conflicts`, `query` with provenance, citing eids | offered, without the writing steps |
| `work-on-a-branch` | `label` (required) | `forks` and `fork`, `branch` on every call, `preview_merge_back`, then `merge_back` with `--allow-merge`, else `request_merge_back` | left out |
| `review-a-merge` | `branch` (required) | `preview_merge_back` with its review reasons and digest, `merge_requests`, `conflicts` on the fork | offered |

With `branch`, every memory-tool step passes it. The reading prompts' `branch` must be a live fork (`UnknownFork` otherwise); a label that looks like a path is `PathNotAllowed`. A missing required argument or an unknown prompt is a `-32602` error.

## Errors

A failed call is a tool result with `isError: true` whose content is `{"code", "message"}`; a `ConstraintViolated` refusal adds `program`, `constraint` and `violations` (each `{program, constraint, severity, bindings, eids, valid}`). Codes are the JSON bridge's (`InvalidArgument`, `Parse`, `Unsupported`, `NotLive`, `InvalidPatch`, `DeadlineExceeded`, `ResultLimitExceeded`, `TextIndexUnavailable`, `ConstraintViolated`, ...) plus `ReadOnly` and `PathNotAllowed`. Protocol errors (malformed JSON-RPC, an unknown method or tool) are JSON-RPC errors.

## Protocol

JSON-RPC 2.0, one message per line on stdin and stdout; diagnostics go to stderr. Methods: `initialize`, `ping`, `tools/list`, `tools/call`, `resources/list`, `resources/templates/list`, `resources/read`, `resources/subscribe`, `resources/unsubscribe`, `prompts/list`, `prompts/get`; notifications from the client are accepted and need no answer, and the server sends `notifications/resources/list_changed` and `notifications/resources/updated`. The server speaks revision `2025-06-18` and accepts `2025-03-26` and `2024-11-05`; tool results carry `structuredContent`, and resources and prompts a `title`, from `2025-06-18` on.

## As a library

`Server` handles one message at a time with no transport of its own, so it can be embedded or tested without a process. Write the notifications `Server::take_notifications` returns after each response, and call `Server::tick` on a timer to see other processes' writes (`Server::serve_watching` does both over a reader and a writer):

```rust
use serde_json::{json, Value};
use tiramemsu_mcp::{Config, Server};

# let dir = tempfile::tempdir().unwrap();
let mut server = Server::open(Config::new(dir.path().join("memory.db")))?;
let call = |name: &str, args: Value| {
    json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": name, "arguments": args } })
    .to_string()
};
let alice = json!({ "iri": "urn:tiramemsu:v:alice" });
let works_at = json!({ "iri": "urn:tiramemsu:v:worksAt" });
let acme = json!({ "iri": "urn:tiramemsu:v:acme" });
let out = server.handle(&call("assert", json!({ "s": alice, "p": works_at, "o": acme }))).unwrap();
let out: Value = serde_json::from_str(&out).unwrap();
assert_eq!(out["result"]["structuredContent"]["new"], true);

let q = "SELECT ?o WHERE { v:alice v:worksAt ?o }";
let r = server.call_tool("query", &json!({ "language": "sparql", "text": q }))?;
assert_eq!(r["result"]["rows"], json!([{ "o": acme }]));
assert_eq!(r["provenance"]["coverage"], "complete");
assert_eq!(r["view"], json!({ "kind": "now" }));
# Ok::<(), tiramemsu_mcp::ToolError>(())
```

## License

MIT OR Apache-2.0.
