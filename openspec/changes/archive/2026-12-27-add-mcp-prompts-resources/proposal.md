# MCP resources and prompts

## Why

`tiramemsu-mcp` offers tools only: `initialize` advertises `"tools": {"listChanged": false}` and nothing else ([[crates/tiramemsu-mcp/src/lib.rs#Server]]). A saved answer can turn `recheck` or `stale`, but an agent learns that only if it remembers to call `check_answers`. MCP resources with change notifications let the client watch an answer instead, and MCP prompts let a user start a session with the memory verbs already explained. The item has been open since the 0.6 plan and is listed for 0.16 ("Fits your stack") in the feature roadmap.

## What Changes

- **Resources.** `resources/list`, `resources/templates/list` and `resources/read` serve each saved answer as `tiramemsu://answers/<name>` (main memory) and `tiramemsu://branches/<label>/answers/<name>` (a live fork), as JSON: the record `saved_answers` returns plus a `pending` flag that says whether events arrived after the answer's cursor. Proposed, pending the owner: read-only list resources `tiramemsu://checkpoints` and `tiramemsu://forks`.
- **Change notifications.** The server advertises `"resources": {"subscribe": true, "listChanged": true}`, accepts `resources/subscribe` and `resources/unsubscribe`, sends `notifications/resources/list_changed` when the set of answer names (or forks) changes, and sends `notifications/resources/updated` for a subscribed answer when it becomes pending, when its committed status changes (`fresh`, `recheck`, `stale`) and when it is saved again or refreshed. Detection reads only: the server never runs `check_answers` on its own.
- **Watching.** The server checks for changes after every request it answers and, with a new flag `--watch-ms <n>`, on a timer, so writes by another process on the same file (a second session, `tm`) are seen.
- **Prompts.** `prompts/list` and `prompts/get` with `record-what-you-learned`, `check-before-you-answer`, `work-on-a-branch` and `review-a-merge`. Each prompt is built from the tools the server actually lists, so read-only mode offers only the reading prompts, and a prompt's optional `branch` argument puts `branch` into every step.
- **Policy unchanged.** Resources and prompts follow read-only mode, the per-call budget, the `branch` rules (live fork label or UUID, else `UnknownFork`) and the path policy. No resource or prompt writes.
- **Protocol revision unchanged.** The server stays on `2025-06-18` (accepting `2025-03-26` and `2024-11-05`); resources, subscriptions and prompts exist in all three. Prompt and resource `title` fields are sent from `2025-06-18` on.

Not in this change: the stateless `2026-07-28` revision (`server/discover`, `subscriptions/listen` replacing `resources/subscribe`); writing through resources; completion (`completion/complete`) for prompt arguments; resources for statements or query results other than saved answers.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `mcp-memory-adapter`: adds resources for saved answers, change notifications, prompts, and the rule that both follow the server's policy.

## Impact

- Code: `crates/tiramemsu-mcp/src/lib.rs` (methods, capabilities, notification queue, serve loop), new `crates/tiramemsu-mcp/src/resources.rs` and `crates/tiramemsu-mcp/src/prompts.rs`, `crates/tiramemsu-mcp/src/config.rs` (`--watch-ms`), `crates/tiramemsu-mcp/src/branches.rs` (resolving a branch for a resource URI), `crates/tiramemsu-mcp/README.md`, `crates/tiramemsu-mcp/tests/server.rs` and `tests/stdio.rs`. No change to the facade, the JSON bridge or the file format: answers are read with `savedAnswer`/`savedAnswers` and the head with `resolve` of `now`.
- lat.md: [[api#MCP Tools]] (protocol methods, resources, prompts, `--watch-ms`), [[query#Saved Answers]] (a pointer to the resource form), [[tests#MCP Adapter]] (new test specs).
- Decisions that bind the area: [[branching#Agents Address Branches By Label]] (D81: a fork is chosen per call, never by session state; a resource names its branch in the URI for the same reason), [[branching#Merge-Back Is Policy-Gated]] and [[branching#The Policy Is The Parent's]] (the merge prompts may preview and request, and suggest `merge_back` only when the server lists it), [[checkpoints#Agents Revert Only By Opt-In]] (no prompt mentions `revert` unless the server lists it).
- Requirements added: [[openspec:mcp-memory-adapter#Saved answers as resources]], [[openspec:mcp-memory-adapter#Resource change notifications]], [[openspec:mcp-memory-adapter#Memory prompts]], [[openspec:mcp-memory-adapter#Resources and prompts follow the server policy]].
