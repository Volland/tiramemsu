# Time Model

Tiramemsu is bitemporal. Transaction time records when the database learned or stopped believing a fact. Valid time records when the fact held in the world. Nothing is ever deleted.

Transaction time follows Datomic: transactions are entities, and there are `asOf`, `since`, `history` and `with` queries. Valid time follows Graphiti's edge validity windows, but stored as immutable columns. See [[prior-art#Datomic]] and [[prior-art#Graphiti]].

## Transaction Time

Every committed transaction gets a gap-free, strictly increasing number `t` and a strictly increasing wall-clock `instant`. A statement is believed during `[t_add, t_ret)`.

- `t` starts at 1 and is allocated inside the writer transaction. See [[architecture#Connections and Concurrency]].
- `instant = max(now_ms, previous_instant + 1)`. A clock that jumps backwards cannot break the monotonic mapping from instant to `t`.
- `asOf(instant)` resolves to the largest `t` whose `instant` ≤ the given time. Before the first transaction, it is the empty view.
- Every committed `transact` call creates a tx row, even when all its operations were idempotent no-ops. The tx then records that the attempt happened, along with its metadata.
- A transaction is a node with tag `TX`. Metadata is ordinary triples with the tx as subject: `sys:author`, `sys:source`, `sys:reason`, or any user predicate.

## Valid Time

A statement's `[v_from, v_to)` says when the fact held in the world, as epoch milliseconds. NULL means unbounded. The interval is immutable content of the statement.

- Half-open intervals: a fact valid `[2025-01-01, 2026-03-01)` is not valid on 2026-03-01.
- A statement with no valid time (both NULL) is valid for all time.
- Changing valid time, including closing an open interval ("she left in March"), is a [[time-model#Operations#Supersede]], never an in-place update.
- Two live statements with the same `(s, p, o)` and **non-overlapping** intervals are two episodes of the fact, e.g. Alice at Acme in 2020–22 and again from 2024.
- Queries never filter on valid time unless asked (`validAt`). See [[query#Temporal Syntax]].
- A time-respecting path uses each fact at some instant inside its interval, never going back in time, and reports its earliest arrival; `validAt` instead fixes one instant for every hop. See [[query#Physical Planning#Path Engine#Time-Respecting Search]] and, for SPARQL and Cypher, [[query#Temporal Path Syntax]].

## Statement Lifecycle

A statement is born live, may be retracted exactly once, and is never deleted. Retraction is explicit or caused by a cascade, a supersede, or a cardinality-one replacement.

```plantuml
@startuml lifecycle
skinparam shadowing false
[*] --> Live : assert / create\n(t_add = t)
Live --> Retracted : retract\n(ret_kind = explicit)
Live --> Retracted : cascade from s/o eid\n(ret_kind = cascade)
Live --> Retracted : supersede\n(ret_kind = supersede)
Live --> Retracted : cardinality-one replacement\n(ret_kind = cardinality)
Retracted --> Retracted : visible in history() and\nasOf(t) for t_add ≤ t < t_ret
note right of Retracted
  never deleted (Never Forget)
  eid never reused
end note
@enduml
```

## Operations

All writes happen inside `db.transact(|tx| …)` on the single writer. One call is one transaction with one `t`. The report lists what was asserted, retracted and cascaded.

```plantuml
@startuml tx-api
skinparam shadowing false
hide empty members
class Tx {
  assert(s, p, o, valid?) : Asserted
  create(s, p, o, valid?) : Eid
  retract(eid) : bool
  retract_matching(s?, p?, o?) : Vec<Eid>
  supersede(eid, Patch) : Eid
  confirm(eid) : Eid
  upsert(p, o) : NodeId
  new_node() : NodeId
  meta(p, o)
  set_volatile(s, key, value)
  clear_volatile(s, key)
  claim_lease(s, key, holder, at, until) : LeaseClaim
  release_lease(s, key, holder) : bool
  new_bnode() : BNodeId
}
class TxOptions {
  dry_run : bool
  max_cascade : usize = 10_000
}
class TxReport {
  t : Tx
  instant : EpochMs
  asserted : Vec<Eid>
  existing : Vec<Eid>
  retracted : Vec<(Eid, RetKind)>
  superseded : Vec<(old: Eid, new: Eid)>
}
class Patch {
  o : ObjectId?
  v_from : Option<EpochMs?>
  v_to : Option<EpochMs?>
}
enum RetKind {
  Explicit
  Cascade
  Supersede
  Cardinality
}
Tx ..> TxReport
Tx ..> Patch
TxReport ..> RetKind
Tx ..> TxOptions
@enduml
```

### Assert

`assert` is idempotent. If a live statement with the same `(s, p, o)` and an overlapping valid interval exists, its eid is returned unchanged. Otherwise a new statement is inserted.

- Overlap test: `(a.v_from IS NULL OR b.v_to IS NULL OR a.v_from < b.v_to) AND (b.v_from IS NULL OR a.v_to IS NULL OR b.v_from < a.v_to)`.
- An overlapping but different interval is **not** merged or widened. Use supersede to change it.
- `Asserted` says `New(eid)` or `Existing(eid)`. With `on_existing = Confirm`, an existing match also gets a `sys:confirmedBy` triple. See [[time-model#Operations#Confirm]].
- Statement-valued subjects and objects must already exist and be live; ordinary assertions and creates reject unknown, forward and retracted endpoints with `NotLive`. Engine-owned `sys:supersedes` lineage may point to allocated historical statements. Checks run again after cardinality replacement.
- Schema checks run before insert: `sys:valueType` on the object, `sys:subjectType` on the subject, `sys:unique`, then `sys:cardinality`. The two type checks run before the idempotency lookup. See [[data-model#Predicate Schema]].
- SPARQL `INSERT` and Cypher `MERGE` / `SET` map to assert.

```plantuml
@startuml assert-flow
skinparam shadowing false
start
:assert(s, p, o, valid);
:check sys:valueType(p) and sys:subjectType(p);
if (live (s,p,o) with overlapping valid?) then (yes)
  :return Existing(eid);
  if (on_existing = Confirm?) then (yes)
    :assert (eid sys:confirmedBy t);
  endif
  stop
endif
if (p is sys:unique and live (s' ≠ s, p, o)?) then (yes)
  :error UniqueViolation(s');
  stop
endif
if (p is sys:one?) then (yes)
  :retract live (s,p,o' ≠ o) with overlapping valid\n(ret_kind = cardinality, with cascade);
endif
:insert (eid, s, p, o, t_add = t, v_from, v_to);
:return New(eid);
stop
@enduml
```

### Create

`create` always inserts a new statement, even when an identical live one exists. It is how parallel edges are made: Cypher `CREATE (a)-[:CALLED]->(b)` twice gives two relationships.

Schema checks still apply. `sys:unique` rejects a duplicate, and `sys:one` retracts the previous objects.

### Retract

`retract(eid)` sets `t_ret` on a live statement and cascades. Retracting an already-retracted eid is a no-op that returns false. `retract_matching` retracts every live match of a pattern.

The reason for a retraction goes on the transaction (`tx sys:reason "…"`), never on the retracted statement: a triple about it added in the same tx would itself be cascaded away. Cypher `DELETE r`, `DETACH DELETE n` and SPARQL `DELETE` map here.

### Supersede

`supersede(eid, patch)` corrects a fact. It retracts the fact's cascade set and replays it under new eids, with the patch applied to the root, all in one transaction. The result is the new root eid.

Supersede is the general **update** verb. It covers changing the object, correcting `v_from`, closing an interval via `v_to`, and fixing typos. `s` and `p` cannot be patched, because that would be a different fact.

Algorithm:
1. Compute the cascade set C of `eid`. See [[time-model#Cascade]].
2. Select foreign memberships, and derived statements reached through a support link other than the root ([[derived-beliefs#Supersede Drops Derived Dependents]]), for dropping and propagate exclusion through their structural dependents inside C. The retained root must survive. Allocate fresh eids only for the structurally closed retained set R, forming `σ = {old → new}`.
3. Retract every member of C with `ret_kind = supersede`.
4. Insert every retained member again with `s` and `o` rewritten through σ, content and valid time unchanged, except the root, which gets the patch. A graph membership is replayed only when its graph is in C (the contents of a statement graph, [[data-model#Named Graphs#Statement Graphs]]); other memberships and their structural annotations are dropped. Root object patches are substituted through σ as well; an endpoint selected for dropping or a direct self-reference is rejected. External structural endpoints must remain live after schema replacement.
5. Assert `(σ(eid) sys:supersedes eid)`.

```plantuml
@startuml supersede
skinparam shadowing false
participant Caller
participant Tx
database triple
Caller -> Tx : supersede(e1, {v_from: Feb})
Tx -> triple : cascade set C = {e1, e2, e7, e8}
Tx -> Tx : σ = {e1→e10, e2→e11, e7→e12, e8→e13}
Tx -> triple : set t_ret = t, ret_kind = supersede for C
Tx -> triple : insert e10 = (alice worksAt acme, v_from = Feb)
Tx -> triple : insert e11 = (e10 confidence 0.8)
Tx -> triple : insert e12 = (belief9 supportedBy e10)
Tx -> triple : insert e13 = (e12 method "llm-extraction")
Tx -> triple : insert (e10 sys:supersedes e1)
Tx --> Caller : e10
@enduml
```

A statement whose object is a member of C is itself in C, transaction metadata included, so a transaction that cites a statement cites the new root after a supersede; only history keeps the original link ([[crates/tiramemsu/tests/elpi_sanctions.rs#citation_by_statement_follows_supersede]]). To cite a version that cannot drift, cite the transaction and read the view as of it.

The replay is bounded by `max_cascade`. Retained annotations move to the new root; layers on dropped memberships remain only in history. Lineage references may keep allocated historical targets. Existing cyclic histories remain readable and replayable, while ordinary writes reject forward references.

### Cardinality One

For a `sys:one` predicate, asserting a new object retracts the live objects whose valid time overlaps. It is retract plus assert, **not** supersede: the old value's annotations do not carry over.

`(alice age 30)` → `(alice age 31)` is a different fact. The source or confidence of "30" does not apply to "31", so the annotations on the old eid are cascaded away with `ret_kind = cardinality`, and nothing is replayed. Episodes whose valid time does not overlap coexist.

### Unique Upsert

For a `sys:unique` predicate, at most one live subject may hold a given object. `upsert(p, o)` returns that subject, or creates a new `NODE` and asserts `(node, p, o)`.

The check is a lookup on the `live_pos` index inside the writer transaction, not a SQLite UNIQUE constraint, because only live rows count. Cypher `MERGE (n:Person {email: $e})` uses `upsert` when `email` is unique. Otherwise it matches the whole pattern inside the writer transaction, which is atomic because there is a single writer.

### Confirm

`confirm(eid)` records that another source corroborated a live fact. It asserts `(eid sys:confirmedBy t)`, where `t` is the current tx, and changes no state.

The tx that confirms carries the source and author, so "seen five times from three sources" is a query over `sys:confirmedBy` joined to tx metadata.

## Cascade

Retracting a statement retracts, in the same transaction and recursively, every live statement whose subject or object is that eid, and every live belief derived from it. Only statement eids cascade; nodes never do.

- Walk: breadth-first over `live_spo` (`s = e`) and `live_osp` (`o = e`), with a visited set so cycles terminate.
- Support rule: a live link `(D sys:derivedFrom e)` also reaches `D`, so a derived belief falls with any of its supports ([[data-model#Derived Beliefs]], [[derived-beliefs#Support Links Extend The Referent Relation]]). `D` joins the dependents of the same parent in eid order, gets the same `ret_kind` as every cascade member, and counts toward `max_cascade`. Each frontier is expanded in one query per 500 ids, visiting parents in queue order and each parent's dependents in eid order, so the order equals a node-at-a-time walk; supersede then loads the set's rows in chunks of the same size ([[tests#Review Fixes#Batched Cascade Keeps Its Order]]).
- Retracting `(alice worksAt acme)` touches only triples about that eid, never other triples about `alice` or `acme`.
- Nothing is lost: cascaded rows get the same `t_ret`, so `asOf(t_ret − 1)` still shows the whole structure, including e.g. what a belief relied on.
- Guard rails: `TxReport.retracted` lists the full set, `dry_run` previews it, `View::dependents` previews it without the writer (see below), and `max_cascade` (default 10 000) aborts the transaction with `CascadeLimitExceeded`.

### Dependents

`View::dependents(eid)` is the cascade walk as a read on any view: what a retraction would take with it now, what depended on a fact then, or everything that ever did. It needs no writer lock and burns no id.

- **Walk:** `eid` first, then breadth-first over the statements visible in the view whose `s` or `o` is a statement already reached, and over the visible statements `D` with a visible link `(D sys:derivedFrom x)` to a reached `x`, each expansion in ascending eid order, with a visited set. It is the order of the cascade, and an eid not visible in the view gives an empty list. See [[crates/tm-core/src/read.rs#dependents]].
- **Time:** the root check and every expansion take their predicates from [[crates/tm-core/src/view.rs#scan_predicates]], so `asOf(t)` gives the structure as it was (also after it was retracted), `history` every statement that ever stood on the root, including ones retracted before it, and `validAt` keeps only statements valid at the instant.
- **Equivalence:** under the now view the set equals the retracted statements and memberships of a dry-run `retract(eid)`, and the ends of the path `(^sys:subject|^sys:object|^sys:derivedFrom)*` from `eid` ([[query#Physical Planning#Path Engine]]). The path engine is not used, because `tm-core` must run on a host without virtual tables.
- **Unbounded:** the read is never truncated and never fails for size. An under-reported impact list is the worst answer to "what would this take with it", so `max_cascade` stays a guard on retractions only; a caller compares `len()` with its own limit.
- **Fact bundles** start from the same walk. See [[data-model#Fact Bundles]].

## Event Log

The log of every operation, with its time and kind, is a view over the triple table. It feeds `since t`, replay, auditing, and future replication.

`event(t, eid, op, kind)`: one `assert` row at `t_add` for every statement, plus one `retract` row at `t_ret` carrying `ret_kind` for every retracted statement. A supersede is a pair of retract and assert rows, linked by a `sys:supersedes` triple. The SQL is in [[storage#Event View]].

Correctness property: for every `t`, `asOf(t)` equals the state obtained by replaying `event` rows with time ≤ `t`. See [[tests#Time Travel]].

Peer sync exports this view: a change set is the events of `(since_t, last_t]` with canonical ids ([[branching#Peers Exchange Change Sets]]). The transaction and instant at which a peer learned of a statement are local to that peer and may differ between converged files; the original ones are kept in `merged_from`.

## Never Forget

No code path deletes a statement, a term or a transaction. The only mutation of a stored row is setting `t_ret` and `ret_kind` once, from NULL. Forgetting means retracting.

- SQLite triggers enforce this in the database itself. See [[storage#Invariant Triggers]].
- `asOf(t)` is exact for every `t`, forever.
- High-churn state that does not deserve history goes in the `volatile` table, which is not part of the graph. See [[storage#Volatile Table]].
- Legal erasure does not break this invariant: it destroys a key, not a row. See [[time-model#Erasure]].

## Erasure

Erasure is crypto-shredding: literals of `sys:sensitive` predicates are sealed with their data subject's key, and erasing destroys the key. No row is deleted, so [[time-model#Never Forget]] still holds.

Milestone M6 (`add-crypto-shredding`), complete on the SQLite backend and, since `add-redb-sealing`, on redb (bindings, `tm erase`, merge-back and sync are covered in [[branching#Erasure Crosses Forks]]); the JSON bridge, Node and Python expose `eraseSubject`, `sealKeyStatus` and the open options `sealing` and `keyEncryptionKey`, and the MCP server renders `sys:Erased` and offers no erase tool. Every write path seals: the Rust API, the bridge, SPARQL updates and Cypher `CREATE`, `MERGE` and `SET`. Built on the SQLite backend: format 8 creates `seal_key`, tag 15 `SEALED` is a dictionary tag, and `sys:sensitive` is a valid flag ([[crates/tm-core/src/seal.rs]], [[crates/tm-core/src/engine/seal.rs]]). The redb store holds the same keys in its `seal_key` table (layout 4); its engine seals on write in [[crates/tm-store/src/engine/seal.rs]], the native runner unseals through the snapshot's key manager and applies the same equality rewrite ([[crates/tm-exec/src/sealed_query.rs#rewrite_store]]), and `convert` carries keys and destroyed generations both ways. Redb is copy-on-write, so the facade compacts the file after an erase commit; old pages of the previous tree version would otherwise still hold the key, and a failed compaction is reported as an error rather than as success. A key-encryption key does not change that: a stale page plus the key-encryption key unwraps the old copy, so only compaction (or a key provider that holds the key outside the file) makes erasure final. The facade has the open options `sealing`, `key_encryption_key` and `key_provider` and `Tx::erase_subject`, which truncates the WAL after the commit. Query results unseal values (plaintext, or `sys:Erased`, `null` in Cypher) and never cache them. A query matches a sealed value only by constant equality, in a pattern or a `FILTER(?o = const)`: [[crates/tm-exec/src/sealed_query.rs]] rewrites it before planning into a join with the sealed ids whose decrypted value equals the constant (a scan of that predicate, restricted to a constant subject). Ranges, functions, ordering and aggregates on a sealed value fail with `Unsupported` rather than match nothing; there is no `tm_unseal` UDF. The derived-storage guards are in place: the text index skips sealed terms; `Tx::set_embedding` refuses a sealed statement (`SealedValue`) and `erase_subject` deletes the erased subject's embeddings by lifting the `embedding_no_delete` guard inside the erase transaction only (when an embedding model is defined); `View::bundle_with` withholds sealed statements and their referencers and reports their eids ([[crates/tiramemsu/src/view.rs]]); a saved answer stores a sealed SPARQL cell as `{"sealed": id}`, read back as the value or `sys:Erased`, and refuses a sensitive constant (`SensitiveConstant`) or a Cypher query that can read a sensitive predicate. A value computed from a sealed cell (for example `UCASE(?e)`) is stored as computed. See [[data-model#ObjectId]].

- **Sealing:** the object of a statement whose predicate is `sys:sensitive` is stored as a `SEALED` dictionary term whose `lex` is ciphertext. A sealed value is never inlined, since an `INT` or `SHORT_STR` id would carry the plaintext.
- **Idempotence:** encryption is deterministic per key (AES-SIV), so one value under one key always gives the same term, and assert still matches by id. Equality works within one data subject. Range filters on sealed values run in Rust after decryption and use no index.
- **Term form:** the sealed term's `lex` is `<subject>.<generation>.<predicate>:<base64 ciphertext>`; the predicate is also the AES-SIV associated data, so the term decodes without context and a ciphertext cannot move to another predicate.
- **Data subject:** the node the statement is ultimately about, found by following `STMT` subjects down to a node. Annotations of a sensitive fact share its key.
- **Keys:** `seal_key(subject, generation, key, provider_ref, created_t, destroyed_t)` is the one table where a value is erased. Erasing is an ordinary transaction, so its tx metadata records who erased and why. It overwrites the key and sets `destroyed_t`. `PRAGMA secure_delete` and a WAL checkpoint keep the old key bytes out of the file. A host may supply keys through a `KeyProvider` (OS keychain, KMS) instead.
- **After erasure:** statements, eids, times, provenance and history stay queryable. A sealed value decodes as the literal `sys:Erased`. Backups taken before erasure still hold the key, which is documented rather than solved.
- **Limit:** IRIs are never sealed. Personal data that must be erasable is modelled as literals of sensitive predicates, not as node IRIs.

## Speculative Transactions

`db.with(ops, |view| …)` applies a transaction hypothetically, lets the caller query the result, and discards it. Discarded speculation never reaches history.

- Implementation: take the writer lock, `SAVEPOINT spec`, run the operations with the full engine (schema, cascade, supersede), run the caller's queries **on the writer connection** so they see the uncommitted state, then `ROLLBACK TO spec; RELEASE spec`.
- `TxOptions.dry_run` uses the same mechanism and returns the `TxReport` without committing.
- Ids allocated during speculation are burned: the id counters are advanced for real after the rollback, so no id seen inside `with` is ever reissued. No tx row is written.
- Panics in operations or queries follow the same cleanup: capture advanced counters, roll back, burn ids, then resume the original panic. Ordinary transaction panics roll back their dictionary state and counters without burning ids.
- It holds the single write lock, so it is meant for short speculation, not long-lived sandboxes.
- Speculation always starts from "now". Branching the past is not supported, as in Datomic.

## Checkpoints

A tag names a committed transaction. A diff reports the net change between two moments, and a revert returns the live statements to an earlier moment without deleting or rewriting a row.

The decisions are D54–D60 in [[checkpoints]]. The OpenSpec capability is `memory-checkpoints`.

- **Tags:** `tx.tag(name, &at)` writes `(tx:<at> sys:tag "name")`, `tx.untag(name)` retracts it, and `View::tags` lists the live ones. A moment is a `TxRef`: `now`, a transaction number, or a tag. `Db::at_tag(name)` is `as_of` of the tagged transaction.
- **Diff:** [[crates/tiramemsu/src/checkpoint.rs#Db#diff]] lists added, removed (with retraction kind and transaction), superseded pairs and, on request, transient statements. It reads only the rows with an event after `from`, through the event indexes. Content mode makes a revert read as no change, and bookkeeping (tags, transaction metadata, restored-from links) is left out by default.
- **Revert:** [[crates/tm-core/src/checkpoint.rs#TxHandle#revert_to]] retracts what the target did not hold, then re-asserts what it held with fresh eids and `sys:restoredFrom` links, and records `sys:revertedTo`. Bookkeeping is left alone, and `tag_before` makes the revert itself revertible.
- **Preview:** `Db::preview_revert` is the same revert as a dry run.
- **Surfaces:** the JSON bridge (`tags`, `resolve`, `diff`, `previewRevert`, and the ops `tag`, `untag`, `revertTo`), Node and Python, `tm tag|untag|tags|diff|revert`, and the MCP tools `checkpoint`, `checkpoints`, `diff` and `revert`, the last behind `--allow-revert`.
- **Forks and merge-back:** lineage statements (`sys:forkedTo`, `sys:forkLabel`, `sys:forkExpires`, `sys:forkedAt`, `sys:mergedBack`, `sys:discarded`, `sys:mergeRequested`, `sys:mergeDeclined`, `sys:mergeUndone`, `sys:mergeApproval`, `sys:rebasedFrom`) are bookkeeping like tags: a diff leaves them out and a revert neither retracts nor restores them, so a parent never forgets its forks or merge history ([[branching#Files Have An Identity And A Lineage]]). A fork made at a checkpoint reverts in the clone, and its own work starts at `base_t`. Every merge-back tags the parent's previous transaction (`merge-back/<label>/<t>`) before applying so `revert_to` can roll it back, and `Tx::undo_merge_back` undoes one merge transaction selectively without touching later merges ([[branching#One Merge-Back Can Be Undone]]).
- **Both backends:** diff and revert are written once, over `ReadStore` and the backend-neutral write handle, so SQLite and redb give equal results.

Speculation tries a change from now and discards it, while a checkpoint names a moment to compare with or return to. Neither is a branch: two lines of work are two files, forked and merged back or synced as [[branching]] proposes.
