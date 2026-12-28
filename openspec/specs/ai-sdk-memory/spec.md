# ai-sdk-memory Specification

## Purpose

The `@tiramemsu/ai-sdk` package gives Vercel AI SDK agents a tiramemsu memory: tools, direct calls and an optional middleware that map onto recall, assert, supersede, retract, layers, named graphs and forks without hiding that the store never deletes.

## Requirements

### Requirement: Package over the Node binding
The package SHALL be published to npm separately from `@tiramemsu/node`, SHALL depend on it and declare `ai` major 7 as a peer dependency, and SHALL reach the database only through the public `@tiramemsu/node` API. It SHALL open a file from a path or take an open `Database`, and SHALL return tools usable as the `tools` of `generateText`, `streamText` and `ToolLoopAgent`.

#### Scenario: Tools in an agent
- **WHEN** an application passes `memory.tools({ userId: "u1" })` to `generateText` with a mock model that calls `remember` and then `recall_memory`
- **THEN** both calls run against the file and the recall result contains the remembered fact

#### Scenario: Existing database
- **WHEN** the application passes an open `Database` instead of a path
- **THEN** the package uses it and does not open a second handle on the file

### Requirement: Recall returns ranked memories with evidence
`recall_memory` SHALL run one hybrid recall over the scope and return, per hit, the statement id, subject, predicate, object, valid time, fused score and rank, and the store's evidence: confidence or `null`, confirmations, number of authors and the instant it was added. Absent evidence SHALL be reported as absent, never estimated. Hits SHALL be in the store's rank order.

#### Scenario: Evidence on a hit
- **WHEN** a fact was remembered with confidence 0.8 and confirmed once, and the model recalls it
- **THEN** the hit carries its statement id, confidence 0.8 and one confirmation

#### Scenario: No confidence layer
- **WHEN** a fact was remembered without a confidence
- **THEN** its hit reports confidence `null`

#### Scenario: Past view
- **WHEN** a direct `recall` call passes `asOf` with an instant before a fact was remembered
- **THEN** that fact is not among the hits

### Requirement: Embeddings are supplied by the application
The package SHALL take either an AI SDK embedding model or a function from texts to vectors, compute vectors in the application's process before the write transaction, and store them with the memory they describe. Without an embedder it SHALL store no vectors and recall by text only. A vector of the wrong dimension SHALL fail the call with the store's error and write nothing.

#### Scenario: Function embedder
- **WHEN** the package is created with an embedding function returning 4-dimension vectors and a memory is remembered
- **THEN** the memory has a stored vector under the configured model, and a recall whose text shares no word with it finds it by vector

#### Scenario: No embedder
- **WHEN** the package is created without an embedder and the model recalls
- **THEN** recall runs on the text channel only and the result says so

#### Scenario: Wrong dimension
- **WHEN** the embedder returns a 3-dimension vector for a 4-dimension model
- **THEN** `remember` returns an error result with code `InvalidQuery` and no statement is written

### Requirement: Remember asserts with layers
`remember` SHALL assert the memory in one transaction with, when given, a confidence layer (`v:confidence`), a source layer (`v:source`) and a valid-time interval, and SHALL make the memory a member of the scope's graph. It SHALL return the statement id and whether the memory is new.

#### Scenario: Fact with layers
- **WHEN** the model calls `remember` with subject `alice`, predicate `worksAt`, object entity `acme`, confidence 0.9 and source `"user said so"`
- **THEN** one transaction asserts the fact, a `v:confidence` 0.9 layer and a `v:source` layer on it, and its membership in the scope's graph

#### Scenario: Note
- **WHEN** the model calls `remember` with only `text: "prefers window seats"`
- **THEN** a string statement about the scope's subject is asserted and is found by a text recall for `window seats`

### Requirement: Authority comes from the application
The `sys:author` and `sys:source` metadata of every transaction the package writes SHALL come from the application's configuration or scope, never from tool input. Tool input SHALL NOT name a statement outside the scope's graphs for `correct_memory` or `forget_memory`.

#### Scenario: Model cannot claim an author
- **WHEN** the model passes an `author` field to `remember`
- **THEN** the call is refused as an invalid argument and nothing is written

#### Scenario: Out-of-scope id
- **WHEN** the model calls `forget_memory` with the id of a statement in another user's graph
- **THEN** the call returns an error result and nothing is retracted

### Requirement: Remembering again confirms
Remembering a memory identical to a live one in the scope SHALL record a confirmation of the existing statement instead of a second statement, and SHALL return the existing id with `new: false`.

#### Scenario: Repeated fact
- **WHEN** the same fact is remembered twice in two calls
- **THEN** one statement exists, it has one confirmation, and the second call returns its id with `new: false`

### Requirement: Correct supersedes with a reason
`correct_memory` SHALL take a statement id, a new object or valid time, and a non-empty reason; it SHALL supersede the statement and record the reason as `sys:reason` on the transaction. The old statement SHALL stay readable in as-of and history views, and the corrected statement SHALL be returned with its new id.

#### Scenario: Correction keeps the old fact
- **WHEN** `alice worksAt acme` is corrected to `globex` with reason `"user correction"`
- **THEN** a now recall returns `globex` under a new id, an as-of view before the correction returns `acme`, and the history view shows the reason

#### Scenario: Missing reason
- **WHEN** `correct_memory` is called without a reason
- **THEN** the call is refused as an invalid argument and nothing is written

### Requirement: Forget retracts and never deletes
`forget_memory` SHALL retract the statement, with its layers by the store's cascade, and record a non-empty reason as `sys:reason`. The tool description SHALL state that the memory remains in history. No package operation SHALL delete a row or offer a hard delete.

#### Scenario: Forgotten memory leaves now and stays in history
- **WHEN** a memory is forgotten with reason `"user asked"`
- **THEN** a now recall no longer returns it, an as-of view before the retraction still does, and the history view joins it to `"user asked"`

#### Scenario: Tool description is honest
- **WHEN** the tools are listed
- **THEN** the description of `forget_memory` says the memory stays in history and can be read as of an earlier time

### Requirement: Memories are scoped by named graph
Every memory the package writes SHALL be a member of the graph of its scope (`userId`, and `threadId` when given), and recall SHALL read only the graphs of the scope. The documentation SHALL state that a scope is not access control and that physical isolation needs one file per user.

#### Scenario: Users do not see each other
- **WHEN** users `u1` and `u2` each remember a fact with the word `tea`
- **THEN** a recall for `tea` in scope `u1` returns only `u1`'s fact

#### Scenario: Thread scope widens to the user
- **WHEN** a fact is remembered in scope `{ userId: "u1", threadId: "t1" }`
- **THEN** recall in `{ userId: "u1", threadId: "t2" }` does not return it by default and returns it when the user scope is requested

### Requirement: Context middleware is opt-in
The package SHALL offer a language model middleware that, on a call whose last prompt message is a user message, recalls for that message and adds the hits with their ids and evidence to the prompt in a delimited block; it SHALL add nothing on tool-loop continuation steps and SHALL write nothing. It SHALL be used only when the application wraps a model with it.

#### Scenario: New user turn
- **WHEN** a model wrapped with the middleware receives a prompt ending in a user message `"where does alice work?"`
- **THEN** the model receives one added block listing the recalled facts with their statement ids

#### Scenario: Continuation step
- **WHEN** the last prompt message is a tool result
- **THEN** the middleware passes the prompt unchanged

#### Scenario: Recall failure
- **WHEN** recall fails during the middleware
- **THEN** the call proceeds without the block and the failure is reported to the application's error callback

### Requirement: Threads can write to a branch
When thread branches are enabled, the first write in a thread SHALL fork the memory file under a label derived from the thread id, later writes and recalls in that thread SHALL use the fork, and closing the thread SHALL merge back only a merge that is clean under the parent's merge policy, otherwise record a pending merge request and report it.

#### Scenario: Clean merge-back
- **WHEN** a thread remembers a new fact in its branch and is closed
- **THEN** the fact is merged into the parent and the fork is reported merged

#### Scenario: Conflicting merge-back
- **WHEN** the thread corrects a fact the parent changed after the fork, and the thread is closed
- **THEN** nothing is merged, a merge request is recorded, and the result names the conflict
