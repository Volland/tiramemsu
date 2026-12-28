# memory-ingest Specification

## Purpose

An optional companion package that turns conversations and documents into memory writes with a model the caller supplies: candidate facts, entity resolution against existing memory, a previewed plan of attributed writes, and conflicts left for the caller to resolve.

## Requirements

### Requirement: The caller supplies the model
The package SHALL call a language model only through the callable the caller passes in, and an embedding model only through the optional embedding callable. It SHALL depend on no model provider package and make no network call of its own. The tiramemsu store SHALL receive only statements, layers and vectors.

#### Scenario: Scripted model, no network
- **WHEN** a conversation is ingested with a scripted model callable and the network is disabled
- **THEN** ingestion completes and the scripted callable received every model request

#### Scenario: No embedding callable
- **WHEN** no embedding callable is given
- **THEN** resolution uses text recall only and no vector is written

### Requirement: Candidate facts are validated
Each candidate the model returns SHALL have a subject, a predicate from the caller's vocabulary, an object, a confidence in [0, 1] and an evidence quote found in the source; valid time is optional. A candidate that fails any check SHALL appear in the plan as a rejected item with the failed check and SHALL NOT be written.

#### Scenario: Unknown predicate
- **WHEN** the model returns `(Ana, v:favouriteColour, "green")` and the vocabulary lacks `v:favouriteColour`
- **THEN** the plan lists it as rejected with reason `predicate not in vocabulary` and no op writes it

#### Scenario: Quote not in source
- **WHEN** a candidate's evidence quote does not occur in its chunk
- **THEN** it is rejected with reason `evidence not found`

### Requirement: Relative time is resolved against the source
A relative valid time in a candidate (for example "since last March", "yesterday") SHALL be resolved against the timestamp of the message or document it came from, and the plan SHALL show both the original expression and the resolved interval. A relative time with no source timestamp SHALL leave valid time unbounded and mark the item.

#### Scenario: Since last March
- **WHEN** a message sent on 2026-06-10 says "Ana has worked at Globex since last March"
- **THEN** the planned assert has valid time from 2026-03-01, and the item shows "since last March"

### Requirement: Entities are resolved against memory
Each subject and object mention SHALL be matched against the now view by text recall over the configured label predicates and, when an embedding callable is given, by vector recall. One candidate above the match threshold and ahead of the next by the configured margin SHALL be used; several SHALL make an ambiguity item listing them with their scores and evidence; none SHALL plan a new node with the mention as its label.

#### Scenario: Existing entity reused
- **WHEN** memory holds node `n1` labelled "Ana Silva" and a message mentions "Ana Silva"
- **THEN** the planned statement's subject is `n1` and no new node is planned

#### Scenario: Two close matches
- **WHEN** memory holds "Ana Silva" and "Ana Sousa" and a message mentions "Ana"
- **THEN** the plan has an ambiguity item listing both, and the candidate is not written until the caller picks one

### Requirement: Each candidate is planned by rule
The plan SHALL classify each resolved candidate without asking the model: no live statement with that subject and predicate → `assert`; a live statement with the same object and overlapping valid time → `confirm` of that statement; a candidate naming premises → `derive` with those premises as support; a live statement with a different object and overlapping valid time → a conflict item.

#### Scenario: New fact
- **WHEN** memory has nothing about Ana's employer and the candidate is `(Ana, v:worksAt, Globex)`
- **THEN** the plan holds one `assert` op for it

#### Scenario: Same fact from a new source
- **WHEN** `(Ana, v:worksAt, Globex)` is live from session `s1` and session `s2` states it again
- **THEN** the plan holds a `confirm` of the existing statement and no new statement

#### Scenario: Inference with premises
- **WHEN** the model returns `(Ana, v:livesIn, Lisbon)` with premises the live statements `e5` and `e9`
- **THEN** the plan holds a `derive` op with support `[e5, e9]`

### Requirement: Conflicts are surfaced
A conflict item SHALL list the candidate, the live statements it disagrees with and their evidence, and SHALL NOT be written until the caller resolves it as `supersede` (with the valid time the caller confirms), `keep_both` or `skip`. The plan SHALL never contain an `assert` on a cardinality-one predicate whose subject has a different live object with overlapping valid time.

#### Scenario: Moved city
- **WHEN** `(Ana, v:livesIn, Porto)` is live, `v:livesIn` has cardinality one, and a message says Ana lives in Lisbon
- **THEN** the plan has a conflict item showing Porto with its source and Lisbon with its quote, and no op touches `v:livesIn`

#### Scenario: Caller resolves by supersede
- **WHEN** the caller resolves that item as `supersede` from 2026-06-01
- **THEN** the plan holds a `supersede` of the Porto statement to Lisbon with valid time from 2026-06-01, and after apply the history view still holds Porto

### Requirement: Writes carry source author and confidence
Every statement the plan writes SHALL carry a confidence layer with the candidate's confidence and a source layer naming the source node (conversation or document, with message id or offsets); a confirm is attributed through its transaction's `sys:source`. The transaction SHALL carry `sys:author` (the configured author), `sys:source` (the source id) and `sys:reason` (`ingest <run id>`). Layer predicates SHALL be configurable and default to the package vocabulary.

#### Scenario: Layers and metadata
- **WHEN** a plan with one assert is applied
- **THEN** the statement has a confidence layer and a source layer, and its adding transaction has `sys:author`, `sys:source` and `sys:reason` `ingest <run id>`

#### Scenario: Conflict review reads them
- **WHEN** two ingested sources disagree and conflicts are inspected with the package's confidence and source predicates
- **THEN** each value lists its confidence and source

### Requirement: Dry run by default
`ingest()` SHALL return a plan and its preview, the report of running the plan's transaction with `dry_run`, and SHALL commit nothing. The preview SHALL list statements that would be asserted, confirmed, superseded, derived and retracted, including retractions by cascade or cardinality.

#### Scenario: Nothing committed
- **WHEN** a conversation is ingested without apply
- **THEN** the store's latest transaction number and event log are unchanged and the preview shows the planned writes

### Requirement: Apply is explicit and atomic
`plan.apply()` SHALL write every op of the plan in one transaction. A plan that still has unresolved conflict or ambiguity items SHALL apply only its other ops when the caller passes `partial=True`, and SHALL otherwise fail with `UnresolvedItems`. A plan whose base transaction is older than the store's latest SHALL be revalidated, and SHALL fail whole with `StalePlan` when any planned op's preconditions no longer hold.

#### Scenario: Unresolved items block apply
- **WHEN** a plan with one conflict item is applied without `partial=True`
- **THEN** apply fails with `UnresolvedItems` and nothing is committed

#### Scenario: Memory changed under the plan
- **WHEN** the statement a planned `confirm` targets is retracted after planning, and the plan is applied
- **THEN** apply fails with `StalePlan` naming that statement and nothing is committed

### Requirement: Apply into a fork for review
`plan.apply(into_fork=label)` SHALL create a fork of the store (or reuse the live fork with that label), commit the plan in the fork, and return the fork's merge-back preview. The parent SHALL hold none of the plan's writes until the caller merges back; its only new transaction is the fork's own record.

#### Scenario: Review before merge
- **WHEN** a plan is applied into fork `ingest-s7`
- **THEN** the parent holds none of the writes and its only new transaction is the fork record, the fork holds the writes, and the returned preview lists them for merge-back

### Requirement: Re-ingesting a source is idempotent
Ingesting a source already recorded SHALL plan no new statement and no new confirmation for candidates already recorded from that same source; they SHALL appear as `already recorded` items.

#### Scenario: Same conversation twice
- **WHEN** a conversation is ingested and applied, then ingested again with the same model responses
- **THEN** the second plan has no ops and lists every candidate as `already recorded`

### Requirement: Runs are recorded for evaluation
Each run SHALL produce a run record (JSON) with the run id, inputs, every model request and response, the plan, the preview, the apply report and timings, and SHALL call each configured observer at the extract, resolve, plan and apply steps. A recorded-model wrapper SHALL replay a run record's responses so a rerun produces the same plan without calling the model.

#### Scenario: Replay reproduces the plan
- **WHEN** a run is recorded and then rerun on a copy of the same store with the recorded-model wrapper
- **THEN** the second plan equals the first and the wrapped model receives no call

#### Scenario: Observer sees each step
- **WHEN** an observer is configured and a plan is applied
- **THEN** it receives extract, resolve, plan and apply events with the run id, in that order
