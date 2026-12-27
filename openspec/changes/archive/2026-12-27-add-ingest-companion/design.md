# Design: tiramemsu-ingest

## Context

What the store already offers, through the Python binding (`bindings/python/python/tiramemsu/_db.py`, [[bindings#Python]]):

- Writes: `TxBuilder.assert_` (with `on_existing`), `confirm` (adds `sys:confirmedBy`), `supersede` (value or valid-time patch), `derive(s, p, o, support)` ([[data-model#Derived Beliefs]]), `new_node`, `upsert`, `meta(p, o)` on the current transaction (`sys:author`, `sys:source`, `sys:reason`, [[recipes#Provenance From Transaction Metadata]]), `set_embedding`, `add_to_graph`.
- Previews: `Database.transact(ops, dry_run=True)` returns the `Report` without committing ([[time-model#Speculative Transactions]]); `speculate(ops, queries)` runs queries on the hypothetical state; `preview_bundle` for bundles ([[data-model#Fact Bundles#Import Preview]]).
- Review: `View.conflicts(s=, p=, confidence=, source=)` ([[query#Conflict Inspection]]); `Database.fork(path, label=)`, `preview_merge_back`, `request_merge_back`, `merge_back` ([[branching#Merge-Back Is Policy-Gated]]).
- Recall: `View.text_search`, `vector_search`, `recall` with evidence ([[query#Hybrid Recall]]).
- Schema: a cardinality-one predicate retracts live objects with overlapping valid time on assert ([[time-model#Operations#Cardinality One]]), so a naive extractor that asserts "Ana lives in Lisbon" silently retracts "Porto". The retraction stays in history, but nobody decided it.

Extraction products for comparison: Mem0 asks the model to choose ADD, UPDATE, DELETE or NONE against retrieved memories and applies the answer; CrewAI's unified memory deletes on LLM consolidation above similarity 0.85 (docs.crewai.com/en/concepts/memory); LlamaIndex's `FactExtractionMemoryBlock` keeps up to `max_facts` and summarizes the rest. All three let the model decide what is lost. See proposal.md - Why.

## Goals / Non-Goals

**Goals:**
- Raw conversation or document in, a reviewable plan of attributed writes out, with any model.
- Model output is evidence for a write, never the authority to remove one.
- Reproducible runs, so evaluation can rerun ingestion without model cost or drift.

**Non-Goals:**
- A Node package in this change (Open questions).
- Prompt tuning per model, multimodal input, summarization.
- Designing the LongMemEval or LoCoMo harness (Track E). This change gives it a hook.

## Decisions

All decisions below are proposed and await the owner's interview.

### 1. A separate Python package; the model is a callable (proposed)

`tiramemsu-ingest` depends only on `tiramemsu`. The caller passes `llm: Callable[[ModelRequest], ModelResponse]`, where a request is `{"messages", "json_schema", "temperature"}` and a response is `{"text" | "json", "usage"?}`. Thin helpers in the README show OpenAI, Anthropic, Ollama and LiteLLM wrappers in a few lines each; they are not dependencies. An optional `embed: Callable[[list[str]], list[list[float]]]` enables vector resolution.

- motivated_by:: [[query#Vector Recall]] {weight: primary, note: "the store never calls a model"}

Rejected: provider SDKs as optional extras (version churn for no gain over a callable). Rejected: ingestion inside the MCP server or the core (the roadmap's principle 4 keeps model calls out of the store and its server).

### 2. The model extracts; rules decide the write (proposed)

The model returns candidate facts only. Comparison with memory and the choice of op are deterministic (spec: Each candidate is planned by rule). The model never sees an instruction to delete or update.

- motivated_by:: [[constraints#Never Forget]] {weight: primary}

Rejected: Mem0-style ADD/UPDATE/DELETE decided by the model. It is the behaviour the strategy names as the leading complaint, it is not reproducible, and it cannot be previewed honestly because the decision is hidden in a prompt.

### 3. Conflicts are items, not writes (proposed)

A different live value for the same subject and predicate with overlapping valid time is a conflict item. The caller resolves it (`supersede` with a confirmed valid time, `keep_both`, `skip`) or passes a resolution function. `keep_both` on a cardinality-one predicate is refused with the reason, since the store cannot hold both. There is no default policy that writes a conflict.

- motivated_by:: [[time-model#Operations#Cardinality One]] {weight: primary, note: "an assert would retract the old value"}
- motivated_by:: [[constraints#Never Forget]] {weight: secondary}

The memory-conflict-review rule "the system SHALL NOT claim synchronization or silently choose a source" ([[openspec:memory-conflict-review#Explicit resolution and revalidation]]) constrains this decision.

Rejected: auto-supersede when the newer source has a later timestamp. A later message is not always a correction ("Ana used to live in Porto"), and an opt-in policy can be added after the owner decides (Open questions).

### 4. Resolution by recall, deterministic (proposed)

Mentions are matched by `text_search` over the label predicates (default `rdfs:label`, `schema:name`, configurable) and, with `embed`, by `vector_search` on the label statements under the caller's model. A match is used when its score passes `threshold` and leads the next by `margin`; otherwise an ambiguity item. New nodes are planned with `new_node` plus a label assert, so the plan can be previewed. Mentions within one plan that resolve to the same new entity share one planned node.

Rejected: asking the model to pick the entity (cost per mention, not reproducible). An optional `resolve` hook lets a caller add one.

### 5. Layers and transaction metadata (proposed)

Each written statement gets `(eid ingest:confidence c)` and `(eid ingest:source src)` in the same transaction, where `src` is an upserted source node keyed by `ingest:sourceId` with `ingest:uri`, `ingest:messageId` or offsets, and the evidence quote as `(eid ingest:quote "...")`. `ingest:confidence` is declared `sys:subjectType sys:STMT` on first use ([[data-model#Layers]], typed layers). The transaction carries `sys:author`, `sys:source` and `sys:reason "ingest <run id>"`. Namespace `urn:tiramemsu:ingest:`; every predicate is overridable so a project can use its own vocabulary.

Rejected: putting provenance only on the transaction. Several sources can be planned into one transaction, and `conflicts` reads source and confidence as statement layers ([[bindings#JSON Bridge#Conflict Review]]).

### 6. The plan is bridge ops plus items; preview is a dry-run transaction (proposed)

`IngestPlan` holds `base_t`, the ordered bridge op dicts (with `as`/`ref` names), and items (`assert`, `confirm`, `derive`, `conflict`, `ambiguous`, `rejected`, `already_recorded`), each linking its candidate, evidence and ops. `preview` is `transact(ops, dry_run=True)`, so it includes cascade and cardinality retractions the store would make. The plan serializes to JSON, so a Node port or a review UI can read it.

Rejected: a `tiramemsu-bundle/1` as the plan format. Bundles are portable and signable, but they carry statements, not `confirm`, `supersede` or `derive` with support on existing eids. A bundle export of the assert part can come later.

### 7. Apply revalidates; stale plans fail whole (proposed)

`apply()` reruns the planner's checks for each op against the now view when the latest transaction is past `base_t` (a confirm's target is live, a supersede's target is live and still the conflicting value, no new conflict appeared), then commits all ops in one transaction. Any failed check is `StalePlan` and nothing commits. Model calls never run inside the write transaction.

- motivated_by:: [[constraints#Single Writer]] {weight: primary}

Rejected: holding the writer from planning to apply (blocks every other writer for the model's latency).

### 8. Review in a fork (proposed)

`apply(into_fork=label, fork_dir=...)` forks the store ([[branching#Fork Is A Copy-On-Write Clone]]), or reuses a live fork with that label, applies there and returns `preview_merge_back(fork)`. Merging is the caller's `merge_back` or `request_merge_back`, under the parent's merge policy.

### 9. Run records and replay for evaluation (proposed)

A run record is JSON: `run_id`, package version, store identity and `base_t`, sources, every model request and response, items, ops, preview, apply report, timings and token usage when the callable reports it. Observers get `extract`, `resolve`, `plan`, `apply` events. `RecordedModel(run_record)` answers requests from the record by request hash and raises on a request it lacks. A benchmark harness feeds sessions, applies plans (or applies into forks per question), then queries with `recall` or SPARQL as of a time; that harness belongs to Track E.

Rejected: no recording (evaluation would pay for and drift with the model on every rerun).

### 10. Idempotence by source (proposed)

Before planning an assert or confirm, the planner checks whether a live statement with that content already has this source's layer or was confirmed in a transaction with this `sys:source`; then the item is `already_recorded`.

## Constraints

- [[constraints#Never Forget]] constrains Decisions 2 and 3: corrections are supersedes the caller chose. {strength: must}
- [[constraints#Grounded Memory]] constrains derive: a derived fact names live premises and falls with them ([[derived-beliefs#Support Links Extend The Referent Relation]]). {strength: must}
- [[constraints#Single Writer]] constrains Decision 7. {strength: must}
- Model output is untrusted input: candidate terms are validated against the vocabulary and term rules before any op is built, so a prompt-injected IRI in a reserved namespace (`sys:`) is rejected, not attempted.

## Risks / Trade-offs

- [Rule planning misses paraphrased duplicates ("Globex" vs "Globex Inc")] → resolution by label recall; duplicates show up as conflicts or as two nodes the caller can merge; measured later by Track E.
- [Many conflict items burden the caller] → items are grouped by subject and predicate; a resolution callback handles them in code.
- [Prompt injection in documents] → vocabulary allow-list, reserved-namespace refusal, quote check, and the fork review path. Quarantine forks (0.17) build on this.
- [Plans go stale under busy writers] → revalidation and a cheap replan from the recorded model responses.

## Migration Plan

New package; nothing to migrate.

## Open Questions

1. Node counterpart: build `@tiramemsu/ingest` in 0.16 (the Vercel AI SDK audience), or ship Python first and keep the plan JSON as the shared contract with fixtures?
2. Should there be an opt-in correction policy (for example: same author, explicit correction phrase, later message → `supersede`), or must every conflict stay manual in 0.16?
3. `keep_both` on cardinality-one predicates: refuse (proposed), or write the new value in a fork only?
4. Default layer vocabulary: `urn:tiramemsu:ingest:` (proposed), PROV-O (`prov:wasDerivedFrom`), or both?
5. Should ingestion also write raw messages as records (so recall can return the quote), or only facts with a quote layer (proposed)?
6. Should `tiramemsu-ingest` and `tiramemsu-memory` (`add-python-framework-memory`) share a package or a vocabulary module?
7. Default prompts: ship one generic extraction prompt and JSON schema (proposed) or none?
