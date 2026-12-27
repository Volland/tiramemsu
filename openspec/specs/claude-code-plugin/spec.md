# claude-code-plugin Specification

## Purpose

A Claude Code plugin that gives a coding agent a project memory served by `tiramemsu-mcp`, with one fork per git branch that is merged back when the branch merges, and a read-only mode for reviewers.

## Requirements

### Requirement: Plugin bundles the memory server
The repository SHALL contain a Claude Code plugin named `tiramemsu` in `plugins/claude-code/` and a marketplace file at `.claude-plugin/marketplace.json` that lists it. The plugin SHALL register exactly one stdio MCP server, `memory`, that runs `tiramemsu-mcp`, and SHALL pass `claude plugin validate --strict`.

#### Scenario: Install from the repository marketplace
- **WHEN** a user runs `/plugin marketplace add Volland/tiramemsu` and `/plugin install tiramemsu@tiramemsu`
- **THEN** the plugin is installed and the `memory` server's tools appear as `mcp__plugin_tiramemsu_memory__<tool>`

#### Scenario: Manifest validates
- **WHEN** `claude plugin validate plugins/claude-code --strict` runs
- **THEN** it reports `Validation passed`

#### Scenario: Plugin version follows the workspace
- **WHEN** the workspace version in `Cargo.toml` is bumped for a release
- **THEN** the plugin manifest's `version` and the minimum binary version in the launcher are the same version

### Requirement: Binary is found and never downloaded
The launcher SHALL use the binary at the configured path if set, else `tiramemsu-mcp` on `PATH`, and SHALL refuse a binary older than the minimum version it was released with. When no usable binary is found it SHALL exit with an install instruction on stderr, and the session-start hook SHALL show the same instruction. The plugin SHALL NOT download or build software.

#### Scenario: Binary on PATH
- **WHEN** `tiramemsu-mcp` of the required version is on `PATH` and no path is configured
- **THEN** the launcher starts it

#### Scenario: Binary missing
- **WHEN** no binary is configured and none is on `PATH`
- **THEN** the server does not start, stderr says `cargo install tiramemsu-mcp --locked`, and the session context tells the user the same

#### Scenario: Binary too old
- **WHEN** the binary found reports a version below the minimum
- **THEN** the launcher exits with a message naming both versions and does not start it

### Requirement: One memory per repository
Inside a git repository the launcher SHALL open `<git common dir>/tiramemsu/memory.tm` with forks in `<git common dir>/tiramemsu/forks/`, so all worktrees of the repository share one memory. Outside a git repository it SHALL open `<project dir>/.tiramemsu/memory.tm`. The plugin SHALL NOT write memory files into a git working tree.

#### Scenario: Two worktrees share memory
- **WHEN** a statement is asserted on the default branch in one worktree and a session starts in a second worktree of the same repository on the default branch
- **THEN** the second session reads the statement

#### Scenario: Nothing in the working tree
- **WHEN** a session in a git repository writes to memory
- **THEN** `git status` in that worktree shows no new file

#### Scenario: Outside git
- **WHEN** a session starts in a directory that is not in a git repository
- **THEN** the memory is `<project dir>/.tiramemsu/memory.tm`

### Requirement: A fork per git branch
On the default branch memory calls SHALL go to the main memory. On another branch, once a fork labelled for that branch exists, every memory tool call that takes `branch` and does not set it SHALL be sent with `branch: <label>`. Before the fork exists reads SHALL go to the main memory and writes SHALL be refused with an instruction to call `fork`. The label SHALL be the branch name when that is a valid label, else a sanitized prefix plus a hash of the name.

#### Scenario: Default branch
- **WHEN** the worktree is on the default branch and the agent calls `assert`
- **THEN** the call reaches the server without `branch` and writes the main memory

#### Scenario: Write before the fork exists
- **WHEN** the worktree is on `feature/login`, no fork for it exists, and the agent calls `assert`
- **THEN** the call is refused before reaching the server, with a reason that names `fork` and the label

#### Scenario: Routed after fork
- **WHEN** the agent has called `fork` with the branch's label and then calls `assert` and `query`
- **THEN** both reach the server with `branch` set to that label, and the main memory is unchanged

#### Scenario: Label from a branch name
- **WHEN** the branch is `feature/login`
- **THEN** the label consists of `[A-Za-z0-9._-]`, is at most 64 characters, is the same on every call, and differs from the label of `feature-login`

#### Scenario: Explicit branch is kept
- **WHEN** the agent calls a memory tool with `branch` already set
- **THEN** the plugin does not change it

#### Scenario: Branch switch inside a session
- **WHEN** the worktree switches from one branch to another during a session
- **THEN** the next memory call is routed by the new branch

### Requirement: Merge-back follows the branch
When a session starts, the plugin SHALL report each live fork it made whose git branch is merged into the default branch. The `merge-memory` skill SHALL preview the merge-back, SHALL apply it only through `merge_back` when the server lists that tool, and otherwise SHALL record a request and show the person the preview's review reasons, digest and the `tm merge-back` command that applies it with `--expect`. The plugin SHALL NOT merge on its own.

#### Scenario: Merged branch reported
- **WHEN** a session starts after `feature/login` was merged into the default branch and its fork is live
- **THEN** the session context names the fork and suggests the `merge-memory` skill

#### Scenario: Clean merge with merge allowed
- **WHEN** the plugin runs with merge allowed and the preview is clean under the configured policy
- **THEN** `merge-memory` applies it with `merge_back` and reports the merge transaction and the pre-merge tag

#### Scenario: Merge needs review
- **WHEN** the preview has review reasons, or merge is not allowed
- **THEN** `merge-memory` calls `request_merge_back` with a note naming the git branch and merge commit, and prints the digest and a `tm merge-back --expect <digest>` command

#### Scenario: Unmerged branch not reported
- **WHEN** a fork's git branch has commits not in the default branch
- **THEN** the session context does not suggest merging it

### Requirement: Reviewer mode is read-only
With the `mode` option set to `read-only`, the launcher SHALL start the server with `--read-only`. Branch routing SHALL still apply, so reads on a branch go to that branch's fork.

#### Scenario: Reviewer cannot write
- **WHEN** the plugin runs in read-only mode and the agent tries to call `assert`
- **THEN** the write tools are not listed and a call is refused with `ReadOnly`

#### Scenario: Reviewer reads the branch memory
- **WHEN** a reviewer in read-only mode checks out a branch whose fork exists and the agent calls `query`
- **THEN** the query runs on that fork

### Requirement: The plugin adds no authority
Every effect on memory SHALL go through the `memory` server under the flags the user configured. Hooks and scripts SHALL NOT open, copy, delete or discard memory files or forks, SHALL NOT pass `--allow-revert` unless the user enables it, and SHALL NOT set a merge policy other than the configured file.

#### Scenario: Default flags
- **WHEN** the plugin starts the server with default options
- **THEN** the command line has neither `--allow-revert` nor `--allow-merge` nor `--merge-policy`

#### Scenario: Hooks do not touch memory files
- **WHEN** every hook runs through a full session (start, routed calls, fork, merge suggestion)
- **THEN** no file under `<git common dir>/tiramemsu/` other than the plugin's own branch map is created, changed or removed by a hook
