# Tasks

Before starting: the owner answers the open questions in `design.md` and marks C1–C8 accepted or changed. Questions 1, 3 and 4 change groups 2 and 4.

Applied on 2026-12-26 with the proposed answers (the owner chose them when starting): 1. find the binary, never fetch it; 2. memory in the git common directory only; 3. POSIX `sh` with `git` and `jq`, no Windows; 4. deny writes until the branch's fork exists; 5. suggest merges only; 6. fork TTL 90 days, 32 forks, text index on, `allow_merge` off; 7. fork renewal (G1) accepted as a risk for 0.16; 8. the repository marketplace only for now; 9. no nudge hooks. C1–C8 as proposed.

## 1. Package skeleton

- [x] 1.1 `plugins/claude-code/.claude-plugin/plugin.json` (`name: tiramemsu`, `version` = workspace version, metadata, the `userConfig` options of design C7) and `.claude-plugin/marketplace.json` at the repository root listing it. Verify with `claude plugin validate plugins/claude-code --strict` and `claude plugin validate .` for the marketplace.
- [x] 1.2 `plugins/claude-code/.mcp.json`: server `memory`, `command` `${CLAUDE_PLUGIN_ROOT}/scripts/launch`, options passed through `env` as `${user_config.KEY}`. Verify `claude plugin validate` reports no MCP errors.
- [x] 1.3 `plugins/claude-code/tests/run.sh`: a test runner that creates throwaway git repositories (with a second worktree) under `$TMPDIR` and runs each script with sample hook JSON; wire it into `.github/workflows/ci.yml` as a job that installs `jq` and builds `tiramemsu-mcp`. Verify the job runs (empty suite passes).
- [x] 1.4 Tests in `tests/run.sh`, each with `# @tg: verifies:: [[openspec:claude-code-plugin#Plugin bundles the memory server#<Scenario>]]`: Manifest validates (skipped with a notice when `claude` is not installed), Plugin version follows the workspace (manifest `version` and the launcher's minimum equal the `Cargo.toml` workspace version); Install from the repository marketplace as a manual check recorded in the PR. Annotate `scripts/launch` with `@tg: implements:: [[openspec:claude-code-plugin#Plugin bundles the memory server]]`.

## 2. Launcher

- [x] 2.1 `scripts/launch`: binary lookup (option, then `PATH`), minimum version check, database and fork directory in the git common directory or `<project>/.tiramemsu/`, flags from options, `exec`. Annotate with `@tg: implements:: [[openspec:claude-code-plugin#Binary is found and never downloaded]]` and `@tg: implements:: [[openspec:claude-code-plugin#One memory per repository]]`. Verify with `tests/run.sh`.
- [x] 2.2 Tests in `tests/run.sh`, each preceded by `# @tg: verifies:: [[openspec:claude-code-plugin#Binary is found and never downloaded#<Scenario>]]`: Binary on PATH, Binary missing, Binary too old (a stub script printing an old version).
- [x] 2.3 Tests, each with `# @tg: verifies:: [[openspec:claude-code-plugin#One memory per repository#<Scenario>]]`: Two worktrees share memory and Nothing in the working tree (drive the real binary over stdio from two worktrees), Outside git.
- [x] 2.4 Tests for the option mapping, each with `# @tg: verifies:: [[openspec:claude-code-plugin#Reviewer mode is read-only#Reviewer cannot write]]` and `# @tg: verifies:: [[openspec:claude-code-plugin#The plugin adds no authority#Default flags]]`: the launcher with `mode=read-only` passes `--read-only` and `tools/list` has no write tool; default options pass none of `--allow-revert`, `--allow-merge`, `--merge-policy`. Annotate the flag mapping with `@tg: implements:: [[openspec:claude-code-plugin#Reviewer mode is read-only]]`.

## 3. Branch routing

- [x] 3.1 `scripts/label`: branch name to label (design C5). Verify with table tests in `tests/run.sh`, including `# @tg: verifies:: [[openspec:claude-code-plugin#A fork per git branch#Label from a branch name]]`.
- [x] 3.2 `scripts/route` (`PreToolUse`, matcher `^mcp__plugin_tiramemsu_memory__`) and `scripts/record-fork` (`PostToolUse` on `fork`; drop entries on `UnknownFork`), the branch map, and `hooks/hooks.json`. Annotate with `@tg: implements:: [[openspec:claude-code-plugin#A fork per git branch]]`.
- [x] 3.3 Tests, each with `# @tg: verifies:: [[openspec:claude-code-plugin#A fork per git branch#<Scenario>]]`: Default branch, Write before the fork exists, Routed after fork, Explicit branch is kept, Branch switch inside a session; and Reviewer reads the branch memory under `# @tg: verifies:: [[openspec:claude-code-plugin#Reviewer mode is read-only#Reviewer reads the branch memory]]`.
- [x] 3.4 A Rust test in `crates/tiramemsu-mcp/tests/server.rs` that reads the write-tool list from `plugins/claude-code/scripts/route` and compares it with `tools::is_write_tool` for every listed tool under default features. Verify with `cargo test -p tiramemsu-mcp`.

## 4. Merge-back

- [x] 4.1 `scripts/session-start` (`SessionStart`): tool checks (`git`, `jq`, binary), current branch and label as context, tips recorded in the branch map, merged branches detected by ancestry or `gh pr view`. Annotate with `@tg: implements:: [[openspec:claude-code-plugin#Merge-back follows the branch]] {confidence: partial}`.
- [x] 4.2 `skills/merge-memory/SKILL.md`: preview, `merge_back` only when listed, else `request_merge_back` with the note, digest and the `tm merge-back --expect` command. Annotate the skill with the same `@tg: implements::` line as an HTML comment.
- [x] 4.3 Tests, each with `# @tg: verifies:: [[openspec:claude-code-plugin#Merge-back follows the branch#<Scenario>]]`: Merged branch reported, Unmerged branch not reported (hook output on a throwaway repository); Clean merge with merge allowed and Merge needs review (the MCP calls the skill prescribes, run against the binary with and without `--allow-merge`, checking the report, the pending request and the printed command).

## 5. Skills and authority

- [x] 5.1 `skills/memory`, `skills/review-memory`, `skills/memory-status` (design C8). Verify every tool name the skills mention is in `tools/list` of the binary (a check in `tests/run.sh`).
- [x] 5.2 Annotate the hook scripts' shared header with `@tg: implements:: [[openspec:claude-code-plugin#The plugin adds no authority]]`; test `# @tg: verifies:: [[openspec:claude-code-plugin#The plugin adds no authority#Hooks do not touch memory files]]` by snapshotting `<common>/tiramemsu/` before and after running every hook.

## 6. Documentation

- [x] 6.1 `plugins/claude-code/README.md`: install, options, how branches map to forks, merge-back, reviewer mode, requirements (`git`, `jq`, `tiramemsu-mcp`). Verify each command in it runs as written in a throwaway repository.
- [x] 6.2 New `lat.md/plugins.md` with `type: Decision` and `openspec: [claude-code-plugin]` in its frontmatter: C1–C8 as accepted decisions (with the owner's ids), each with the `- motivated_by::` lines of design.md; add `- constrains::` lines from [[constraints#Never Forget]] and [[constraints#Single Writer]] to the decisions they bind. Link it from [[api#MCP Tools]] and [[branching#Agents Address Branches By Label]].
- [x] 6.3 Main `README.md` and `crates/tiramemsu-mcp/README.md`: a "Claude Code plugin" install line; `CHANGELOG.md` entry; add the plugin version bump to the release checklist.

## 7. Checks

- [x] 7.1 `claude plugin validate plugins/claude-code --strict` passes, `tests/run.sh` passes, and the CI job is green. (2026-12-26: validate and `tests/run.sh` pass locally under sh and dash, 26/26; the CI job has not run yet, the branch is not pushed.) CI job green in run 52131020156 (2026-12-27).
- [x] 7.2 Run `tg check`, `tg ontology check` and `tg trace claude-code-plugin --gaps`; close every gap they report. Run `openspec validate add-claude-code-plugin --strict`.

## Workflow follow-up

- Archive the change once the owner has reviewed it.
- Track the dependencies G1–G5 of design.md as separate changes if the owner wants them.
