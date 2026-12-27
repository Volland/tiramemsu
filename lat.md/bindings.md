---
openspec: [ai-sdk-memory, langgraph-store, langgraph-checkpointer, framework-memory, crewai-memory, llamaindex-memory, memory-ingest]
---
# Bindings

The Node.js and Python packages are thin wrappers over one Rust JSON bridge, so both behave the same and a new facade feature reaches both through a single change. The layout follows oxilite's bindings.

The bridge crate `tiramemsu-json` sits beside the two native crates under `bindings/` and is publishable, because the MCP server ([[api#MCP Tools]]) is built on it too; and none of the three inherits the workspace's `unsafe_code = "forbid"`, because the napi and pyo3 macros expand to `unsafe`. See [[api#Bindings]] for the list of planned bindings.

## JSON Bridge

One `Database` object takes an operation name and a JSON object and returns JSON text, so each native crate is a constructor and a single `call` method, and every conversion lives in Rust once.

The bridge is [[bindings/json/src/lib.rs#Database]]. `call_text(op, args)` returns the result as JSON text, or an error as `{"code", "message"}` text. The native crates prefix that error text with `tiramemsu:` so a wrapper can parse it back into an exception with a code.

Four consumers share the bridge. Node.js, Python and WebAssembly call `call_text` with JSON text; the MCP server calls `call` with `serde_json` values in Rust. The WASM binding refuses budgets and bulk import before the bridge sees the call ([[bindings#WebAssembly]]).

```plantuml
@startuml json-bridge
skinparam componentStyle rectangle
skinparam shadowing false
[Node.js wrapper\n(@tiramemsu/node)] as NODE
[Python wrapper\n(tiramemsu)] as PY
[Web Worker JS\n(tiramemsu-wasm)] as WJS
[MCP tools\n(tiramemsu-mcp)] as MCP
[napi-rs class Native] as NAPI
[PyO3 module _native\n(GIL released)] as PYO3
[wasm-bindgen Database\n(refuses budget, import)] as WB
[tiramemsu-json Database\ncall(op, args) / call_text\nviews · terms · budgets · errors] as BRIDGE
[tiramemsu facade\nDb · View · Tx] as FACADE
[tm-rusqlite] as RUSQ
[tm-wasm] as WASM

NODE --> NAPI
PY --> PYO3
WJS --> WB
NAPI --> BRIDGE : call_text
PYO3 --> BRIDGE : call_text
WB --> BRIDGE : call_text
MCP --> BRIDGE : call (JSON values)
BRIDGE --> FACADE
FACADE --> RUSQ : Db::open
WB ..> WASM : open on own host\n(Database::from_db)
@enduml
```

### Operations

Reads take a view and return rows; writes are one transaction each; anything that would surprise a caller is an error, never a silent default.

- **Reads:** `sparql` (`text`, `provenance`, `queryOnly`, `params`, `pathCompleteness`; with provenance the result adds `provenance` and `provenanceGaps`), `cypher` (`text`, `params`, `pathCompleteness`), `triples`, `path`, `events`, `graphs`, `graphMembers`, `values`, `dependents` (`eid`, see [[time-model#Cascade#Dependents]]) and `bundle` (`eid`, returns the `tiramemsu-bundle/1` JSON of [[data-model#Fact Bundles#Bundle Formats]]), each with `{"view": …}` plus its own arguments. They are [[bindings/json/src/read.rs#run]]. `path` takes `start`, `path`, `mode`, `maxHops`, an optional `graphs` list of terms (a term that is not stored names no graph) and `timeRespecting: true | {"after": time}`, and every row carries `arrival` (epoch ms or `null`). `path` also takes `capped: true` (stop an unbounded search at `pathMaxHops`) and `completeness: true`, which returns `{"rows": [...], "completeness": …}` instead of the plain array.
- **Temporal paths and completeness:** `sparql` `params` is `{"name": time}` (epoch ms or an RFC 3339 date or date-time), the starts of `SERVICE <urn:tiramemsu:tm:timeRespecting/$name>` ([[query#Temporal Path Syntax]]). With `pathCompleteness: true`, a `select` result and a `cypher` result gain `"pathCompleteness": {"kind": "exhaustive" | "bound" | "cap", "maxHops": n | null, "complete": bool}` or `null` when no path ran; without it the responses are unchanged.
- **Writes:** `transact` (a list of op objects in one transaction), `cypherWrite`, and `with` (speculation: ops applied hypothetically, then queries run on the result, then everything discarded). They are in [[bindings/json/src/tx.rs#transact]].
- **Transaction ops:** `assert`, `create`, `derive` (`s`, `p`, `o`, `support`: a list of eids or `{"ref"}`, optional valid time; returns `{"eid", "new"}`, see [[data-model#Derived Beliefs]]), `retract`, `retractMatching`, `supersede`, `confirm`, `meta`, `upsert`, `newNode`, the five graph ops, `importBundle` (`bundle`; returns `{"root", "statements": [{"id", "eid", "new"}]}`, and `as` names the imported root) and `cypher`. An op may carry `"as": name`, and a later op may use `{"ref": name}` as a statement id or as a subject or object, which is how a layer is written on a statement created earlier in the same transaction. A `newNode` op with `as` binds the node, so `{"ref": name}` in a subject or object position resolves to it ([[tests#Review Fixes#Bridge Resolves New Node Refs]]).
- **Explain:** `explainSparql` (`text`, plus `view` and `budget`), see [[bindings#JSON Bridge#Explain]].
- **Housekeeping:** `optimize`, `info` (with `importActive` and `statisticsDue`), `cancel` (`key`, see [[bindings#JSON Bridge#Budgets]]), `rebuildTextIndex` and `enableTextIndex` (see [[bindings#JSON Bridge#Text Recall]]).
- **Bulk import:** `importBegin`, `importChunk`, `importProgress`, `importFinish` and `importCancel`, see [[bindings#JSON Bridge#Bulk Import]].
- **Saved answers:** `saveAnswer`, `savedAnswer`, `savedAnswers`, `checkSavedAnswers`, `refreshAnswer` and `deleteSavedAnswer`, see [[bindings#JSON Bridge#Saved Answers]].
- **Conflict review:** the read `conflicts` and the dry-run `previewBundle`, see [[bindings#JSON Bridge#Conflict Review]].
- **N3 reasoning** (feature `n3`): the reads `reason` and `ruleSetInfo`, the transaction op `storeRules` and `materialize`, see [[bindings#JSON Bridge#N3 Reasoning]].

### Budgets

Reads, `transact` and `cypherWrite` take an optional `budget` object that bounds the whole call, and `cancel` stops a running call by key from another thread.

The budget is `{"timeoutMs", "readerTimeoutMs", "maxRows", "maxBytes", "cancelKey"}`, all optional, mapped to a `QueryBudget` ([[query#Query Budgets]]); a read call runs under `QueryBudget::run`, so its term lookups, the read and decoding share one meter. An unknown key or a negative number is `InvalidArgument`. The open option `readerTimeoutMs` sets `OpenOptions::reader_timeout`.

`cancel` (`{"key"}`) cancels the token registered by the call running with that `cancelKey` and returns `{"running": bool}`. A key cancelled before its call starts makes that call fail at once, so callers use a fresh key per call. The key is released when its call ends.

### Bulk Import

The bridge keeps bulk import sessions by id, so a wrapper drives one with plain calls: begin, chunks, progress, then finish or cancel.

`importBegin` returns `{"session": n}` from `Db::bulk_import_shared` ([[query#Bulk Import]]). `importChunk` takes `session`, `ops`, `options` and `budget`, like `transact`, and returns the report with a `progress` member. Chunks of one session run one at a time.

Progress is `{"chunks", "rejected", "asserted", "existing", "retracted", "txs", "elapsedMs", "maintenanceMs"}`. `importFinish` returns `{"progress", "analyzed", "statisticsDue", "maintenanceError"}` (an error object or `null`); `importCancel` returns the progress. Both remove the session, and an unknown session is `InvalidArgument`.

### Text Recall

`textSearch` is a read like the others, so it takes a view and a budget, and returns ranked hits with their evidence ([[query#Text Recall]]).

Arguments are `text`, `mode` (`"all"`, `"any"`, `"phrase"`), `graphs` and `predicates` (lists of terms; a term that is not stored matches nothing), `limit` and `confidence` (a predicate term). Each hit is `{"eid", "s", "p", "o", "text", "lang", "score", "rank", "evidence": {"confidence", "confirmations", "authors", "tAdd", "addedAt"}}`, with an absent confidence as `null`.

The open option `textIndex: true` builds the index at open. `rebuildTextIndex` returns `{"values": n}` and `enableTextIndex` returns `{"built": bool}`. Errors are `TextIndexUnavailable` and `MissingCapability`; an unknown option is `InvalidArgument`. Node's `View.sparql` takes `{ provenance, queryOnly }` and returns `provenanceGaps`; Python's `View.sparql` takes `provenance` and `query_only` and returns `provenance_gaps`. Node exposes `View.textSearch`, `Database.rebuildTextIndex` and `enableTextIndex`; Python `View.text_search`, `Database.rebuild_text_index` and `enable_text_index`.

### Vector Recall

`vectorSearch` and `unembedded` are reads; `defineEmbeddingModel`, `dropEmbeddingModel` and `setEmbedding` are transaction ops ([[query#Vector Recall]]).

- `defineEmbeddingModel` takes `model` (an IRI string or term), `dimensions`, `metric` (default `"cosine"`) and `encoding` (default `"f32"`). `dropEmbeddingModel` takes `model` and returns `{"dropped": bool}`. `setEmbedding` takes `eid` (a number, `{"stmt": n}` or a `{"ref": …}`), `model` and `vector` (a list of numbers). `defineEmbeddingModel` and `setEmbedding` return `{"new": bool}`.
- `vectorSearch` takes `model`, `vector`, `limit`, `graphs`, `predicates`, `prefilter` and `confidence`, and returns `{"hits": [{"eid", "s", "p", "o", "similarity", "rank", "evidence"}], "candidates", "exact"}`. `unembedded` takes `model` and `limit` and returns eids.
- A model that was never stored is `InvalidQuery`, and a different vector for a stored pair is `EmbeddingConflict`. Node exposes `Tx.defineEmbeddingModel`, `Tx.dropEmbeddingModel`, `Tx.setEmbedding`, `View.vectorSearch` and `View.unembedded`. Python exposes `define_embedding_model`, `drop_embedding_model`, `set_embedding`, `vector_search` (returning `VectorResult`) and `unembedded`. MCP has the tools `define_embedding_model`, `drop_embedding_model`, `set_embedding` (hidden in read-only mode), `vector_search` and `unembedded`.

### Hybrid Recall

`recall` fuses text and vector recall in one read ([[query#Hybrid Recall]]).

Arguments are `text`, `mode`, `model`, `vector`, `limit`, `depth`, `expand`, `rrfK`, `prefilter`, and `graphs` and `predicates` for both channels. Each hit is `{"eid", "s", "p", "o", "score", "rank", "lexical", "similarity", "textRank", "vectorRank", "evidence", "via"}`. Node's `View.recall({...})`, Python's `View.recall(text, model=, vector=, ...)` and the MCP tool `recall` wrap it.

### Explain

`explainSparql` explains SPARQL query text without running it, so a caller can see whether a cyclic pattern took the native cyclic-join route ([[query#Physical Planning#LFTJ]]) and why not.

It returns `{"regions": [{"kind", "note", "aliases", "queryPlan"}], "sql", "shortCircuit", "queryPlan"}` from [[bindings/json/src/read.rs#explain_json]]. Kinds are `sql`, `nativePath`, `nativeLftj` and `native` (the whole native runner on redb, whose `queryPlan` lists its steps); notes are `none`, `cyclicLftjDisabled`, `lftjUnavailable`, `lftjUnsupportedShape`, `lftjBelowEstimate`, `lftjNative`, `pathForward` and `pathInverted`. An update is `Unsupported`.

The open options `lftj` (boolean) and `lftjMinRows` (non-negative integer) set `OpenOptions::planner.lftj`. Node exposes `Database.open(path, { lftj, lftjMinRows })` and `View.explainSparql(text)` with `Explain` and `ExplainRegion` types; Python `Database(path, lftj=, lftj_min_rows=)` and `View.explain_sparql(text)`, which returns the dictionary.

### Saved Answers

The saved-answer calls of [[query#Saved Answers]], in [[bindings/json/src/saved.rs#run]]: save a query, check events into marks once, refresh, read and delete.

`saveAnswer` takes `name`, `text`, `language` (`"sparql"` default, or `"cypher"`), `params`, `view` and `budget`; `refreshAnswer` takes `name` and `budget`; `savedAnswer` and `deleteSavedAnswer` take `name`. An answer is `{"name", "language", "text", "params", "view", "vocab", "prefixes", "result", "dependencies", "coverage", "checkpoint", "cursor", "evaluatedAt", "revision", "status", "invalidation", "error"}`, where `result` has the shape of a live `sparql` or `cypher` call. `checkSavedAnswers` returns the new invalidations `{"name", "status", "cause", "t", "event"}`, and an unknown name on refresh is `SavedAnswerNotFound`.

Node exposes `Database.saveAnswer(name, {text, language, params, view}, budget)`, `savedAnswer`, `savedAnswers`, `checkSavedAnswers`, `refreshAnswer` and `deleteSavedAnswer`; Python `Database.save_answer(name, text, language=, params=, view=, budget=)`, `saved_answer`, `saved_answers`, `check_saved_answers`, `refresh_answer` and `delete_saved_answer`, returning `SavedAnswer` and `Invalidation` dataclasses.

### Conflict Review

The read `conflicts` ([[query#Conflict Inspection]]) and the dry run `previewBundle` ([[data-model#Fact Bundles#Import Preview]]), so a wrapper can show disagreement and preview an import before writing.

`conflicts` takes `view`, `budget`, `s`, `p` (terms; one that is not stored matches nothing), `limit`, and the layer predicates `confidence` and `source`. Each entry is `{"s", "p", "declaredMany", "overlaps": [{"validFrom", "validTo"}], "values": [{"o", "statements": [{"eid", "validFrom", "validTo", "tAdd", "addedAt", "confidence", "confirmedBy", "authors", "sources", "sourceLayer"}]}]}` with `null` for an unbounded bound or an absent confidence ([[bindings/json/src/read.rs#conflicts]]).

`previewBundle` takes `bundle` and `budget` and returns `{"wouldCommit", "failure", "root", "statements", "report", "burned": {"statements", "nodes", "blankNodes", "terms"}, "scope": {"basis", "t", "instant", "reserved": false}}` ([[bindings/json/src/tx.rs#preview_bundle]]); `failure` is the schema error object, and then `root`, `statements` and `report` are `null`. Applying is the `importBundle` op of `transact`. Node exposes `View.conflicts(opts)` and `Database.previewBundle(bundle, budget)`; Python `View.conflicts(s=, p=, limit=, confidence=, source=)` and `Database.preview_bundle(bundle, budget=)`, returning `Conflict` and `BundlePreview` dataclasses.

Signed bundles ([[data-model#Fact Bundles#Bundle Formats]], bridge feature `signing`, [[bindings/json/src/signing.rs]]): the reads `signBundle` (`bundle`, `secretKey` as 32 base64url bytes, `signedAt`) and `verifyBundle` (`signed`, `trustedKeys`; a bad signature is reported in `error`, not thrown), and the fields `signed`, `trustedKeys`, `requireSignature` and `confirmExisting` on the `importBundle` op and `previewBundle` (whose result then has `signer`). The policy is checked before the transaction opens. Without the feature they fail with `Unsupported`; Node, Python and the MCP server build with it.

### Checkpoints

The checkpoint calls of [[time-model#Checkpoints]], in [[bindings/json/src/checkpoint.rs]]. A moment (`ref`, `from`, `to`, `target`, `at`) is a transaction number, `"now"` or a tag name.

The reads are `tags` (`view`), returning `{"tags": [{"name", "t", "taggedIn", "eid"}]}`; `resolve` (`ref`), returning `{"t"}`; `diff` (`from`, `to` default `"now"`, `byContent`, `includeTransient`, `includeBookkeeping`, `limit`, `budget`), returning `{"from", "to", "added", "removed", "superseded": [{"removed", "added"}], "transient", "complete"}`; and `previewRevert` (`target`, `tagBefore`), returning `{"wouldCommit", "report", "failure"}`. Diff entries have the shape of a `triples` row.

The transaction ops are `tag` (`name`, `at`) → `{"eid"}`, `untag` (`name`) → `{"t"}`, and `revertTo` (`target`, `tagBefore`), which returns `{"t", "target", "retracted", "restored": [{"from", "to"}], "erased"}`. An `asOf` view also accepts `tag`. The error codes are `TagExists`, `TagNotFound`, `InvalidTag` and `InvalidTx`.

The wrappers:

- **Node:** `Database.tags`, `resolve`, `diff(from, to?, opts)` and `previewRevert`; `Tx.tag`, `untag` and `revertTo`; `asOf({tag})`.
- **Python:** `Database.tags`, `resolve`, `diff(from_, to, by_content=, …)` and `preview_revert`; `TxBuilder.tag`, `untag` and `revert_to`; `as_of(tag=)`.

### N3 Reasoning

The N3 calls of [[reasoning]] behind the bridge feature `n3`, in [[bindings/json/src/n3.rs]]; without the feature they fail with `Unsupported`. Node, Python, wasm, the MCP server and the CLI build with it.

`reason` is a read: `view`, `budget`, exactly one of `rules` (N3 text) and `ruleSet` (a term; a plain string is an IRI), `scope` (`"all"`, `{"graphs": [terms]}` or `{"seeds": {"nodes": [terms], "hops": n}}`), `window` (`{"from", "to"}`), `time` (`"pointwise"` or `"atemporal"`), `maxSegments`, `proofN3` and `limits` (`maxIterations`, `maxMatchSteps`, `maxBackwardDepth`, `maxTermBytes`). It returns `{"conclusions", "t", "now", "loaded", "pruned", "segments", "status": "complete" | "incomplete", "limits", "errors", "contradiction", "ruleSet", "ruleSetStatement", "proofN3"}`. A conclusion is `{"s", "p", "o", "validFrom", "validTo", "proof": {"ruleSet", "rule", "premises": [{"eid"} | {"conclusion": i}]}}`; its terms are bridge terms, or `{"blank"}`, `{"list"}` and `{"formula"}` for what the store has no value for.

`ruleSetInfo` (`ruleSet`) returns `{"ruleSet", "statement", "text", "rules", "monotonicity": {"kind", "rule", "builtin"}, "predicates", "variablePredicate"}`. The transaction op `storeRules` (`ruleSet`, `n3`) returns `{"eid"}` and may be named with `as`. `materialize` (`ruleSet`, `scope`, `window`, `maxSegments`, `limits`, `requireComplete`, `dryRun`, `budget`) returns `{"ruleSet", "rulesStatement", "reasonedAt", "report", "derived", "existing", "widened": [{"old", "new"}], "skolems", "staleSupport", "unstorable", "status", "limits", "dryRun"}`. The error codes are `N3Parse`, `UnknownRuleSet`, `N3NotMaterializable`, `N3Contradiction` and `N3Incomplete`.

Node exposes `View.reason(opts)`, `View.ruleSetInfo(ruleSet)`, `Database.reason`, `Database.ruleSetInfo`, `Database.materialize(ruleSet, opts)` and `Tx.storeRules(ruleSet, n3)`; Python `View.reason(rules, rule_set=, scope=, window=, time=, max_segments=, proof_n3=, limits=)`, `rule_set_info`, the same on `Database` plus `materialize(rule_set, …, require_complete=, dry_run=)`, and `TxBuilder.store_rules(rule_set, n3)`, returning the bridge's dicts with decoded terms.

### Datalog

The Datalog calls of [[datalog]] behind the bridge feature `datalog`, in [[bindings/json/src/datalog.rs]]; without the feature they fail with `Unsupported`. Node, Python, wasm, the MCP server and the CLI build with it.

A call names its program with exactly one of `program` (Datalog text) and `stored` (a program node; a plain string is an IRI). The read `datalog` takes `goal` (a body, with or without `?-`) and the options `view`, `budget`, `scope` (as for `reason`), `window`, `time` (`"pointwise"` or `"atemporal"`), `limits` (`maxIterations`, `maxFacts`, `maxFragments`, `maxNewValues`), `demand` (default true), `proof`, `access` (`"auto"`, `"probe"`, `"load"`), `parallelThreshold` and `requireComplete`. It returns `{"columns", "rows": [{"values", "valid": [{"from", "to"}], "proof"?}], "facts", "t", "now", "strata", "derived", "predicates", "pruned", "demand", "status", "limits", "program", "programStatement"}`; a term is a bridge term or `{"invented": n}`, and a proof is `{"rule", "premises": [{"eid"} | {"fact": i}]}`.

`datalogReason` (with `includeRelations`) returns `{"conclusions": [{"s", "p", "o", "validFrom", "validTo", "proof"}], "relations", "facts", ...}`; `programInfo` returns `{"program", "statement", "text", "rules", "goals", "constraints": [{"name", "severity"}], "strata": [{"relations", "recursive", "monotonic"}], "predicates", "variablePredicate", "metricRecursion", "inventionRecursion"}`; `explainDatalog` returns `{"plan", "result"}`, the plan ending with `time: evaluation <ms> ms` and `time: results <ms> ms`; `check` (with `only`, constraint names) returns `{"violated": [{"name", "severity", "violations": [{"bindings": {var: term}, "eids", "valid"}]}], "checked", "t", "now", "status", "limits"}`. The transaction op `storeProgram` (`program`, `text`) returns `{"eid"}` and may be named with `as`; `enforce` (`program`, `on`, default true) writes or retracts `(program dl:enforced true)` and returns `{"eid"}` (`null` when turned off). Transaction reports carry `constraintChecks`, `seedRows` and `constraintViolations` (`[{"program", "constraint", "severity", "bindings", "eids", "valid"}]`), transaction options accept `constraintBudget` (`{"timeoutMs", "maxSeedRows"}`), and a `ConstraintViolated` error object adds `program`, `constraint` and `violations`. The error codes are `DatalogParse`, `DatalogUnsafe`, `DatalogUnstratifiable`, `DatalogReserved`, `DatalogNotHorn`, `DatalogUnboundedRecursion`, `DatalogUnboundedInvention`, `DatalogTemporalOperatorInAtemporal`, `DatalogDuplicateConstraint`, `DatalogIncomplete`, `UnknownProgram`, `RuleLanguageConflict`, `ConstraintViolated`, `ConstraintNotEnforceable` and `ConstraintBudgetExceeded`.

The database op `materializeProgram` (`stored`, `scope`, `window`, `limits`, `requireComplete`, `dryRun`, `budget`) returns `{"program", "programStatement", "reasonedAt", "report", "derived", "existing", "widened": [{"old", "new"}], "reconciled", "skolems", "staleSupport", "unstorable", "needsRerunAfterWrites", "status", "limits", "dryRun"}`.

Node exposes `View.datalog(opts)`, `datalogReason`, `programInfo`, `explainDatalog`, `check`, the same on `Database`, and `Tx.storeProgram(program, text)`; Python `View.datalog(goal, program, stored=, scope=, window=, time=, limits=, demand=, proof=, access=, parallel_threshold=, require_complete=)`, `datalog_reason`, `program_info`, `explain_datalog`, `check(only=)`, the same on `Database`, and `TxBuilder.store_program(program, text)`.

### ELPI

The ELPI calls of [[elpi]] behind the bridge feature `elpi`, in [[bindings/json/src/elpi.rs]]; without the feature they fail with `Unsupported`. Only the CLI and the MCP server build with it so far ([[elpi#Native Library Distribution]]).

A call names its program with exactly one of `program` (ELPI text) and `stored` (a program node). The read `elpi` takes `goal` and the options `validAt`, `fuel`, `limit` and `maxRows`, and returns `{"rows": [{var: term}], "exhausted", "fuelUsed", "rowsRead"}`; a term no value holds is `{"elpi": "<printed>"}`. `elpiCheck` returns `{"violations": [{"severity", "name", "message", "eids", "valid"}]}`, `elpiConclude` `{"conclusions": [{"s", "p", "o", "support", "validFrom", "validTo"}], "nonMonotonic"}`, and `elpiProgramInfo` (`program`) `{"program", "statement", "text", "includes": [{"program", "statement"}], "nonMonotonic", "enforced"}`. The transaction ops `storeElpiProgram` (`program`, `text`) and `enforceElpi` (`program`, `on`) return `{"eid"}`. The database op `materializeElpi` (`stored`, `fuel`, `dryRun`, `budget`) returns `{"program", "programStatement", "reasonedAt", "commit", "derived", "existing", "widened", "reconciled", "staleSupport", "needsRerunAfterWrites", "dryRun"}`. The error codes are `ElpiProgram`, `ElpiRun`, `ElpiOutOfFuel` and `ProgramCycle`.

### Views

A view selects both clocks and is the same object for every read: `{"kind": "now" | "asOf" | "history", "tx", "instant", "validAt"}`.

`asOf` takes exactly one of `tx` (a transaction number) or `instant` (epoch milliseconds or an RFC 3339 string), and `validAt` may accompany any kind. Valid-time filtering is off unless `validAt` is given, as everywhere else. See [[query#Temporal Syntax]] and [[time-model]].

### Terms

A term is a JSON value: a string is a plain string, a number is an integer or a double, a boolean is a boolean, and an object with one key of `iri`, `node`, `bnode`, `stmt`, `tx`, `$int`, or `lex` with `datatype` or `lang` covers everything else.

What JSON cannot hold exactly comes back as `{"lex", "datatype"}`: integers beyond 2^53 use `{"$int"}`, and whole doubles, dates, date-times and decimals keep their canonical lexical form. So a value read from a result can be written back unchanged. The conversion is [[bindings/json/src/value.rs#value_to_json]] and its inverse `value_from_json`. Cypher results use the core's own `CypherValue::to_json`.

### Volatile Values And Leases

The volatile and lease calls of [[storage#Volatile Table]] and [[storage#Leases]], with op names that follow the Rust methods. Instants are epoch milliseconds or RFC 3339 text and are required: the bridge reads no clock.

The transaction ops are `setVolatile` (`s`, `key`, `value`) and `clearVolatile` (`s`, `key`), both → `null`; `claimLease` (`s`, `key`, `holder`, `at`, `until`, `require`) → `{"granted", "lease": {"holder", "claimedAt", "expiresAt"}}`; `releaseLease` (`s`, `key`, `holder`) → `{"released"}`; and `pruneLeases` (`at`) → `{"pruned"}`. Volatile values are not interned as triples. The reads are `lease` (`s`, `key`, `at`) → a lease or `null`, and `leases` (`at`) → `{"leases": [{"s", "key", "holder", "claimedAt", "expiresAt"}]}`, both in a now view only. They are in [[bindings/json/src/tx.rs#volatile_op]] and [[bindings/json/src/tx.rs#claim_lease]].

`require: true` turns a held claim into the error `LeaseHeld` with `holder`, `claimedAt` and `expiresAt`, so the whole op list rolls back: claim and work commit together or not at all.

The wrappers:

- **Node:** `Tx.setVolatile`, `clearVolatile`, `claimLease(s, key, holder, at, until, {require})`, `releaseLease` and `pruneLeases`; `View.lease` and `leases`; `Database.claimLease` for a claim on its own.
- **Python:** `TxBuilder.set_volatile`, `clear_volatile`, `claim_lease(…, require=)`, `release_lease` and `prune_leases`; `View.lease` and `leases`; `Database.claim_lease`.
- `Database.claimLease` / `claim_lease` always claim with `require` and turn `LeaseHeld` back into `granted: false`, so a held claim commits no transaction. `TiramemsuError` carries `holder`, `claimedAt` / `claimed_at` and `expiresAt` / `expires_at`.

### Errors

Every failure has a code: the name of the core `Error` variant (`Parse`, `NotLive`, `UniqueViolation`, `DeadlineExceeded`, `Cancelled`, `PoolTimeout`, `ResultLimitExceeded`, ...), or `InvalidArgument` when the bridge rejected the call itself.

A malformed op, an unknown operation, or a term of the wrong shape is `InvalidArgument`, and inside a transaction it fails the whole transaction, so nothing is committed. Codes are [[bindings/json/src/lib.rs#BindError]]`::code`.

## Node.js

`@tiramemsu/node` is a napi-rs addon plus a typed TypeScript wrapper, in `bindings/node`, built with `scripts/build-native.mjs` into `tiramemsu.<platform>-<arch>.node` and tested with vitest.

The native class is `Native(path, options)` with `call(op, args)`. The wrapper (`lib/index.ts`) adds `Database`, `View`, `Tx`, `Ref`, term helpers and `TiramemsuError`. It is synchronous, like the Rust API.

Every bridge operation has a wrapper method: `sparql(text, { provenance })`, `path` with `graphs` and `timeRespecting` (rows carry `arrival`), `dependents`, `bundle`, and `Tx.importBundle`.

Temporal paths: `sparql(text, { params, pathCompleteness })`, `cypher(text, params, { pathCompleteness })`, `PathOptions.capped` and `View.pathReport(start, expr, opts)` returning `{ rows, completeness }` with the typed `PathCompleteness`.

Bulk import: `Database.bulkImport()` returns a `BulkImport` with `chunk(fn | ops, options)`, `progress()`, `finish()` and `cancel()`, and `info()` reports `importActive` and `statisticsDue`.

Budgets: `View.withBudget({ timeoutMs, readerTimeoutMs, maxRows, maxBytes, cancelKey })`, a `budget` member in the options of `transact` and `cypherWrite`, `Database.cancel(key)`, and the open option `readerTimeoutMs`. Because the API is synchronous, `cancel` from the same thread only affects a call that starts later.

Text recall: the open option `textIndex`, `View.textSearch(text, { mode, graphs, predicates, limit, confidence })` returning typed `TextHit`s, `Database.rebuildTextIndex()` and `Database.enableTextIndex()`.

The package carries one addon per platform, and the loader names the platform when none matches. A `Date` is written as an `xsd:dateTime` literal and an `xsd:dateTime` is read back as a `Date`. Releases are built by `.github/workflows/npm-publish.yml`; see `docs/node-publishing.md`.

## Python

The `tiramemsu` package is a PyO3 module (`tiramemsu._native`, stable ABI) plus a typed Python wrapper, in `bindings/python`, built with maturin and checked with pytest and `mypy --strict`.

Every bridge operation has a wrapper method, as in Node.js: `sparql(text, provenance=)`, `path(graphs=, time_respecting=)`, `dependents`, `bundle`, and `TxBuilder.import_bundle`, whose result is in `Report.results`.

Temporal paths: `sparql(text, params=, path_completeness=)`, `cypher(text, params, path_completeness=)`, `path(capped=)` and `View.path_report(...)` returning a `PathReport(rows, completeness)` with the frozen dataclass `PathCompleteness(kind, max_hops, complete)`.

Bulk import: `Database.bulk_import()` returns a `BulkImport` context manager (finish on clean exit, cancel on an exception) with `chunk()` in both `transact` forms, `progress()`, `finish()` and `cancel()`, and the dataclasses `ImportProgress` and `ImportSummary`.

Budgets: the frozen dataclass `QueryBudget(timeout_ms=, reader_timeout_ms=, max_rows=, max_bytes=, cancel_key=)`, `View.with_budget`, `budget=` on `transact` (both forms) and `cypher_write`, `Database(reader_timeout_ms=)`, and `Database.cancel(key)`, which works from another thread because the GIL is released during calls.

Text recall: `Database(text_index=True)`, `View.text_search(text, mode=, graphs=, predicates=, limit=, confidence=)` returning frozen `TextHit` dataclasses with a `TextEvidence`, `Database.rebuild_text_index()` and `Database.enable_text_index()`.

`Database.transact` is both a context manager, which records ops and submits them when the block exits cleanly, and a function of a list of op dicts. The GIL is released during each call, so threads can query one `Database` in parallel.

A `datetime` is written as an `xsd:dateTime` literal (a naive one is taken as UTC) and a `date` as `xsd:date`, and both are read back as the same Python types. `supersede` tells an omitted bound from `None`, which clears it. Wheels and the sdist are built by `.github/workflows/python-wheels.yml`; see `docs/python-publishing.md`.

## Vercel AI SDK

`@tiramemsu/ai-sdk` (`integrations/ai-sdk/`) is a TypeScript package over `@tiramemsu/node`: AI SDK tools, the same operations as direct calls, and an opt-in middleware. It adds nothing to the core, the bridge or the binding.

[[integrations/ai-sdk/src/memory.ts#TiramemsuMemory]] maps `remember` to `assert` with `onExisting` confirmation, layers and graph membership; `correct_memory` to `supersede`; `forget_memory` to `retract`, each with `sys:reason`; and `recall_memory` to `View.recall` over the scope's graphs. `ai` 7 is a peer dependency. Its tests (vitest, a real file, AI SDK mock models) run in the CI `node` job, and the release workflow stages it after `@tiramemsu/node`, pinned to the same version. The decisions are in [[ai-sdk]].

## Framework Memory

`tiramemsu-memory` (`integrations/memory/`) is a pure-Python package over `tiramemsu` with the extras `crewai` and `llamaindex`. It adds nothing to the core, the bridge or the binding.

[[integrations/memory/src/tiramemsu_memory/records.py#RecordStore]] is the shared encoding: a record is a node with one statement per field, each a member of its scope's graph. Removal is a retraction with `sys:reason` and `sys:author`, and a change is a supersede. [[integrations/memory/src/tiramemsu_memory/crewai.py#TiramemsuStorage]] implements CrewAI's `StorageBackend`. [[integrations/memory/src/tiramemsu_memory/llamaindex.py#TiramemsuChatStore]] and [[integrations/memory/src/tiramemsu_memory/llamaindex.py#TiramemsuMemoryBlock]] are LlamaIndex's chat store and a long-term memory block. Its tests run real CrewAI and LlamaIndex objects in the CI `python` job; a weekly workflow tests the newest frameworks, and `tiramemsu-memory.yml` publishes it on its own tag. The decisions are in [[integrations]].

## Ingest Companion

`tiramemsu-ingest` (`integrations/ingest/`) is a pure-Python companion over `tiramemsu` that turns conversations and documents into memory writes with a model the caller passes as a function. It depends on no model provider package.

[[integrations/ingest/src/tiramemsu_ingest/ingest.py#ingest]] extracts candidate facts per chunk, validates them ([[integrations/ingest/src/tiramemsu_ingest/model.py#validate]]), resolves names against labels ([[integrations/ingest/src/tiramemsu_ingest/resolve.py#Resolver]]) and plans each fact by rule. [[integrations/ingest/src/tiramemsu_ingest/plan.py#IngestPlan]] holds the items, the bridge ops and their dry-run preview; conflicts wait for the caller, `apply()` writes one transaction or raises `StalePlan`, and `apply(into_fork=)` writes into a fork for review. Run records replay through `RecordedModel`. Tests use a scripted model with sockets disabled in the CI `python` job, and `tiramemsu-ingest.yml` publishes it on its own tag. The decisions are in [[ingest]].

## LangGraph

`tiramemsu-langgraph` (`integrations/langgraph/`) is a pure-Python package over `tiramemsu`: a LangGraph store and checkpointer on one file. It adds nothing to the core, the bridge or the binding.

[[integrations/langgraph/src/tiramemsu_langgraph/store.py#TiramemsuStore]] maps a namespace to a named graph, a put to the diff of its fields (supersede, retract, assert), a delete to `retract_matching` with `sys:reason`, and a search with a query to `View.recall` over index statements. [[integrations/langgraph/src/tiramemsu_langgraph/saver.py#TiramemsuSaver]] keeps checkpoints, channel values and pending writes as statements, one transaction per `put`, and reads the store as of a checkpoint's transaction. It passes LangGraph's checkpointer conformance suite. Its pytest suite (real files, LangGraph graphs, the conformance suite and the README's examples) runs in the CI `python` job, and `python-wheels.yml` publishes it after `tiramemsu`. The decisions are in [[langgraph]].

## WebAssembly

`tiramemsu-wasm` (`bindings/wasm`) serves the JSON bridge from a Web Worker on the `tm-wasm` host ([[architecture#WebAssembly Host]]); it is built with wasm-bindgen and not published.

The JavaScript surface is the class `Database` (`await Database.open(config)`, `call(op, args)`, `capabilities()`, `exportFile()`, `close()`) and the functions `importFile(config, bytes)` and `runtimeInfo()`. The configuration is `{"storage": "memory" | "opfs", "path", "journal": "rollback" | "wal", "queryEngine", "opfs", "options"}`; `journal` is required and `wal` fails at open on both browser VFSes.

Operations and errors are those of the Node.js `call`: results are JSON text, and failures throw `Error("tiramemsu:{code,message}")`. `budget` arguments, the bulk import operations and `cancel` are refused with `Unsupported`, since the target has no `Instant` and a worker runs one call at a time. `Database::open_options` and `Database::from_db` in the bridge let the binding open the `Db` on its own host.

## Test Strategy

Each binding runs the same story as the time-travel article against a real file, so the two packages and the article cannot drift apart.

The story is: Alice at Acme from 2020, corrected to end in 2024, then at Globex from March 2024, queried as of a transaction, valid at a date, both, and as history. Rust tests of the bridge itself are in `bindings/json/tests/bridge.rs`, and they are the reference the wrapper tests are written against.

The quick-start templates and hero demos are a second layer of tests over both packages: CI runs each one in a fresh directory against the packages built from the commit and compares its output with its `expected.txt` ([[templates#CI Against The Workspace]]). A binding change that alters a template's output fails there before a user meets it.
