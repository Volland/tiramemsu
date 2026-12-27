# Design: Claude Code plugin

## Context

`tiramemsu-mcp` already gives an agent everything the plugin needs ([[api#MCP Tools]]): every memory tool takes `branch`, a live fork's label or UUID ([[branching#Agents Address Branches By Label]]); `fork` (`label`, `expiresInSeconds`, `at`), `forks`, `discard_fork`, `preview_merge_back`, `request_merge_back`, `merge_requests`, `preview_rebase` and `rebase` are listed by default; `merge_back` only with `--allow-merge`, under the server's `--merge-policy` ([[branching#Merge-Back Is Policy-Gated]], [[branching#The Policy Is The Parent's]]). Forks live in `--fork-dir` as `<label>-<uuid8>.tm`; at most `--max-forks` (16) are live; a fork expires after at most `--fork-ttl` (7 days) and its file is deleted `--fork-grace` (24 hours) after that. `tm merge-back <parent> <child> --expect <digest> [--allow-expired]` applies a reviewed merge from a shell. `tiramemsu-mcp` 0.14.0 is on crates.io; the repository has no workflow that publishes binaries (`.github/workflows/`: `ci`, `npm-publish`, `pages`, `python-wheels`).

The Claude Code plugin format used here is from the plugin manifest reference (code.claude.com/docs/en/plugins-reference) and the hooks reference (code.claude.com/docs/en/hooks), read 2026-12-26:

- `.claude-plugin/plugin.json` holds metadata and `userConfig`; components sit at the plugin root: `skills/<name>/SKILL.md`, `hooks/hooks.json` (with a top-level `"hooks"` key), `.mcp.json`, `scripts/`.
- `userConfig` options have `type` (`string`, `number`, `boolean`, `directory`, `file`), `title`, `description`, and optional `default`, `options`, `min`/`max`. Values reach MCP `command`, `args` and `env` as `${user_config.KEY}` and hook processes as `CLAUDE_PLUGIN_OPTION_<KEY>`.
- MCP stdio servers and hooks get `CLAUDE_PLUGIN_ROOT`, `CLAUDE_PLUGIN_DATA` and `CLAUDE_PROJECT_DIR`. `CLAUDE_PLUGIN_DATA` is deleted when the plugin is uninstalled.
- Tools of a plugin server are named `mcp__plugin_<plugin>_<server>__<tool>`; a hook `matcher` is a regex over tool names.
- `PreToolUse` gets `tool_name`, `tool_input` and `cwd`, and may return `hookSpecificOutput.updatedInput` (a complete replacement input) or `permissionDecision: "deny"` with a reason. `SessionStart` (matchers `startup`, `resume`, `clear`, `compact`) may add `additionalContext`. `PostToolUse` gets the tool's response. `WorktreeCreate` replaces git's own worktree creation, so the plugin does not use it.
- A marketplace is `.claude-plugin/marketplace.json` in a repository; `claude plugin validate --strict` checks a plugin.

## Goals / Non-Goals

**Goals:**

- Install, then work: no database path to choose, no `branch` to remember.
- Memory follows the code: branch work stays in a fork until the branch merges, and then goes through the same review gate as any merge-back.
- Nothing the server does not already allow.

**Non-Goals:**

- Core or server changes. Gaps the plugin exposes are listed under Dependencies.
- Team-shared memory. One clone has one memory; sharing goes through bundles or peer sync, not this plugin.
- Windows in the first version (see C4).

## Decisions

### C1. The plugin lives in this repository, with its own marketplace (status: proposed)

`plugins/claude-code/` holds the plugin; `.claude-plugin/marketplace.json` at the repository root lists it with `"source": "./plugins/claude-code"`. The plugin's `version` equals the workspace version and is bumped by the release checklist with the crates.

Rejected: a separate repository. The launcher's minimum binary version, the write-tool list in C5 and the skills' tool names must move with `tiramemsu-mcp`; one repository lets a test compare them. Rejected: putting the plugin at the repository root. The root already has a project `.claude/` and `.mcp.json` for developing tiramemsu, and a root plugin would load those directories' meaning twice.

### C2. The binary is found, never fetched (status: proposed)

`scripts/launch` uses `CLAUDE_PLUGIN_OPTION_BINARY` (a `file` option) if set, else `tiramemsu-mcp` on `PATH`, compares `tiramemsu-mcp --version` with the minimum it was released with, and `exec`s it. A missing or old binary exits non-zero with `cargo install tiramemsu-mcp --locked` on stderr; `SessionStart` repeats the instruction as context, because Claude Code shows MCP start failures less prominently.

Rejected: downloading a release binary into `CLAUDE_PLUGIN_DATA`. No release binaries exist yet, a download needs checksum and signature handling in shell, and the data directory is deleted on uninstall. Rejected: an `.mcpb` bundle URL in `mcpServers`. It needs per-platform bundles built and hosted by a release workflow that does not exist. Rejected: building with `cargo` from a hook. It takes minutes and needs a toolchain the user did not ask for. When release binaries exist (Dependencies, G2), C2 can add them as a third lookup without changing the rest.

### C3. One memory per repository, in the git common directory (status: proposed)

The launcher resolves `git -C "$CLAUDE_PROJECT_DIR" rev-parse --path-format=absolute --git-common-dir` and opens `<common>/tiramemsu/memory.tm` with `--fork-dir <common>/tiramemsu/forks`. Every worktree of a clone has the same common directory, so they share one main memory and one fork directory, and nothing is written into a working tree. Outside git: `<project>/.tiramemsu/memory.tm`.

- motivated_by:: [[branching#A Branch Is A Forked File]] {weight: primary, note: "forks of one parent must share the parent's fork directory"}

Rejected: `<project>/.tiramemsu/` inside a repository. Each worktree would get its own unrelated memory instead of forks of one, and the file could be committed by accident. Rejected: `CLAUDE_PLUGIN_DATA/<repo hash>/`. Uninstalling the plugin deletes it, and Never Forget is a promise about the user's memory, not about the plugin's lifetime.

### C4. Hooks are POSIX shell over `git` and `jq` (status: proposed)

Scripts in `scripts/` use only `sh`, `git` and `jq`. `SessionStart` checks that all three exist and says which is missing.

Rejected: helpers as a subcommand of `tiramemsu-mcp` (for example `tiramemsu-mcp claude-hook route`). It would work on Windows and need no `jq`, but it changes the server crate for one client; it is listed as G5 for the owner to choose. Rejected: Node or Python helpers. Claude Code's native installer needs neither, so they are not reliably present.

### C5. Routing by hook, per call, from the git branch (status: proposed)

A `PreToolUse` hook with matcher `^mcp__plugin_tiramemsu_memory__` runs `scripts/route`. It reads `cwd` and computes the current branch (`git symbolic-ref --short HEAD`; detached HEAD counts as the default branch) and the default branch (`git symbolic-ref refs/remotes/origin/HEAD`, else the `default_branch` option, default `main`). Then:

1. Tools that manage forks (`fork`, `forks`, `discard_fork`, `preview_merge_back`, `request_merge_back`, `merge_requests`, `preview_rebase`, `rebase`, `merge_back`, `undo_merge_back`) and calls that already set `branch` pass unchanged.
2. On the default branch, every call passes unchanged.
3. On another branch whose label is in the branch map, the hook returns `updatedInput` = the input plus `branch: <label>`.
4. On another branch without a fork, reads pass unchanged (they read the main memory, which the branch started from) and write tools are denied with "this worktree is on `<branch>`; call fork with label `<label>` first". The write-tool list is fixed in the script and tested against `tools::is_write_tool`.

The branch map `<common>/tiramemsu/plugin-branches.json` (`label → {branch, tip, fork uuid}`) is written by a `PostToolUse` hook on `fork` (from the tool's response), updated with the branch tip at `SessionStart`, and entries are dropped when a routed call fails with `UnknownFork`. It is the plugin's own file; the server never reads it.

The label is the branch name if it matches `[A-Za-z0-9._-]{1,64}`; otherwise every other character becomes `-`, the result is cut to 55 characters, and `-` plus the first 8 hex digits of `git hash-object --stdin` over the name is appended, so `feature/login` and `feature-login` differ.

- motivated_by:: [[branching#Agents Address Branches By Label]] {weight: primary, note: "the fork is named on each call; no session-wide current branch"}

Rejected: a server flag for a default branch. D81 rejects a session-wide current branch, a branch switch inside a session would leave the server on the old one, and it is a core change. Rejected: telling the agent to pass `branch` itself, with context only. One forgotten argument writes branch work into the main memory. Rejected: creating the fork from a hook with `tm fork`. The server finds forks only under its generated file names, and a hook that creates files breaks C7.

### C6. Merge-back is suggested at session start and done by a skill (status: proposed)

`SessionStart` checks each map entry: if the recorded tip is an ancestor of the default branch's tip (`git merge-base --is-ancestor`), or the branch is gone and `gh pr view <branch> --json state` (when `gh` is present) says `MERGED`, it adds context naming the fork and the `merge-memory` skill. The skill calls `preview_merge_back`, shows totals, review reasons and the digest, then calls `merge_back` if the server lists it, else `request_merge_back` with the note `git branch <name> merged at <sha>`, and prints `tm merge-back <memory.tm> <fork file> --expect <digest>` for a person. It finds the fork file name from `forks` and the fork directory.

- motivated_by:: [[branching#Merge-Back Is Policy-Gated]] {weight: primary}
- motivated_by:: [[branching#Approval Is Bound To A Digest]] {weight: secondary, note: "the person applies exactly what was previewed"}
- motivated_by:: [[branching#A Merge Request Is Lineage]] {weight: secondary}

Rejected: merging from a hook at session start. A hook cannot call MCP tools, and even if it could, the user would see memory change without asking. Rejected: a git `post-merge` hook. Merges usually happen on the forge, not in the local clone, and installing git hooks touches the user's repository.

### C7. Options map to flags and nothing else (status: proposed)

`userConfig`: `mode` (`read-write` or `read-only`, default `read-write`), `allow_merge` (boolean, default `false`), `merge_policy` (`file`, optional), `fork_ttl_days` (number, default 90, max 365), `max_forks` (number, default 32), `default_branch` (string, default `main`), `binary` (`file`, optional), `text_index` (boolean, default `true`). The launcher turns them into `--read-only`, `--allow-merge`, `--merge-policy`, `--fork-ttl`, `--max-forks` and `--text-index`. `--allow-revert` has no option in the first version.

- motivated_by:: [[branching#The Policy Is The Parent's]] {weight: primary, note: "the policy is the server's configuration, never an agent argument"}
- motivated_by:: [[checkpoints#Agents Revert Only By Opt-In]] {weight: secondary}

Rejected: the 7-day default TTL. A feature branch often lives longer, and an expired fork cannot be renewed through MCP (G1). Rejected: exposing every server flag. Budgets keep their defaults; a user who needs more registers the server by hand.

### C8. Skills, not commands (status: proposed)

`skills/memory` (model-invoked: when to recall, how to record with a source, supersede instead of re-asserting, conflicts before answering, saved answers), `skills/merge-memory`, `skills/review-memory` (preview, review reasons, `merge_requests`, `conflicts` on the fork) and `skills/memory-status` (current branch and label, map entries, `forks`, pending requests). The last three set `disable-model-invocation: true` so they run only when the user asks. When the server offers the prompts of `add-mcp-prompts-resources`, `skills/memory` points to them; it does not depend on them.

Rejected: `commands/`. The plugin reference recommends skills for new plugins.

## Constraints

- [[constraints#Never Forget]] constrains C5, C6 and C7: the plugin discards no fork and deletes no file; an expired fork stays mergeable with `tm merge-back --allow-expired` until `--fork-grace` passes.
- [[constraints#Single Writer]] constrains C3: sessions in several worktrees run one server each on the same SQLite file; their writes serialise on the file lock (`BEGIN IMMEDIATE`, 5 s busy timeout). The plugin always uses SQLite: a redb file opens with an exclusive writer and would refuse the second session.
- The Claude Code plugin format constrains C1, C2, C5 and C7: component paths start with `./` and stay inside the plugin root; `userConfig` options are strict objects; the plugin name must not start with `claude-` or `anthropic-`.

## Risks / Trade-offs

- [Squash merges and rebases on the forge hide ancestry] → `gh` is consulted when present; otherwise `memory-status` lists forks whose branch no longer exists so the user can decide.
- [The write-tool list in `route` drifts from the server] → A repository test compares it with `tools::is_write_tool` for every tool `tools/list` offers.
- [Fork limit] → 32 live forks by default; a refused `fork` returns `ForkLimit`, and `memory-status` lists forks of merged or deleted branches.
- [An expired fork] → Routed calls fail with `UnknownFork`, the hook drops the map entry, and the next write asks for a new fork; the old one is still on disk until grace and mergeable with `tm`. `memory-status` warns 7 days before expiry. This is G1.
- [`jq` missing] → `SessionStart` says so; routing then denies writes on non-default branches rather than risk writing to the main memory.

## Dependencies (core gaps, not designed here)

- G1. No way to extend a fork's expiry through MCP or `tm`; `--fork-ttl` caps the request at creation.
- G2. No release workflow publishes `tiramemsu-mcp` binaries (or `.mcpb` bundles), so users need a Rust toolchain.
- G3. The server cannot say whether a fork's work reached the parent by another route (for example the same facts asserted on the default branch); the preview shows it as reused statements, which is enough for review.
- G4. `forks` does not return the fork's file name; the skill rebuilds it from the label and UUID, which ties it to the server's naming.
- G5. Optional: a `tiramemsu-mcp` subcommand for the hook helpers (Windows support, no `jq`).

## Migration Plan

New files only. Users who registered `tiramemsu-mcp` by hand keep their registration; the plugin's server has a different name (`plugin_tiramemsu_memory`), so both can run, on different databases unless the user points them at the same one. Rollback: uninstall the plugin; the memory stays in the git common directory.

## Open Questions

1. Binary: is "find, never fetch" (C2) right for the first version, or should the 0.16 release add a binary workflow (G2) so the launcher can download a checked release?
2. Memory location: the git common directory (C3) keeps memory out of commits. Should there be an option to keep it in the working tree so a team can commit it?
3. Hook helpers: POSIX shell with `jq` and no Windows (C4), or a `tiramemsu-mcp` subcommand (G5)?
4. Before a branch has a fork: deny writes and ask the agent to fork (C5), or let the skill fork automatically on the first write?
5. Merge: suggest only (C6), or apply clean previews automatically at session start when `allow_merge` is on?
6. Defaults: fork TTL 90 days, 32 forks, text index on, `allow_merge` off. Agree or change.
7. Fork renewal (G1): accept the risk for 0.16, or plan a core change first?
8. Distribution beyond the repository marketplace: submit to Anthropic's plugin directory, and under which name (`tiramemsu` passes the reserved-name check)?
9. Optional nudges: a `Stop` or `PreCompact` hook that reminds the agent to record what it learned. Off in this proposal; wanted?
