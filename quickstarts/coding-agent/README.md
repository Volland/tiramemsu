# Coding agent: project memory over MCP

<!-- type -->
```sh
claude mcp add memory -- tiramemsu-mcp --db .tiramemsu/memory.db --text-index --allow-merge
```

Project memory for Claude Code or any MCP client. The agent records decisions with who made them and why, checks memory before answering about the project, and works on each task in a fork that is merged back once the work is reviewed. There is no program: an MCP configuration, a `CLAUDE.md` snippet and a seed session.

The server is a Rust program. Install it first:

<!-- type -->
```sh
cargo install tiramemsu-mcp --locked
```

It compiles the server from source: 47 seconds on an Apple M2 Max with 12 cores once the crates are downloaded, or 356 CPU-seconds, so about three minutes on a two-core laptop. That is the slow step of this template; the rest takes seconds.

Then either run the `claude mcp add` line above in your project, or copy `.mcp.json` into the project root, where Claude Code and other clients pick it up:

<!-- from: quickstarts/coding-agent/.mcp.json -->
```json
{
  "mcpServers": {
    "memory": {
      "command": "tiramemsu-mcp",
      "args": ["--db", ".tiramemsu/memory.db", "--text-index", "--allow-merge"]
    }
  }
}
```

`--text-index` makes `recall` and `text_search` work on a fresh file; `--allow-merge` lists the `merge_back` tool, which applies only clean merges and records a merge request otherwise. Leave it out to keep merges to a person with `tm merge-back`.

## Tell the agent when to use it

Append this to your project's `CLAUDE.md` (or `AGENTS.md`):

<!-- from: quickstarts/coding-agent/CLAUDE.md -->
```markdown
# Project memory

This project keeps its decisions in a tiramemsu memory, served by the `memory` MCP server (`.mcp.json`). The memory never forgets: a correction is a `supersede`, a mistake is a retraction, and the history of both stays.

- **Record a decision** when you or the user settle how something is done: `assert` it as `(v:project v:decision "<the decision>")`, then `assert` two layers on the statement it returns, `({"stmt": eid} v:author "<who>")` and `({"stmt": eid} v:reason "<why>")`.
- **Check before answering** a question about how this project works: `recall` with the question's words and `expand: 2`, so each hit comes with its author and reason. Say which statement you relied on.
- **Correct, never re-assert**: when a decision changes, `supersede` the old statement and record the new reason.
- **Work on a task in a fork**: `fork` with the task as `label`, pass `branch: "<label>"` to every write and read for that task, and call `merge_back` only when the user has reviewed the work. A merge that conflicts is recorded as a request instead of applied.
```

## The seed session

`session.jsonl` is a session as a client sends it: one tool call per line, with the part of the response that must not change. CI replays it through the server (`cargo test -p tiramemsu-mcp --test templates`). It records a decision with its author and reason, recalls it, forks for a task, writes in the fork, shows that the parent does not see the write, merges the fork back and reads the merged statement's `tm:mergedFrom` provenance.

<!-- from: quickstarts/coding-agent/session.jsonl -->
```json
{"note": "record a decision", "call": "assert", "args": {"s": {"iri": "urn:tiramemsu:v:project"}, "p": {"iri": "urn:tiramemsu:v:decision"}, "o": "Open the cache database in WAL mode"}, "expect": {"eid": 1, "new": true, "t": 1}}
{"note": "who decided it", "call": "assert", "args": {"s": {"stmt": 1}, "p": {"iri": "urn:tiramemsu:v:author"}, "o": "claude"}, "expect": {"eid": 2, "new": true, "t": 2}}
{"note": "and why", "call": "assert", "args": {"s": {"stmt": 1}, "p": {"iri": "urn:tiramemsu:v:reason"}, "o": "readers must not block the writer"}, "expect": {"eid": 3, "new": true, "t": 3}}
{"note": "check before answering about the project", "call": "recall", "args": {"text": "cache WAL", "expand": 2}, "expect": {"hits": [{"eid": 1, "rank": 1, "o": "Open the cache database in WAL mode", "via": null}, {"eid": 2, "p": {"iri": "urn:tiramemsu:v:author"}, "o": "claude", "via": 1}, {"eid": 3, "p": {"iri": "urn:tiramemsu:v:reason"}, "o": "readers must not block the writer", "via": 1}]}}
{"note": "a fork for a task", "call": "fork", "args": {"label": "task-42"}, "expect": {"label": "task-42", "forkT": 3}}
{"note": "work in the fork", "call": "assert", "args": {"branch": "task-42", "s": {"iri": "urn:tiramemsu:v:project"}, "p": {"iri": "urn:tiramemsu:v:decision"}, "o": "Retry a write once on SQLITE_BUSY"}, "expect": {"branch": "task-42", "eid": 4, "new": true}}
{"note": "the parent does not see it", "call": "text_search", "args": {"text": "SQLITE_BUSY"}, "expect": {"hits": []}}
{"note": "the fork does", "call": "text_search", "args": {"branch": "task-42", "text": "SQLITE_BUSY"}, "expect": {"branch": "task-42", "hits": [{"eid": 4, "o": "Retry a write once on SQLITE_BUSY"}]}}
{"note": "merge the reviewed task back", "call": "merge_back", "args": {"branch": "task-42"}, "expect": {"applied": true, "clean": true, "conflictsTotal": 0, "insertedTotal": 1, "inserted": [{"childEid": 4, "parentEid": 8, "o": "Retry a write once on SQLITE_BUSY"}], "tag": "merge-back/task-42/5"}}
{"note": "the parent has it now, with its provenance", "call": "query", "args": {"language": "sparql", "provenance": false, "text": "PREFIX v: <urn:tiramemsu:v:> SELECT ?decision ?from WHERE { ?s v:decision ?decision ~ ?r . ?r tm:mergedFrom ?from }"}, "expect": {"result": {"rows": [{"decision": "Retry a write once on SQLITE_BUSY"}]}}}
```

Memory per git branch, merged when the branch merges, is what the Claude Code plugin in `plugins/claude-code/` adds on top of this.
