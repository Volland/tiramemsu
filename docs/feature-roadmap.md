# Feature roadmap — after 0.14

Revised on 2026-12-26 from the product strategy in [product-strategy.md](product-strategy.md). It replaces the plan of 2026-10-10 ("after 0.4.0", written with [project-review.md](project-review.md)); what became of that plan is listed at the end, and its full text is in git history. The milestone table and the record of OpenSpec changes stay in `lat.md/roadmap.md`. Each item below is sized to become one OpenSpec change; none of the new items has a proposal yet.

## Principles for choosing work

1. **Adoption before depth.** The engine already covers more than any agent-memory product we compared. The next releases make it reachable from the frameworks agents are built with, and visible, before adding engine features.
2. **Recall is the agent's main query.** Agents recall by meaning, expand by structure and rank by evidence. Work that improves that loop, or brings it to a new surface, comes first.
3. **Trust is the product.** Never forget, erase provably, trace every belief to its source and undo any write. New features should make one of these easier to use or easier to show.
4. **Stay embedded.** One file, a library, no network server, no model calls from the store. Companions that call models live in their own packages.

## Overview

| Release | Theme | Headline items |
|---|---|---|
| **0.15** | Ship trust and erasure | Release crypto-shredding (SQLite and redb), peer sync, signed bundles and leases; leases on every surface; site and README corrected |
| **0.16** | Fits your stack | Framework adapters, MCP prompts and resources, Claude Code plugin, `tiramemsu-ingest`, registry listings |
| **0.17** | Memory you can defend | Taint trace, poisoning rollback, quarantine forks, trust-aware recall, verified authors, read-time salience |
| **0.18** | Memory you can prove | Audit export with a verifier, decision receipts, an interop profile for portable memory |
| **0.19** | Memory you can see | Memory inspector in the browser: timeline, "why", fork diff, merge-review queue |
| **Track E** | Evidence | Open temporal-memory benchmark, LongMemEval and LoCoMo runs, scale ceiling and nightly gates |
| **Track L** | Time in every language | Cypher temporal types, interval algebra, SPARQL value fixes |
| **1.0** | Stability | Format and API stability promise, migration tooling, hosted docs |

```mermaid
flowchart LR
  S["0.15 ship trust"] --> A["0.16 fits your stack"]
  A --> D["0.17 defend"]
  S --> P["0.18 prove"]
  D --> P
  A --> V["0.19 see"]
  D --> V
  E["Track E evidence"] -.-> V1["1.0 stability"]
  L["Track L time in every language"] -.-> V1
  P --> V1
  V --> V1
```

0.18 and 0.19 can run in parallel with 0.17 once 0.16 is out. Track E runs alongside every release; its benchmark post is a launch item for 0.16. Track L touches only the front ends and expression evaluation and can land in any release.

## 0.15 — Ship trust and erasure

Mostly a release of work already on `main` or in review.

| Item | What | Why |
|---|---|---|
| Release | Crypto-shredding on SQLite and redb, peer sync, signed bundles, embedding-model drop on every surface, volatile leases (`add-volatile-leases`, PR #2) | Four headline features are built and invisible |
| Leases everywhere | `claim_lease`, `release_lease`, `leases` on the JSON bridge, Node, Python, MCP and `tm` | Task claims for teams of agents; today Rust-only |
| Site and README | Replace "erasure is designed and not shipped" on the home page; status line; a "what's new in 0.15" article | The site undersells the release |
| Registry | Publish `tiramemsu-mcp` to the official MCP Registry and Glama | The directories agents are installed from |

## 0.16 — Fits your stack

Separate packages over the Python and Node bindings; the core does not change.

| Item | What | Why |
|---|---|---|
| Vercel AI SDK provider | A memory provider beside the listed Mem0, Zep, Letta and Supermemory providers | The default TypeScript agent stack |
| LangGraph | `BaseStore` over recall and layers; a checkpointer over checkpoints and forks | The default Python agent stack; forks map onto its threads |
| CrewAI, LlamaIndex | Memory backends | Distribution, as Mem0 grew |
| MCP prompts and resources | Saved answers as resources with `listChanged` notifications when they turn stale; prompts "record what you learned" and "check before you answer" | Open since the 0.6 plan; teaches agents the verbs |
| Claude Code plugin | The MCP server plus memory per worktree: a fork per branch, merged back when the branch merges | Coding agents are the largest audience |
| `tiramemsu-ingest` | Optional companion: conversations and documents to `assert` and `derive` calls with source, confidence and author layers, with any LLM; dry run by default | Competitors take raw chat; without this every user writes an extractor |
| Quick-start templates | Assistant, coding agent, sanctions screening, research notes | Time to first recall under five minutes |

## 0.17 — Memory you can defend

Answers memory poisoning with the provenance the store already keeps.

| Item | What | Why |
|---|---|---|
| Taint trace | `View::taint(source)`: everything a source, author, bundle or transaction contributed, and everything derived from it through `sys:derivedFrom` | Lineage tracing is the defense the research proposes |
| Poisoning rollback | Retract a taint set in one compensating transaction with a reason; previewable like a revert | Repair without losing the record of the attack |
| Quarantine forks | A write path that sends untrusted input (web pages, mail, tool output) to a fork that merges only under policy | Keeps injected facts out of shared memory |
| Trust-aware recall | Recall and hybrid recall filter or rank by source trust levels stored as layers | Untrusted sources stop steering answers |
| Verified authors | `sys:author` as a key-backed identity, tied to signed bundles; conflicts count verified distinct sources | From the 0.8 plan; makes source counts meaningful |
| Read-time salience | `add-read-time-salience` | Ranking that fades without forgetting |

## 0.18 — Memory you can prove

| Item | What | Why |
|---|---|---|
| Audit export | The event log since `t` as signed, append-only JSON Lines, with a verifier in the CLI | From the 0.8 plan; record-keeping evidence (EU AI Act Article 12 obligations apply from 2 December 2027) |
| Decision receipts | A receipt records the transaction and the statement ids an action relied on; `tm replay` reconstructs the view the agent saw | "What did the system know when it acted?" as an artifact; extends saved answers |
| Interop profile | Import and export in the format of the W3C AI Agent Memory Interoperability group, with signed bundles as the integrity layer | Portability without losing provenance |

## 0.19 — Memory you can see

| Item | What | Why |
|---|---|---|
| Memory inspector | A static web app on the WASM host: fact timeline on both clocks, "why does it believe X" (layers, support, sources), fork diff, merge-review queue for `request_merge_back`, erasure status | Human-in-the-loop review needs a human screen; every demo needs it |

## Track E — Evidence

| Item | What | Why |
|---|---|---|
| Temporal-memory benchmark | Open, reproducible tasks for temporal correctness, retraction, erasure verification and poisoning rollback; other systems invited | No benchmark measures these; we can define the category |
| Standard benchmarks | LongMemEval and LoCoMo runs with `tiramemsu-ingest`, the same judge model as published results | Buyers compare on them |
| Scale evidence | `add-scale-benchmarks`: scale ceiling, nightly gates, `Db::metrics()` | Still the last open input of the design |

## Track L — Time in every language

Unchanged from the previous plan: `add-cypher-temporal-types`, `add-interval-algebra`, `fix-sparql-value-semantics`, plus a "Cypher for Neo4j users" page.

## 1.0 — Stability

- **Format stability promise.** Storage format N is readable by every later 1.x; an upgrade path for each format bump and a corpus of files from every released version.
- **API stability.** Semver policy for the Rust facade, the JSON bridge ops, the MCP tool schemas, the bindings and the adapters; deprecation windows.
- **Hosted docs.** docs.rs, a TypeDoc site for Node, a Python docs site, and a cookbook generated from the tested queries in `lat.md/recipes.md`.

## Explicitly not planned

- A network server, a hosted service or a multi-writer process model. The MCP server, the bindings and peer sync cover the need.
- Calling embedding or language models from the store. `tiramemsu-ingest` is a separate, optional package.

Two items of the previous list were reversed by later decisions: a second storage engine (redb, 2026-10-27, `lat.md/backends.md`) and rule engines (Datalog, N3 and ELPI, 2026-10-28 and 2026-10-31).

## Ideas worth a spike, not yet a commitment

- **SHACL shapes as predicate schema.** Reuse paper 2's SHACL validators for write-time validation.
- **Metapath queries.** Paper 2's executable metapaths as a query form over statement graphs.
- **Temporal snapshots as files.** `VACUUM INTO` an `as_of` view to hand another agent a frozen copy of past memory.
- **Incremental materialization** for Datalog programs.

## What became of the 2026-10-10 plan

| Release in that plan | Item | Status on 2026-12-26 |
|---|---|---|
| 0.4.x | Hardening and legibility (CHANGELOG, npm release, parity, cache and lock fixes) | CHANGELOG and npm releases exist; the other items were not re-audited here |
| 0.5 | `add-scale-benchmarks` | Open; moved to Track E |
| 0.6 | Vector and hybrid recall | Shipped in 0.5.0 |
| 0.6 | Derived beliefs | Shipped (`add-derived-beliefs`) |
| 0.6 | Read-time salience | Open (`add-read-time-salience`); moved to 0.17 |
| 0.6 | MCP resources and prompts | Not built; moved to 0.16 |
| 0.7 | Cypher temporal types, interval algebra, SPARQL value fixes | Open; Track L |
| 0.8 | Crypto-shredding | Built on SQLite and redb; releases in 0.15 |
| 0.8 | Signed bundles | Built; releases in 0.15 |
| 0.8 | Audit export, author identity | Not built; moved to 0.18 and 0.17 |
| 0.9 | Memory merge, cross-origin policies, incremental sync | Built as peer sync (`add-memory-merge`, `add-redb-peer-sync`); releases in 0.15 |
| — | Not in that plan: redb backend, native runner, `tm` CLI, Datalog, N3, ELPI, checkpoints, forks, merge-back, rebase, leases | Shipped in 0.8–0.14, leases in review |
| — | `publish-eyeron-dependency` | eyeron comes from crates.io; the clock option waits for an eyeron release |
| — | `add-libsql-host` | Deferred since 2026-10-11 |
| Spike | Browser-side memory | Becomes the memory inspector, 0.19 |
