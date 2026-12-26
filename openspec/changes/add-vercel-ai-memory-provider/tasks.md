# Tasks

Applied on 2026-12-26 with the design's proposed answers: 1 `integrations/ai-sdk/`; 2 `@tiramemsu/ai-sdk`; 3 tool names without a prefix; 4 `forget_memory` in the default tool set; 5 the `v:text` layer; 6 no persist mode; 7 no conflicts tool in this change; 8 base `urn:tiramemsu:ai:`. Decisions found while implementing are A9–A11 in `lat.md/ai-sdk.md`: shared statements (forget leaves only the caller's scope, correct refuses with `SharedMemory`), the fact's evidence for text-layer hits, and the middleware block inside the user message. `retractMatching` with a `Ref` subject works inside one `transact` (task 2.3), and `supersede` drops graph memberships, which `correct` re-adds.

## 1. Package

- [x] 1.1 Create the package directory chosen in design Open question 1 with `package.json` (`@tiramemsu/ai-sdk`, ESM, `@tiramemsu/node` dependency, peer `ai@^7`), `tsconfig.json`, vitest and a README stub; verify `npm run build` and an empty `npm test` pass.
- [x] 1.2 `createTiramemsuMemory({ path | db, base, author, source, embedding?, branches? })` opening or adopting a `Database`, with the IRI mapping of names (design A2); unit tests for the percent-encoding rule and for adopting an open `Database`. Annotate with `@tg: implements:: [[openspec:ai-sdk-memory#Package over the Node binding]]`.
- [x] 1.3 Test `generateText` with a mock language model that calls `remember` then `recall_memory` against a real file; annotate the tests with `@tg: verifies:: [[openspec:ai-sdk-memory#Package over the Node binding#Tools in an agent]]` and `@tg: verifies:: [[openspec:ai-sdk-memory#Package over the Node binding#Existing database]]`.

## 2. Writes

- [x] 2.1 `remember` as a tool and a direct call: fact or note, `v:confidence`, `v:source`, valid time, graph membership, `onExisting: "confirm"`, `tx.meta` author and source from configuration, `v:text` layer for non-string facts (design A2, A3, A5); tool schemas with `jsonSchema()` and `additionalProperties: false`. Annotate with `@tg: implements::` for [[openspec:ai-sdk-memory#Remember asserts with layers]], [[openspec:ai-sdk-memory#Authority comes from the application]] and [[openspec:ai-sdk-memory#Remembering again confirms]].
- [x] 2.2 Tests, one per scenario, each with `@tg: verifies::`: `Remember asserts with layers#Fact with layers`, `#Note`; `Authority comes from the application#Model cannot claim an author`, `#Out-of-scope id`; `Remembering again confirms#Repeated fact`.
- [x] 2.3 `correct_memory`: supersede plus `sys:reason`, retract the replayed `v:text` layer and write a fresh one with a fresh vector in the same transaction (design A3, A6); verify first, in a test, that `retractMatching` with a `Ref` subject works inside one `transact`, and fall back to reading the replayed layer eids after commit in a second transaction only if it does not. Annotate with `@tg: implements:: [[openspec:ai-sdk-memory#Correct supersedes with a reason]]`.
- [x] 2.4 `forget_memory`: retract plus `sys:reason`, the honest tool description, the scope check (design A6, A7). Annotate with `@tg: implements:: [[openspec:ai-sdk-memory#Forget retracts and never deletes]]`.
- [x] 2.5 Tests with `@tg: verifies::`: `Correct supersedes with a reason#Correction keeps the old fact`, `#Missing reason`; `Forget retracts and never deletes#Forgotten memory leaves now and stays in history`, `#Tool description is honest`.

## 3. Recall and embeddings

- [x] 3.1 Embedding configuration (AI SDK `EmbeddingModel` through `embedMany`, or a function), `defineEmbeddingModel` once, vectors computed before `transact`, `embedBacklog()` over `unembedded` (design A4). Annotate with `@tg: implements:: [[openspec:ai-sdk-memory#Embeddings are supplied by the application]]`.
- [x] 3.2 `recall_memory` and direct `recall`: `View.recall` over the scope's graphs with `expand`, mapping `v:text` hits to the fact they describe, evidence passed through unchanged, `asOf` for direct calls, a `channels` field saying which channels ran. Annotate with `@tg: implements:: [[openspec:ai-sdk-memory#Recall returns ranked memories with evidence]]`.
- [x] 3.3 Tests with `@tg: verifies::`: `Embeddings are supplied by the application#Function embedder`, `#No embedder`, `#Wrong dimension`; `Recall returns ranked memories with evidence#Evidence on a hit`, `#No confidence layer`, `#Past view`.

## 4. Scopes, middleware, branches

- [x] 4.1 Scope graphs and the user/thread read rule (design A7). Annotate with `@tg: implements:: [[openspec:ai-sdk-memory#Memories are scoped by named graph]]`; tests with `@tg: verifies::` for `#Users do not see each other` and `#Thread scope widens to the user`.
- [x] 4.2 `memory.middleware(scope, { onError })`: a `LanguageModelV4Middleware` whose `transformParams` recalls on a new user turn and adds one delimited block with ids and evidence (design A1). Annotate with `@tg: implements:: [[openspec:ai-sdk-memory#Context middleware is opt-in]]`; tests with `@tg: verifies::` for `#New user turn`, `#Continuation step` and `#Recall failure`, using `wrapLanguageModel` and a mock model.
- [x] 4.3 Thread branches: fork on first write, `closeThread` with `mergeBackIfClean` then `requestMergeBack` (design A8). Annotate with `@tg: implements:: [[openspec:ai-sdk-memory#Threads can write to a branch]]`; tests with `@tg: verifies::` for `#Clean merge-back` and `#Conflicting merge-back`.

## 5. Documentation and release

- [x] 5.1 README: quick start with `generateText`, embeddings, scopes ("not access control"), what `forget_memory` does and does not do, erasure as a direct call, thread branches; verify every code block runs in a vitest doc test.
- [x] 5.2 Publish job beside `.github/workflows/npm-publish.yml` that builds and publishes the package after `@tiramemsu/node`; verify with a dry run (`npm publish --dry-run`).
- [x] 5.3 lat.md: a new `bindings.md` section for the package with `openspec: [ai-sdk-memory]` in the file's frontmatter, the row in [[api#Bindings]], and [[roadmap#Milestones]]; record design A1–A8 as `Decision` sections (`status: proposed` until agreed) with `motivated_by::` edges to [[constraints#Never Forget]], [[constraints#Single Writer]], [[query#Hybrid Recall]], [[recipes#Provenance From Transaction Metadata]], [[data-model#Named Graphs]] and [[branching#Merge-Back Is Policy-Gated]], and `constrains::` edges from [[constraints#Never Forget]] to [[openspec:ai-sdk-memory#Forget retracts and never deletes]] and [[openspec:ai-sdk-memory#Correct supersedes with a reason]] `{strength: must}`.
- [x] 5.4 `CHANGELOG.md` entry under 0.16.
- [x] 5.5 Run `tg check`, `tg ontology check` and `tg trace ai-sdk-memory --gaps`, close every gap, and run `openspec validate add-vercel-ai-memory-provider --strict`.
