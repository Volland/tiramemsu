# Design: Vercel AI SDK memory provider

## Context

`@tiramemsu/node` (`bindings/node/lib/index.ts`) is synchronous: `Database.transact(fn)` records ops on a `Tx` and commits them in one native call, and `View.recall(opts)` returns `RecallHit`s with `HitEvidence` (`confidence`, `confirmations`, `authors`, `tAdd`, `addedAt`). The ops this package needs all exist: `assert` with `onExisting: "confirm"`, `supersede`, `retract`, `meta`, `addToGraph`, `defineEmbeddingModel`, `setEmbedding`, plus `Database.fork`, `mergeBackIfClean` and `requestMergeBack`. Text recall matches only string objects ([[query#Text Recall]]), and supersede copies layers but no vector ([[query#Vector Recall#Embeddings And Models]]).

The AI SDK has no shared memory interface. Its memory page (ai-sdk.dev/docs/agents/memory) lists three shapes: tool bundles (Supermemory `supermemoryTools`, Hindsight `createHindsightTools`, Membase, Upstash `createMemoryTools`), model wrappers (Mem0 `createMem0`, Letta `lettaCloud()`, Redis `memory.model()`), and middleware (Zep `createZepMiddleware`, help.getzep.com/vercel-ai-memory, which injects a system message on new user turns). Tools are `tool({ description, inputSchema, execute })` with `execute(input, { toolCallId, messages, abortSignal, context })` (ai-sdk.dev/docs/reference/ai-sdk-core/tool). Middleware is `LanguageModelV4Middleware` with `specificationVersion: "v4"` and `transformParams`, applied with `wrapLanguageModel` (ai-sdk.dev/v7/docs/ai-sdk-core/middleware; `ai@7.0.40`). Embeddings come from `embed`/`embedMany` with an `EmbeddingModel` or a model string (ai-sdk.dev/docs/reference/ai-sdk-core/embed).

## Goals / Non-Goals

**Goals:**
- One package that fits all three shapes: tools first, direct calls, and an opt-in middleware.
- Every operation maps onto one store operation a reader of [[time-model]] would expect; nothing is emulated by deleting.

**Non-Goals:**
- Extracting facts from conversation turns; persisting raw turns.
- A Mem0-style model wrapper that writes memories on its own.
- Running in the browser over `tiramemsu-wasm`.

## Decisions

All decisions are proposed; none is agreed yet.

### A1. Tools first, middleware optional, no model wrapper

`memory.tools(scope)` returns `recall_memory`, `remember`, `correct_memory` and `forget_memory`. `memory.middleware(scope)` returns a read-only middleware. There is no wrapper that writes on its own.

- motivated_by:: [[constraints#Never Forget]] {weight: secondary, note: "every write is an explicit, attributable call"}

Rejected: a model wrapper that stores every turn (Mem0, Redis). It needs extraction, which is `tiramemsu-ingest`, and it hides writes from the application. Rejected: middleware on by default. Zep's own docs warn that system-message injection gives stored content instruction priority; that is a poisoning path and must be the application's choice.

### A2. Facts and notes, with names mapped to IRIs

`remember` takes either a fact `{ subject, predicate, object }`, where `object` is a string, number, boolean or `{ entity: name }`, or a note `{ text }`. Names become IRIs under a configured base (default `urn:tiramemsu:ai:`) by one percent-encoding rule. A note is `(scope subject, v:note, text)`.

Rejected: free text only (Supermemory, Upstash). It discards the structure that conflicts, supersede and reasoning work on. Rejected: raw IRIs in tool input. Models produce names, and a bad IRI would be an error the model cannot fix.

### A3. A text layer carries the searchable string and the vector

A fact whose object is not a string gets a `v:text` layer: `(eid v:text "alice worksAt acme")`. The vector is stored on the statement that carries the string (the note itself, or the `v:text` layer), so the text and vector channels hit the same eid and fuse. The package reports the fact the layer is about. On `correct_memory`, the package retracts the replayed `v:text` layer of the new statement and writes a fresh one with a fresh vector in the same transaction.

- motivated_by:: [[query#Hybrid Recall]] {weight: primary, note: "fusion is by eid"}

Rejected: the vector on the fact and text from entity labels. The channels then hit different eids, so fusion never combines them. Rejected: string objects only. `worksAt acme` as a string loses the entity.

### A4. Embeddings computed before the transaction

`embedding` is `{ model: EmbeddingModel | string, iri, dimensions }` (the package calls `embedMany`) or `{ embed: (texts) => Promise<number[][]>, iri, dimensions }`. The package defines the model once with `defineEmbeddingModel`, computes vectors for the strings it will write, then commits the assert and `setEmbedding` in one `transact`. `memory.embedBacklog()` fills vectors for `unembedded` statements.

- motivated_by:: [[constraints#Single Writer]] {weight: primary, note: "an awaited model call inside a transaction would hold the writer"}

The store still never calls a model; the application's process does, through the package. Rejected: embedding after commit. A crash between the two leaves a memory recall cannot find by meaning, and the backlog job would be required, not optional.

### A5. Authority from configuration, evidence from the store

`createTiramemsuMemory({ author, source })` and the scope fix `sys:author` and `sys:source` on every transaction (`tx.meta`). Tool input may give `confidence` and a `source` note, written as statement layers (`v:confidence`, `v:source`), which recall reports as evidence and conflicts list as `sourceLayer`. Tool schemas reject unknown keys, so a model cannot pass `author`.

- motivated_by:: [[recipes#Provenance From Transaction Metadata]] {weight: primary}

Rejected: model-supplied author. A poisoned prompt could then write as a trusted author, which the 0.17 trust filters would read as authority.

### A6. Forget is a retraction with a required reason

`forget_memory({ id, reason })` is `retract` plus `tx.meta(sys:reason, reason)`; `correct_memory` is `supersede` plus the same reason. The description of `forget_memory` says the memory stays in history. Erasure (`eraseSubject`) is a direct call the application makes, not a tool.

- motivated_by:: [[constraints#Never Forget]] {weight: primary, since: "0.16"}
- motivated_by:: [[time-model#Erasure]] {weight: secondary, note: "erasure is an application decision with its own key setup"}

Rejected: a `delete` that calls `eraseSubject`. Erasure destroys a key for a whole data subject, needs `sys:sensitive` predicates set up in advance, and is not undoable; a model should not trigger it.

### A7. Scopes are named graphs, ids are checked against the scope

A user scope is graph `<base>user/<userId>`; a thread scope is `<base>user/<userId>/thread/<threadId>`. A memory written with a thread is a member of the thread graph only. Recall with a thread reads the user graph and that thread graph; recall with `scope: "user"` reads the user graph and every thread graph under it (from `View.graphs()`). `correct_memory` and `forget_memory` check that the id is a member of a scope graph before writing.

- motivated_by:: [[data-model#Named Graphs]] {weight: primary}

Rejected: one file per user as the default. It is the right answer for isolation, and the package supports it by taking a `Database` per request, but it makes the common demo heavier. The README says graphs are not access control.

### A8. Thread branches over forks, merged by the parent's policy

With `branches: { dir, policy }`, the first write in a thread forks the file into `dir` with label `thread-<id>` and keeps the handle; `memory.closeThread(threadId)` calls `mergeBackIfClean` and, when it refuses, `requestMergeBack` with a note, and returns the report.

- motivated_by:: [[branching#Merge-Back Is Policy-Gated]] {weight: primary}

Rejected: forks for every thread by default. A fork is a file copy (a clone where the filesystem allows), and most chat threads never need isolation.

## Constraints

- [[constraints#Never Forget]] constrains `correct_memory`, `forget_memory` and every direct call: no delete, no rewrite.
- [[constraints#Grounded Memory]]: forgetting a fact retracts its layers (`v:text`, `v:confidence`, `v:source`) and anything derived from it in the same transaction.
- [[constraints#Single Writer]] constrains A4.
- The store never calls a model ([[query#Vector Recall#Embeddings And Models]]); the package may, in the application's process.
- AI SDK 7 interfaces as cited in Context; a later major may change `LanguageModelV4Middleware`.

## Risks / Trade-offs

- [The model writes poisoned facts] → authority from configuration (A5), middleware off by default (A1), every write attributable and reversible by retraction or revert.
- [Sync native calls block the event loop] → calls are short; the README says to use a worker for large recalls. The package does not hide sync calls behind fake async.
- [Thread branches leave forks behind] → forks carry `expiresInMs`; the README documents `discardFork`.
- [AI SDK peer major moves] → peer range `^7`; the middleware is a separate entry point so a v8 change does not break tools.

## Migration Plan

New package; nothing to migrate. Published with the 0.16 release from the same workflow as `@tiramemsu/node`.

## Open questions

1. Directory: `integrations/ai-sdk/` (proposed) or `bindings/ai-sdk/`? It is not a binding of the Rust API.
2. Package name: `@tiramemsu/ai-sdk` (proposed) or `@tiramemsu/vercel-ai-provider`, which matches Mem0's naming.
3. Tool names: `recall_memory`, `remember`, `correct_memory`, `forget_memory` (proposed), or a `tiramemsu_` prefix to avoid clashes with other memory tools.
4. Should `forget_memory` be in the default tool set, or added only when the application asks for it?
5. Text layer (A3): accept the extra `v:text` statement per fact, or index IRI local names in the text index (a core change, out of the "core unchanged" rule)?
6. Should the middleware also offer a `persist` mode that writes raw turns as notes for later ingest, or is that only `tiramemsu-ingest`?
7. Should a `memory_conflicts` read tool (over `View.conflicts`) ship in this change?
8. Default IRI base: `urn:tiramemsu:ai:` or an application-chosen base with no default?
