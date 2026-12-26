# tiramemsu-ingest: conversations and documents to memory writes

## Why

Competitors take raw chat and return facts; tiramemsu takes only facts, so every user writes an extractor and many pick Mem0 or Zep instead ([product strategy, `docs/product-strategy.md` on branch `product-strategy`], row "Conversation → facts: not offered", 0.16 item 4). The extractors they pick decide updates with the model and delete on conflict; the leading complaint about extraction-based memory is stale or silently overwritten facts.

The store never calls a model ([[query#Vector Recall]]; roadmap principle 4, "Companions that call models live in their own packages"). An optional companion package can call the caller's model, and then write through the operations the store already has: `assert`, `confirm`, `supersede` and `derive` with source, author and confidence, a transaction preview (`dry_run`), and a fork for review (`fork`, `preview_merge_back`).

## What Changes

- **New package `tiramemsu-ingest`** (Python, import `tiramemsu_ingest`) under `integrations/python/tiramemsu-ingest`, depending only on `tiramemsu`. No LLM provider SDK is a dependency: the caller passes a model as a callable.
- **Extraction:** sources (a conversation of timed messages, or a document with a URI) are chunked and passed with a vocabulary of allowed predicates to the caller's model, which returns candidate facts: subject, predicate, object, valid time, confidence and the quoted evidence span. Relative times ("since last March") are resolved against the message time. Malformed or out-of-vocabulary candidates are kept as rejected items with a reason.
- **Resolution:** each subject and object mention is matched to existing nodes by text recall over label predicates and, when the caller passes an embedding function, vector recall. A clear match is used; several close matches are an ambiguity item; no match makes a new node.
- **Planning, not deciding:** each resolved candidate is compared with live memory by rule, not by the model: new → `assert`; same value already live → `confirm`; candidate with premises → `derive`; different value for the same subject and predicate → a conflict item, written only when the caller resolves it (`supersede`, keep both, or skip). Plain asserts on a cardinality-one predicate over a different live value are never emitted, because the store would retract the old value.
- **Layers:** every written statement gets confidence and source layers, and the transaction gets `sys:author`, `sys:source` and `sys:reason` (`ingest <run id>`).
- **Dry run by default:** `ingest()` returns an `IngestPlan` (items, bridge ops) and its preview, the report of the same transaction run with `dry_run`. Nothing is committed until `plan.apply()`, which is atomic and fails whole when memory changed under the plan.
- **Review in a fork:** `plan.apply(into_fork=label)` writes into a fork and returns `preview_merge_back`, so a person or a policy merges it later.
- **Evaluation hook:** each run produces a JSON run record (inputs, model calls, plan, preview, report, timings) and calls optional observer hooks; a recorded-model wrapper replays a run without calling the model. Track E benchmark runs (LongMemEval, LoCoMo) can drive ingestion through it; the benchmark is not designed here.

Not in this change: a Node package (see design.md, Open questions), prompts tuned per model, extraction from images or audio, automatic conflict resolution, the benchmark harness.

## Capabilities

### New Capabilities

- `memory-ingest`: turning conversations and documents into previewed, attributed memory writes with a caller-supplied model, with conflicts surfaced and an evaluation hook.

### Modified Capabilities

None. The package uses `python-binding`, `transactions` (dry run), `supersede`, `derived-beliefs`, `predicate-schema`, `text-retrieval`, `vector-retrieval`, `memory-conflict-review` and `memory-fork` / `memory-merge-back` as they are.

## Impact

- Code: new `integrations/python/tiramemsu-ingest/` (package, prompts, tests with a scripted model, CI job). No change under `crates/` or `bindings/`.
- lat.md: [[bindings#Python]] (companion paragraph), [[api#Bindings]], [[roadmap#Milestones]], [[data-model#Layers]] (the ingest layer vocabulary), a new `lat.md/ingest.md` typed `Decision` holding the decisions of design.md.
- Binding constraints: [[constraints#Never Forget]] (corrections are supersedes), [[constraints#Grounded Memory]] (derived facts fall with their premises, [[derived-beliefs#Support Links Extend The Referent Relation]]), [[constraints#Single Writer]] (model calls happen outside the write transaction), [[time-model#Operations#Cardinality One]] (an assert would retract silently, so the planner refuses it), and the memory-conflict-review rule "the system SHALL NOT claim synchronization or silently choose a source".
- Requirements added: [[openspec:memory-ingest#The caller supplies the model]], [[openspec:memory-ingest#Candidate facts are validated]], [[openspec:memory-ingest#Relative time is resolved against the source]], [[openspec:memory-ingest#Entities are resolved against memory]], [[openspec:memory-ingest#Each candidate is planned by rule]], [[openspec:memory-ingest#Conflicts are surfaced]], [[openspec:memory-ingest#Writes carry source author and confidence]], [[openspec:memory-ingest#Dry run by default]], [[openspec:memory-ingest#Apply is explicit and atomic]], [[openspec:memory-ingest#Apply into a fork for review]], [[openspec:memory-ingest#Re-ingesting a source is idempotent]], [[openspec:memory-ingest#Runs are recorded for evaluation]].
