# Design: MCP resources and prompts

## Context

`tiramemsu-mcp` is a hand-rolled JSON-RPC layer over `serde_json` ([[api#MCP Tools]]). `Server::handle` takes one line and returns at most one line; `Server::serve` reads stdin line by line and writes each answer. The server sends no message of its own: it has no requests and no notifications, and `initialize` advertises only `"tools": {"listChanged": false}` ([[crates/tiramemsu-mcp/src/lib.rs#Server]]).

Saved answers ([[query#Saved Answers]]) carry `status`, `cursor`, `coverage` and `revision`. Marks are set only by `check_saved_answers` (the `check_answers` tool), which is a derived write: it advances each cursor and reports each invalidation once. The bridge reads answers with `savedAnswer` and `savedAnswers`, and `resolve` of `now` returns the head transaction ([[bindings#JSON Bridge#Saved Answers]]). Nothing here needs a change below the MCP crate.

The server negotiates `2025-06-18`, `2025-03-26` or `2024-11-05`. All three define `resources/list`, `resources/read`, `resources/templates/list`, `resources/subscribe`, `resources/unsubscribe`, `notifications/resources/updated`, `notifications/resources/list_changed`, `prompts/list` and `prompts/get`. MCP has since published `2025-11-25` and `2026-07-28`; the latter removes `initialize` and replaces `resources/subscribe` with `subscriptions/listen` (MCP changelog, modelcontextprotocol.io/specification/2026-07-28/changelog).

## Goals / Non-Goals

**Goals:**

- A client can watch a saved answer and hear when it may be out of date, without the agent polling `check_answers`.
- A user can start a session from a prompt that names the memory verbs correctly for this server's configuration.
- No new authority: everything a resource or prompt reaches, a tool already reaches under the same flags.

**Non-Goals:**

- Moving to protocol revision `2026-07-28`.
- A non-committing check in the facade. If wanted later it is a facade change of its own.
- Resources for arbitrary statements, query results or files.

## Decisions

### P1. Answers are resources; a branch is part of the URI (status: proposed)

`tiramemsu://answers/<name>` reads the configured database; `tiramemsu://branches/<label-or-uuid>/answers/<name>` reads a live fork, resolved exactly like the tool argument `branch`. `<name>` is percent-encoded. `resources/list` lists the main database's answers; fork answers are reached through the template `tiramemsu://branches/{branch}/answers/{name}`.

- motivated_by:: [[branching#Agents Address Branches By Label]] {weight: primary, note: "the fork is chosen per request, never by session state"}

Rejected: a session-wide current branch for resources (D81 rejects it for tools, for the same reason: two identical reads would answer from different memories). Rejected: listing every fork's answers in `resources/list`, which opens up to `--max-forks` files on every list; forks are listed only when the client asks through the template. Rejected: a `branch` query parameter (`?branch=`), because URI templates in MCP name path segments more clearly and a query string invites other parameters.

### P2. Notifications are detected by reading, never by checking (status: proposed)

The server keeps, per watched database (main, and each fork with a subscribed answer), the last head it saw and, per subscribed answer, the last `(status, revision, pending)` it reported. After each request and on each watch tick it reads the head (`resolve` of `now`); if the head moved, it reads the saved answers and compares. It sends `updated` for a subscribed answer whose triple changed and `list_changed` when the set of names changed. `pending` is true for a `mutableView` answer whose cursor is behind the head, and for a `clock` answer.

- motivated_by:: [[query#Saved Answers]] {weight: primary, note: "marks are replayable and each invalidation is reported once, to whoever runs the check"}
- motivated_by:: [[api#MCP Tools]] {weight: secondary, note: "read-only mode starts no transaction"}

Rejected: the server running `check_answers` after every write. It would commit in read-only mode, which refuses every write, and it would consume the invalidations an agent's own `check_answers` is meant to return. Rejected: adding a non-committing check to the facade now; `pending` plus the committed status tells the client enough to decide to call `check_answers` or `refresh_answer`, and stays a thin MCP change. The cost is that a notification says "may have changed", and only the check says whether it is `recheck` or `stale`.

### P3. Notifications follow the response; a watch flag adds a timer (status: proposed)

`Server` gains a queue of outgoing notifications, filled after each handled request and drained by `serve` after it writes the response, so a notification about a write never arrives before the write's result. `--watch-ms <n>` (default `0`, off) moves stdin reading to a thread that sends lines over a channel; the main loop waits with `recv_timeout(n)` and runs the same detection on timeout. The `Server` stays single-threaded. The library keeps `Server::handle` and adds `Server::take_notifications()` for embedders.

Rejected: a second thread that owns its own `Database` and writes to stdout. Two writers on stdout need a lock around every line and a second open of the file, and the detection state would be shared. Rejected: on by default. Polling a file every few hundred milliseconds is a cost a user should choose, and in-process writes are already covered without it.

### P4. Prompts are templates over the listed tools (status: proposed)

`prompts/get` builds the text at call time from the tool list the server would return for its configuration. Each step names a tool and its arguments; a step whose tool is not listed is replaced by its fallback (`request_merge_back` for `merge_back`) or left out. With a `branch` argument every step carries `branch: "<label>"`, and `record-what-you-learned` and `work-on-a-branch` start by checking `forks` and calling `fork` if the label is missing. The result is one `user` message of type `text`.

| Prompt | Arguments | Teaches | Read-only |
|---|---|---|---|
| `record-what-you-learned` | `topic`, `source`, `branch` (all optional) | `assert` with a source layer, `onExisting: "confirm"` for repeats, `supersede` for corrections, `derive` with `support`, `checkpoint` at the end | left out |
| `check-before-you-answer` | `question` (required), `branch` | `recall` or `text_search`, `conflicts`, `query` with provenance, cite eids, `saved_answers` and `check_answers` before reusing an answer | offered; the `check_answers` step is left out |
| `work-on-a-branch` | `label` (required) | `fork`, `branch` on every call, `preview_merge_back`, then `merge_back` if listed, else `request_merge_back` | left out |
| `review-a-merge` | `branch` (required) | `preview_merge_back`, its review reasons and digest, `merge_requests`, `conflicts` on the fork | offered |

- motivated_by:: [[branching#Merge-Back Is Policy-Gated]] {weight: primary, note: "agents preview and request; apply only through the gated tool"}
- motivated_by:: [[checkpoints#Agents Revert Only By Opt-In]] {weight: secondary, note: "no prompt names revert unless listed"}

Rejected: static prompt text. It would name tools a read-only or no-merge server does not list, and an agent following it would hit `ReadOnly` or an unknown tool. Rejected: prompts with embedded resources. Clients differ in how they show them, and plain text with tool names works everywhere.

### P5. Errors on the new methods are JSON-RPC errors (status: proposed)

An unknown answer is `-32002` ("Resource not found", the code of the negotiated revisions). An unknown fork, a URI that is not of the two forms, a URI containing `..` or another scheme, and a read whose JSON exceeds `--max-bytes` are `-32602`, with `data: {"code": "UnknownFork" | "InvalidArgument" | "PathNotAllowed" | "ResultLimitExceeded"}` so the bridge code is still visible. An unknown prompt or a missing required argument is `-32602`.

Rejected: answering a failed read with empty contents. A client could not tell an empty answer from a refused one.

## Constraints

- [[constraints#Never Forget]] constrains P2: detection reads; nothing a resource or prompt does adds, retracts or marks.
- [[constraints#Single Writer]] constrains P3: a watch tick takes a reader, never the writer, so it cannot delay a write.
- The MCP revisions the server negotiates constrain P1, P3 and P5: `notifications/resources/updated` is sent only for subscribed URIs, and both notifications only after the client's `notifications/initialized`.

## Risks / Trade-offs

- [A client ignores notifications] → Resources still read correctly; `pending` is in every read.
- [Many subscriptions on many forks] → One head read per watched file per tick, and answer reads only when a head moved. The subscription set is capped by the fork limit times the answers per file; a cap of 256 subscriptions per session is proposed, beyond which `resources/subscribe` fails with `-32602`.
- [A `clock` answer is always pending] → `pending` is reported once per transition, so a clock answer notifies once after save or refresh, not on every tick.
- [Protocol drift] → The design uses only methods present in the three negotiated revisions. A move to `2026-07-28` is a separate change: `subscriptions/listen` maps onto the same detection, but the handshake and `resultType` change the whole server.

## Migration Plan

Additive. `initialize` adds `resources` and `prompts` to `capabilities`; clients that do not use them see no change. `--watch-ms` defaults to off. Rollback is reverting the crate.

## Open Questions

1. Should checkpoints and forks also be resources (`tiramemsu://checkpoints`, `tiramemsu://forks`, with `list_changed` when a fork is made, discarded or merged)? The proposal includes them as optional; they add little beyond the `checkpoints` and `forks` tools.
2. Is "may have changed" (P2) enough, or should a read-write server run `check_answers` itself so notifications say `recheck` or `stale` exactly? The second consumes invalidations and does not work read-only.
3. Default of `--watch-ms`: off (proposed), or a value such as 2000 so a second session's writes are seen without configuration?
4. Prompt names and set: are the four prompts right, and should `work-on-a-branch` exist given the Claude Code plugin ([[openspec:claude-code-plugin#A fork per git branch]] in `add-claude-code-plugin`) does the same job by hook?
5. Subscription cap per session: 256 (proposed) or bound to `--max-forks`?
6. When should the server adopt `2025-11-25` or `2026-07-28`? This change deliberately stays on `2025-06-18`.
