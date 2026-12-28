# Claude Code plugin

## Why

Coding agents are the largest audience for agent memory, and the product strategy's angle for them is memory per branch or worktree, merged with the code. Everything needed exists in `tiramemsu-mcp` (forks addressed by `branch`, policy-gated merge-back, read-only mode), but a user has to register the server by hand, choose a database path, and tell the agent which fork to use on every call. A Claude Code plugin can do that wiring once. The 0.16 roadmap ("Fits your stack") lists it.

## What Changes

- **A plugin package** at `plugins/claude-code/`, named `tiramemsu`, with `.claude-plugin/plugin.json`, `.mcp.json`, `hooks/hooks.json`, `skills/` and `scripts/`, and a marketplace file at the repository root (`.claude-plugin/marketplace.json`) so it installs with `/plugin marketplace add Volland/tiramemsu` and `/plugin install tiramemsu@tiramemsu`.
- **The server, launched by a script.** `.mcp.json` registers one stdio server, `memory`, whose command is `scripts/launch`. The script finds the `tiramemsu-mcp` binary (a configured path, then `PATH`), checks its version, chooses the database and fork directory, and passes the flags the user configured. It never downloads anything; a missing binary produces an install instruction.
- **One memory per repository.** The database is `<git common dir>/tiramemsu/memory.tm` with forks in `<git common dir>/tiramemsu/forks/`, so every worktree of a repository shares one memory and nothing lands in the working tree. Outside a git repository it is `<project>/.tiramemsu/memory.tm`.
- **A fork per git branch.** On the default branch the agent uses the main memory. On any other branch a `PreToolUse` hook adds `branch: <label>` to every memory tool call once that branch's fork exists; until then, reads go to the main memory and writes are refused with an instruction to call `fork`. The label is derived from the branch name.
- **Merge-back when the branch merges.** A `SessionStart` hook notices branches whose fork is live and whose git branch has been merged into the default branch, and tells the agent. The `merge-memory` skill previews the merge-back, applies it with `merge_back` only when the server lists that tool (`--allow-merge`) and the preview is clean under the configured merge policy, and otherwise records a request and prints the `tm merge-back --expect <digest>` command for a person.
- **Reviewer mode.** A `mode` option (`read-write` or `read-only`) starts the server with `--read-only`; branch routing still applies, so a reviewer reads what the agent learned on the branch under review.
- **Skills.** `memory` (when and how to read and write memory), `merge-memory`, `review-memory` and `memory-status`.

Not in this change: changes to `tiramemsu-mcp` or the core; downloading or bundling binaries; sharing memory between clones (bundles and peer sync exist and are out of scope here); a plugin for other agents (Cursor, Codex).

## Capabilities

### New Capabilities

- `claude-code-plugin`: the Claude Code plugin package: how it starts the memory server, where the memory lives, how git branches map to forks, how branch memory is merged back, and reviewer mode.

### Modified Capabilities

None. The plugin uses `mcp-memory-adapter`, `memory-fork` and `memory-merge-back` as they are.

## Impact

- New files only: `plugins/claude-code/**`, `.claude-plugin/marketplace.json`. No Rust crate changes.
- CI: a job that runs the plugin's script tests (POSIX `sh`, `git`, `jq`) and, where Claude Code is available, `claude plugin validate plugins/claude-code --strict`.
- lat.md: a new `lat.md/plugins.md` (typed `Decision`) for the plugin's decisions; pointers from [[api#MCP Tools]] (registration) and [[branching#Agents Address Branches By Label]] (the plugin as the client that picks the label).
- Decisions that bind the area: [[branching#Agents Address Branches By Label]] (D81: the fork is chosen per call; the plugin chooses it per call from the git branch, never as server state), [[branching#Merge-Back Is Policy-Gated]] (D71) and [[branching#The Policy Is The Parent's]] (D79: the policy is the server's, from `--merge-policy`, never the agent's), [[branching#Approval Is Bound To A Digest]] (D78: the person applies with `--expect`), [[branching#A Merge Request Is Lineage]] (D80), [[checkpoints#Agents Revert Only By Opt-In]] (D60: the plugin never passes `--allow-revert` by default).
- Constraints: [[constraints#Never Forget]] (the plugin deletes no memory file and discards no fork on its own), [[constraints#Single Writer]] (several sessions on one repository share one SQLite file; writes serialise).
- Depends on: `tiramemsu-mcp` 0.14 or later (branch tools, merge-back, rebase); uses the prompts and resources of `add-mcp-prompts-resources` when present but does not need them.
- Requirements added: [[openspec:claude-code-plugin#Plugin bundles the memory server]], [[openspec:claude-code-plugin#Binary is found and never downloaded]], [[openspec:claude-code-plugin#One memory per repository]], [[openspec:claude-code-plugin#A fork per git branch]], [[openspec:claude-code-plugin#Merge-back follows the branch]], [[openspec:claude-code-plugin#Reviewer mode is read-only]], [[openspec:claude-code-plugin#The plugin adds no authority]].
