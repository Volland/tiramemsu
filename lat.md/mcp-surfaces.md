---
type: Decision
openspec: [mcp-memory-adapter]
---
# MCP Surfaces

Decisions P1–P5 of the OpenSpec change `add-mcp-prompts-resources` (2026-12-26): saved answers as MCP resources, change notifications and prompts in `tiramemsu-mcp`.

The behaviour is in [[api#MCP Tools]]. The change applied the design's proposed answers to its open questions: no checkpoint or fork resources, notifications that say "may have changed", `--watch-ms` off by default, the four prompts, 256 subscriptions per session, and the protocol kept at `2025-06-18`.

## Answers Are Resources With The Branch In The URI

P1: `tiramemsu://answers/<name>` reads the configured database and `tiramemsu://branches/<label-or-uuid>/answers/<name>` a live fork, resolved like the tool argument `branch`; `resources/list` lists only the main database's answers.

- motivated_by:: [[branching#Agents Address Branches By Label]] {weight: primary, note: "the fork is chosen per request, never by session state"}
- changed_by:: [[changes#Add MCP Prompts And Resources]] {date: 2026-12-26}

Fork answers are reached through the template `tiramemsu://branches/{branch}/answers/{name}`. Rejected: a session-wide current branch (two identical reads would answer from different memories), listing every fork's answers (opening up to `--max-forks` files on each list), and a `?branch=` query parameter.

## Notifications Come From Reading Not Checking

P2: the server compares, per subscribed answer, the last `(status, revision, pending)` it reported with what it reads now; `pending` is true for a `mutableView` answer whose cursor is behind the head, or a `clock` answer.

- motivated_by:: [[query#Saved Answers]] {weight: primary, note: "marks are replayable and each invalidation is reported once, to whoever runs the check"}
- motivated_by:: [[api#MCP Tools]] {weight: secondary, note: "read-only mode starts no transaction"}
- changed_by:: [[changes#Add MCP Prompts And Resources]] {date: 2026-12-26}

The server never runs `check_answers` itself: that would commit in read-only mode and consume the invalidations the agent's own check should return. The cost is that a notification says "may have changed"; only the check says `recheck` or `stale`. A `clock` answer notifies once per transition, not on every tick.

## Notifications Follow The Response

P3: `Server` queues notifications after each `tools/call` and `serve` writes them after the response, so a notification about a write never arrives before the write's result; `--watch-ms <n>` adds a timer for other processes' writes.

- motivated_by:: [[api#MCP Tools]] {weight: primary, note: "the server is single-threaded and answers each line in order"}
- changed_by:: [[changes#Add MCP Prompts And Resources]] {date: 2026-12-26}

With the timer, stdin is read on its own thread and lines arrive over a channel; the main loop waits with `recv_timeout` and runs the same detection on timeout, reading the answers only when a watched head moved. `Server::serve` keeps its signature; `Server::serve_watching` takes a `Send + 'static` reader. Rejected: a second thread with its own `Database` writing to stdout, and the timer on by default.

## Prompts Are Built From The Listed Tools

P4: `prompts/get` builds its text at call time from the server's `tools/list`, so every step names a listed tool; `merge_back` falls back to `request_merge_back`, and other unlisted steps are left out.

- motivated_by:: [[branching#Merge-Back Is Policy-Gated]] {weight: primary, note: "agents preview and request; apply only through the gated tool"}
- motivated_by:: [[checkpoints#Agents Revert Only By Opt-In]] {weight: secondary, note: "no prompt names revert unless listed"}
- changed_by:: [[changes#Add MCP Prompts And Resources]] {date: 2026-12-26}

With `branch`, every memory-tool step carries it; fork-management steps (`forks`, `fork`, `preview_merge_back`, ...) name the fork by their own argument. The reading prompts resolve `branch` as a tool would (`UnknownFork`); the prompts that may create the fork only refuse a path. Rejected: static text, which would name tools a read-only or no-merge server hides, and embedded resources, which clients show differently.

## New Methods Fail With JSON-RPC Errors

P5: an unknown answer is `-32002` (resource not found); a bad URI, an unknown fork or an answer over `--max-bytes` is `-32602` with `data.code` set to the bridge code; an unknown prompt or missing argument is `-32602`.

- motivated_by:: [[api#MCP Tools]] {weight: primary, note: "protocol faults are JSON-RPC errors and the server keeps serving"}
- changed_by:: [[changes#Add MCP Prompts And Resources]] {date: 2026-12-26}

Rejected: answering a refused read with empty contents, which a client could not tell from an empty answer.
