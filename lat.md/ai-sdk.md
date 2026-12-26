---
type: Decision
openspec: [ai-sdk-memory]
---
# AI SDK Memory

Decisions A1–A11 of the OpenSpec change `add-vercel-ai-memory-provider` (2026-12-26): the npm package `@tiramemsu/ai-sdk` in `integrations/ai-sdk/`, which gives Vercel AI SDK agents a tiramemsu memory.

The change applied the design's proposed answers: directory `integrations/ai-sdk/`, package name `@tiramemsu/ai-sdk`, unprefixed tool names, `forget_memory` in the default tool set, a `v:text` layer per non-string fact, no persist mode, no conflicts tool in this change, and the IRI base `urn:tiramemsu:ai:`. A9–A11 were decided while implementing. The package is described in [[bindings#Vercel AI SDK]].

## Tools First Middleware Optional

A1: `memory.tools(scope)` returns `recall_memory`, `remember`, `correct_memory` and `forget_memory`; `memory.middleware(scope)` is read-only and runs only where the application wraps a model. There is no model wrapper that writes on its own.

- motivated_by:: [[constraints#Never Forget]] {weight: secondary, note: "every write is an explicit, attributable call"}
- changed_by:: [[changes#Add Vercel AI SDK Memory Provider]] {date: 2026-12-26}

Rejected: a model wrapper that stores every turn, which needs extraction (`tiramemsu-ingest`) and hides writes, and middleware on by default, which hands stored text to every prompt.

## Names Map To IRIs

A2: `remember` takes a fact `{ subject, predicate, object }`, the object a string, number, boolean or `{ entity }`, or a note `{ text }` about the scope's user. Names become IRIs under the base by one percent-encoding rule.

- motivated_by:: [[data-model#Named Graphs]] {weight: secondary, note: "user and thread graphs use the same encoding"}
- changed_by:: [[changes#Add Vercel AI SDK Memory Provider]] {date: 2026-12-26}

Every UTF-8 byte outside `A-Z a-z 0-9 . _ ~ -` becomes `%XX`, so the mapping is injective and `/` in a name never reaches the IRI's path. Rejected: free text only, which discards the structure conflicts and supersede work on, and raw IRIs in tool input.

## A Text Layer Carries The Words And The Vector

A3: a fact whose object is not a string gets a `(fact, v:text, "alice worksAt acme")` layer, a member of the scope graph, carrying the vector, so both recall channels hit one statement; recall reports the fact.

- motivated_by:: [[query#Hybrid Recall]] {weight: primary, note: "fusion is by eid"}
- changed_by:: [[changes#Add Vercel AI SDK Memory Provider]] {date: 2026-12-26}

A correction retracts the replayed text layer with `retractMatching` on the new statement's `Ref` in the same transaction (checked to work) and writes fresh words and a fresh vector. Rejected: indexing IRI local names, a core change.

## Embeddings Before The Transaction

A4: the application gives an AI SDK embedding model (through `embedMany`) or a function; the package computes vectors, then commits the statement and `setEmbedding` in one transaction. `embedBacklog()` fills memories written before an embedder.

- motivated_by:: [[constraints#Single Writer]] {weight: primary, note: "an awaited model call inside a transaction would hold the writer"}
- motivated_by:: [[query#Vector Recall#Embeddings And Models]] {weight: primary, note: "the store never calls a model"}
- changed_by:: [[changes#Add Vercel AI SDK Memory Provider]] {date: 2026-12-26}

A wrong-length vector fails the whole transaction with `InvalidQuery`. Rejected: embedding after commit, which can leave a memory recall cannot find by meaning.

## Authority From Configuration Evidence From The Store

A5: `sys:author` and `sys:source` of every transaction come from the options or the scope; tool input is checked against its schema's keys, so a model naming an `author` is refused. Confidence and the model's source note are layers.

- motivated_by:: [[recipes#Provenance From Transaction Metadata]] {weight: primary}
- changed_by:: [[changes#Add Vercel AI SDK Memory Provider]] {date: 2026-12-26}

Errors reach the model as `{ error: { code, message } }` tool output, so it can fix its call. Rejected: a model-supplied author, which a poisoned prompt could use to write as a trusted one.

## Forget Is A Retraction With A Reason

A6: `forget_memory({ id, reason })` is `retract` plus `sys:reason`; `correct_memory` is `supersede` plus the reason. The tool description says the memory stays in history. Erasure is a direct call on the database, not a tool.

- motivated_by:: [[constraints#Never Forget]] {weight: primary, since: "0.16"}
- motivated_by:: [[time-model#Erasure]] {weight: secondary, note: "erasure is an application decision with its own key setup"}
- changed_by:: [[changes#Add Vercel AI SDK Memory Provider]] {date: 2026-12-26}

Rejected: a `delete` tool over `eraseSubject`, which destroys a whole subject's key and cannot be undone.

## Scopes Are Named Graphs

A7: a user's graph is `<base>user/<userId>`, a thread's `<base>user/<userId>/thread/<threadId>`; recall with a thread reads both, `scope: "user"` reads all the user's threads, and correct and forget check the id is a member of a scope graph.

- motivated_by:: [[data-model#Named Graphs]] {weight: primary}
- changed_by:: [[changes#Add Vercel AI SDK Memory Provider]] {date: 2026-12-26}

`supersede` does not carry graph memberships to the new statement, so a correction adds the new fact and its text layer to the old fact's scope graphs in the same transaction. The README says a scope is not access control; one file per user isolates.

## Thread Branches Over Forks

A8: with `branches: { dir }`, a thread's first write forks the file with label `thread-<id>` (or a sanitized one plus a hash); `closeThread` calls `mergeBackIfClean` with the parent's policy and, when it refuses, `requestMergeBack` with a note.

- motivated_by:: [[branching#Merge-Back Is Policy-Gated]] {weight: primary}
- changed_by:: [[changes#Add Vercel AI SDK Memory Provider]] {date: 2026-12-26}

A thread reads its fork once it has one. Rejected: a fork for every thread by default.

## Shared Statements Stay Shared

A9: identical facts in two scopes are one statement. `forget_memory` on a statement another scope also holds removes it from the caller's graphs only; `correct_memory` refuses with `SharedMemory`: a supersede would change the other scope.

- motivated_by:: [[data-model#Named Graphs]] {weight: primary, note: "a membership, not a copy, puts a statement in a graph"}
- changed_by:: [[changes#Add Vercel AI SDK Memory Provider]] {date: 2026-12-26}

Found while implementing: the spec's out-of-scope rule forbids touching another user's memory, and the store's identity rule makes such a fact the same statement. Rejected: scope-specific copies of facts, which would break confirmation and conflicts.

## Fact Evidence For Text Layer Hits

A10: when recall hits a `v:text` layer, the package reports the fact's evidence, read in the same view the way the store computes it: largest `v:confidence`, `sys:confirmedBy` count, distinct authors of its transactions.

- motivated_by:: [[query#Hybrid Recall]] {weight: primary, note: "a hit's evidence is that of the hit statement"}
- changed_by:: [[changes#Add Vercel AI SDK Memory Provider]] {date: 2026-12-26}

Authors are those of the adding, confirming and merged-from transactions. The instant is the layer's, which the package always writes in its fact's transaction. Peer-sync sources are not counted (the package does not sync). Rejected for this change: a bridge operation for the evidence of arbitrary statements, which would change the binding.

## The Context Block Goes In The User Message

A11: the middleware puts its block, delimited and marked as data, in front of the user's words inside the last user message, never in a system message, so stored text gets no instruction priority.

- motivated_by:: [[constraints#Never Forget]] {weight: secondary, note: "what was stored stays; it must not steer the model"}
- changed_by:: [[changes#Add Vercel AI SDK Memory Provider]] {date: 2026-12-26}

It adds nothing when recall finds nothing, on tool-loop steps, or when recall fails, which goes to `onError`.
