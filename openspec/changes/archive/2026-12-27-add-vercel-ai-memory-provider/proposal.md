# Vercel AI SDK memory provider

## Why

The Vercel AI SDK is the default TypeScript agent stack, and its memory page (ai-sdk.dev/docs/agents/memory, read 2026-12-26) lists packages for Mem0, Letta, Supermemory, Hindsight, MongoDB, Redis, Upstash and others; Zep ships `@getzep/zep-vercel-ai`. Tiramemsu has none, so a TypeScript developer who wants memory picks one of those. Every listed provider either deletes, overwrites or keeps no history. Tiramemsu can offer recall with evidence, corrections that keep the old fact, and forgetting that stays in history, with no server and no model call inside the store.

The roadmap places this in 0.16 "Fits your stack": separate packages over the bindings, the core unchanged.

## What Changes

- **A new npm package `@tiramemsu/ai-sdk`** over `@tiramemsu/node`, with `ai` as a peer dependency (major 7, the current one). It adds nothing to the core, the JSON bridge or `@tiramemsu/node`.
- **Tools.** `createTiramemsuMemory(options)` returns AI SDK tools built with `tool()`: `recall_memory` (hybrid recall with evidence), `remember` (assert, with confidence and source layers, and the application's author and source on the transaction), `correct_memory` (supersede, with a reason) and `forget_memory` (a retraction with a reason; nothing is deleted, and the tool description says so).
- **Direct calls.** The same operations as plain async functions (`recall`, `remember`, `correct`, `forget`) for applications that retrieve before the model runs instead of through a tool call.
- **Caller-supplied embeddings.** The package takes an AI SDK `EmbeddingModel` or an embedding function. The application's process computes vectors before the write transaction; the store still never calls a model. Without an embedder, recall is text-only.
- **Scopes.** Memories are members of a named graph per user (and optionally per thread); recall reads only the scope's graphs. A scope is not access control.
- **Optional context middleware.** A `LanguageModelMiddleware` (`specificationVersion: "v4"`) that recalls on each new user turn and adds the hits, with their statement ids and evidence, to the prompt. Off unless asked for.
- **Optional thread branches.** A thread can write to a fork of the memory file and be merged back through the parent's merge policy, or left as a pending merge request.

Not in this change: extraction of facts from raw conversation (`tiramemsu-ingest`, a separate 0.16 item), a hosted service, erasure as a model tool, a browser (WASM) build of the package, and a pull request to the AI SDK docs (a launch item after release).

## Capabilities

### New Capabilities

- `ai-sdk-memory`: The `@tiramemsu/ai-sdk` package: how AI SDK tool calls, direct calls and middleware map onto recall, assert, supersede, retract, layers, named graphs and forks, and what the mapping refuses to pretend.

### Modified Capabilities

None. The package uses existing Node binding operations only.

## Impact

- Code: a new package directory (proposed `integrations/ai-sdk/`; see design Open questions) with `src/`, `test/` (vitest against a real file), `package.json`, `README.md`; a CI job beside `.github/workflows/npm-publish.yml`. No change under `crates/` or `bindings/`.
- Dependencies: `@tiramemsu/node` (same minor as the release), peer `ai@^7`. No `zod` dependency: schemas use the SDK's `jsonSchema()`.
- lat.md: [[bindings]] (a new section for the package), [[bindings#Node.js]], [[api#Bindings]] (the table of bindings), [[query#Hybrid Recall]] and [[query#Vector Recall#Embeddings And Models]] (cited, unchanged), [[recipes#Provenance From Transaction Metadata]] (the author, source and reason the package writes), [[branching#A Branch Is A Forked File]] (thread branches), [[roadmap#Milestones]].
- Binding constraints: [[constraints#Never Forget]] constrains `forget_memory` and `correct_memory` (no delete, no rewrite); [[constraints#Grounded Memory]] (a retracted memory takes its layers and derivations with it); [[constraints#Single Writer]] (vectors are computed before the transaction, not inside it); the rule in [[query#Vector Recall#Embeddings And Models]] that the store never calls a model.
- Requirements added: [[openspec:ai-sdk-memory#Package over the Node binding]], [[openspec:ai-sdk-memory#Recall returns ranked memories with evidence]], [[openspec:ai-sdk-memory#Embeddings are supplied by the application]], [[openspec:ai-sdk-memory#Remember asserts with layers]], [[openspec:ai-sdk-memory#Authority comes from the application]], [[openspec:ai-sdk-memory#Remembering again confirms]], [[openspec:ai-sdk-memory#Correct supersedes with a reason]], [[openspec:ai-sdk-memory#Forget retracts and never deletes]], [[openspec:ai-sdk-memory#Memories are scoped by named graph]], [[openspec:ai-sdk-memory#Context middleware is opt-in]], [[openspec:ai-sdk-memory#Threads can write to a branch]].
