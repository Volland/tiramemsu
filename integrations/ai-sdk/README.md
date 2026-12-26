# @tiramemsu/ai-sdk

**tiramemsu memory for the [Vercel AI SDK](https://ai-sdk.dev): recall with evidence, corrections that keep the old fact, and forgetting that stays in history. No server, and no model call inside the store.**

The package gives an AI SDK agent four tools over a tiramemsu memory file, the same operations as plain async functions, and an opt-in middleware that adds recalled memories to each new user turn. It is a thin layer over [`@tiramemsu/node`](https://www.npmjs.com/package/@tiramemsu/node): every memory is a statement in a bitemporal store that never deletes a row.

```sh
npm install @tiramemsu/ai-sdk ai
```

`ai` 7 is a peer dependency. Node 20 or later; the native store ships for macOS, Linux and Windows through `@tiramemsu/node`.

## Quick start

```ts
import { generateText, stepCountIs } from "ai";
import { anthropic } from "@ai-sdk/anthropic";
import { createTiramemsuMemory } from "@tiramemsu/ai-sdk";

const memory = createTiramemsuMemory({ path: "memory.tm", author: "support-bot", source: "chat" });

const { text } = await generateText({
  model: anthropic("claude-sonnet-5-6"),
  tools: memory.tools({ userId: "u42" }),
  stopWhen: stepCountIs(5),
  prompt: "I moved to Lisbon last month. Where should I look for a flat?",
});
console.log(text);
```

The model gets these tools:

| Tool | What it does in the store |
|---|---|
| `recall_memory` | One hybrid recall (text, and vector with an embedder) over the scope, in the store's rank order, each hit with its statement id and evidence |
| `remember` | Asserts a fact or a note in one transaction, with optional confidence, source and valid time; remembering it again confirms it |
| `correct_memory` | Supersedes a memory by id with a new object or valid time and a required reason; the old fact stays readable as of before |
| `forget_memory` | Retracts a memory by id with a required reason; it leaves recall now but stays in history |

A fact is `{ subject, predicate, object }`, where `object` is a string, number, boolean or `{ entity: name }`; a note is `{ text }`. Names become IRIs under `urn:tiramemsu:ai:` (change it with `base`) by percent-encoding, so `Mary Ann` is `urn:tiramemsu:ai:Mary%20Ann`.

## Direct calls

The same operations run without a model, for applications that retrieve before the model runs:

```ts
import { createTiramemsuMemory } from "@tiramemsu/ai-sdk";

const memory = createTiramemsuMemory({ path: "memory.tm", author: "onboarding" });
const scope = { userId: "u42" };

const { id } = await memory.remember(scope, { subject: "u42", predicate: "livesIn", object: { entity: "Lisbon" }, confidence: 0.9 });
const fixed = await memory.correct(scope, { id, object: { entity: "Porto" }, reason: "user corrected the city" });

const { hits } = await memory.recall(scope, { query: "Porto" });
console.log(hits[0].object, hits[0].evidence); // { entity: "Porto" } { confidence: 0.9, confirmations: 0, ... }

// the store keeps what it believed before the correction
const before = await memory.recall(scope, { query: "Lisbon", asOf: { tx: fixed.t - 1 } });
console.log(before.hits[0].object); // { entity: "Lisbon" }
```

Each hit carries the store's evidence: `confidence` (the largest `v:confidence` layer, or `null` when there is none, never a guess), `confirmations`, the number of distinct `authors`, and the transaction and instant it was added. `asOf` takes an instant or `{ tx }`.

Calls are synchronous native calls behind async functions that only wait for embeddings. They are short; run large recalls in a worker if your event loop is busy.

## Who wrote it

`sys:author` and `sys:source` of every transaction come from the options or the scope, never from tool input: a tool call that names an `author` is refused. Confidence and the model's `source` note are statement layers (`v:confidence`, `v:source`), which recall reports as evidence.

## Embeddings

The application computes vectors; the store never calls a model. Give an AI SDK embedding model or a function:

```ts
import { createTiramemsuMemory } from "@tiramemsu/ai-sdk";

const embed = async (texts: string[]) => texts.map((t) => [t.length % 7, 1, 0, 0]); // your embedder here

const memory = createTiramemsuMemory({ path: "memory.tm", embedding: { embed, dimensions: 4 } });
await memory.remember({ userId: "u42" }, { text: "drinks an espresso every morning" });
console.log((await memory.recall({ userId: "u42" }, { query: "coffee" })).channels); // [ "text", "vector" ]
await memory.embedBacklog(); // vectors for memories written before the embedder
```

With an AI SDK model: `embedding: { model: openai.embedding("text-embedding-3-small"), dimensions: 1536 }`. Vectors are computed before the write transaction and stored in it, so a memory is never committed without its vector. A vector of the wrong length fails the call with `InvalidQuery` and writes nothing. Without an embedder no vectors are stored and recall is text-only; its result says which channels ran.

A fact whose object is not a string gets a `v:text` layer, such as `"u42 livesIn Lisbon"`, which carries the searchable words and the vector, so both recall channels land on one statement. Recall reports the fact, not the layer.

## Scopes

Every memory is a member of the named graph of its scope: `urn:tiramemsu:ai:user/<userId>`, or `.../thread/<threadId>` with a thread. Recall with a thread reads the user's graph and that thread's; pass `scope: "user"` to read all of the user's threads.

```ts
import { createTiramemsuMemory } from "@tiramemsu/ai-sdk";

const memory = createTiramemsuMemory({ path: "memory.tm" });
await memory.remember({ userId: "u42", threadId: "t1" }, { text: "prefers aisle seats on this trip" });

const other = await memory.recall({ userId: "u42", threadId: "t2" }, { query: "aisle" });
const all = await memory.recall({ userId: "u42", threadId: "t2" }, { query: "aisle", scope: "user" });
console.log(other.hits.length, all.hits.length); // 0 1
```

**A scope is not access control.** Graphs keep users' memories apart in recall, but they share one file and one process. For physical isolation, open one file per user and pass `{ db }` per request. Identical facts are one statement: when two users remember `alice worksAt acme`, `forget_memory` in one scope only takes it out of that scope, and `correct_memory` refuses with `SharedMemory`.

## What forget does, and what it does not

`forget_memory` retracts the statement with a reason: it is no longer recalled, and its layers (`v:text`, `v:confidence`, `v:source`) and anything derived from it are retracted with it. Nothing is deleted. The memory and the reason stay in the history view, and an as-of view before the retraction still returns it. The package has no delete.

Erasure is not a tool. To make a data subject's sealed values unreadable for good (crypto-shredding), the application decides and calls the store directly, after declaring which predicates are sensitive:

```ts
import { iri } from "@tiramemsu/node";
import { createTiramemsuMemory } from "@tiramemsu/ai-sdk";

const memory = createTiramemsuMemory({ path: "memory.tm" });
memory.db.transact((tx) => tx.eraseSubject(iri("urn:tiramemsu:ai:u42")));
```

See [crypto-shredding](https://github.com/Volland/tiramemsu#status) in the tiramemsu README for the key setup.

## Context middleware (opt-in)

The middleware recalls on each new user turn and puts one delimited block of hits, with ids and evidence, before the user's words, inside the user message rather than a system message, so stored text never gets instruction priority. It writes nothing and leaves tool-loop steps alone. It runs only where you wrap a model:

```ts
import { generateText, wrapLanguageModel } from "ai";
import { anthropic } from "@ai-sdk/anthropic";
import { createTiramemsuMemory } from "@tiramemsu/ai-sdk";

const memory = createTiramemsuMemory({ path: "memory.tm" });
const model = wrapLanguageModel({
  model: anthropic("claude-sonnet-5-6"),
  middleware: memory.middleware({ userId: "u42" }, { onError: (e) => console.error("recall failed", e) }),
});
const { text } = await generateText({ model, prompt: "Where do I live?" });
console.log(text);
```

`memoryMiddleware(memory, scope, options)` is also exported from `@tiramemsu/ai-sdk/middleware`. When recall fails, the call goes on without the block and `onError` gets the error.

## Thread branches

With `branches`, a thread's first write forks the memory file, the thread then reads and writes its fork, and `closeThread` merges it back only when the merge is clean under the parent's merge policy. Otherwise it records a pending merge request for a person:

```ts
import { createTiramemsuMemory } from "@tiramemsu/ai-sdk";

const memory = createTiramemsuMemory({ path: "memory.tm", branches: { dir: "forks" } });
await memory.remember({ userId: "u42", threadId: "t7" }, { text: "booked the 9:40 train" });

const closed = memory.closeThread("t7");
console.log(closed.merged, closed.request); // true null, or false and the pending request
```

A fork expires after 7 days by default (`branches.expiresInMs`); `memory.db.discardFork(uuid)` throws one away. Merge-back and its review are described in [Forking and merging agent memory](https://github.com/Volland/tiramemsu/blob/main/site/articles/forking-and-merging.html).

## Options

| Option | Default | |
|---|---|---|
| `path` or `db` | | The memory file, or an open `Database` |
| `base` | `urn:tiramemsu:ai:` | IRI base for names, scopes and agents |
| `author`, `source` | none | `sys:author` and `sys:source` of every transaction; a scope can override them |
| `embedding` | none | `{ model, dimensions }` or `{ embed, dimensions }`, with an optional model `iri` |
| `branches` | off | `{ dir, policy?, expiresInMs? }` |
| `recallLimit` | 8 | Hits per recall |
| `openOptions` | | `@tiramemsu/node` open options; the text index is always on |

## License

MIT OR Apache-2.0.
