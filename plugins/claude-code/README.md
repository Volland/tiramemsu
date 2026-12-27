# tiramemsu: Claude Code plugin

**Project memory for Claude Code: one bitemporal, never-forget memory per repository, a fork per git branch, merged back when the branch merges.**

The plugin starts [`tiramemsu-mcp`](../../crates/tiramemsu-mcp) for the project you open, puts its memory in the repository's git directory, and sends every memory call on a feature branch to that branch's fork, so branch work stays out of the main memory until the branch merges and someone reviews the merge-back.

## Requirements

- `tiramemsu-mcp` 0.16.0 or later on `PATH`: `cargo install tiramemsu-mcp --locked`. The plugin never downloads or builds it.
- `git` and `jq`, and a POSIX `sh` (macOS and Linux; Windows is not supported yet).
- `tm` (`cargo install tiramemsu-cli --locked`) only for applying a reviewed merge-back by hand.

## Install

```
/plugin marketplace add Volland/tiramemsu
/plugin install tiramemsu@tiramemsu
```

The memory server's tools appear as `mcp__plugin_tiramemsu_memory__<tool>`. The session context says where the memory is and which fork the current branch uses.

## Where the memory lives

| Project | Memory | Forks |
|---|---|---|
| A git repository | `<git common dir>/tiramemsu/memory.tm` | `<git common dir>/tiramemsu/forks/` |
| Not in git | `<project>/.tiramemsu/memory.tm` | `<project>/.tiramemsu/forks/` |

The git common directory is `.git` of the main checkout, shared by every worktree (`git rev-parse --git-common-dir`), so all worktrees of a clone use one memory and nothing appears in `git status`. Uninstalling the plugin leaves the memory where it is.

## Branches and forks

- **Default branch** (origin's `HEAD`, else the `default_branch` option, `main`; a detached `HEAD` counts too): calls use the main memory.
- **Another branch, no fork yet:** reads use the main memory, which the branch started from. Writes are refused with an instruction to call `fork` with the branch's label; the agent does that once.
- **Another branch with its fork:** a `PreToolUse` hook adds `branch: <label>` to every memory call. A call that already names a `branch` is left alone, and the fork tools (`fork`, `forks`, `preview_merge_back`, ...) are never changed. The rewritten call still goes through your permission rules.

The label is the branch name when it is a valid fork label (1–64 of letters, digits, `.`, `_`, `-`), else a sanitized prefix plus 8 hex digits of the name's hash: `feature/login` becomes `feature-login-` followed by the hash, which differs from the label of a branch actually named `feature-login`. `scripts/label <branch>` prints it.

The plugin keeps a small branch map, `<memory dir>/plugin-branches.json`, of the forks it saw the agent make. The server never reads it, and a fork the server no longer knows (`UnknownFork`) drops out of it.

## Merging branch memory back

At session start the plugin lists the forks whose git branch has been merged into the default branch: by ancestry, or, for a deleted branch, through `gh pr view` when `gh` is installed. It suggests the `merge-memory` skill and never merges by itself. The skill:

1. previews the merge-back and shows its totals, review reasons and digest;
2. applies it with `merge_back` only when you enabled `allow_merge` and the preview is clean under your merge policy;
3. otherwise records a merge request and prints the command for a person, which applies exactly what was previewed:

```sh
tm merge-back <memory dir>/memory.tm <memory dir>/forks/<label>-<uuid8>.tm --expect <digest>
```

## Options

Set them in `/plugin` (configure) or when installing.

| Option | Default | Server flag |
|---|---|---|
| `mode` | `read-write` | `read-only` adds `--read-only` (reviewer mode) |
| `allow_merge` | `false` | `--allow-merge` |
| `merge_policy` | none | `--merge-policy <file>` |
| `fork_ttl_days` | 90 | `--fork-ttl <days × 86400>` |
| `max_forks` | 32 | `--max-forks` |
| `default_branch` | `main` | (routing only) |
| `binary` | `tiramemsu-mcp` on `PATH` | (the program run) |
| `text_index` | `true` | `--text-index` |

`--allow-revert` has no option: agents never revert through the plugin. Budgets keep the server's defaults; register `tiramemsu-mcp` by hand if you need other flags.

**Reviewer mode** (`mode: read-only`): the server lists no write tools and refuses writes with `ReadOnly`; routing still applies, so a reviewer on a branch reads what the agent learned there. Use the `review-memory` skill.

## Skills

- `memory`: when to recall and how to record facts with a source, corrections and conclusions. Claude uses it on its own.
- `merge-memory`, `review-memory` and `memory-status` run when you ask for them (`/tiramemsu:merge-memory <label>`).

## What the plugin does not do

Its hooks read git and write only the branch map; they never open, copy, delete or discard a memory file or fork. Every change to memory goes through the server under the flags above. A fork that expires can no longer be written; it can be merged with `tm merge-back --allow-expired` until the server deletes its file (24 hours later). The plugin cannot extend a fork's lifetime.

## Development

```sh
cargo build -p tiramemsu-mcp -p tiramemsu-cli
plugins/claude-code/tests/run.sh
claude plugin validate plugins/claude-code --strict
```
