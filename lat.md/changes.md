---
type: Change
---
# Changes

Units of work that moved intent and code together, recorded so decisions can say which change shaped them through `changed_by` edges.

## Tune Datalog Performance

The OpenSpec change of 2026-10-29 that made Datalog closures 2.5–4× faster and `datalog_reason` up to 11×: rank-ordered results, every-instant shortcuts, emit filtering, a row table, resolved accesses and cached plans.

Its decisions R1–R7 are in `openspec/changes/archive/2026-10-29-tune-datalog-performance/design.md`. [[datalog#Rank-Ordered Results]] records R1, and [[datalog#Sorted Columnar Relations]] and [[datalog#Interval Sets Through Joins]] describe the rest as built. Measurements are in [[datalog#Gates And Oracles]] and `bench/datalog/README.md`. Not part of it: sorted columnar relations with leapfrog joins, a thread pool for morsels, and incremental runs ([[datalog#Incremental By DRed]]).

## Add ELPI Engine

The OpenSpec change of 2026-10-31 that added the `tm-elpi` crate: λProlog programs run by lean-elpi 0.4 over a view, with host builtins, structured terms and stated support.

It needed lean-elpi 0.4 (`leanelpi_declare`, `leanelpi_solve_host`, term trees). The facade calls are `View::elpi`, `View::elpi_check` and `View::elpi_conclude`, and the CLI gained `tm elpi query|check|conclude`. Archived in `openspec/changes/archive/2026-10-31-add-elpi-engine/`.

## Add ELPI Programs

The OpenSpec change of 2026-10-31 that added the `tm-elpi-store` crate: `elpi:source` program nodes with includes, `elpi:enforced`, and delta-seeded checks at commit.

The facade gained `TxElpi`, `View::elpi_program_info` and the commit hook beside Datalog's; N3 and Datalog stores refuse nodes that hold ELPI text. Archived in `openspec/changes/archive/2026-10-31-add-elpi-programs/`.

## Add ELPI Materialization

The OpenSpec change of 2026-10-31 that made `Db::materialize_elpi` write ELPI conclusions through the commit shared with N3 and Datalog, reconciling on every run.

The plan is built in `tm-elpi-store`; support is the stated eids plus the program's and its includes' sources. Archived in `openspec/changes/archive/2026-10-31-add-elpi-materialization/`.

## Add ELPI Query Calls

The OpenSpec change of 2026-10-31 that made ELPI goals callable from SPARQL and Cypher, and added the bridge ops and MCP tools.

Goal calls of both languages share one path: `GoalLanguage` on the IR leaf and plan node, and `GoalProviders` in `tm-exec`. Archived in `openspec/changes/archive/2026-10-31-add-elpi-query-calls/`.

## Add Volatile Leases

The OpenSpec change of 2026-12-26 that added leases: exclusive, expiring claims on `(s, key)` judged at the caller's instant, in a `lease` table beside the volatile table.

It was asked for by Credenza as prerequisite P11 (open-on-demand owner files and mailbox consumers). It moved SQLite to format 10 and redb to layout 5 together, because both share one logical format number. [[storage#Leases]] describes the result. [[changes#Add Volatile Surfaces]] exposed leases beyond Rust; the query languages still do not.

## Add Quickstart Templates

The OpenSpec change of 2026-12-27 that added four runnable quick-start templates in `quickstarts/` and four hero demos in `demos/`, each compared with a checked-in transcript in CI.

New files, a `templates` job in CI, a manual `record-demos` workflow, links from the README, the site and the sanctions article, and a demos page; nothing under `crates/` or `bindings/` changed apart from one MCP test. The decisions are in [[templates]].

## Add Ingest Companion

The OpenSpec change of 2026-12-27 that added `tiramemsu-ingest` in `integrations/ingest/`: conversations and documents to previewed, attributed memory writes with a model the caller supplies.

New files, a step in the CI `python` job and a release workflow on its own tags; nothing under `crates/` or `bindings/` changed. The decisions are in [[ingest]].

## Add Python Framework Memory

The OpenSpec change of 2026-12-26 that added `tiramemsu-memory` in `integrations/memory/`: a CrewAI storage backend, and a LlamaIndex chat store and memory block, over one record encoding on the `tiramemsu` Python package.

New files, a step in the CI `python` job, a weekly workflow against the newest frameworks and a release workflow on its own tags; nothing under `crates/` or `bindings/` changed. The decisions are in [[integrations]].

## Add LangGraph Store

The OpenSpec change of 2026-12-26 that added `tiramemsu-langgraph` in `integrations/langgraph/`: a LangGraph `BaseStore` and `BaseCheckpointSaver` over the `tiramemsu` Python package.

New files, a step in the CI `python` job and two jobs in `python-wheels.yml`; nothing under `crates/` or `bindings/` changed. The decisions are in [[langgraph]].

## Add Vercel AI SDK Memory Provider

The OpenSpec change of 2026-12-26 that added `@tiramemsu/ai-sdk` in `integrations/ai-sdk/`: AI SDK tools, direct calls, an opt-in middleware and thread branches over `@tiramemsu/node`.

New files, a step in the CI `node` job and a job in the npm release workflow; nothing under `crates/` or `bindings/` changed. The decisions are in [[ai-sdk]].

## Add Claude Code Plugin

The OpenSpec change of 2026-12-26 that added the Claude Code plugin in `plugins/claude-code/`: a launcher for `tiramemsu-mcp`, hooks that route memory calls to the git branch's fork, and skills for memory and merge-back.

New files only, plus a CI job and a server test of the hook's tool lists. The decisions are in [[plugins]].

## Add MCP Prompts And Resources

The OpenSpec change of 2026-12-26 that gave `tiramemsu-mcp` saved answers as resources, change notifications, a `--watch-ms` timer and four prompts; until then the server offered tools only.

No format change and no change below the MCP crate. The decisions are in [[mcp-surfaces]]; the behaviour is in [[api#MCP Tools]].

## Add Volatile Surfaces

The OpenSpec change of 2026-12-26 that put volatile values and leases on the JSON bridge, Node, Python, MCP and the `tm` CLI, which until then were Rust-only.

No format change. The decisions are in [[volatile-surfaces]]: op names follow Rust, `require` maps to `LeaseHeld`, the clock is defaulted only at the edges, and single-claim calls abort a held claim's transaction.

