---
type: Decision
openspec: [claude-code-plugin]
---
# Plugins

Decisions C1–C8 of the OpenSpec change `add-claude-code-plugin` (2026-12-26): the Claude Code plugin in `plugins/claude-code/`, which wires `tiramemsu-mcp` into a project with a fork per git branch.

The change applied the design's proposed answers: find the binary and never fetch it, memory in the git common directory, POSIX `sh` with `git` and `jq`, writes denied until a branch's fork exists, merges suggested and never applied by a hook, fork TTL 90 days and 32 forks, and no nudge hooks. The server it drives is [[api#MCP Tools]]; the gaps it leaves (fork renewal, release binaries, Windows) are listed in its design.

## The Plugin Lives In This Repository

C1: the plugin is `plugins/claude-code/`, listed by a marketplace at `.claude-plugin/marketplace.json`; its `version` and the launcher's minimum binary version equal the workspace version and are bumped with the crates.

- motivated_by:: [[api#MCP Tools]] {weight: primary, note: "the write-tool list and the skills' tool names move with the server"}
- changed_by:: [[changes#Add Claude Code Plugin]] {date: 2026-12-26}

A test in `crates/tiramemsu-mcp/tests/server.rs` compares the route hook's tool lists with the server's. Rejected: a separate repository, which could not run that test, and a plugin at the repository root, where the project's own `.claude/` and `.mcp.json` already live.

## The Binary Is Found Never Fetched

C2: `scripts/launch` runs the configured binary or `tiramemsu-mcp` on `PATH`, refuses one older than the minimum, and otherwise exits with `cargo install tiramemsu-mcp --locked`, which the session-start context repeats.

- motivated_by:: [[api#MCP Tools]] {weight: primary, note: "no workflow publishes server binaries yet"}
- changed_by:: [[changes#Add Claude Code Plugin]] {date: 2026-12-26}

Rejected: downloading a release into `CLAUDE_PLUGIN_DATA` (no release binaries, checksum handling in shell, deleted on uninstall), an `.mcpb` bundle, and building with `cargo` from a hook.

## One Memory Per Repository In The Git Directory

C3: inside git the memory is `<git common dir>/tiramemsu/memory.tm` with forks beside it, so every worktree of a clone shares one memory and nothing lands in a working tree; outside git it is `<project>/.tiramemsu/memory.tm`.

- motivated_by:: [[branching#A Branch Is A Forked File]] {weight: primary, note: "forks of one parent share the parent's fork directory"}
- changed_by:: [[changes#Add Claude Code Plugin]] {date: 2026-12-26}

Rejected: `<project>/.tiramemsu/` inside a repository (one unrelated memory per worktree, easy to commit by accident) and `CLAUDE_PLUGIN_DATA` (deleted when the plugin is uninstalled).

## Hooks Are POSIX Shell Over Git And Jq

C4: the scripts use only `sh`, `git` and `jq`; session start says which is missing, and without `jq` routing refuses calls on a non-default branch instead of sending them to the main memory.

- motivated_by:: [[api#MCP Tools]] {weight: secondary, note: "no change to the server crate for one client"}
- changed_by:: [[changes#Add Claude Code Plugin]] {date: 2026-12-26}

The tests run under dash in CI. Rejected for now: hook helpers as a `tiramemsu-mcp` subcommand (Windows, no `jq`), and Node or Python helpers, which Claude Code's native installer does not bring.

## Routing By Hook Per Call From The Git Branch

C5: a `PreToolUse` hook on the memory server's tools adds `branch: <label>` on a branch whose fork is in the plugin's branch map, denies writes on a branch without one, and leaves the default branch, explicit `branch` arguments and fork tools alone.

- motivated_by:: [[branching#Agents Address Branches By Label]] {weight: primary, note: "the fork is named on each call; no session-wide current branch"}
- changed_by:: [[changes#Add Claude Code Plugin]] {date: 2026-12-26}

The rewritten input carries no `permissionDecision`, so the user's permission rules still decide. A `PostToolUse` hook adds a map entry when `fork` succeeds with the branch's label and drops it on `discard_fork` or `UnknownFork`. Labels are the branch name or a sanitized prefix plus 8 hex digits of its hash. Rejected: a server flag for a current branch, context-only instructions, and creating forks from a hook.

## Merge-Back Is Suggested And Done By A Skill

C6: session start reports forks whose git branch was merged; the `merge-memory` skill previews, applies only through `merge_back`, and otherwise records a request and prints `tm merge-back --expect`.

- motivated_by:: [[branching#Merge-Back Is Policy-Gated]] {weight: primary}
- motivated_by:: [[branching#Approval Is Bound To A Digest]] {weight: secondary, note: "the person applies exactly what was previewed"}
- motivated_by:: [[branching#A Merge Request Is Lineage]] {weight: secondary}
- changed_by:: [[changes#Add Claude Code Plugin]] {date: 2026-12-26}

Merged means the branch has commits of its own, all in the default branch, or, when the branch is gone and `gh` is present, a merged pull request. A branch with no commits of its own is not reported, though its tip is in the default branch. Rejected: merging from a hook, which cannot call MCP tools and would change memory unasked, and a git `post-merge` hook, which misses forge merges and touches the user's repository.

A `merge_back` that returns `needsReview` has already recorded a request, so the skill reports it from `merge_requests` and records no second one; it calls `request_merge_back` only when it did not call `merge_back` (fixed 2026-12-28).

## Options Map To Flags And Nothing Else

C7: the options `mode`, `allow_merge`, `merge_policy`, `fork_ttl_days` (90), `max_forks` (32) and `text_index` become server flags; `default_branch` and `binary` steer the plugin; no option passes `--allow-revert`.

- motivated_by:: [[branching#The Policy Is The Parent's]] {weight: primary, note: "the policy is the server's configuration, never an agent argument"}
- motivated_by:: [[checkpoints#Agents Revert Only By Opt-In]] {weight: secondary}
- changed_by:: [[changes#Add Claude Code Plugin]] {date: 2026-12-26}

The flags are `--read-only`, `--allow-merge`, `--merge-policy`, `--fork-ttl`, `--max-forks` and `--text-index`. An unsubstituted `${user_config.*}` placeholder counts as unset. Rejected: the server's 7-day fork TTL (feature branches live longer and a fork cannot be renewed) and exposing every server flag.

## Skills Not Commands

C8: `memory` is model-invoked; `merge-memory`, `review-memory` and `memory-status` set `disable-model-invocation` and run when the user asks; `memory` points to the server's prompts without depending on them.

- motivated_by:: [[mcp-surfaces#Prompts Are Built From The Listed Tools]] {weight: secondary, note: "the prompts teach the same verbs for the server's configuration"}
- changed_by:: [[changes#Add Claude Code Plugin]] {date: 2026-12-26}

A test checks that every tool a skill names is listed by the server. Rejected: `commands/`, which the plugin reference no longer recommends for new plugins.
