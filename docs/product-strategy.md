# Product strategy — after 0.14

Written on 2026-12-26, after 0.14.0 (2026-12-06) and with crypto-shredding, peer sync, signed bundles and volatile leases built but unreleased. It is the product-side companion of [feature-roadmap.md](feature-roadmap.md), which turns the priorities here into releases. Market facts come from web research done the same day; star counts were read from the GitHub API that day, funding and pricing from the cited articles, and benchmark scores are vendor claims. Items marked *unverified* could not be confirmed.

## Summary

Tiramemsu answers the questions that regulated users and memory-security researchers ask in 2026 — *can I trust this memory, why does the agent believe this, can I undo it, can I prove I erased someone* — better than any agent-memory product we found. It is behind on adoption: no framework adapters, no path from raw conversation to facts, no visual tool, no public memory benchmark, and the shipped work since 0.14 is not released.

The next releases should therefore turn existing strengths into adoptable surfaces and visible demos before adding engine depth:

1. **Ship and say it.** Release 0.15 and correct the site.
2. **Fit the stack.** Framework adapters, MCP prompts and resources, a Claude Code plugin, an optional extraction companion.
3. **Defend memory.** Poisoning quarantine, taint trace and rollback, verified authors, trust-aware recall.
4. **Prove memory.** Audit export with a verifier, decision receipts, an interop profile.
5. **Show memory.** A browser inspector for timelines, "why", fork diffs and merge review.
6. **Measure memory.** An open benchmark for temporal correctness, retraction, erasure and poisoning rollback.

## Where we stand

| | Tiramemsu | Mem0 | Zep / Graphiti | Dolt |
|---|---|---|---|---|
| Deletes or overwrites | Refused; a retraction stays in history | Conflict resolver deletes facts (user reports) | Invalidates edges | Versioned rows |
| Bitemporal recall | Two clocks, every query, vectors included | No | Bitemporal edges | Table versions only |
| Branch and merge back | Forks, previews, policy, approval digest, undo | No | No | Yes, SQL tables |
| Provable erasure | Crypto-shredding (unreleased) | Cascading delete | No | No |
| Reasoning with support | Datalog, N3, ELPI; derived beliefs fall with premises | No | No | No |
| Deployment | One embedded file; SQLite, redb, WASM | Hosted first | Needs Neo4j or FalkorDB | Server |
| Framework integrations | None | Many (AWS Strands, CrewAI, Vercel AI SDK, …) | Several | Some |
| Conversation → facts | Not offered | LLM extraction | LLM extraction | No |
| Memory benchmarks | None published | LoCoMo, LongMemEval (self-reported) | Same | — |

### Landscape (2026-12-26)

| Product | Emphasis | Traction | Weak spot relevant to us |
|---|---|---|---|
| Mem0 | Hosted memory layer, LLM extraction, vector + graph | 71.0k★; $24M (Oct 2025); AWS Strands memory provider | Silent deletes on conflict; staleness admitted in its own docs |
| Zep / Graphiti | Temporal knowledge graph, "context engineering" | Graphiti 33.9k★; Thoughtworks Radar "Trial" (Apr 2026) | An LLM call per write; server graph database |
| Letta | Agent runtime with self-editing memory; Letta Code | 25.8k★; $10M seed | A runtime, not a library |
| Cognee | Knowledge-graph pipelines; Rust edge engine planned | 34.2k★; $7.5M seed (Feb 2026) | Moving into embedded, not there yet |
| Supermemory | Memory API, MCP, free coding plugins | 32.3k★ | Little temporal or provenance depth |
| Vendor memory (ChatGPT, Claude, Gemini) | Built-in memory; Claude Managed Agents memory stores keep immutable versions (Apr 2026) | Bundled | Siloed; "import" is a pasted prompt |
| Dolt | "Database for AI": branch, diff, merge; "EU AI Act ready" | 25.2k★ | Tables, not semantic memory; no recall or reasoning |
| Local MCP memory servers | basic-memory (5.1k★, AGPL) leads Glama; many small ones | Crowded, all small | Shallow |

Threats to watch: Dolt owns "git for agent data + AI Act" messaging; Anthropic's immutable memory stores; Cognee's Rust edge engine; a reported embedded Rust/WASM graph database from Neo4j with MCP (*unverified*, single source).

## What the market is asking for

1. **Memory poisoning.** The most active 2026 research thread on agent memory: persistent injection succeeds about half the time even behind prompt-injection defenses (arXiv 2606.04329), with sleeper memories and exfiltration variants. Proposed defenses are provenance, origin-bound authority, lineage tracing and repair (arXiv 2606.24322, 2612.13381). This is our data model.
2. **Stale and contradictory memory.** The leading user complaint about extraction-based memory; silent overwrite and deletion lose facts users still need.
3. **"Why does the agent believe X?"** Compliance guidance for sanctions and AML (FTI, KPMG 2026) requires a justified, reconstructable decision and a human decision-maker.
4. **EU AI Act record-keeping.** Article 12 automatic logging is unchanged; the Digital Omnibus moved Annex III high-risk obligations to 2 December 2027 (White & Case, IAPP). Messages must use that date.
5. **Erasure in derived stores.** Personal data survives in embeddings and inferences; access requests cover derived data. No competitor offers crypto-shredding with indexes that never hold plaintext.
6. **Shared memory for many agents.** Named "the most pressing open challenge" (arXiv 2603.10062); isolation and conflict-preserving merge are active topics.
7. **Portability.** The W3C AI Agent Memory Interoperability Community Group (charter 2026) and portable-memory proposals with cryptographic integrity and verifiable deletion.
8. **No trustworthy benchmark.** LoCoMo and LongMemEval scores are self-reported and disputed; nobody measures temporal correctness, retraction, erasure or poisoning resistance.

## Use cases, by fit and evidence of demand

1. **Sanctions, KYC, AML.** As-of screening, rules whose conclusions retract when lists change, review by merge. Builds on the sanctions-audit article and its tests.
2. **Legal research.** Saved answers that turn stale when a cited fact changes; every output traced to statement ids. Demand: a growing record of hallucinated-citation sanctions.
3. **Clinical assistants.** Belief and confidence layers instead of "latest statement wins"; erasure on request; local deployment.
4. **Coding agents.** Largest volume, most competition. Angle: memory per branch or worktree, merged with the code.
5. **Teams of agents.** Leases as task claims, conflicts instead of overwrites, peer sync. Answer to Dolt: meaning, recall and reasoning, not row diffs.
6. **Security operations.** Memory that can be traced and rolled back after a poisoning — a category nobody owns.
7. **Private personal assistants.** Memory that lives in the browser (WASM, OPFS) and never leaves the device.

Insurance claims, finance audit and research notes fit logically, but we found no concrete 2026 demand evidence.

## Feature priorities

Ranked by expected adoption per unit of work. Release placement is in [feature-roadmap.md](feature-roadmap.md).

### Tier 1 — adoption

| # | Feature | Why | Builds on |
|---|---|---|---|
| 1 | Release 0.15, correct the site ("erasure designed and not shipped" is now wrong) | Four features are invisible | Shipped code |
| 2 | Framework adapters: Vercel AI SDK memory provider, LangGraph `BaseStore` and checkpointer, CrewAI and LlamaIndex memory backends | Competitors grew through distribution, not features | Python and Node bindings, forks as checkpoints |
| 3 | MCP prompts and resources (saved answers as resources with `listChanged`), Claude Code plugin with memory per worktree, MCP Registry and Glama listings | Coding agents are the largest audience; the 0.6 item is still open | `tiramemsu-mcp`, forks, saved answers |
| 4 | `tiramemsu-ingest`, an optional companion that turns conversations and documents into `assert` and `derive` calls with source layers, with any LLM | Without it every user writes an extractor and picks Mem0 or Zep instead | Bindings; the core still never calls a model |

### Tier 2 — differentiators as named features

| # | Feature | Why | Builds on |
|---|---|---|---|
| 5 | **Poisoning quarantine and rollback**: taint trace (everything a source, author or bundle contributed and everything derived from it), one-transaction rollback, quarantine forks for untrusted input, trust filters in recall | The defenses research asks for, mostly assembled from parts we have | Provenance, `dependents`, forks, merge policy, signed bundles |
| 6 | **Audit export and decision receipts**: signed append-only JSON Lines of the event log with a verifier; a receipt that records the transaction and statement ids an action relied on | "What did the system know when it acted?" as an artifact; Article 12 evidence | Event log, saved answers, signed bundles |
| 7 | **Verified author identity**: `sys:author` as a key-backed identity | Conflict review and ranking count verified sources | Signed bundles |
| 8 | **Memory inspector**: a browser app on the WASM host with timeline, "why", fork diff and a merge-review queue | Human-in-the-loop review has no human screen; every demo needs it | `tm-wasm`, merge requests |
| 9 | **Leases everywhere**: bindings, MCP, CLI | Task claims for teams of agents | `add-volatile-leases` |
| 10 | **Read-time salience** | Ranking that fades without forgetting | `add-read-time-salience` |

### Tier 3 — strategic bets

- **An open temporal-memory benchmark**: temporal correctness, retraction, erasure verification and poisoning rollback, reproducible, other systems welcome. Also report LongMemEval and LoCoMo with the same judge model others use.
- **An interop profile** for the W3C community group, with signed bundles as a reference implementation.
- **Incremental materialization** for Datalog, the "time in every language" changes, and published scale evidence (`add-scale-benchmarks`).

### Not now

A hosted service or network server; calling models from the store; a non-embedded deployment. "One file, local" is part of the pitch.

## Positioning and messaging

**Line:** *Git and an audit log for agent memory — memory you can rewind, branch and prove.*

| Against | Message |
|---|---|
| Mem0 | Never silently deletes; a correction keeps the old fact and its reason |
| Zep / Graphiti | No server, no LLM call per write, exact time travel including vectors |
| Dolt | Semantic memory with recall, provenance and reasoning, not row diffs |
| Vendor memory | Yours, in one file, portable and signed |

Keep the honest limits on the site: a library, not a compliance product, certified for nothing; no access control inside a file.

### Five hero demos

Each a 60–90 s recording and a runnable script.

1. **Rewind** — "what did the agent believe last Tuesday?": an as-of recall, vectors included.
2. **Branch and review** — a sub-agent works in a fork; the preview shows a conflict; a person approves; the merge is undone.
3. **Poisoned memory** — an injected fact is traced to its source and rolled back with everything derived from it.
4. **Forget a person, provably** — `erase_subject`, then show the text index, vectors and bundles hold no plaintext.
5. **Stale answer** — a saved answer flags itself when its evidence is superseded.

### Launch sequence

1. Release 0.15; refresh the home page, features page and README status.
2. Show HN: "Git for agent memory — embedded, in Rust", leading with demos 1 and 2 (a 2025 proof of concept on the idea reached 198 points).
3. Official MCP Registry, Glama, Claude Code plugin.
4. Vercel AI SDK provider pull request; LangGraph and CrewAI packages.
5. Benchmark post on the new axis.
6. Vertical long reads: sanctions (exists), then legal, then clinical.
7. A security paper on poisoning rollback through provenance; join the W3C memory interop group.

## Metrics to watch

- Weekly downloads on PyPI, npm and crates.io; GitHub stars and forks.
- MCP installs (registry and Glama), Claude Code plugin installs.
- Adapter usage: downloads of each framework package.
- Time to first recall in the quick start (target under five minutes).
- Inbound from regulated domains (issues, emails, article replies).

## Sources

Mem0 funding: TechCrunch 2025-10-28. Mem0 conflict deletes: dev.to "Mem0 auto-resolves memory conflicts…", mem0ai/mem0#2062. Graphiti: Thoughtworks Technology Radar, April 2026. Cognee seed: cognee.ai blog, February 2026. Claude Managed Agents memory: claude.com blog, April 2026. Dolt AI Act: aidatabase.dolthub.com. Poisoning: arXiv 2606.04329, 2605.15338, 2605.01970, 2606.24322, 2612.13381. Multi-agent memory: arXiv 2603.10062, 2606.17182, 2607.05844. Portability: W3C AI Agent Memory Interoperability CG; arXiv 2605.11032. EU AI Act Omnibus: White & Case and IAPP alerts, 2026. Legal hallucination cases: Law Gazette, June 2026. Benchmarks: LongMemEval-V2 site; vendor benchmark round-ups. Show HN "Git instead of vector DB": news.ycombinator.com/item?id=44969622.
