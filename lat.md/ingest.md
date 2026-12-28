---
type: Decision
openspec: [memory-ingest]
---
# Ingest Companion

Decisions I1–I14 of the OpenSpec change `add-ingest-companion` (2026-12-27): `tiramemsu-ingest` in `integrations/ingest/`, which turns conversations and documents into previewed, attributed memory writes with the caller's model.

The change applied the design's proposed answers. The answers: Python first, with the plan JSON as the contract for a later Node port; every conflict stays manual in 0.16; `keep_both` is refused on cardinality-one predicates; the layer vocabulary is `urn:tiramemsu:ingest:`; facts carry a quote layer and raw messages are not stored as records; the package shares nothing with `tiramemsu-memory`; one generic prompt and schema ship. I11–I14 were decided while implementing. Every decision has status proposed until it is agreed. The package is described in [[bindings#Ingest Companion]].

## The Model Is A Callable

I1: the caller passes `llm(request) -> response`, where a request holds chat messages, a JSON schema and a temperature, and an optional `embed(texts) -> vectors`. The package depends only on `tiramemsu`.

- motivated_by:: [[query#Vector Recall]] {weight: primary, note: "the store never calls a model; companions that call one live in their own packages"}
- changed_by:: [[changes#Add Ingest Companion]] {date: 2026-12-27}

The README carries wrappers for Anthropic, OpenAI, Ollama and LiteLLM, type-checked in the tests; none is a dependency. CI fails when a provider package comes in with the install, and the tests run with sockets disabled. Rejected: provider SDKs as extras, and ingestion inside the MCP server or the core.

## The Model Extracts And Rules Decide

I2: the model returns candidate facts only. The op is chosen by rule against the now view: same live value → `confirm`, different live value → conflict, premises → `derive`, otherwise `assert`.

- motivated_by:: [[constraints#Never Forget]] {weight: primary}
- changed_by:: [[changes#Add Ingest Companion]] {date: 2026-12-27}

The prompt never asks the model to update or delete. Rejected: Mem0-style ADD/UPDATE/DELETE chosen by the model, which hides the decision in a prompt and cannot be previewed honestly.

## Conflicts Are Items Not Writes

I3: a different live value with overlapping valid time, on a predicate not declared `sys:many`, is a conflict item. It is written only when the caller resolves it: `supersede` with the valid time the caller confirms, `keep_both` or `skip`.

- motivated_by:: [[time-model#Operations#Cardinality One]] {weight: primary, note: "an assert would retract the old value without anyone deciding"}
- motivated_by:: [[query#Conflict Inspection]] {weight: secondary, note: "an undeclared predicate can conflict, as View.conflicts reports it"}
- changed_by:: [[changes#Add Ingest Companion]] {date: 2026-12-27}

`keep_both` on a cardinality-one predicate is refused with the reason. A second value for the same cardinality-one subject planned earlier in the same run is also a conflict. A supersede retracts the layers it replays from the old statement and writes the candidate's own, since the old value's confidence and source do not describe the new one. Rejected: auto-supersede by message time ("Ana used to live in Porto").

## Resolution By Label Recall

I4: a mention is matched by a text search (`mode="any"`) over the label predicates and, with `embed`, a vector search over embedded labels. A node scores the larger of its token overlap with the mention and its vector similarity.

- motivated_by:: [[query#Hybrid Recall]] {weight: secondary}
- changed_by:: [[changes#Add Ingest Companion]] {date: 2026-12-27}

Nodes under `threshold` (0.5) are dropped; one left, or a first ahead by `margin` (0.15), is the match; several make an ambiguity item; none plans a new node labelled with the mention. Mentions that differ only in case share one new node. With `embed`, new labels are stored with their vectors. Rejected: asking the model to pick the entity.

## Layers On Statements And Metadata On The Transaction

I5: each asserted, derived or superseded statement, and each new label, gets `ingest:confidence`, `ingest:source` and `ingest:quote` layers. The transaction carries `sys:author`, `sys:source` and `sys:reason "ingest <run id>"`.

- motivated_by:: [[recipes#Provenance From Transaction Metadata]] {weight: primary}
- motivated_by:: [[data-model#Layers]] {weight: primary, note: "the three layer predicates are declared sys:subjectType sys:STMT on first use"}
- changed_by:: [[changes#Add Ingest Companion]] {date: 2026-12-27}

The source layer names a source node per message or document span. A confirm adds no layer; it is attributed by its transaction's `sys:source`. Every predicate is a field of `Layers`, so a project can use its own vocabulary. Rejected: provenance only on the transaction, which cannot tell apart several sources in one plan.

## The Plan Is Ops And Items

I6: `IngestPlan` holds `base_t`, the items and the bridge op dicts they compile to. `preview` is the same ops run with `dry_run`, so it includes cascade and cardinality retractions.

- motivated_by:: [[time-model#Speculative Transactions]] {weight: primary}
- changed_by:: [[changes#Add Ingest Companion]] {date: 2026-12-27}

Item kinds are `assert`, `confirm`, `derive`, `conflict`, `ambiguous`, `rejected` and `already_recorded`. `to_json()` gives `tiramemsu-ingest-plan/1`. Resolving an item recompiles the ops and the preview; a resolved ambiguity is planned again with the chosen entity. Rejected: a fact bundle as the plan, which cannot carry a confirm, a supersede or a derive on existing eids.

## Apply Revalidates

I7: `apply()` writes every op in one transaction. When the store moved past `base_t`, each writing item's checks run again first; a failed one raises `StalePlan` naming the eid, and nothing is written.

- motivated_by:: [[constraints#Single Writer]] {weight: primary, note: "model calls never run inside the write transaction"}
- changed_by:: [[changes#Add Ingest Companion]] {date: 2026-12-27}

The checks: a confirm's or supersede's target is still live, a derive's premises are live, and no new value appeared for an assert. Unresolved items raise `UnresolvedItems` unless `partial=True`. After `StalePlan`, `plan.replan()` (added 2026-12-28) runs `ingest()` again on the same sources and options, with a new run id and a `RecordedModel(record, match="chunk")`, so the model is not called again. Rejected: holding the writer from planning to apply.

## Review In A Fork

I8: `apply(into_fork=label, fork_dir=...)` creates `fork_dir` if missing, forks the store into `<fork_dir>/<label>.tiramemsu`, or reuses the active fork with that label, commits there and returns the parent's `preview_merge_back`.

- motivated_by:: [[branching#Merge-Back Is Policy-Gated]] {weight: primary}
- changed_by:: [[changes#Add Ingest Companion]] {date: 2026-12-27}

Forking records the fork in the parent, so the parent's only new transaction is that record; the spec scenario was worded to say so. Merging is the caller's `merge_back` or `request_merge_back`.

## Runs Are Recorded

I9: every plan keeps a JSON run record: inputs, each model request and response with its hash, items, ops, preview, the apply report, timings and token usage. Observers receive `extract`, `resolve`, `plan` and `apply` events with the run id.

- changed_by:: [[changes#Add Ingest Companion]] {date: 2026-12-27}

`RecordedModel(record)` answers by request hash and raises `MissingResponse` (or calls a fallback) on a request it lacks, so a rerun on a copy of the store with the same `run_id` gives the same plan without calling the model. With `match="chunk"` it matches on the user message and schema only: the system prompt carries the known facts, which change as memory does, so an exact hash cannot replan a stale plan. The README's ten-line loop is the hook for the Track E benchmarks. Rejected: no recording.

## Idempotence By Source

I10: before planning a confirm, the planner checks whether the live statement already has a source layer from this source, or was added or confirmed in a transaction with this `sys:source`; then the item is `already_recorded`.

- motivated_by:: [[constraints#Never Forget]] {weight: secondary, note: "a rerun adds no confirmation that did not happen"}
- changed_by:: [[changes#Add Ingest Companion]] {date: 2026-12-27}

The check also reads the history view: a value this source recorded that was since superseded or retracted is `already_recorded` too, not a conflict with the newer live value (fixed 2026-12-28; before, re-ingesting an old source brought its old values back as conflicts). A fact stated twice in one run is `already_recorded` the second time. An ingest that plans nothing has no ops and no preview, and its apply writes nothing.

## Relative Time Against The Message

I11: a candidate's `time_expression` is resolved against the time of the message or document its quote was found in, by a small fixed grammar; the resolved interval replaces dates the model gave.

- changed_by:: [[changes#Add Ingest Companion]] {date: 2026-12-27}

`since X` opens at the start of X, `until X` ends where X starts, a bare or `in X` period is X itself. "Last March" is the latest March before the message's month. Without a source time, or outside the grammar, valid time stays unbounded and the item says why. The model is not trusted with date arithmetic.

## Model Output Is Untrusted

I12: each candidate is checked before any op is built: subject, predicate in the vocabulary, object, confidence in [0, 1], the quote found in the chunk (whitespace and case ignored), and live premises.

- motivated_by:: [[constraints#Grounded Memory]] {weight: primary, note: "a derived fact names live premises and falls with them"}
- changed_by:: [[changes#Add Ingest Companion]] {date: 2026-12-27}

A term in the reserved `urn:tiramemsu:sys:` namespace is rejected as such, so a prompt-injected IRI is not attempted. A reply that is not JSON of the expected shape is one rejected item. Rejections stay in the plan with their reason.

## Source Nodes Are IRIs

I13: a source node is the IRI `ingest:source:<source id>/<message id or offsets>`, asserted once, rather than a node upserted by `ingest:sourceId`.

- changed_by:: [[changes#Add Ingest Companion]] {date: 2026-12-27}

Found by probing: the bridge's `upsert` op takes no `as` name, so later ops in the same transaction cannot point at the node it returns. An IRI keyed by the source is just as unique and needs no `sys:unique` declaration.

## Superseding New Entities Get IRIs

I14: a supersede patch takes a term, not a reference to a node created in the same transaction. A new entity that becomes a superseding value is therefore minted as `ingest:entity:<run id>/<n>`; every other new entity is an anonymous node.

- changed_by:: [[changes#Add Ingest Companion]] {date: 2026-12-27}

Found by test: superseding Porto with a Lisbon not yet in memory failed with "is not a term". The IRI includes the run id, so a replay with the same run id mints the same one.
