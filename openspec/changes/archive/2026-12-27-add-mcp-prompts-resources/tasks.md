# Tasks

Before starting: the owner answers the open questions in `design.md` and marks P1–P5 accepted or changed. Tasks 2.4 and 5.2 depend on questions 1 and 3.

Applied on 2026-12-26 with the proposed answers (the owner chose to apply before answering): 1. no checkpoint or fork resources, so 2.4 is dropped; 2. notifications say "may have changed", the server never checks on its own; 3. `--watch-ms` off by default; 4. the four prompts; 5. a cap of 256 subscriptions per session; 6. the protocol stays on `2025-06-18`. P1–P5 as proposed.

## 1. Protocol plumbing

- [x] 1.1 `crates/tiramemsu-mcp/src/lib.rs`: track `notifications/initialized`; add an outgoing notification queue, `Server::take_notifications()`, and make `serve` write queued notifications after each response. Verify with a unit test in `tests/server.rs` that a queued notification follows the response line and none is sent before `initialized`.
- [x] 1.2 `initialize` advertises `"resources": {"subscribe": true, "listChanged": true}` and `"prompts": {"listChanged": false}` beside `tools`; `title` on resources and prompts only from `2025-06-18`. Verify by extending the test of [[tests#MCP Adapter#Protocol Handshake And Errors]] for each negotiated revision.

## 2. Resources

- [x] 2.1 New `crates/tiramemsu-mcp/src/resources.rs`: parse `tiramemsu://answers/<name>` and `tiramemsu://branches/<branch>/answers/<name>` strictly (percent-decoding, no `..`, no other scheme); resolve the branch with the same lookup as the `branch` argument in `branches.rs`. Verify with unit tests for every accepted and refused form.
- [x] 2.2 `resources/list`, `resources/templates/list` and `resources/read` over `savedAnswers`/`savedAnswer`, adding `pending` from `coverage`, `cursor` and the head (`resolve` of `now`); the `--max-bytes` bound; errors as in design P5. Annotate with `@tg: implements:: [[openspec:mcp-memory-adapter#Saved answers as resources]]`. Verify with `cargo test -p tiramemsu-mcp`.
- [x] 2.3 Tests in `crates/tiramemsu-mcp/tests/server.rs`, one per scenario, each with `@tg: verifies:: [[openspec:mcp-memory-adapter#Saved answers as resources#<Scenario>]]` above it: List saved answers, Read an answer, Pending after a write, Fixed historical view is never pending, Unknown answer.
- [x] 2.4 (Dropped: open question 1 answered no.) If the owner keeps them (open question 1): `tiramemsu://checkpoints` and `tiramemsu://forks` read through the `tags` and `forks` bridge calls, with a test each. Otherwise drop this task.

## 3. Change notifications

- [x] 3.1 `resources/subscribe` and `resources/unsubscribe` with the per-session cap; detection state per watched file (last head, last `(status, revision, pending)` per subscribed URI, last name set) run after every request. Annotate with `@tg: implements:: [[openspec:mcp-memory-adapter#Resource change notifications]]`. Verify that a read-only server commits no transaction during detection (last `t` unchanged).
- [x] 3.2 `--watch-ms <n>` in `config.rs` (`0` off, the default) and the stdin reader thread with `recv_timeout` in `serve`; usage text and `parse_args` doc test. Verify with the config unit test of [[tests#MCP Adapter#Command Line Configures The Server]].
- [x] 3.3 Tests, each with `@tg: verifies:: [[openspec:mcp-memory-adapter#Resource change notifications#<Scenario>]]`: Subscribed answer turns pending, Status change after a check, New answer name and No subscription in `tests/server.rs`; Write by another process in `tests/stdio.rs` (the binary with `--watch-ms 200`, a second `Database` handle committing to the same file).

## 4. Prompts

- [x] 4.1 New `crates/tiramemsu-mcp/src/prompts.rs`: the four prompts of design P4, built from `Server::tools()` so each step names only listed tools, with the `branch` argument threaded into every step and required arguments checked. Annotate with `@tg: implements:: [[openspec:mcp-memory-adapter#Memory prompts]]`. Verify with `cargo test -p tiramemsu-mcp`.
- [x] 4.2 Tests, each with `@tg: verifies:: [[openspec:mcp-memory-adapter#Memory prompts#<Scenario>]]`: List prompts, Get a prompt, Prompt on a branch, Merge tool not listed, Missing required argument. Add a test that every tool name appearing in any prompt text under each configuration (default, read-only, `--allow-merge`, `--allow-revert`) is in that configuration's `tools/list`.

## 5. Policy

- [x] 5.1 Read-only filtering of prompts, branch and path checks on URIs, byte bound on reads; annotate the shared checks with `@tg: implements:: [[openspec:mcp-memory-adapter#Resources and prompts follow the server policy]]`.
- [x] 5.2 Tests, each with `@tg: verifies:: [[openspec:mcp-memory-adapter#Resources and prompts follow the server policy#<Scenario>]]`: Read-only prompts, Read-only resources, Unknown branch in a URI, Path in a URI, Oversized answer.

## 6. Documentation

- [x] 6.1 `crates/tiramemsu-mcp/README.md`: Resources, Prompts and Notifications sections, `--watch-ms` in the options table, the protocol methods line. Verify the README doctest still passes (`cargo test -p tiramemsu-mcp --doc`).
- [x] 6.2 `lat.md/api.md#MCP Tools`: protocol methods, resources, notifications, prompts and `--watch-ms`; a pointer from `lat.md/query.md#Saved Answers`; list `mcp-memory-adapter` in the `openspec:` frontmatter of `lat.md/api.md`. Add test-spec sections under `lat.md/tests.md#MCP Adapter` for resources, notifications and prompts.
- [x] 6.3 Record P1–P5 as accepted `Decision` sections (with the owner's ids) in a lat.md file for the MCP server, each with `- motivated_by::` lines to [[branching#Agents Address Branches By Label]], [[query#Saved Answers]], [[branching#Merge-Back Is Policy-Gated]] or [[checkpoints#Agents Revert Only By Opt-In]] as in design.md, and add `- constrains::` lines from [[constraints#Never Forget]] and [[constraints#Single Writer]] to the decisions they bind.
- [x] 6.4 `CHANGELOG.md` entry under the unreleased section.

## 7. Checks

- [x] 7.1 `cargo clippy -p tiramemsu-mcp --all-targets -- -D warnings` and `cargo test -p tiramemsu-mcp` pass, with default features and with `--no-default-features`.
- [x] 7.2 Run `tg check`, `tg ontology check` and `tg trace mcp-memory-adapter --gaps`; close every gap they report. Run `openspec validate add-mcp-prompts-resources --strict`.

## Workflow follow-up

- Archive the change once the owner has reviewed it.
