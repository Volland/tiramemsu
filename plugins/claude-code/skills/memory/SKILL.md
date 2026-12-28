---
name: memory
description: Use the project's tiramemsu memory (the mcp__plugin_tiramemsu_memory__* tools) to recall what earlier sessions learned before answering, and to record decisions, facts and corrections with their source. Use when a task depends on project knowledge, when you learn something worth keeping, or when the user says "remember" or "what do we know about".
---

# Project memory

This project has a tiramemsu memory: a bitemporal, never-forget store of statements `(s, p, o)`, each with its own id (`eid`). Its tools are `mcp__plugin_tiramemsu_memory__<tool>`; below they are named by `<tool>` only. Nothing is ever deleted: a correction supersedes the old statement, which stays visible in history.

## Which memory you are in

The plugin routes every call by the git branch of the worktree. On the default branch calls use the main memory. On any other branch they go to that branch's fork once it exists; the session context says whether it does. If a write is refused with "call fork with label ...", call `fork` with exactly that label, then repeat the write. Do not pass `branch` yourself unless you mean another fork on purpose.

## Before you answer

1. `saved_answers`: reuse a saved answer only if its `status` is `fresh`. If it is `recheck` or `stale`, call `check_answers` or `refresh_answer` first.
2. `recall` with the question's words (or `text_search`), then `query` (SPARQL) with `provenance` for exact reads.
3. `conflicts` on each subject you rely on: when values disagree, say so and show the evidence.
4. Cite the `eid` of every statement your answer uses. If memory holds nothing, say that rather than guess.

## When you learn something

1. `assert` each fact with `onExisting: "confirm"`, so repeating a known fact confirms it instead of duplicating it.
2. Layer the source on it: `assert` with `s: {"stmt": <eid>}`, `p: {"iri": "urn:tiramemsu:v:source"}` and where it came from (a file, a PR, a person).
3. A fact memory has wrong: `supersede` its `eid` with a `patch`, never assert a contradicting fact beside it.
4. A conclusion drawn from other facts: `derive` with `support` (their eids); it is retracted when a support is.
5. At the end of a piece of work, `checkpoint` with a short name.

Terms are JSON: `{"iri": "urn:tiramemsu:v:alice"}` is `v:alice` in SPARQL, a plain string is a literal, and `{"stmt": 7}` names a statement. Use stable, readable IRIs for project things (`urn:tiramemsu:v:module-auth`, `urn:tiramemsu:v:decision-token-ttl`). Keep `/` out of them: the `v:` short form in SPARQL cannot carry a slash, so `v:module/auth` does not parse and you would have to write `<urn:tiramemsu:v:module/auth>` in full.

If the server offers prompts (`record-what-you-learned`, `check-before-you-answer`), they describe the same steps for this server's configuration.
