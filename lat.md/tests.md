---
type: Scenario
lat:
  require-code-mention: true
---
# Tests

Test specifications for the invariants the design depends on. Each leaf is one test or one property test, and implementation code references it with an `@tg: verifies::` comment.

Every leaf is referenced by exactly one `@lat:` comment in test code, and `lat check` enforces it (`require-code-mention`). The Query leaves belong to the query engine crates (`tm-exec`, `tm-sparql`, `tm-cypher`) and the facade.

## Time Travel

Properties of transaction time. They are checked with property-based tests (`proptest`) over random operation sequences.

### AsOf Equals Replay

For random sequences of assert, create, retract, supersede and cardinality-one operations: for every t, `asOf(t)` must equal the state rebuilt by replaying `event` rows with time ≤ t.

### Instants Are Monotonic

Committing transactions while the mocked clock moves backwards still gives strictly increasing `tx.instant`, and `asOf(instant)` resolves to the correct `t`.

### Historical Reads Are Stable

A result of `asOf(t)` computed before later transactions (retracts, supersedes, cascades) is identical when recomputed afterwards.

## Operations

Behaviour of the write operations in [[time-model#Operations]].

### Assert Is Idempotent

Asserting the same `(s, p, o)` twice with overlapping valid time returns `Existing` with the first eid, and adds no row.

### Non-Overlapping Episodes Coexist

Asserting the same `(s, p, o)` with disjoint valid intervals creates two live eids.

### Create Makes Parallel Edges

`create` of an identical live triple always returns a new eid, and both are live.

### Retract Is Once

Retracting a retracted eid returns false and changes nothing; `t_ret` keeps its first value.

### Supersede Replays Layers

Superseding e1 (with annotation e2 and reference e7) creates new eids for all three, rewires `s`/`o` through σ, keeps annotation content, links the roots with `sys:supersedes`, and marks the old eids `ret_kind = supersede`.

### Cardinality One Does Not Replay

On a `sys:one` predicate, asserting a new object retracts the old statement and its annotations (`ret_kind = cardinality`), and does not copy the annotations to the new statement.

### Unique Rejects Second Subject

With `sys:unique` on p, asserting `(s2, p, o)` while `(s1, p, o)` is live fails with `UniqueViolation`, and the transaction leaves no trace.

### Upsert Returns Existing Node

`upsert(p, o)` on a unique predicate returns the existing subject when there is one, and otherwise creates a new `NODE`.

## Cascade

Behaviour of [[time-model#Cascade]].

### Cascades Subject And Object

Retracting e1 retracts, in the same tx, live statements with `s = e1` and with `o = e1`, recursively, and leaves triples about the plain nodes untouched.

### Cascade Terminates On Cycles

Two statements that reference each other are both retracted exactly once.

### Cascade Limit Aborts

A cascade larger than `max_cascade` fails with `CascadeLimitExceeded`, and the database is unchanged.

### Dry Run Reports Without Commit

`dry_run` returns the full retracted set while the triple and tx tables stay unchanged. Only the burned-id counters in `meta` advance.

## Dependents

Behaviour of [[time-model#Cascade#Dependents]], the read-only cascade walk on any view.

### Dependents Follow Layers

`dependents(e1)` lists e1, then its layers and references breadth-first in cascade order; plain nodes are not walked, a retracted layer is not walked, and an invisible root gives nothing.

### Dependents Terminate On Cycles

Two statements that reference each other, plus a statement linking them, are each listed once from either end, on the now and the history view.

### Dependents Follow The View

After a structure is retracted, `asOf` before the retraction lists it again, by transaction and by instant; `history` lists every statement that ever stood on the root, and `validAt` drops a layer valid in another period.

### Dependents Are Unbounded

A statement with 20 layers lists all 21 statements while a retraction with `max_cascade = 10` fails, and the read advances no id counter.

### Dependents Match The Dry Run

On random layered graphs (both hosts), `dependents(e)` on the now view equals the retracted set plus retracted memberships of a dry-run `retract(e)`, in the same order, and is empty for a retracted `e`.

The graphs mix layers, references, links between statements, reference cycles, memberships, confirmations, supersedes and retractions.

### Dependents Match Cascade And Path

Through the facade, for random layered graphs, `View::dependents(e)`, the dry-run retraction of `e` and the ends of `View::path(e, "(^sys:subject|^sys:object)*", REACH)` are the same set for every live statement.

### Dependents Reproduce The Past

Through the facade, the as-of and history views reproduce the dependents of a retracted structure (layer on a layer, a belief, a membership), and a speculation sees its own new layers.

## Derived Beliefs

Beliefs written with support links through `Tx::derive`, on SQLite and redb ([[data-model#Derived Beliefs]]). The tests are in `crates/tiramemsu/tests/derived_beliefs.rs`.

### Support Retraction Retracts The Belief

Retracting one of two supports retracts, in that transaction, the support explicitly and the derived belief, both its links and its layers with kind `cascade`.

### Derivations Are Idempotent Per Support Set

Deriving the same content from the same live supports again, in any order and with repeats, returns `Existing` and writes nothing.

### Dependents Include Derived Beliefs

`dependents(e)` lists the beliefs derived from `e` with their links in cascade order, equals the dry-run retraction, and an as-of view reproduces it after the retraction.

### Supersede Drops Derived Beliefs

Correcting a support retracts the derived belief, its link and its layers with kind `supersede`, replays only the support, and leaves no live statement with the belief's content.

### Derived Answers Go Stale

A saved SPARQL answer citing a derived belief is marked `stale` with cause `supportRetracted` and the belief's cascade retraction as its event when a support is retracted.

### Derivations Round Trip In Bundles

A bundle of a derived belief carries its links and supports; importing it re-derives the belief in the target across backends, and a second import writes nothing.

### Derived Keys Are Reused

`upsert_derived` with the same key and the same supports, in any order, returns the same node in a later transaction and writes nothing.

### Support Cascade Counts Toward The Limit

A support whose retraction reaches its link and its derived belief needs `max_cascade` of three; two fails with `CascadeLimitExceeded`.

## Fact Bundles

Behaviour of [[data-model#Fact Bundles]]: building a bundle from a view, importing it into another database, and its text forms.

### Bundle Collects Layers And Evidence

A bundle holds the root's layers, nested layers, beliefs and memberships with valid times, references first and ties by eid; a belief's bundle carries its evidence but not the evidence's other layers; output is stable; an invisible root is `NotLive`.

### Bundle Leaves Out Local Statements

Confirmations and layers on them, supersede links, and statements that reference a statement outside the view are left out; a root about a transaction or outside the view is `Unsupported`.

### Bundle Round Trip Between Databases

Importing into an empty database creates every statement, and the target's bundle of the imported root equals the source bundle: contents, layer structure, membership and valid times.

### Import Is Idempotent

A second import of the same bundle maps every id to the same eid with `new` false, asserts nothing, and leaves every table but `tx` unchanged.

### Import Attaches To An Existing Root

When the target already holds the root fact, the root maps to that eid and the layers are asserted on it; its valid time is not changed.

### Anonymous Nodes Stay Distinct

`NODE` and `BNODE` ids export as bundle-local labels; import mints fresh nodes that do not alias the target's, keeps a shared node shared and two nodes distinct, and mints again on a second import.

### Import Rejects Cycles And Malformed Bundles

A bundle on a reference cycle (or a self-reference) is refused with `Unsupported`, and skolem or local-id values, dangling references, duplicate ids, an unknown root and a literal predicate with `InvalidTerm`, leaving the target unchanged.

### Import Fails Atomically On Schema

Importing a statement that violates `sys:unique` in the target fails with `UniqueViolation` and stores nothing from the bundle.

### Bundle Of The Past

The as-of bundle of a structure retracted since imports as live copies whose bundle equals it.

### Bundles Round Trip On Random Graphs

On random layered graphs (both hosts), for every live statement whose bundle is not refused, import into an empty database then re-export gives the same bundle, and a second import is a no-op.

### Bundle JSON Round Trip

The `tiramemsu-bundle/1` JSON of a bundle with every term kind reads back equal and writes the same text; another version, missing fields, malformed terms, dangling references and skolem IRIs are `InvalidTerm`.

### Bundle N-Triples Is RDF 1.2

The N-Triples export parses as RDF 1.2 and holds each triple, its `rdf:reifies` reifier, layers as annotations on the reifier, valid-time bounds, and blank nodes for anonymous nodes.

### Bundle Travels As JSON Text

Through the facade, a belief's bundle written as JSON text and read back imports into a second database, where SPARQL finds the belief in its graph with its evidence.

### Bundles Cross The JSON Bridge

The bridge read `bundle` feeds a `transact` op `importBundle` on another database; `as` names the imported root, memberships and valid times arrive, and a malformed bundle fails.

## Recovery

Callback panics and failed read commits must release transactions and preserve reusable database connections without changing committed history.

### Transaction Panic

A caught transaction panic preserves its payload, rolls back facts and dictionary entries, and leaves the writer usable with gap-free transaction numbering.

### Speculative Panic

Panics in dry runs, speculative operations, and speculative queries leave no graph or event trace, preserve their payload, and burn allocated node, blank-node, term, and statement ids.

### Read Panic

Caught query panics on a pooled reader or the writer roll back the snapshot, return reader capacity, and permit repeated subsequent reads.

### Read Commit Failure

An injected read-commit error on either the writer or a pooled reader triggers rollback before connection reuse; the next read succeeds.

## Query Budgets

Opt-in budgets of [[query#Query Budgets]]: bounded reader waits, deadlines and cancellation of SQL and native work, atomic writes, and result budgets per operation.

### Pool Exhaustion Times Out

With the only reader held, a budgeted read fails with `PoolTimeout` after its reader timeout, `DeadlineExceeded` under a shorter deadline, or `Cancelled`; once released, reads succeed again.

### Default Reader Timeout

`OpenOptions::reader_timeout` (default `None`) bounds every read's wait with `PoolTimeout`, a budget overrides it, and without a pool the wait for the writer is bounded the same way.

### Reader Freed Before The Deadline

A read waiting under a long budget gets the reader once it is released and returns one committed state that includes a transaction committed while it waited.

### Cancel A Path

Cancelling or timing out a trail search on a dense graph (`View::path`, and Cypher `-[:knows*]->` through `tm_path`) stops it quickly with the typed error; the single reader is reusable at once.

### Native Checks Without Host Interrupts

On a host whose executors ignore `set_interrupt`, cancelling a native trail search still stops it during frontier expansion, through the path engine's own polling.

### Cancel SQL Execution

A cross join in SPARQL or Cypher stops with `DeadlineExceeded` or `Cancelled` through the progress handler; afterwards the reader carries no stale interrupt and runs a long plain query.

### Cancel A Write

A SPARQL update or Cypher write stopped by its deadline or token, and a budgeted transaction whose body outlives its deadline, commit no `tx` row, statement, term or event; later writes keep gap-free numbers.

### Result Overflow Fails

Past `max_rows` or `max_bytes`, SPARQL, Cypher, `triples`, `path` and `events_since` fail with `ResultLimitExceeded` instead of a truncated result, and an overflowing Cypher write commits nothing.

### Composite Operations Share One Budget

A row budget that fits a plain `SELECT` fails the same query with provenance, because its sibling lookups draw on the same meter; the statements of a multi-clause Cypher query do too.

### Default Budget Changes Nothing

`QueryBudget::default()` returns the same results as no budget, keeps the view's time selection and numbering, and budgeted reads still run in parallel on the pool.

### Bridge Budgets And Error Codes

The bridge's `budget` argument bounds reads, `cypherWrite` and `transact` with codes `DeadlineExceeded`, `ResultLimitExceeded` and `Cancelled`, rejects malformed budgets, and accepts `readerTimeoutMs`.

### Bridge Cancels A Running Call

`cancel` from another thread finds the running call by its `cancelKey`, stops it with `Cancelled`, and leaves other keys unaffected.

## Bulk Import

Opt-in import sessions of [[query#Bulk Import]]: chunks commit atomically under the write lease, statistics are refreshed once, and interruption keeps committed history.

### Later Chunk Fails

Two chunks commit and a third violates `sys:unique`: the first two stay visible with their transaction numbers, the third leaves no `tx` row, statement or term, and the next chunk keeps gap-free numbering.

### Retry An Assertion Chunk

Retrying an assertion chunk reuses the live statements by normal assertion semantics: the retry asserts nothing new and reports the same eids as `existing`.

### Finalize Many Chunks

With `optimize_every: 1`, twenty chunks run no analysis and write no STAT4 samples; `finish` runs one full `ANALYZE`, bumps the schema cookie for pooled readers, and restores the per-commit trigger.

### Analysis Failure

When another connection holds the write lock, the final `ANALYZE` fails with `Sqlite`; the summary lists both committed chunks and the maintenance error, the data stays, and statistics remain due until `optimize`.

### Cancel Between Chunks

Cancelling or dropping a session after a committed chunk keeps it (also across a reopen), runs no analysis, leaves statistics due, frees ordinary writes, and the next commit runs the upkeep.

### Read While Importing

A pooled reader on the importing thread or another thread, queried while a chunk is uncommitted, sees only the last committed chunk; SPARQL between chunks sees each committed one.

### Exclusive Write Lease

While a session lives, `transact`, SPARQL updates, Cypher writes and a second session fail with `ImportInProgress` from any thread; a shared session moves between threads, and a session cannot start inside a transaction.

### Budgeted Chunk

A chunk under a cancelled budget fails with `Cancelled`, leaves no trace and counts as rejected; a dry-run chunk commits nothing and is counted neither way.

### Bridge Import Sessions

The bridge's `importBegin`, `importChunk`, `importProgress`, `importFinish` and `importCancel` run a session by id, report progress and summaries, and map the lease error to `ImportInProgress`.

## Text Retrieval

Text recall of [[query#Text Recall]] over the derived index of [[storage#Text Index]]: view-aware visibility, inline strings, deterministic ranking with absent evidence, the index lifecycle and the entrypoints. Tests are in `text_retrieval.rs` and the bridge suite.

### Inline Text Is Recalled Without A Dictionary Row

A short string stored inline in its ObjectId is recalled like a dictionary string, keyed in `term_fts` by its full ObjectId, and neither recall nor a rebuild inserts a `term` row for it.

### Language Tagged Text Keeps Its Tag

A language-tagged string is recalled with its `lang`, diacritics fold (`cafe` matches `Café`), and typed literals are not searchable.

The all, any, phrase and prefix modes match as documented, query text is never FTS5 syntax, and wordless text is `InvalidQuery`.

### Retracted Text Leaves Now Recall

A matching statement retracted later is absent from the now view and from an as-of view at the retraction, and present in as-of views (by tx and by instant) before it and in history.

### Recall Honors Graph And Valid Time

With a graph list and a valid instant every hit is a visible member of a listed graph and valid at the instant; each filter alone, an empty graph list and a predicate filter behave as specified.

### Absent Confidence Is Reported As Absent

A hit without a confidence layer reports `None` and ranks after one with a layer at equal lexical score; a custom confidence predicate the hit lacks stays absent.

The largest numeric layer, confirmations, authors, `t_add` and its instant are reported.

### Equal Hits Keep Their Order

Hits with equal lexical score and evidence come back in ascending eid order on every repetition, and `limit` keeps the first hits by rank.

### Host Without FTS5 Rejects Recall

On a host that declares no FTS5, recall, rebuild and enable fail with `MissingCapability("fts5")`, no `term_fts` is created, and triple lookups, SPARQL and Cypher keep working.

### Writes Without FTS5 Are Caught Up

String statements written by a host without FTS5 set `meta.text_stale`; reopening on a host with FTS5 indexes them, clears the mark, and recall finds them.

### Stale Index Is Refused

Without a built index recall is `TextIndexUnavailable` and writes keep no index; enabling builds it once; a stale mark makes recall refuse until the next write with FTS5 closes the gap.

### Rebuild Restores Recall Without Touching History

After the index is emptied, a rebuild restores identical now and history recall, while every `triple`, `term` and `tx` row and the event log stay unchanged.

### Migration To Format 2 Keeps Every Row

A file written by a format-1 build migrates to format 2 on open with every `triple`, `term` and `tx` row unchanged, recall then covers its strings, and a format-1 build refuses the migrated file.

### Recall Sees Speculative Strings

Recall inside `Db::with` finds the speculative strings, and neither a speculation nor a dry run leaves an index row behind.

### Recall Honors Budgets

Recall is one budgeted operation: a row budget smaller than the hits fails with `ResultLimitExceeded` (also through SPARQL), a limit within it succeeds, and a cancelled token fails with `Cancelled`.

### SPARQL And Cypher Share The Recall

`tm:textMatch` with score, rank and confidence bindings and `CALL tiramemsu.text.search` return the same hits in the same order as `View::text_search`; limit, mode, graphs and time clauses apply, and misuse of the SPARQL patterns is `InvalidQuery`.

### Bridge Text Recall

The bridge's `textSearch`, `rebuildTextIndex`, `enableTextIndex` and `textIndex` open option return hits with evidence (`null` for absent confidence) and reach SPARQL and Cypher.

Errors map to `TextIndexUnavailable`, `ResultLimitExceeded`, `InvalidQuery` and `InvalidArgument`.

## Storage Invariants

Checks of the SQLite-level guarantees in [[storage#Invariant Triggers]] and [[storage#Query Shapes]].

### Triggers Block Deletion

DELETE on `triple`, `term` or `tx`, a second retraction, and any change to statement content are rejected by the database even through a raw SQLite connection.

### Views Use Covering Indexes

`EXPLAIN QUERY PLAN` for the generated "now", "asOf", "validAt" and object-bound shapes names a covering `live_*`, `hist_*` or `valid_p` index.

### Speculation Leaves No Trace

After `db.with`, the triple, term and tx tables are unchanged. The `meta` id counters have advanced past every id allocated during speculation, so those ids are never reissued.

### Failed Transactions Leave No Trace

A transaction body that writes statements, terms and volatile values and then fails leaves `meta`, `term`, `tx`, `triple` and `volatile` unchanged on every host, and the next commit gets the next gap-free `t`.

### Engine Never Fires A Trigger

Random sequences of every write operation never make an invariant trigger abort, and the dictionary never holds two terms with the same `(tag, lex, dt, lang)`.

### Core Runs On A Minimal Host

The whole `tm-core` suite also runs on a host that declares no capability, and no SQL the core issues calls a user function, a virtual table or FTS5. See [[architecture#Executor]].

### Id Counters Are Bounded

With `next_stmt` seeded to 2⁴⁸ − 1 the statement is still allocated; at 2⁴⁸ assert and supersede fail with `IdSpaceExhausted { kind: STMT }` and leave no trace. `NODE`, `BNODE` and `TX` stop at 2⁴⁸ − 1 the same way.

## ObjectId

Checks of the codec in [[data-model#ObjectId]].

### Canonical Round Trip

For every tag, encode then decode returns the value. A value that can be inlined never gets a dictionary id.

### Order Within Tag

For INT, DATE and DATETIME, integer order of the ObjectIds equals value order, negative values included, under SQLite's signed comparison. For DATETIME, value order is the order of `id >> 15`.

### DateTime Keeps Its Offset

`"2026-03-01T12:00:00+02:00"` and `"2026-03-01T10:00:00Z"` get two ObjectIds that decode to their own lexical offsets. SPARQL `=` and Cypher `=` on them are true, and `sameTerm` is false.

### Reserved Tag Is Rejected

Tag 15 `SEALED` names a sealed dictionary term: an id no sealing wrote decodes to `InvalidTerm`, and no write position takes a sealed id directly. See [[time-model#Erasure]].

### Origin And Counter Split

`origin()` and `counter()` split the payload of `NODE`, `BNODE`, `STMT` and `TX` at bit 48, at the bounds 2⁴⁸ − 1 and 2⁶⁰ − 1; local ids keep their old value and other tags have no origin. See [[data-model#ObjectId#Origin Bits]].

### Foreign Origin Is Rejected

An id with origin 1 is refused with `Unsupported` naming the origin: as a skolem IRI, as a `Value`, as a raw id or eid in every write operation, in a read lookup and in a bundle import. Failed writes leave no trace.

## Query

Checks of [[query#Front Ends]] and [[query#Physical Planning#Path Engine]].

### Differential SPARQL Cypher

A corpus of equivalent SPARQL/Cypher query pairs over shared fixtures returns identical result multisets, after normalising for set-versus-bag semantics.

### openCypher TCK

The openCypher TCK (2024.3) runs end to end on `tm-cypher`. Scenarios expected to fail are listed with a reason in `crates/tm-cypher/tests/tck/allowlist.txt`, and the run fails on an unexpected failure and on an unexpected pass.

### Dual View Binds Same Eid

A Cypher relationship variable used in node position and a SPARQL `~ ?r` reifier bind the same eid for the same fact.

### Per Pattern Time Scopes

A query that mixes an `asOf(t)` pattern and a now pattern returns the before and after values of a superseded fact. In SPARQL, the `asOf` pattern sits in `SERVICE <tm:asOf/t>`, and a `tm:` IRI in `GRAPH` fails with a `Parse` error.

### SPARQL Golden Cases

Every case under `crates/tm-sparql/tests/golden` runs on a fresh database and is compared with the files next to the query: IR text, SPARQL JSON or N-Triples, or the error. A rejected request runs no SQL and opens no transaction.

### SPARQL W3C Subset

The manifest-driven runner executes the in-scope SPARQL 1.0, 1.1 and 1.2 categories on fresh databases, with `graphData` as named graphs. It fails on any failure not in `expected-deviations.toml`, and on any listed test that now passes.

### Skewed Joins Start Selective

With bound parameters on a skewed fixture, every golden BGP's plan starts from its most selective pattern, without an explicit `optimize()` call.

The fixture has one class holding 90 % of the nodes, a 50-row predicate and churned properties. It is loaded through the ordinary API, so the test also checks that statistics appear automatically. See [[query#Physical Planning#Join Ordering]].

### Unknown Constant Short Circuits

A pattern with a constant that is missing from the term dictionary empties its join, and the query runs no SQL statement and inserts no term. See [[query#Logical IR]].

### Set Semantics Dedupes Eids

Under `SetOfTriples`, parallel eids for one `(s, p, o)` match once unless the eid is bound, and duplicate removal is skipped for a predicate absent from `pred_multi`. See [[storage#Multi-Eid Predicates]].

### Isomorphism Excludes Reused Eids

Under `RelIsomorphism`, two relationship patterns of one match group never bind the same eid in a row, while `Homomorphism` and different match groups allow it. See [[query#Physical Planning#SQL Codegen]].

### Order By Decoded Value

`ORDER BY` sorts by decoded value across numeric kinds, dictionary and inline strings, and datetimes, with missing values first under `Unbound` and last under `Null3VL`. See [[data-model#ObjectId#Range Scans]].

### Paths Cross Layers

A path using `sys:subject` hops finds the entities behind a statement that a belief references.

### Unbounded Paths Are Capped

A Cypher `-[*]->` pattern without an upper bound stops at `max_hops` and does not fail.


### Statement Instants Come From The Tx Table

`tm:addedAt` and `tm:retractedAt` return the commit instants of `t_add` and `t_ret` as UTC date-times, under Now, History and `asOf` (which shows a later retraction), with one triple alias for a bound eid.

A constant with another offset compares by instant and seeks `tx_instant`, and an instant of no transaction or a constant of another kind matches nothing. See [[query#Views and Scans#Virtual Predicates]].

### Statement Instants Filter By Instant

A `FILTER` comparing `tm:addedAt` with a date-time constant in another offset keeps exactly the statements committed after or before that instant.

### Bitemporal Recipes In SPARQL

With a manual clock, "learned late" (`addedAt > validFrom`) and "recorded after it stopped being true" (`addedAt > validTo`) return the expected statements, and a constant instant finds every statement of that transaction.

### Cypher Statement Instants

`r.addedAt` and `r.retractedAt` read the commit instants on a relationship, its node form and in `USE HISTORY`, and a property map matches them.

`keys()` omits them, a stored `v:addedAt` stays reachable by CURIE, and `SET` or `REMOVE` of them is `Unsupported` and writes nothing.

### Bitemporal Recipes In Cypher

`r.addedAt.epochMillis - r.validFrom.epochMillis > $days * 86400000` finds statements learned more than N days late, and `r.addedAt > r.validTo` finds statements recorded after they stopped being true.

### Time Respecting Paths Match Brute Force

For random small graphs with random valid intervals and a random start instant, every mode equals an enumeration of all time-respecting walks within the hop bound.

`REACH` gives each end once with its shortest length and earliest arrival, `TRAIL` the edge-distinct walks with their arrivals, `ALL_SHORTEST` the minimal-length walks, and `ANY_SHORTEST` the lexicographically smallest of them per end. A property test.

### Time Respecting Scenarios

Hand cases of the hop rule, with the arrival each one expects in the modes it names.

An infection chain, a start instant that cuts early facts, same-instant chaining and its exclusive boundary, unbounded intervals, a longer walk that arrives earlier, a pair re-expanded with an earlier time, and shortest paths that avoid going back in time.

### Time Respecting Combines With Graphs And Layers

Virtual hops through layers keep the time, a stored hop after them still needs its fact to hold, a graph set and the view's `validAt` still filter every hop, and the arrival is the same through every surface.

### tm_path Arrival Column

`tm_path` makes a call time-respecting through a `timeRespecting` view part, returns `arrival` for `REACH` and `TRAIL` rows (NULL without the option), matches `View::path_with`, and rejects a malformed or repeated part with `tm_path: view:`.

### Time Respecting View Text

The `view` text parser accepts `timeRespecting` alone, with an RFC 3339 date or date-time or epoch milliseconds, in any order with the other parts and with the `tm:` prefix, and rejects a repeated or malformed part.

## Temporal Path Syntax

The SPARQL `SERVICE <urn:tiramemsu:tm:timeRespecting…>` scope with `tm:arrival`, the Cypher `MATCH TIME RESPECTING` modifier, and path completeness, from [[query#Temporal Path Syntax]].

### Reverse Order Does Not Match

Two consecutive facts that cannot be taken in non-decreasing valid time match as an ordinary path but not as a temporal one, in SPARQL (`ASK` and `SELECT`) and Cypher, and match again once a later fact allows the order.

### Virtual Hop Keeps The Arrival

A journey through `sys:subject` keeps the arrival instant across the virtual hop: the arrival at the subject is the support's start, not the statement's, the same in SPARQL, Cypher and the Rust API.

### Earliest Arrival Over Journeys

When a longer journey arrives earlier than a direct one, SPARQL reachability binds the earlier arrival, equal to the Rust API.

Cypher trails carry one arrival each and their minimum is the same; `shortestPath` binds the minimal-length journey's arrival.

### Parameterized Start Matches The API

For a range of epoch-ms starts, `SERVICE <…timeRespecting/$start>` with `SparqlOptions::params` and Cypher `AFTER $start` give the same endpoints and arrivals as `View::path_with`.

Literal integers and dates mean the same, and a missing parameter fails.

### Unbounded Arrival Is Unbound

With no start and no `v_from` on the way, the arrival is −∞: `None` in Rust, unbound in SPARQL, `null` in Cypher. A zero-length match, also from a constant in no statement, arrives at the start instant.

### Uses The Graph Scope And Snapshot

A temporal path reads in its scope's view: an as-of `SERVICE` (outside or inside the modifier) and Cypher `USE AS OF` see a fact retracted later, and `GRAPH` (outside or inside) keeps only member statements, as the Rust API on the same view.

### Row Shapes Are Unchanged

Without `tm:arrival` or `ARRIVAL AS`, `SELECT *` and Cypher columns are those of the query without the modifier, the Cypher rows of a chain that respects time are identical, and `tm_path` keeps a NULL `arrival` for ordinary calls.

### Completeness Tells Bound From Cap

With `path_max_hops = 3`, an unbounded Cypher `*` (also time-respecting) and `shortestPath` report `StoppedAtCap`, while an explicit `*1..2` and a search that runs out of states are `Exhaustive`.

SPARQL paths are `Exhaustive`, a query with no path region has no verdict, and `View::path_report` tells an explicit bound from `capped` and from a bound that leaves nothing to expand.

### State Guard Still Fails

Past `path_max_states`, a temporal SPARQL query, a temporal Cypher query and a time-respecting `View::path_report` fail with `PathLimitExceeded` instead of returning a prefix.

### Grammar Errors

Through the facade, malformed temporal syntax fails before anything runs, and a journey bound only at its end is `Unsupported` in both languages.

SPARQL: `tm:arrival` outside a scope, on a node that ends no temporal path or with a constant object, a scope with no path, a malformed start and the modifier in `FROM` are `Parse`. Cypher rejects a modifier without a variable-length relationship, `ARRIVAL` with two of them or with a bound name, `ARRIVAL` without `AS` and a float start; `OPTIONAL MATCH` keeps the row with a null arrival.

### SPARQL Scope Lowers To The Shared IR

The scope lowers to `PathPattern.time_respecting`, and outside it the IR is unchanged.

Covered: no start, an integer, a date (as its instant) or a `$parameter`, the arrival variable, inheritance through a nested time `SERVICE`, and a non-recursive path in the scope as a region.

### SPARQL Scope Grammar

Every malformed scope or `tm:arrival` pattern is a `Parse` error at lowering.

Covered: starts `soon`, `$` and `$1x`, the modifier in `FROM` or `GRAPH`, a scope with no path, `tm:arrival` outside a scope, on a node that ends no path or ends two, a variable bound by two `tm:arrival` patterns, and `timeRespectingly`.

### Cypher Modifier Lowers To The Shared IR

`TIME RESPECTING` adds the shared IR's modifier to the variable-length region, and an unbounded `*` carries the cap as `:hopCap` while a bounded one does not.

Covered: no start, an integer (also negative), `datetime`, `date` or a parameter as epoch ms, the arrival variable, a preceding match mode and `shortestPath`.

### Cypher Modifier Grammar

`compile` rejects every malformed modifier with `Parse`; the arrival is in scope afterwards, and `time` / `respecting` stay ordinary names.

Covered: no variable-length relationship, `ARRIVAL` with two of them, `ARRIVAL` without `AS` or without a name, `AFTER` without an argument or with a float or a string, and an arrival name already bound.

### Completeness Report Scopes

The thread-local completeness scope returns the least complete verdict of the searches it saw, nested scopes merge outward, and a verdict recorded outside any scope is dropped.

### Bridge Temporal Paths And Completeness

Through the JSON bridge, SPARQL `params` (an integer or an RFC 3339 time) gives the same arrivals as the `path` operation, and Cypher `AFTER $start` works with `params`.

`pathCompleteness` adds the verdict only when asked (`exhaustive` for SPARQL, `cap` for Cypher under `pathMaxHops`), `path` with `capped` and `completeness` returns the object form, and bad arguments are `InvalidArgument`.

## Named Graphs

Checks of [[data-model#Named Graphs]] across the core, the planner, SPARQL query and update, and Cypher.

### Membership Is Engine Owned

Asserting `sys:inGraph` through `Tx::assert` or `create` fails with `ReservedNamespace`, and a schema statement cannot be added to a graph. Nothing is written in either case. See [[data-model#Named Graphs]].

### Graph Names Are Validated

A literal or a transaction as graph name fails with `InvalidGraphName` on every graph method and writes nothing, while IRI, `NODE` and `BNODE` names work.

### Error Messages Name The Term

`InvalidGraphName`, `GraphNotFound` and `GraphExists` render messages that name the rejected term or graph.

### Statement Can Be In Many Graphs

One statement added to two graphs keeps one eid and gets two memberships, adding twice is idempotent, and a retracted statement cannot be added. The report lists memberships apart from statements.

### Remove And Clear Keep Statements

`remove_from_graph` and `clear_graph` retract memberships only, removing a non-member is a no-op, `create_graph` is idempotent, and `drop_graph` retracts the declaration and keeps other metadata.

### Views Apply To Membership

`graph_members` and `graphs` honour `asOf`, `history` and `validAt` for the membership, and the member statement must be visible in the same view.

### Cascade And Supersede Drop Memberships

Retracting a statement retracts its memberships with `ret_kind` cascade in the same transaction. Supersede and cardinality-one replacement do not copy a statement's own memberships to the replacement.

### Membership Lookups Use Live Indexes

`EXPLAIN QUERY PLAN` of `(p = sys:inGraph, o = g)` and `(s = eid, p = sys:inGraph)` shows index seeks with no table scan and no new index. After churn and `ANALYZE` the graph lookup uses `live_pos`, and `sqlite_stat4` has samples for it.

### Membership Matches A Model

For random adds, removes, clears and retracts, `graph_members` of every graph equals a model of `(eid, graph)` pairs now and as of every earlier transaction.

### Graph Selector Text And Validation

The IR text form prints `:graph` for a set or a variable, the variable is in scope, and an empty set, a variable in a set or a selector on a virtual predicate is invalid.

### Graph Selector Lowers To Membership Join

A graph selector of one graph, several graphs or a variable runs as a membership join in the pattern's view. A statement in two listed graphs matches once, and `Var` gives a row per membership.

An unknown graph matches nothing, and no internal variable reaches the result.

### Graph Selector SQL Snapshots

The generated SQL for a graph set of one, of several and a variable, and for a membership under `asOf`, matches the stored `insta` snapshots.

### Small Graph Seeks First

With an 1 800-member graph and a 3-member graph over the same statements, a pattern restricted to the small graph starts its plan from the membership scan, after `ANALYZE` (D19).

### GRAPH Selects By Membership

`GRAPH <g>`, `GRAPH ?g` (one row per membership), a bound graph variable, nested `GRAPH` and an unknown graph give the rows of the spec, and a statement in no graph has no graph.

### Default Graph Is The Union

Without `FROM`, a query sees every statement once, a statement in two graphs appears once, `FILTER NOT EXISTS { ?e sys:inGraph ?g }` selects statements in no graph, and a store without graphs behaves as before.

### Dataset Clauses

`FROM` narrows the default graph to the union of the listed graphs, `FROM NAMED` limits `GRAPH` for constant and variable names, and a time IRI may sit beside a graph IRI.

### Graphs Combine With Service Scopes

`SERVICE <tm:asOf/t> { GRAPH <g> { … } }` and `GRAPH <g> { SERVICE … }` read membership and statement in the scoped view, and a `tm:` IRI as a graph name still fails with a `Parse` error that names `SERVICE`.

### Graph Metadata Is Ordinary Triples

Triples about a graph node are written and read like any triple, are visible in the default graph, and are not members of the graph.

### Membership Carries Layers

A membership is a statement: `~ ?m {| … |}` annotates it, and a statement annotated inside `GRAPH` follows the graph while its annotation triples read the default view.

### Duplicates Follow Memberships

A statement in two graphs appears once in the default graph and once per membership under `GRAPH ?g`, also for a predicate that holds parallel eids.

### Membership Is Bitemporal In SPARQL

`asOf` shows a past membership, `history` lists a removed one, `validAt` honours a bounded membership, and a plain delete retracts a statement together with its memberships.

### Property Paths Run Inside Graphs

A recursive path under `GRAPH <g>`, `GRAPH ?g` (enumerated, bound by a triple pattern, or bound outside the block), `FROM` and `FROM NAMED` follows only member statements, also in an update `WHERE`.

A non-recursive path puts the graph on each triple of its translation, and the same path outside a graph reads the union.

### Zero Length Paths Per Graph

A nullable path gives its zero-length match once per graph in scope: once per graph under `GRAPH ?g` (also for a term in no statement), once under `GRAPH <g>` even for a graph with no member, and once for a `FROM` default graph.

### Graph Paths Under asOf

After a membership is removed, `GRAPH <g>` paths stop at it now, `SERVICE <tm:asOf/t>` still follows it, and `GRAPH ?g` enumerates the graphs of the view it runs in.

### Paths Cross Layers Inside Graphs

Virtual `sys:subject` and `sys:object` hops inside `GRAPH <g>`, forward and inverse, step only from and to statements that are members of `g`, and `GRAPH ?g` binds the one graph the whole path lies in.

### Graph Scoped Paths Follow Membership

Through `View::path_with`, a graph set confines every mode to member statements. A statement in two listed graphs is one hop, zero-hop rows ignore the set, and memberships are read in the hop's view (`asOf`, `history`).

### Graph Scoped Virtual Hops

A virtual hop needs the statement whose part it steps to or from in the graph set, in both directions, and a store that never wrote `sys:inGraph` gives only zero-hop rows.

### Graph Filter Fetch Uses An Index Seek

With a graph set, every fetch shape under `now`, `asOf` and `history` holds the membership `EXISTS` with no data in its text, and `EXPLAIN QUERY PLAN` shows a covering-index seek for the membership. The SQL and plans match `insta` snapshots.

### tm_path Graphs Argument

`tm_path` takes one graph as an integer, several as JSON text, NULL as no filter, `'[]'` as the empty set and a column as a correlated graph, keeps the pushed-down end, and rejects a malformed `graphs` with `tm_path: graphs:`.

### Path Graph Selector Text And Validation

The IR text form of a path prints `:graph` for a set or a variable and nothing for `Any`, the variable is in scope, and an empty set or a variable in a set is invalid.

### Path Graph Selector SQL Snapshots

The planner passes a set of one graph as an integer and several as JSON text, correlates a variable bound by a joined pattern and enumerates an unbound one, matching `insta` snapshots, and a path without a selector keeps its five-argument call.

### Graph Names Are Rejected When Invalid

A transaction IRI as graph name, in `GRAPH`, `FROM`, `CREATE` or a template, and a graph variable bound to a literal, fail with `InvalidGraphName` and write nothing.

### SPARQL Insert Into A Graph

`INSERT DATA` and templates into a graph assert the statement and a membership idempotently, an already-live statement only gains a membership, `GRAPH ?g` templates use the `WHERE` binding, and an unbound graph variable is a `Parse` error.

### SPARQL Delete From A Graph

Deleting in a `GRAPH` block retracts the membership only, a non-member or unknown graph is a no-op, and a plain delete retracts the statement and every membership.

### SPARQL WITH And USING

`WITH` sets the graph of templates and scopes the `WHERE`, `USING` and `USING NAMED` scope the `WHERE` default and `GRAPH`, and a time IRI as a data-block graph is a `Parse` error.

### SPARQL Graph Management

`CREATE`, `CLEAR`, `DROP` with `GRAPH` and `NAMED`, `SILENT`, `GraphNotFound` and `GraphExists` behave as specified: `CLEAR` keeps statements and `DROP` also drops the declaration but not other metadata.

### Graph Updates Fail Atomically

A failing graph operation or a rejected `LOAD`, `ADD`, `MOVE`, `COPY`, `CLEAR DEFAULT` or `DROP ALL` aborts the whole request and stores nothing.

### SPARQL Membership Predicate Is Engine Owned

`INSERT DATA` of a `sys:inGraph` triple is `ReservedNamespace`, a schema statement in a `GRAPH` block is rejected, and memberships are readable in SPARQL.

### Cardinality One Drops Old Memberships

A cardinality-one replacement written into a graph retracts the old statement and its membership with kind cardinality, and the new statement is a member.

### A Statement Holds A Subgraph

A live statement is a graph name: `add_to_graph` with a statement graph is idempotent, `remove_from_graph` and `clear_graph` keep the members, and a retracted statement graph fails with `NotLive` and writes nothing.

### Retracting A Statement Graph Keeps Its Members

Retracting a statement that names a graph cascades to its memberships in the same transaction and leaves the members live; `asOf` before the retraction still shows the members.

### Supersede Carries The Contents Of A Statement Graph

Superseding an edge replays the memberships of its graph onto the new eid with the members keeping their eids, while the edge's own membership in another graph and a superseded member's membership are dropped.

### SPARQL Statement Graphs

`GRAPH <urn:tiramemsu:stmt:n>`, `GRAPH ?e` bound by `~ ?e`, `FROM`, a template graph bound to a statement and `CLEAR GRAPH` work on a statement graph; deleting the edge empties the graph, keeps the members, and blocks new contents.

### Cypher Keeps One Graph

`USE GRAPH g1 MATCH …` and `USE g1 …` fail with `Unsupported("USE GRAPH")` before any write, and the time forms of `USE` are unaffected.

## Recipes

The queries of [[recipes]], run on small fixtures in `crates/tiramemsu/tests/recipes.rs`. They guard combinations of features, not one feature.

### Evidence Chains Travel In Time

A path from a belief through `v:supportedBy/v:derivedFrom*` returns the retracted derivation under `SERVICE <tm:asOf/t>` and not now, and `v:supportedBy/sys:subject` reaches the subject of the supporting fact.

### Provenance From Transaction Metadata

Facts are selected by the `sys:author` of the transaction that added them, and a retracted fact is joined to the `sys:reason` of the transaction that retracted it, in the history view.

### Edit Lineage Follows Supersedes

After two supersedes, `sys:supersedes+` from the current root returns both earlier versions, from a reifier variable and from the root's skolem IRI.

### Contradictions Between Sources

Two authors' facts with the same subject and predicate, different objects and overlapping valid time are reported once; a later episode that overlaps neither is not.

### Signed Opinions On A Disputed Fact

Two sources hold opposite signed certainties on one fact. At a cut before a withdrawal both appear, and after it only the source that did not withdraw remains.

### Metagraph Containers Nesting And Fold

Nested graphs through `within*` and `GRAPH ?g` (also in Cypher, under a cycle and `asOf`), fold by `INSERT … WHERE`, an edge holding a subgraph through a supersede and a retraction, and n-ary role statements.

## Query Provenance

Tests of per-row SPARQL provenance: which stored statements produced each solution. See [[query#Front Ends#SPARQL#Query Provenance]].

### Provenance Lists Matched Statements

A row lists the eids of its BGP statements, of a matched `OPTIONAL` part (none when absent), of the `UNION` branch taken, of annotation and reifier triples, and of each hop of a fixed-length path.

### Tested Statements Are Not Cited

Statements only tested by `FILTER EXISTS`, `FILTER NOT EXISTS` or `MINUS` are not listed, a virtual predicate adds no eid, and a recursive path region contributes nothing.

### Distinct Merges Provenance

`DISTINCT` merges rows equal on the projected variables and unions their eids; `LIMIT` and `OFFSET` after `DISTINCT` count merged rows in `ORDER BY` order, and `REDUCED` keeps each row.

### Groups And Subqueries Union Provenance

A group lists the union over its input rows (an empty list for a group over no rows), `HAVING` keeps it, and plain, `DISTINCT` and grouped subqueries carry their eids into the outer row.

### One Triple Lists All Its Eids

Several visible eids with one `(s, p, o)` give one row listing all of them, a reifier still gives one row per eid, and a valid-time view or a retraction narrows the list to the visible eids.

### Graphs Cite Memberships

`GRAPH <g>`, `GRAPH ?g` and a single `FROM <g>` list the statement and its `sys:inGraph` membership; several `FROM` graphs list the statement only.

### Time Scopes Cite Past Statements

A pattern in `SERVICE <tm:asOf/N>` lists the eid it matched then, even though that statement is retracted in the current view.

### Provenance Is Off By Default

`sparql` and `sparql_with` without provenance give equal results and byte-identical JSON; with it only the `"provenance"` member is added, and `ASK`, `CONSTRUCT` and updates fail with `Unsupported` and write nothing.

### Stale Answers Are Detectable

After a cited statement is retracted, it is missing from the current view's statements and `tm:txRetracted` on the history view names the retracting transaction.

### Provenance Keeps The Solutions

Every `SELECT` of the differential corpus returns the same rows with and without provenance, and every cited eid is visible in the view the query read.

### Provenance Is Sound

Property test: for random data with parallel statements and random BGPs, provenance never changes the rows, cited eids are visible, and a fresh store holding only the cited statements reproduces each row.

### Provenance Eids Keep Set Semantics

A `~prov` eid variable binds the canonical eid and keeps the canonical-eid predicate, so parallel statements still match once; a user eid variable matches each eid.

### Instrumentation Binds Hidden Eids

The provenance pass gives each stored pattern a hidden eid column, reuses a reifier's variable, and skips `EXISTS`, `MINUS` and virtual predicates.

### Provenance JSON Member

The SPARQL JSON document gains a `"provenance"` member between `head` and `results` only when provenance is present, and still parses as SPARQL 1.1 JSON results.

### Bridge Returns Provenance

The JSON bridge `sparql` operation with `"provenance": true` returns a `"provenance"` array parallel to `"rows"`, omits it otherwise, and rejects a non-boolean argument.

### Provenance Reports Its Gaps

A recursive path puts `ProvenanceGap::RecursivePath` in `Solutions::provenance_gaps` and makes `provenance_complete()` false; fixed-length paths stay complete, a text match cites its statement, and plain queries report no verdict.

### Query Only Refuses Updates

With `SparqlOptions::query_only`, `INSERT DATA`, `DELETE WHERE` and `CLEAR` fail with `Unsupported("update in a query-only call")` before any transaction, while `SELECT` and `ASK` still run.

### Bridge Reports Provenance Gaps And Query Only

The bridge `sparql` operation returns `"provenanceGaps"` beside `"provenance"` (`["recursivePath"]` for a `+` path), and `"queryOnly": true` refuses an update with `Unsupported` and commits nothing.

## Typed Layers

Checks of the `sys:subjectType` flag of [[data-model#Predicate Schema]] in the core, through both front ends and through the JSON bridge.

### Subject Type Constrains Subjects

A `sys:STMT` predicate accepts a statement subject and rejects a node with `SubjectTypeMismatch` naming the predicate, the tag IRIs and the tag, on assert and create, leaving no trace.

Several values mean any-of and accumulate, the flag takes effect within its transaction, and the check runs after the value type and before cardinality-one replacement.

### Subject Type Values Are Validated

The five subject tags are accepted as values, while a literal tag, an unknown tag, a datatype IRI or a string fails with `ValueTypeMismatch` for `sys:subjectType`, and a `sys:` subject is `ReservedNamespace`.

### Subject Type Changes Are Checked Against Live Data

The first value over node-level data, and retracting or superseding one of several values, fail with `SchemaConflict` listing the violating eids.

This holds for `retract_matching` too. Retracting the last value lifts the constraint, also after a schema read earlier in the same transaction.

### SPARQL Respects Typed Layers

`INSERT DATA` of a node-level triple on a `sys:STMT` predicate fails with `SubjectTypeMismatch` and the whole request writes nothing, while an annotation `{| v:confidence 0.8 |}` is accepted.

### Cypher Respects Typed Layers

`CREATE` and `SET` of a node property on a `sys:STMT` predicate fail with `SubjectTypeMismatch` and write nothing, while `SET r.confidence` on a relationship is accepted.

### Bridge Reports Subject Type Mismatch

A `transact` call that violates `sys:subjectType` fails with code `SubjectTypeMismatch` and commits none of its operations.

## MCP Adapter

The `tiramemsu-mcp` stdio server of [[api#MCP Tools]]: configuration, write policy, typed tools, bounded auditable queries and the JSON-RPC layer, in process and through the binary.

### Command Line Configures The Server

`--db`, `--read-only`, `--text-index` and the budget flags map to `Config`, `0` turns a bound off, the defaults bound every call, and a missing `--db`, an unknown flag or a bad number is refused.

### Read Only Refuses Writes Before A Transaction

In read-only mode `supersede`, `assert`, `confirm` and `import_bundle` fail with `ReadOnly` before their arguments are parsed, the history rows and last transaction are unchanged, and `tools/list` offers only the read tools.

### Requests Cannot Name Another Database

A tool argument named `path`, `db`, `database` or `file` fails with `PathNotAllowed`, any undeclared argument or the language `sql` is `InvalidArgument`, and no other file is created.

### Repeated Assert Returns The Existing Statement

Asserting the same fact again with overlapping valid time returns the first eid with `new: false`; `confirm`, `supersede` (then `NotLive` on the old eid), `dependents` on an as-of view and `graph` keep their existing semantics.

### Malformed Bundle Commits Nothing

`import_bundle` with an unknown format, a non-object or a broken statement fails with `InvalidArgument` and leaves history unchanged, while the exported bundle imports into a fresh memory.

### Query Reports View And Provenance Coverage

A `+` path query reports coverage `incomplete` with gap `recursivePath`; a plain `SELECT` on an as-of view echoes that view and is `complete`; `ASK`, Cypher and `provenance: false` are `unavailable`; provenance on `ASK` is `Unsupported`.

### Queries Cannot Write

The `query` tool refuses SPARQL `INSERT DATA` and `DELETE WHERE` and a Cypher `CREATE` with `Unsupported`, and the store stays empty.

### Budget Errors Leave The Server Serving

A query past `--max-rows` fails with `ResultLimitExceeded` as a tool error and the next request runs; a 1 ms deadline gives `DeadlineExceeded`; a missing text index gives `TextIndexUnavailable`.

### Protocol Handshake And Errors

`initialize` echoes a supported revision and answers an unknown one with `2025-06-18`, `structuredContent` appears from that revision on, notifications get no answer, and parse, method, tool and request errors carry their JSON-RPC codes.

### Stdio Session End To End

The binary started with `--db` and `--text-index` answers a full session line by line over stdio (handshake, list, assert, a parse error, a query with provenance, text search) and exits cleanly when stdin closes.

### Resources And Prompts Are Advertised

Every negotiated revision's `initialize` advertises resources with subscriptions and list changes and prompts, and resource templates and prompts carry `title` only from `2025-06-18`.

### Notifications Follow The Response

Over `serve`, a notification caused by a request is written after that request's response, and a request before `notifications/initialized` queues no notification.

### Subscriptions Are Capped And Follow Branches

A session holds at most 256 subscriptions, a repeated subscription is not a new one, and a subscribed fork answer is notified by a write on that fork but not by one on the main memory.

### Prompts Name Only Listed Tools

Under the default, read-only, `--allow-merge` and `--allow-revert` configurations, every tool name a prompt's text puts in backticks is in that configuration's `tools/list`.

Every step's example arguments also include each argument that tool's schema requires.

## Saved Answers

Saved answers and conservative invalidation (`add-saved-answer-invalidation`): identity, recheck and stale marks, replayable checkpoints, refreshes and the format-3 migration ([[query#Saved Answers]]).

### Save A Parameterized Query

A Cypher answer with parameters (string, integer, offset date-time, list) on an as-of, valid-at view is recovered unchanged after reopening.

Its refresh uses the saved `@vocab` even after the database's changed, and SPARQL with parameters is refused.

### Negative Condition Requests Recheck

An answer using `NOT EXISTS` reports `negativePattern`; inserting a statement that matches the negated pattern marks it `recheck` with the insertion event, and the refresh drops the row.

### Additional Matching Row Requests Recheck

A new statement that adds a row to a saved current-view `SELECT` marks it `recheck` with that event while every cited statement is still live; the checkpoint stays until the refresh lists both rows.

### Retracted Support Marks Stale

An explicit retraction of a cited statement upgrades `recheck` answers to `stale` with the retract event, a supersede is reported with kind `supersede`, and answers already stale are not reported again.

### Restart Replays Without Duplicates

After reopening, the check reports a retraction made after the persisted cursor exactly once and nothing on later checks; a copy of the file whose consumer never ran reaches the same record by replay.

### Failed Refresh Keeps Stale

A refresh under a cancelled budget fails with `Cancelled` and leaves the old result, the stale mark, its event and the checkpoint, recording the error; a later check does not clear it, and only a successful refresh does.

### Fixed Historical Views Stay Fresh

As-of answers at a past transaction or instant have no coverage reason and stay fresh across retractions and insertions; an as-of point after the head is mutable, and `NOW()` or Cypher `datetime()` answers become `recheck` with cause `clock`.

### Coverage Reasons Are Explicit

Recursive paths, `FILTER EXISTS`, `MINUS`, virtual predicates, `ASK` and Cypher (with `volatile` when node properties are read) report their reasons; updates, `CONSTRUCT` and an empty name are refused.

### Saved Answers Never Touch History

Saving, checking, refreshing and deleting answers leave the counters, `tx`, `triple` and the event log unchanged; a volatile-only transaction marks `recheck` with cause `transaction`.

The calls refuse to run during a bulk import or inside a transaction.

### Migration To Format 3 Keeps Every Row

Opening a format-2 file migrates it to format 3 with the saved-answer tables and leaves every `triple`, `term` and `tx` row byte for byte, also after an answer is saved.

### Bridge Saved Answers

The JSON bridge saves SPARQL and parameterized Cypher answers with results shaped like live calls, and reports a supersede once as `stale`.

A cancelled refresh keeps the mark, a successful one clears it, and argument and missing-name errors keep their codes.

### MCP Saved Answer Tools

The MCP `save_answer`, `check_answers`, `saved_answers` and `refresh_answer` tools mark a superseded answer stale once and refresh it; an update is `Unsupported`, and read-only mode offers only `saved_answers`.

## Cyclic Joins

The native cyclic-join operator of [[query#Physical Planning#LFTJ]] against the SQL route on the same file: rows and multiplicities, routing with reasons, budgets and the triangle harness. Tests are in `tm-exec/tests/lftj.rs` unless noted.

### Parallel Statements Match SQL

Over a cyclic graph with parallel statements, set semantics, bag semantics, a bound eid, and a filter, `DISTINCT` and a count above the region return the SQL rows with the same multiplicities, and bag rows outnumber set rows.

### Cypher Bag Of Eids Matches SQL

Cypher semantics with relationship isomorphism inside the region, bound relationship variables and a fourth grouped pattern match SQL; isomorphism removes rows, and Cypher text returns the same bag on both handles.

### Mixed Temporal Views Match SQL

Triangles whose patterns mix now, as-of, history and valid-at views over a history with retractions and bounded valid times match SQL in set and bag modes, with several non-empty mixes.

### Graph Membership Matches SQL

A `GRAPH` constant and a `GRAPH ?g` variable on every pattern, read as membership access paths, match SQL, the variable form also under bag semantics.

### Provenance Matches SQL

SPARQL text routes natively, explain lists the call with its query-plan rows, and rows with `provenance` eids equal the SQL route's.

### No Installed Operator Falls Back

A query engine with LFTJ enabled and no registered operator keeps the region in SQL with `LftjUnavailable` and returns the SQL rows.

### Unsupported Region Stays SQL

A cycle closed only through `OPTIONAL` (IR and SPARQL text) and a cycle through a virtual predicate stay SQL with `LftjUnsupportedShape`, and acyclic BGPs carry no note.

### Optional Side Composes

A pure cycle on the optional side of a `LEFT JOIN` is its own native region, materialised once through its unflattened derived table, and the composed query matches SQL.

### Estimate Policy Gates Routing

A threshold one above the largest pattern keeps SQL with `LftjBelowEstimate`, the exact count routes natively, and a pattern's own as-of view counts its statements in that view.

### Disabled By Default

Default options leave LFTJ off: cyclic regions report `CyclicLftjDisabled`, the SQL has no `tm_lftj` call, and the table function is not installed.

### Cancellation Returns No Rows

A token cancelled as the statement starts fails the native join with `Cancelled`, a passed deadline with `DeadlineExceeded`, and every pooled reader answers in full afterwards.

### Result Limits Apply

A row budget below the triangle count fails with `ResultLimitExceeded(Rows)`, a byte budget with `ResultLimitExceeded(Bytes)`, and a budget equal to the count returns every row.

### Random Histories Match SQL

Property test: random transactions of creates (parallel statements included) and retractions over two predicates, with a random view per pattern, match SQL in set, bag and isomorphism modes.

### Triangle Harness Verifies Counts

`tiramemsu/tests/lftj_triangles.rs`: the `examples/triangles.rs` harness loads uniform, skewed and layered graphs, refuses to time unless both routes count the same triangles, and counts a layered graph exactly.

### Bridge Exposes LFTJ Routing

The JSON bridge's `lftj` and `lftjMinRows` open options route natively or report `lftjBelowEstimate`, `explainSparql` names kinds and notes, rows equal the SQL route, and bad options and updates keep their codes.

### Bindings Expose LFTJ Routing

Node: `Database.open(path, { lftj, lftjMinRows })` and `View.explainSparql` report `cyclicLftjDisabled` by default and `lftjNative` when enabled, with identical rows.

### Python Exposes LFTJ Routing

Python: `Database(path, lftj=, lftj_min_rows=)` and `View.explain_sparql` report the default note, the native route and the estimate fallback, with identical rows.

## Memory Conflict Review

Spec `memory-conflict-review`: read-only conflict inspection and noncommitting bundle import previews. Facade tests are in `crates/tiramemsu/tests/memory_conflict_review.rs`.

### Disjoint Valid Times Are Not Conflicts

Distinct objects in nonoverlapping half-open intervals are not reported; overlapping ones are, with the exact overlap windows, and a valid-time view narrows the question to one instant.

### Parallel Equal Objects Are Support

Parallel statements with the same object never conflict; next to a different object they are listed together under one value, each with its own source layer.

### Conflict Evidence Is Attributed

Each statement carries its eid, valid time, asserting transaction and instant, stated confidence or `None`, confirming transactions, authors and sources of those transactions, and its source layer; custom layer predicates apply.

### Conflicts Follow The View And Filters

Subject, predicate and limit filters work, `sys:` predicates are skipped unless named, a declared multi-valued predicate is flagged but not an error, as-of views keep past conflicts, history is `Unsupported` and budgets apply.

### Inspection Never Writes

Repeated inspection leaves history, the event log, the live set and the `meta` counters unchanged; inside a speculation it sees the hypothetical value and keeps nothing.

### Preview Reports Schema Violations

A bundle that breaks `sys:unique` previews with a `UniqueViolation` failure, no import and no report, and writes no graph row; the real import fails the same way atomically.

### Preview Refuses Malformed Bundles

A bundle with a dangling reference fails with `InvalidTerm` and a reference cycle with `Unsupported`, and neither leaves a trace.

### Successful Preview Changes Nothing

A preview lists reused and proposed statements, cardinality-one retractions and the burned ids with its scope, leaves history and the event log unchanged, consumes no transaction number, and later writes never reuse a burned eid.

### Application Revalidates

After a successful preview another write takes the unique value: applying fails with `UniqueViolation` and commits nothing; once the state allows it, applying commits the whole bundle in one transaction.

### Bridge Conflicts And Previews

The JSON bridge's `conflicts` returns overlaps and evidence, honors filters, refuses history and unknown options; `previewBundle` reports success, a schema failure as data and a malformed bundle as `InvalidTerm`, writing nothing.

### MCP Conflict And Preview Tools

The MCP `conflicts` and `preview_bundle` tools are offered in read-only mode, echo the view, check their arguments, and leave history and the last transaction unchanged, while `import_bundle` stays a refused write tool.

### Node Exposes Conflict Review

Node: `View.conflicts(opts)` decodes terms and evidence, and `Database.previewBundle(bundle, budget)` previews without committing before `Tx.importBundle` applies.

### Python Exposes Conflict Review

Python: `View.conflicts(...)` returns `Conflict` dataclasses, refuses history, and `Database.preview_bundle(...)` reports a schema failure as data and a success with burned ids and scope.

## Optional Query Frontends

Spec `optional-query-frontends`: runtime smoke tests that run in every facade feature combination, in `crates/tiramemsu/tests/feature_matrix.rs` ([[architecture#Crates#Cargo Features]]).

`scripts/feature-matrix.sh` adds the dependency assertions (`cargo tree -e normal`) and the cross-build file handoff; CI runs it for core, exec, sparql, cypher, default and the bindings.

### Core Operations In Every Build

Whatever the features, a fact asserted and corrected reads back the same in the now, as-of, history and valid-time views, the file records the current storage format, and a reopened file shows the same story.

### Bundle Formats Without A Parser

A core-only build writes a bundle as JSON and RDF 1.2 N-Triples, reads the JSON back to an equal bundle, previews and imports it into another database, and renders RDF terms from `tm-core`.

### Recent Core Features In Every Build

Text recall, conflict review, bulk import with its write lease, row limits and cancellation all work in the core tier, without the query engine.

### One File Across Builds

With `TIRAMEMSU_HANDOFF` set, a file written by one combination is read by the default build (and the reverse) with identical views; a SPARQL build also queries it.

### Shared Execution Without A Parser

With `exec` alone, paths and path reports evaluate with the engine options, and a database opened with `query_engine: false` refuses paths with `Unsupported`.

### SPARQL Only

With `sparql`, updates, property-path queries and `explain_sparql` run on the shared engine; in the sparql-only combination the script asserts that no Cypher parser is linked.

### Cypher Only

With `cypher`, `Db::cypher_write`, a variable-length `MATCH` and `TxCypher` inside `transact` run; in the cypher-only combination the script asserts that no SPARQL parser is linked.

### Default Surface

The default build keeps both front ends and saved answers: a SPARQL insert is read by Cypher and a saved SPARQL answer starts fresh.

## WASM SQLite Host

Spec `wasm-sqlite-host`: the WebAssembly host in `crates/tm-wasm/tests` and its binding in `bindings/wasm/tests` ([[architecture#WebAssembly Host]], [[bindings#WebAssembly]]).

`native_host.rs` runs the host natively on files beside `tm-rusqlite`; `wasm_host.rs` runs it in WebAssembly under Node.js on the memory VFS; `opfs.rs` runs it in a dedicated worker in headless Chrome. CI's `wasm` job runs all three and `scripts/wasm-interop.sh`.

### Probed capabilities

The native probe declares `functions`, `vtab` and `fts5`, `stat4` exactly when `PRAGMA compile_options` lists it, and never `reader_pool`; a database on the host has no readers.

### Core-only runtime

A host limited to the `tm-core` tier refuses a query engine with `MissingCapability` before creating the file, runs transactions, views, history and bundles, and exposes no registration hooks.

### Native operator support

With the engine on, every scalar and aggregate UDF and the `tm_path`, `tm_text`, `tm_lftj` and `rarray` table functions are registered on the writer, and SPARQL, paths, Cypher and text recall run.

### Unsupported journal

`Journal::Wal` on a database the runtime keeps in another mode fails with `MissingCapability` naming both modes; memory and OPFS storage are `Unsupported` natively; each policy holds its mode after the engine's WAL switch.

### Native interchange

A file the WASM host wrote opens with `tm-rusqlite` with identical terms, statements, transactions and id counters; the native host continues it, closes without a `-wal`, and the WASM host opens it again.

### Byte export and import

`export_file` returns the committed bytes and `import_file` stores them as a new file that opens natively with the same rows; importing over an existing file or importing non-database bytes fails.

### Interrupted write

A child process dies with `abort` inside a large uncommitted transaction, leaving a hot journal; reopening rolls it back to the committed fixture, no term of the lost transaction survives, and numbering continues.

### Restart

After a commit and a close, a reopened database shows the fact and the next transaction is number 2.

### Cross-target handoff

Native side of `scripts/wasm-interop.sh`: writes the fixture and its row dump for the WebAssembly build, then opens the file the WebAssembly build exported, compares it row for row and continues it.

### WebAssembly capabilities

In WebAssembly the probe finds functions, virtual tables and FTS5 but no STAT4 and no readers (`THREADSAFE=0`); statistics still work, and reopening a file without STAT4 samples fills `sqlite_stat1`.

### WebAssembly core-only runtime

On the memory VFS, a host limited to the `tm-core` tier refuses the engine with `MissingCapability` and runs the fixture history.

### WebAssembly operator support

On the memory VFS, the query engine registers every function and table function and SPARQL, paths, Cypher and text recall run in WebAssembly.

### WAL refused on the memory VFS

`Journal::Wal` on the memory VFS fails with `MissingCapability` because SQLite keeps `delete`; OPFS without the installed VFS and file storage in WebAssembly fail explicitly too.

### WebAssembly byte export and import

A memory-VFS file exports as SQLite bytes, imports under a new name (not over an existing one) with identical rows, and continues its numbering.

### WebAssembly interrupted write

The storage contents captured while a write is open, as a stopped worker leaves them, reopen as exactly the committed state, without the uncommitted fact, and numbering continues.

### WebAssembly restart

On the memory VFS, a closed and reopened database shows the committed fact and the next transaction is number 2.

### WebAssembly side of the handoff

With `TM_WASM_INTEROP_DIR` set, imports the native file through Node's `fs`, matches the native row dump, commits one more transaction and exports the file and its dump; skipped otherwise.

### OPFS in a worker

In a dedicated worker, OPFS refuses `Journal::Wal`, keeps commits across a close and reopen with the query engine on, and the storage captured during an open write reopens as the committed state.

### Worker binding

The binding's `Worker` serves the JSON bridge on the WASM host: transactions, a property-path SPARQL query, capabilities JSON, and export and import of the file as a new database that continues numbering.

### Worker refusals

Budgets, bulk import operations and `cancel` are refused with `Unsupported`; a worker without the engine refuses queries; a `wal` journal the runtime cannot keep fails at open with `MissingCapability`.

### Worker configuration

Unknown storages, empty paths, a missing journal, unknown fields, reader options and a non-boolean `queryEngine` are `InvalidArgument`; memory storage on a native target is `Unsupported`.

### JavaScript API

Through wasm-bindgen in WebAssembly: `runtimeInfo`, `Database.open`, `call`, `capabilities`, thrown `tiramemsu:{code,message}` errors, `exportFile`, `close`, then `importFile` and a reopened copy.

### JavaScript journal errors

`Database.open` rejects a `wal` journal on memory storage with `MissingCapability`, and OPFS outside a dedicated worker with `MissingCapability` naming OPFS.

## Conformance Repairs

Regression checks cover the four integrity gaps identified by the paper review on both SQLite hosts, plus correction substitution and migration boundaries.

### Statement Endpoints Must Be Live

Ordinary assertion and creation reject retracted and unknown statement endpoints in either position, without leaving transactional changes.

### Dropped Membership Layers Are Not Replayed

Correction excludes foreign memberships and their recursively dependent annotations. Every retained statement reference names an allocated occurrence.

### Direct SQL Cannot Backdate Statements

Raw insertions and retractions cannot use committed or unknown transaction dates. Engine insertion followed by retraction in the same transaction remains valid.

### Correction Remaps Patched References

A patched object naming a retained cascade member is substituted to its fresh copy. The resulting cycle is complete and live.

### Invalid Correction Endpoints Roll Back

Correction rejects self-reference, missing targets, dropped endpoints and dropped roots, preserving the pre-operation database snapshot.

### Format Three Migrates Date Guards

Opening a format-3 file adds both date guards, advances the format, preserves original rows and rejects subsequent backdated graph writes.

### Cardinality Cannot Retract A New Endpoint

A cardinality-one replacement whose cascade removes the proposed new endpoint is rejected; transaction rollback restores the original root and dependent layer.

## Export Boundary

Engine traces for the Statement Graph export paper: both corrections of its running example, checked with a test-local kernel (least fixpoint of the reference operator) on both SQLite hosts.

### Full History Is Closed

After a valid-time correction the full history is closed and wholly exportable, while the current snapshot is not closed because lineage targets the retracted route.

### Snapshot Kernel Drops Dangling Lineage

The kernel of the current snapshot keeps the replayed route and annotation and omits exactly the `sys:supersedes` lineage row.

### History Kernel Drops Only Replay Cycles

An object patch naming the annotation replays into a two-cycle; the history kernel omits the two live replayed rows and the lineage row and keeps the pre-correction rows.

## Review Fixes

Regressions for the 0.4.1 fixes of the 2026-10-10 review (`docs/project-review.md`): cascade batching, the term cache policy, the bounded writer wait, LFTJ memory and binding node refs.

### Batched Cascade Keeps Its Order

Superseding a statement with 1 200 layers, some with their own layers, loads its cascade in chunked queries yet replays every layer onto the new root with new eids in the original order, and leaves no old member live.

### Term Cache Survives A Burst

A warm set used twice stays cached while thousands of terms used once pass through, and the cache never holds more than twice its capacity ([[storage#Term Dictionary]]).

### Bounded Writer Wait Wakes And Cancels

A budgeted write that finds the writer held waits for the release signal and commits after it; cancelling the waiter ends the wait well before the holder lets go ([[query#Query Budgets]]).

### LFTJ Inputs Count Against The Byte Budget

A triangle count within a 4 KiB byte budget succeeds on the SQL route but fails with `ResultLimitExceeded(Bytes)` on the LFTJ route, whose materialised inputs are charged; without a byte budget LFTJ answers ([[query#Physical Planning#LFTJ]]).

### Bridge Resolves New Node Refs

A `newNode` op with `as` binds its node, so later ops in the same list can use `{"ref": …}` as a subject or object ([[bindings#JSON Bridge]]).

### Bindings Return New Node Refs

Python `TxBuilder.new_node()` and Node `Tx.newNode()` return a `Ref` that resolves to the new node in later ops of the same transaction.

## Vector Recall

Vector and hybrid recall ([[query#Vector Recall]], [[query#Hybrid Recall]]) over the append-only embeddings of [[storage#Embeddings]]. Tests are in `vector_recall.rs`, `vector_writes.rs`, the bridge suite, the MCP server suite and both binding suites.

### Models Are Defined Once

Defining a model returns true, the identical definition again false, and a different definition for the same IRI fails with `InvalidQuery`.

A non-IRI model is `InvalidTerm`, zero dimensions `InvalidQuery`, and users cannot assert `sys:dimensions` themselves.

### Embeddings Are Checked And Append Only

The same vector (scaled, after cosine normalisation) is a no-op and a different one is `EmbeddingConflict`.

A wrong dimension, a non-finite component, a zero vector or an undefined model is `InvalidQuery`, and an unknown or retracted statement is `NotLive`.

### Nearest Statements Rank First

Under cosine f32 and f16, dot f32 and L2 f16, the nearest statement ranks first, ranks are 1 … n, similarities never increase, `limit` cuts the list and the search reports `exact` with every visible embedding counted.

### Views Decide Visibility

A retracted statement's vector is invisible now but found as of before the retraction and in history; valid time applies on top; predicate and graph filters restrict the hits and an empty graph list matches nothing.

### Past Views See Past Embeddings

A statement that was live at t1 but embedded later is not found as of t1 and is listed by `unembedded` there; now it is found and no longer listed.

### Writes Roll Back With The Transaction

A failing transaction and a dry run leave no vector; a speculation finds its own vector in its view and leaves nothing behind.

### Supersede Leaves A Backlog

After a supersede the old vector is invisible now and the replacement statement appears in `unembedded`, which also honours its limit.

### Prefilter Reranks Exactly

With a sign-bit prefilter of 5 over 40 vectors the exact match still ranks first with similarity 1, the result reports `exact: false` and 40 candidates, and the exact search agrees.

### Ties Break On Evidence

Statements with equal similarity rank by confidence (higher first, absent last), then eid, also when the limit cuts inside the tie.

### Embeddings Are Never Rewritten

Raw `DELETE` and `UPDATE` on `embedding` abort with the never-forget triggers, and a file migrated from format 4 gains the table and reports format 5.

### Hybrid Recall Fuses Both Channels

A statement found by text and by vector ranks first with both channel ranks, and single-channel hits are included.

Expansion adds the top hit's source layer with `via` and score 0; a vector-only recall works without the text index and a recall with neither channel is `InvalidQuery`.

### SPARQL And Cypher Share The Search

`tm:vectorMatch` with model, similarity and rank bindings and `CALL tiramemsu.vector.search` return the same hits in the same order as `View::vector_search`.

Limit, `GRAPH`, `SERVICE <tm:asOf/…>` and Cypher graph options apply, and misuse is `InvalidQuery` or a Cypher error.

### Bridge Vector Recall

`defineEmbeddingModel` and `setEmbedding` (with a ref) return `{"new": true}`, and `vectorSearch` returns the nearest hit with `exact` and `candidates`.

`recall` fuses text and vectors, `unembedded` lists the backlog, and conflicts and undefined models carry their codes.

### MCP Vector Tools

`define_embedding_model`, `set_embedding`, `vector_search` and `recall` work through the JSON-RPC layer, the read tools stay offered in read-only mode, and a conflicting vector is a tool error `EmbeddingConflict`.

### Bindings Store And Search Vectors

Python defines a model, embeds statements by `Ref`, searches with `vector_search` and `recall`, lists `unembedded`, and raises `TiramemsuError` with code `EmbeddingConflict`.

### Node Stores And Searches Vectors

Node's `Tx.defineEmbeddingModel`, `Tx.setEmbedding`, `View.vectorSearch`, `View.recall` and `View.unembedded` behave like the bridge, and a conflicting vector throws.

### Budgets Bound A Search

A row budget smaller than the hits fails with `ResultLimitExceeded`, a cancelled token with `Cancelled`, and a roomy budget returns every hit.

### Exact Search Equals Brute Force

A property test over random vectors, metrics, f32 and f16, retractions and limits: hits are live, their similarities match a brute-force computation, ranks run 1 … k, and no statement left out is closer than the last hit.

### Prefilter Hits Have Exact Similarities

A property test: with a sign-bit prefilter every hit is live, its similarity is the exact one, hits are ordered, and the result says it is not exhaustive.

### Fusion Recomputes From The Channels

A property test over random notes and queries: every fused score equals the sum of `1 / (60 + rank)` over the standalone channels, channel ranks match, and a single-channel recall keeps its standalone order.

### Hybrid Recall Honours Views And Graphs

Fused hits and expanded layers follow the view: a later note and a later layer are absent as of an earlier transaction. Graph filters restrict both channels.

### Channel Failures Are Typed

On a host without FTS5 a vector-only recall works, a text channel fails with `MissingCapability("fts5")`, and an undefined model is `InvalidQuery`.

### SPARQL And Cypher Share The Recall

`tm:recall*` patterns and `CALL tiramemsu.recall` return the same statements, scores, ranks and `via` as `View::recall` with expansion; misuse is `InvalidQuery`. The vector predicate filter works in both languages.

### Every Surface Returns The Same Hits

Through the JSON bridge, `vectorSearch`, SPARQL `tm:vectorMatch` and the Cypher procedure return the same statements in the same ranks.

### MCP Tools Agree With Queries

The MCP `vector_search` tool returns the same statements in the same order as a SPARQL `tm:vectorMatch` query through the MCP `query` tool.

### Same Results On Every Host

One fixture checked against brute force (now, as of before a retraction, and SPARQL) passes on rusqlite, on the WASM host's logic natively, and in WebAssembly under Node.js.

### Dropping A Model Keeps Its Past

`Tx::drop_embedding_model` makes the model undefined now (search and `set_embedding` are `InvalidQuery`) while an as-of view before the drop returns the same hits; a second drop writes nothing.

A different redefinition is refused; the identical one restores the stored vectors. Tests are in `vector_writes.rs`.

### Definitions Are Read In The View

A model defined after a transaction is undefined in an as-of view of that transaction, so a past search fails with `InvalidQuery` while the now search runs.

### SPARQL Update Defines Embeds And Drops

One `INSERT DATA` defines a model from `sys:` triples and asserts and embeds a statement through an annotation; `INSERT … WHERE` embeds matched statements, and `tm:vectorMatch` finds them.

Deleting an embedding is `Unsupported`; a `GRAPH` block, a non-statement subject, a wrong dimension, a missing model and a definition without dimensions are `InvalidQuery` and write nothing. A non-matching definition delete is a no-op; a matching one drops the model.

### Cypher Creates Embeds And Drops Indexes

A read handle refuses the commands and `setEmbedding`. `CREATE VECTOR INDEX` refuses an existing model without `IF NOT EXISTS` and a different one with it; `setEmbedding` returns `stored`, and search agrees with Rust.

`SHOW VECTOR INDEXES` lists the model; `DROP INDEX` needs `IF EXISTS` the second time. Neo4j `indexConfig`, a `$parameter` map, bad options and `FOR … ON …` are covered.

### SPARQL And Cypher Writes Agree

Two models filled over the same statements, one through SPARQL Update and one through Cypher, return the same statements in the same order.

### Hybrid Expansion Is Capped And Budgeted

With five layers on a hit, `expand: n` adds exactly `min(n, 5)` of them after the fused hits with ranks continuing; a row budget smaller than the result fails with `ResultLimitExceeded` and a cancelled token with `Cancelled`.

## Statement Metadata

Valid-time writes from SPARQL Update, and statement ids and transactions read from a triple in both dialects. Tests are in `statement_metadata.rs`.

### SPARQL Inserts A Fact With Its Valid Time

`INSERT DATA` with a `{| tm:validFrom … ; tm:validTo … |}` annotation (date and dateTime) asserts one statement with that interval and stores no `tm:` triple.

An overlapping re-insert returns it unchanged, and an `xsd:integer` bound is epoch milliseconds.

### SPARQL Closes And Clears An Interval

`INSERT { ?e tm:validTo … } WHERE { … ~ ?e }` supersedes the statement with the end set and moves its confidence annotation; `DELETE { ?e tm:validTo ?t }` clears it. A non-matching delete and an unchanged bound write nothing.

### SPARQL Replaces Both Bounds In One Supersede

A `DELETE/INSERT` that deletes the start and inserts a new start and end reports exactly one supersede, and the live interval is the inserted one.

### SPARQL Valid Time In A Graph Block

A valid-time annotation inside `GRAPH v:g { … }` sets the statement's bound; the report lists one membership, for the statement, and no `tm:` triple is stored.

### SPARQL Valid Time Errors

A non-statement subject, a string value and two values for one bound are `InvalidQuery`; an inverted interval is `InvalidPatch` on supersede and `InvalidInterval` on assert. No transaction commits.

### SPARQL Transaction Time Is Read-Only

`tm:txAdded`, `tm:txRetracted`, `tm:addedAt`, `tm:retractedAt` and `tm:retractKind` in an insert template are `Unsupported` naming the predicate; `sys:subject` stays `ReservedNamespace`.

### SPARQL Reads Statement Id And Transaction

`~ ?e` binds the statement, `?e tm:txAdded ?tx` its transaction, and `?tx sys:author` and `sys:reason` its metadata; `?e tm:txAdded <tx>` returns the three statements that transaction wrote.

### Cypher Statement Id And Transaction Node

`tiramemsu.statementId(r)` is the eid, and `tiramemsu.transaction(r)` a node with `number`, `` `sys:author` ``, label `Transaction`, the tx element id and `instant = r.addedAt`. A tx IRI in a map binds it; `null` maps to `null`.

### Cypher Reads Why A Fact Was Retracted

Under `USE HISTORY`, `tiramemsu.retraction(r).`sys:reason`` is the reason given by the retracting transaction, while `tiramemsu.transaction(r)` still reads the asserting one; `retraction` is `null` on a live statement.

### Cypher Transaction Nodes Are Read-Only

`SET`, `REMOVE`, `DETACH DELETE` on a transaction node and `CREATE` with it as the start node fail with `Unsupported`, and no transaction commits.

### Dialects Agree On Statement Metadata

Valid time written by SPARQL is read by Cypher and the reverse, and the statement and transaction IRIs from SPARQL equal `elementId(r)` and `elementId(tiramemsu.transaction(r))`.

## Transitional Modeling

Tests of `crates/tm-transitional`: posits and assertions after Rönnbäck's paper, stored as tiramemsu statements and resolved on read. See [[architecture#Transitional Layer]].

### Archie Information In Effect

The paper's Archie story gives exactly `{a2, a3}` at (Saturday, 10:01), `{a1, a2, a3}` at (Saturday, 10:03) and `{a2, a3, a5}` at (Sunday, 10:03). A retraction removes a1 and an older assertion still shows in the earlier view.

### Boundary Rule

Donna may hold `0.25` on one alternative and `-0.75` on the other (the sum evaluates to 0.5). A further opinion that makes the sum 1.15 is rejected and nothing is written.

### Reassertion And Restatement

A reassertion (same positor, posit and alpha, later) and a restatement (same value at a later appearance time) are both stored. The latest assertion per value, and the latest appearance time per positor and dset, is in effect.

### Correction Is Atomic

A correction retracts the old opinion and asserts a new posit in one transaction, with one instant for both rows. The old posit leaves the information in effect and the new one enters it.
