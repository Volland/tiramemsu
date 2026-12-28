---
openspec: [storage-format, redb-storage, durability-modes, backend-selection, volatile-state]
---
# Storage

One SQLite file in WAL mode holds the term dictionary, transactions, the triple table with its indexes, volatile state and engine metadata. All tables are STRICT.

SQLite maintains every permutation index, so the engine has no code to keep them in sync by hand. Current-state indexes are partial (`WHERE t_ret IS NULL`), which keeps "now" queries off dead rows. See [[prior-art#CozoDB]] and [[prior-art#Fluree]] for where the idea came from.

## Schema

The complete DDL for format version 1. It is checked: it loads on SQLite 3.53, and the query plans below use covering indexes.

```sql
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;

CREATE TABLE meta (
  key   TEXT PRIMARY KEY,
  value INTEGER NOT NULL
) STRICT;
-- keys: format_version, next_term, next_node, next_bnode, next_stmt, last_t, last_instant, multi_version

CREATE TABLE term (
  id   INTEGER PRIMARY KEY,   -- payload; ObjectId = id << 4 | tag
  tag  INTEGER NOT NULL,      -- IRI, STR, LANG_STR, TYPED, DOUBLE, DECIMAL
  lex  TEXT NOT NULL,
  dt   INTEGER,               -- datatype IRI ObjectId (TYPED / DOUBLE / DECIMAL)
  lang TEXT,                  -- LANG_STR only, lower-cased
  num  REAL                   -- DOUBLE / DECIMAL numeric value
) STRICT;
-- NULL-safe: SQLite UNIQUE treats NULLs as distinct, so dt/lang are coalesced
CREATE UNIQUE INDEX term_key ON term(tag, lex, ifnull(dt, 0), ifnull(lang, ''));
CREATE INDEX term_num ON term(num) WHERE num IS NOT NULL;

CREATE TABLE tx (
  t       INTEGER PRIMARY KEY,
  instant INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX tx_instant ON tx(instant);

CREATE TABLE triple (
  eid      INTEGER PRIMARY KEY,  -- STMT ObjectId
  s        INTEGER NOT NULL,
  p        INTEGER NOT NULL,
  o        INTEGER NOT NULL,
  t_add    INTEGER NOT NULL,
  t_ret    INTEGER,              -- NULL = live
  v_from   INTEGER,              -- NULL = unbounded
  v_to     INTEGER,              -- NULL = unbounded
  ret_kind INTEGER               -- 0 explicit, 1 cascade, 2 supersede, 3 cardinality
) STRICT;

-- current state (partial, covering)
CREATE INDEX live_spo ON triple(s, p, o, t_ret, v_from, v_to) WHERE t_ret IS NULL;
CREATE INDEX live_pos ON triple(p, o, s, t_ret, v_from, v_to) WHERE t_ret IS NULL;
CREATE INDEX live_osp ON triple(o, s, p, t_ret, v_from, v_to) WHERE t_ret IS NULL;
-- time travel (full, newest first)
CREATE INDEX hist_spo ON triple(s, p, o, t_add DESC, t_ret, v_from, v_to);
CREATE INDEX hist_pos ON triple(p, o, s, t_add DESC, t_ret, v_from, v_to);
CREATE INDEX hist_osp ON triple(o, s, p, t_add DESC, t_ret, v_from, v_to);
-- valid time over current beliefs
CREATE INDEX valid_p ON triple(p, v_from, v_to) WHERE t_ret IS NULL;
-- the log
CREATE INDEX log_add ON triple(t_add);
CREATE INDEX log_ret ON triple(t_ret, ret_kind) WHERE t_ret IS NOT NULL;

CREATE TABLE volatile (
  s          INTEGER NOT NULL,
  key        INTEGER NOT NULL,
  value      INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (s, key)
) WITHOUT ROWID, STRICT;

-- predicates that ever held two eids with the same (s, p, o); only grows
CREATE TABLE pred_multi (
  p INTEGER PRIMARY KEY          -- predicate ObjectId
) STRICT;

-- planner statistics: SQLite's own sqlite_stat1 / sqlite_stat4, created by
-- PRAGMA optimize at open, plus a full ANALYZE when STAT4 samples are missing (see query.md#Join Ordering)
PRAGMA optimize = 0x10002;
```

Format 1 reserves names for later milestones, so that no user migration clashes with them: tag 15 `SEALED` and the table `seal_key` (M6, [[time-model#Erasure]]), and the tables `term_fts` and `vec_*` (M7, [[roadmap#Milestones]]). Format 2 adds the `meta` rows `text_index` and `text_stale` of [[storage#Text Index]]; `term_fts` is created only when that index is built.

Native connections also configure `PRAGMA temp_store = MEMORY`, a writer page cache (`OpenOptions::sqlite_cache_size`, default 64 MiB), `PRAGMA query_only = ON` and memory-mapped I/O (`OpenOptions::sqlite_mmap_size`, default 256 MiB) on pooled readers, and optional `wal_autocheckpoint` ([[crates/tm-core/src/storage/mod.rs#configure_writer_with]]).

## Triple Table

One row per statement occurrence. The row is its own lifetime: `t_add` is the assert, and `t_ret` (with `ret_kind`) is the retract. Since eids are never reused, each eid has exactly one interval.

- `eid` is the rowid and holds the full `STMT` ObjectId. Eids are allocated from `meta.next_stmt`, never from `max(rowid)`.
- **Counter bound:** `NODE`, `BNODE`, `STMT` and `TX` numbers stop at 2⁴⁸ − 1, so `meta.next_*` reaches at most 2⁴⁸ and `last_t` at most 2⁴⁸ − 1. Allocating past the bound fails the transaction with `IdSpaceExhausted { kind }`; the high payload bits are the reserved origin ([[data-model#ObjectId#Origin Bits]]).
- **Burned ids:** after a speculative `with` or a `dry_run` rolls back, the writer re-applies the advanced `meta` counters in a small commit. An id that was ever shown to a caller is then never issued again, even though its triple never existed. See [[time-model#Speculative Transactions]].
- The valid-time columns are in every index key so that views combining time filters stay covering.
- A row is only ever updated from `t_ret IS NULL` to a value. See [[storage#Invariant Triggers]].

## Graph Memberships

A graph membership `(e, sys:inGraph, g)` is an ordinary row of the triple table, so it costs one row and nine index entries, and `GRAPH <g>` seeks `(p, o)` on the existing indexes. See [[data-model#Named Graphs]].

On the benchmark fixture (`bench/named-graphs`, 1.1 M statements, 700 000 live), giving every live statement one membership doubled the live rows and grew the file 1.92 times (rows 1.64 times, because retracted rows get none). A graph of 100 members seeks in microseconds and one of 500 000 members takes 44 ms. On the 11 M-statement fixture the ratio is the same (1.92 times, 3.38 GB against 1.76 GB), a 100-member graph takes 0.01 ms, a 50 000-member graph 49 ms and a 5 M-member graph 550 ms (the same join without a graph: 102 ms). No format change is needed. SQLite picks `hist_pos` or `live_pos` for the `(p, o)` seek at equal cost; both are seeks, and after churn plus `ANALYZE` it takes `live_pos`.

## Multi-Eid Predicates

`pred_multi` lists every predicate that has ever held two eids with the same `(s, p, o)`, live or retracted. SPARQL removes duplicates only for those predicates. See [[query#Front Ends#SPARQL]].

- The writer adds `p` when an insert finds another row with the same `(s, p, o)` in `hist_spo`, which is the lookup assert already makes. That happens through `create`, through a second valid-time episode, or through re-asserting after a retract, which the History view shows twice.
- A predicate is never removed from the list. That keeps the list safe for every view, including `asOf` and History. It is bookkeeping, not graph data, so [[time-model#Never Forget]] does not cover it.
- `meta.multi_version` increases whenever a predicate is added. Cached SQL for SPARQL queries is keyed by it, so no cached plan skips duplicate removal for a predicate that now needs it.
- Measured on 750 000 triples, a set-semantics 2-hop join took 10.3 µs with duplicate removal and 5.0 µs without it.

## Term Dictionary

Values that do not fit inline (IRIs, long strings, language strings, other datatypes, doubles, decimals) live in `term`, keyed by `(tag, lex, dt, lang)`. Terms are never deleted.

- Lookup and insert happen in the writer transaction: `SELECT id FROM term WHERE tag=? AND lex=? AND ifnull(dt,0)=ifnull(?,0) AND ifnull(lang,'')=ifnull(?,'')` (this uses `term_key`), and if it is missing, insert with `meta.next_term`.
- `term_key` is an expression index, because a plain UNIQUE index treats NULL `dt`/`lang` as distinct and would let duplicate IRIs and strings through.
- `num` carries the numeric value of `DOUBLE` and `DECIMAL`, and `term_num` serves range filters on them. See [[data-model#ObjectId#Range Scans]].
- The reader side keeps an LRU cache of `id → term`, since result decoding is the hot path.
- The writer's committed cache is a segmented LRU in generations: terms enter on probation and move to a protected segment on a second use; a full probation segment is dropped and a full protected one demoted. A bulk chunk of new terms used once therefore cannot evict the warm set, and the cache holds at most twice `OpenOptions::term_cache_capacity` per direction ([[tests#Review Fixes#Term Cache Survives A Burst]]).

## Query Shapes

The view-aware scan emits exactly these predicate shapes. The partial index is chosen only when `t_ret IS NULL` appears verbatim.

```sql
-- now
SELECT o, eid FROM triple WHERE s=:s AND p=:p AND t_ret IS NULL;
-- asOf t
SELECT o, eid FROM triple WHERE s=:s AND p=:p
  AND t_add <= :t AND (t_ret IS NULL OR t_ret > :t);
-- validAt d (combine with either of the above)
  AND (v_from IS NULL OR v_from <= :d) AND (v_to IS NULL OR v_to > :d)
-- history: no time predicate
```

Verified plans (SQLite 3.53): "now" uses `COVERING INDEX live_spo`, "asOf" uses `COVERING INDEX hist_spo`, and "valid on date" over current beliefs uses `valid_p`. See [[query#Views and Scans]].

- `t_ret` stays in the `live_*` keys even though it is always NULL there. Without it, SQLite 3.53 no longer treats the live index as covering for `t_ret IS NULL`, and picks `hist_*` instead.
- In multi-pattern joins, SQLite may still pick `hist_*` for a `Now` pattern whose predicate has no retracted rows, because the cost is equal. See [[query#Physical Planning#Join Ordering]].

## Measured Footprint

With every index in the schema, 1.1 million statements (700 000 live, 400 000 retracted) take 168.6 MB after `VACUUM`: about 153 bytes per statement, with the indexes at 5.3× the table.

Measured on SQLite 3.53 with small ids, so varints stay 1–3 bytes. By B-tree: `triple` 26.6 MB, each `hist_*` 25.0 MB, each `live_*` 14.6 MB, `log_add` 9.9 MB, `valid_p` 8.4 MB, `log_ret` 4.8 MB.

- The three `hist_*` indexes are 44 % of the file, and they repeat every live row that `live_*` already holds.
- **Candidate, benchmark-gated:** make `hist_*` partial on `t_ret IS NOT NULL` and read as-of as a live branch `UNION ALL` a dead branch. On this data that saves about 30 %. The cost is that SQLite does not flatten a compound subquery into a join, so every as-of pattern would become a subquery. It is adopted only if the as-of benchmarks show no regression. See [[roadmap#Benchmarks]].
- **Embeddings** (`cargo run --release -p tiramemsu --example vector_footprint`, 10 000 vectors after `VACUUM`): 768 f32 adds 4 234 bytes per embedding to the file (table 4 105, `embedding_bits` 113, `embedding_model_eid` 13) for a 3 072-byte vector. A 3.2 KB row fits once in a 4 KB page, so about a quarter is page slack. 768 f16 and 384 f32 add about 2 150 bytes (two rows per page). Choose f16 when file size matters ([[storage#Embeddings]]).
- oxilite writes about 4.8 rows per triple (index entries included) without history and 8.8 with its as-of index ([[prior-art#oxilite]]). The comparable figure here is 9 B-tree entries per assert. A retract moves the row out of the live indexes, rewrites its three `hist_*` entries and adds a `log_ret` entry.

## Event View

The event log is a view, not a table, because every event is already recorded in `t_add` and `t_ret`.

```sql
CREATE VIEW event(t, eid, op, kind) AS
  SELECT t_add, eid, 'assert', NULL FROM triple
  UNION ALL
  SELECT t_ret, eid, 'retract', ret_kind FROM triple WHERE t_ret IS NOT NULL;
```

`since t` is `SELECT … FROM event WHERE t > :t ORDER BY t`. It uses `log_add` and `log_ret`. See [[time-model#Event Log]].

## Invariant Triggers

Triggers make "never forget" a property of the file itself, not just of the engine code. Any tool that opens the file with plain SQLite gets the same protection.

```sql
CREATE TRIGGER triple_no_delete BEFORE DELETE ON triple
BEGIN SELECT RAISE(ABORT, 'tiramemsu: triples are never deleted'); END;

CREATE TRIGGER triple_retract_once BEFORE UPDATE ON triple
WHEN OLD.t_ret IS NOT NULL
  OR NEW.eid IS NOT OLD.eid OR NEW.s IS NOT OLD.s OR NEW.p IS NOT OLD.p
  OR NEW.o IS NOT OLD.o OR NEW.t_add IS NOT OLD.t_add
  OR NEW.v_from IS NOT OLD.v_from OR NEW.v_to IS NOT OLD.v_to
  OR NEW.t_ret IS NULL
BEGIN SELECT RAISE(ABORT, 'tiramemsu: only a single retraction is allowed'); END;

-- INSERT OR REPLACE deletes the old row without firing DELETE triggers
-- (unless recursive_triggers is on), so re-inserting an existing key is blocked explicitly.
CREATE TRIGGER triple_no_replace BEFORE INSERT ON triple
WHEN EXISTS (SELECT 1 FROM triple WHERE eid = NEW.eid)
BEGIN SELECT RAISE(ABORT, 'tiramemsu: eids are never reused'); END;
CREATE TRIGGER term_no_replace BEFORE INSERT ON term
WHEN EXISTS (SELECT 1 FROM term WHERE id = NEW.id)
BEGIN SELECT RAISE(ABORT, 'tiramemsu: term ids are never reused'); END;
CREATE TRIGGER tx_no_replace BEFORE INSERT ON tx
WHEN EXISTS (SELECT 1 FROM tx WHERE t = NEW.t)
BEGIN SELECT RAISE(ABORT, 'tiramemsu: transaction numbers are never reused'); END;

CREATE TRIGGER term_no_delete BEFORE DELETE ON term
BEGIN SELECT RAISE(ABORT, 'tiramemsu: terms are never deleted'); END;
CREATE TRIGGER term_no_update BEFORE UPDATE ON term
BEGIN SELECT RAISE(ABORT, 'tiramemsu: terms are immutable'); END;

CREATE TRIGGER tx_no_delete BEFORE DELETE ON tx
BEGIN SELECT RAISE(ABORT, 'tiramemsu: transactions are never deleted'); END;
CREATE TRIGGER tx_no_update BEFORE UPDATE ON tx
BEGIN SELECT RAISE(ABORT, 'tiramemsu: transactions are immutable'); END;
```

Format 4 also rejects backdated assertions/retractions and dates without an active transaction. The engine inserts the transaction record before graph writes and advances `meta.last_t` on commit. Raw writers must follow that protocol. Guards assume schema and engine metadata are intact; they do not protect against deliberate trigger or metadata tampering.

`ROLLBACK TO` a savepoint is not a DELETE, so speculative transactions still work. See [[time-model#Speculative Transactions]].

## Volatile Table

High-churn state (`lastSeen`, counters, per-turn scores) lives in `volatile(s, key, value, updated_at)`. It is outside the graph: no eid, no history, no layers, and ordinary upserts are allowed.

- Queries see volatile values as virtual properties, e.g. Cypher `n.lastSeen`. A key present in both places resolves to the triple.
- The rule of thumb: if you would ever ask "why" or "as of when" about a value, it is a triple. Otherwise it is volatile.
- Volatile values do not time-travel. Under `asOf` or `history` views, volatile properties are absent rather than wrong.
- Writes are part of their transaction: `set_volatile` upserts with `updated_at` = the tx instant, `clear_volatile` deletes the row. A failed transaction, a dry run or a speculation discards them.
- The bridge ops `setVolatile` and `clearVolatile`, the bindings' `Tx` methods, the MCP tools and `tm volatile` write them ([[bindings#JSON Bridge#Volatile Values And Leases]]).
- Before a query language exists, `View::values(s, key)` resolves a key: statement objects first, else the volatile value under `Now` only.

## Leases

A lease is an exclusive claim on `(s, key)` that lapses by itself: `lease(s, key, holder, claimed_at, expires_at)`, beside the volatile table and, like it, outside the graph. It is live at `at` while `at < expires_at`.

- **Claims:** `Tx::claim_lease(s, key, holder, at, until)` is granted when there is no lease, when the holder already has it (a renewal) or when the existing one is not live at `at`. Otherwise it returns `LeaseClaim::Held` with the live lease and writes nothing. `until <= at` fails with `InvalidLease`.
- **The caller's clock:** `at` is the caller's instant, never the transaction instant, and tiramemsu reads no clock to judge a lease. An application with its own clock, such as a node clock, gets exactly its own answers. A read view has no instant either, so `View::lease(s, key, at)` and `View::leases(at)` take one.
- **Release and prune:** `Tx::release_lease(s, key, holder)` removes the holder's own lease, live or expired. `Tx::prune_leases(at)` deletes every lease not live at `at`. Rows are replaced and deleted in place: the table is outside [[time-model#Never Forget]].
- **Not statements:** no eid, history or layers. Leases are not volatile values or virtual properties, are seen only in a now view, and are part of their transaction like volatile writes.
- **Why a table, not a column:** volatile values are read as properties by the SQL generator, the native runner and the resolvers, none of which has an instant to hide an expired value with. A separate table leaves those paths unchanged.
- **Surfaces:** the bridge, Node, Python, MCP and `tm` expose leases and volatile writes ([[bindings#JSON Bridge#Volatile Values And Leases]], [[api#MCP Tools]], [[api#CLI]]). The bridge and bindings need the instant; MCP and the CLI default it to the wall clock and report it. A single-claim call aborts a held claim's transaction, so polling leaves no history.
- **One implementation:** [[crates/tm-core/src/lease.rs#claim]] and its siblings work over the storage traits. The SQL engine reaches them through `SqlStore`, the storage-trait engine directly, so SQLite, redb and the in-memory store share the rules.

## Format Versioning

`meta.format_version` records the schema version. Opening a file with an unknown newer version fails, and older versions are migrated forward inside one transaction.

Migrations must respect [[time-model#Never Forget]]. They may add columns, indexes and tables, but never drop or rewrite triples.

- **Current:** format 10. The migrations are [[crates/tm-core/src/storage/migrate.rs#MIGRATIONS]], applied in order by `run_migrations` inside the open transaction; a file newer than the build fails with `FormatVersion`.
- **Format 2** inserts the `meta` rows `text_index = 0` and `text_stale = 0` of [[storage#Text Index]]. It runs on every host, creates no FTS5 table and touches no `triple`, `term` or `tx` row.
- **Format 3** creates the empty derived tables of [[storage#Saved Answers]] and reads or writes no graph row.
- **Format 4** adds the triggers `triple_add_date` and `triple_ret_date` ([[crates/tm-core/src/storage/mod.rs#DDL_DATE_GUARDS]]). A statement's dates must name the latest transaction in `tx`, strictly above the committed `meta.last_t` watermark; insertion and retraction in the same transaction are allowed. Historical rows are preserved, including references that were already non-conformant, and older engines refuse the newer format.
- **Format 5** creates the empty, append-only table of [[storage#Embeddings]] with its no-update and no-delete triggers. It needs no host capability and reads or writes no graph row.
- **Format 6** creates the `lineage` table of [[branching#Files Have An Identity And A Lineage]] and inserts the file's `self` row with a fresh v4 UUID, built from SQLite's `randomblob` in a column default so every host can run it. It reads or writes no graph row. Fork records (`parent`) are written only by `fork`.
- **Format 7** adds the merge-back and rebase tables (`merge_map`, `merge_cursor`, `merge_source`, `rebase_map`, plus append-only triggers on `merge_map`, `merge_source` and `rebase_map`, and the `merge_source_merge_t` index, in `crates/tm-core/src/storage/ddl_merge_back.sql`). It reads or writes no graph row.
- **Format 8** creates the empty `seal_key` table of [[time-model#Erasure]] with a no-delete trigger and a destroy-once trigger (`crates/tm-core/src/storage/ddl_seal.sql`), and writer connections set `PRAGMA secure_delete = ON`. It reads or writes no graph row.
- **Format 9** creates the sync tables of [[branching#Sync Origins Come From The Parent]] (`crates/tm-core/src/storage/ddl_sync.sql`): `origin` (number to lineage UUID, never reused), `origin_range` (counters inherited from an ancestor), `merged_from` (the origin transaction and instant of each merged statement) and `sync_peer` (the cursors; the one mutable table), with no-delete and no-update triggers on the first three, and inserts `meta.origin = 0`. No graph row is read or written.
- **Format 10** creates the empty `lease` table of [[storage#Leases]] (`crates/tm-core/src/storage/ddl_lease.sql`), keyed by `(s, key)`, without triggers: rows are replaced and deleted. No graph row is read or written.
- A new file is created as format 1 and migrated forward like an old file, so fresh and migrated files have the same schema.
- The bump is what keeps the derived index honest: a format-1 build, which would write strings without indexing them, refuses a format-2 file with `FormatVersion` instead of letting `term_fts` drift.

Each step adds bookkeeping or derived tables beside the graph and leaves `triple`, `term` and `tx` exactly as they were. Derived state can be rebuilt (`term_fts`) or discarded (`saved_answer`) without losing any fact.

```plantuml
@startuml format-versions
skinparam shadowing false
state "Format 1" as F1 : graph tables: term, tx, triple + indexes\nvolatile, pred_multi, meta\ninvariant triggers (never forget)
state "Format 2" as F2 : + meta rows text_index = 0, text_stale = 0\nterm_fts created only when the index is built\n(derived, rebuildable, FTS5 hosts only)
state "Format 3" as F3 : + saved_answer, saved_answer_dep\n(derived records, written by derived_write,\nno tx row, no event)
[*] --> F1 : new file
F1 --> F2 : v1_to_v2\n(no graph row read or written)
F2 --> F3 : v2_to_v3\n(no graph row read or written)
state "Format 4" as F4 : + date guard triggers\n(triple_add_date, triple_ret_date)
state "Format 5" as F5 : + embedding (append-only vectors,\nsource data supplied by the caller)
state "Format 6" as F6 : + lineage (file UUID, fork record)
state "Format 7" as F7 : + merge_map, merge_cursor, merge_source, rebase_map
F3 --> F4 : v3_to_v4
F4 --> F5 : v4_to_v5\n(no graph row read or written)
F5 --> F6 : v5_to_v6\n(no graph row read or written)
F6 --> [*] : current
note bottom of F6
  An older build opening a newer file fails with FormatVersion.
  Graph history is never rewritten by a migration.
end note
@enduml
```

## Text Index

The derived FTS5 index behind text recall ([[query#Text Recall]]). It holds one row per distinct string ever stored as a statement object, and can always be rebuilt from the graph.

```sql
CREATE VIRTUAL TABLE term_fts USING fts5(text, lang UNINDEXED,
  tokenize = 'unicode61 remove_diacritics 2');
-- rowid = the value's full ObjectId (SHORT_STR, STR or LANG_STR)
-- meta: text_index = index version (0: never built), text_stale = lowest eid not indexed (0: none)
```

- **What is indexed:** plain strings, inline (`SHORT_STR`, decoded into the index without a dictionary row) or in the dictionary (`STR`), and language-tagged strings (`LANG_STR`, with their tag in `lang`). Typed literals, IRIs and numbers are not searchable. Values of retracted statements stay indexed; visibility is decided at recall time.
- **Opt-in:** a file has no `term_fts` until the index is built by `OpenOptions::text_index`, `Db::enable_text_index` or `Db::rebuild_text_index`. Once built, every writer on a host with FTS5 keeps it current.
- **Upkeep:** each new statement with a string object adds its value inside the write transaction (`Tx::index_text`, through [[crates/tm-core/src/text.rs#index_value]]), so speculations, dry runs and failed transactions roll their index rows back with everything else.
- **Hosts without FTS5** never issue FTS5 SQL. While the index exists they set `text_stale` to the first string statement they write. The next writer with FTS5 (at open or at the start of a transaction) indexes every string statement from that eid and clears it; until then recall fails with `TextIndexUnavailable` rather than miss hits.
- **Rebuild** ([[crates/tm-core/src/text.rs#rebuild]]) drops and refills `term_fts` from the statements in one write transaction. It reads `triple` and `term` and changes neither, nor `tx`; recall afterwards returns what it returned before. `text_index` stores the layout version, so a later tokenizer change is a rebuild, not a format migration.

## Saved Answers

Derived records of saved queries and their last results ([[query#Saved Answers]]). Format 3 creates the two tables; they stay empty until an answer is saved and never feed back into the graph.

```sql
CREATE TABLE saved_answer (
  name TEXT PRIMARY KEY, layout INTEGER NOT NULL,       -- record layout version (1)
  language TEXT NOT NULL, query TEXT NOT NULL,          -- 'sparql' | 'cypher', verbatim text
  params TEXT NOT NULL, view TEXT NOT NULL,             -- JSON, exactly as saved
  settings TEXT NOT NULL,                               -- JSON: @vocab and prefixes at save time
  result TEXT NOT NULL, coverage TEXT NOT NULL,         -- JSON
  checkpoint INTEGER NOT NULL, cursor INTEGER NOT NULL, -- t the result reflects; events processed
  evaluated_at INTEGER NOT NULL, revision INTEGER NOT NULL,
  status INTEGER NOT NULL,                              -- 0 fresh, 1 recheck, 2 stale
  cause INTEGER, cause_t INTEGER, cause_eid INTEGER, cause_op INTEGER, cause_kind INTEGER,
  error TEXT                                            -- last failed refresh
) STRICT;
CREATE TABLE saved_answer_dep (name TEXT NOT NULL, eid INTEGER NOT NULL,
  PRIMARY KEY (name, eid)) STRICT, WITHOUT ROWID;      -- the cited statements
CREATE INDEX saved_answer_dep_eid ON saved_answer_dep(eid);
```

- **Derived, not history:** rows are written by `Store::derived_write`, one `BEGIN IMMEDIATE` that allocates no transaction number, logs no event and changes no counter. No invariant trigger guards them, and deleting a saved answer deletes only its record.
- **Layout version:** `layout` lets a later build change the record shape without a format bump; a build refuses a row of a layout it does not know with `Unsupported`.
- **Why a format bump:** a format-2 build would leave the tables alone and still be correct, since the cursor replays the log, but the rule of [[storage#Format Versioning]] is that every schema addition is a migration.

## Embeddings

Vectors of vector recall ([[query#Vector Recall]]), one per (model, statement), in the format-5 table `embedding`. They are source data supplied by the caller, not a derived index, so they are guarded like the graph.

```sql
CREATE TABLE embedding (
  model INTEGER NOT NULL,  -- IRI ObjectId of the model
  eid   INTEGER NOT NULL,  -- STMT ObjectId of the statement the vector describes
  t     INTEGER NOT NULL,  -- transaction that stored it
  bits  BLOB NOT NULL,     -- sign bits, ceil(dim / 8) bytes, for the binary prefilter
  vec   BLOB NOT NULL      -- dim values, little-endian f32 or f16; unit length for cosine
) STRICT;
CREATE UNIQUE INDEX embedding_model_eid ON embedding(model, eid);
CREATE INDEX embedding_bits ON embedding(model, eid, bits);  -- covering index for the prefilter
-- triggers embedding_no_delete and embedding_no_update abort any DELETE or UPDATE
```

- **Append-only:** `Tx::set_embedding` ([[crates/tm-core/src/engine/embedding.rs]]) inserts inside the write transaction, so a rollback, dry run or speculation leaves no row. The identical vector again is a no-op; a different one is `EmbeddingConflict`. A new model IRI adds new rows beside the old ones.
- **Layout:** with f32 at 768 dimensions a row is about 3.2 KB, roughly one page; f16 halves `vec`. The covering index `embedding_bits` lets a prefilter scan read about 100 bytes per row from the index instead of a page per row.
- **No capability:** plain tables, read with ordinary SQL on every host (rusqlite, WASM). The names `vec_*` stay reserved for an optional accelerator ([[query#Vector Recall#Future Tiers]]).
- **Model definitions** are graph statements, not rows here: see [[query#Vector Recall#Embeddings And Models]].

## redb Layout

The second backend keeps the same logical rows in one redb file (layout 5, `tm-redb`): every integer is the one SQLite stores, encoded big-endian with the sign bit flipped so that byte order is numeric order.

Keys and values are byte strings compared with `memcmp`, so redb can shorten the separators of its internal nodes. Decisions are in [[backends#Six Live Permutations]] and [[backends#Same Logical Database]]; the code is [[crates/tm-redb/src/store.rs#RedbStore]].

| Table | Key | Value |
|---|---|---|
| `stmt` | eid | `s, p, o, t_add, t_ret, v_from, v_to, ret_kind` |
| `l_spo`, `l_sop`, `l_pso`, `l_pos`, `l_osp`, `l_ops` | `(a, b, c, eid)` of live statements | `t_add, v_from, v_to` |
| `h_spo`, `h_pos`, `h_osp` | `(a, b, c, MAX − t_add, eid)` of every statement | `t_ret, ret_kind, v_from, v_to` |
| `log_add`, `log_ret` | `(t, eid)` | — |
| `term`, `term_key` | id / encoded `(tag, dt, lang, lex)` | encoded term / id |
| `tx`, `tx_instant` | t / instant | instant / t |
| `meta`, `info` | counter or format key | value; `info` holds `engine = tiramemsu`, `layout = 5` |
| `lineage` | role (`self`, `parent`) | encoded [[crates/tm-core/src/lineage.rs#LineageRow]]: UUID, creation instant and, in a fork, the parent record |
| `merge_map`, `merge_cursor`, `merge_source`, `merge_source_tx`, `rebase_map` | `(fork, kind, id)` / `fork` / `(eid, merge_t, op, fork, child_eid)` | squash merge-back id maps, cursors, provenance rows and rebase id maps ([[branching#Squash Keeps Inherited Ids And Maps New Ones]]) |
| `origin`, `origin_range`, `merged_from`, `sync_peer` | number / `(kind, hi)` / eid / peer UUID | `registered_t`, UUID and label / origin / `(origin, origin_t, instant)` / `(received_to_t, sent_to_t)`: [[branching#Sync Origins Come From The Parent]] |
| `seal_key` | `enc(subject) enc(generation)` | flags, `created_t`, `destroyed_t`, key bytes, provider reference (destroyed once, bytes dropped) |
| `pred_multi`, `pred_stats` | predicate | — / live statements, distinct live subjects, distinct live objects |
| `volatile`, `embedding` | `(s, key)` / `(model, eid)` | value / `t`, sign bits, vector |
| `lease` | `(s, key)` | `holder, claimed_at, expires_at` ([[storage#Leases]]) |
| `text_doc`, `text_token`, `text_post` | value / token / `token 0 value` | token count and language / document frequency / positions |

- **Scans:** every combination of bound positions is a key prefix of one live permutation and one history permutation ([[crates/tm-redb/src/tables.rs#live_for]]); an unbound scan reads `stmt` in eid order. Live rows carry their valid time and `t_add`, so a live scan never looks up `stmt`. `ReadStore::scan_each` streams rows through a callback without boxing an iterator, and `RedbRead::count` counts prefix keys without decoding values.
- **Writes:** an assert inserts the `stmt` row, six live keys, three history keys and the log entry; a retraction deletes the six live keys and rewrites the history values. `Backend::write_with` runs a scoped `RedbWriteSession` that holds lazily-opened `Table` handles across the transaction, encodes fixed-width keys on the stack, and flushes buffered `pred_stats` deltas once per modified predicate before commit.
- **Statistics:** `pred_stats` changes in the same write transaction (buffered per predicate in `RedbWriteSession` and visible to in-transaction reads); a distinct count moves only when the `(p, s)` or `(p, o)` prefix of `l_pso` / `l_pos` becomes empty or non-empty. On SQLite, automatic `ANALYZE` scales with database growth at `max(optimize_every, last_analyzed_statements / 4)` to avoid repeated full-table stalls.
- **Writer caches:** both `tm_core::Store` (invalidated on `PRAGMA data_version`) and `tm_store::Engine` (invalidated on `last_t` mismatch) persist committed `schema_cache`, `multi_seen`, `in_graph`, and predicate metadata across transactions using rollback-safe commit overlays, and `retract` returns the retracted predicate id directly.
- **Text index:** postings with token positions, document lengths and frequencies in redb tables, written in the statement's transaction. Matching and `bm25()` follow FTS5 exactly ([[crates/tm-store/src/search.rs#match_values]]), so recall is identical on both backends.
- **Zero-copy values:** fixed-width values are read as `&[u8; N]`, which redb stores under the same type name as `[u8; N]`, so the file format is unchanged; the owned array type decodes byte by byte and was the largest cost of a scan.
- **Readers:** a view is one redb read transaction whose `ReadOnlyTable` handles open lazily via `OnceLock`; query entry points share one MVCC snapshot across settings, planning, execution, and decoding. There is no pool and no wait for the writer. Compaction (`Db::compact`) needs no other open transaction and uses redb's `CompactionMode::Balanced`: pages move to the front and the file is truncated, but partly filled pages are not repacked.
- **Layout 4 → 5:** layout 5 adds the `lease` table; a layout-4 file gains it in place on open and its `meta.format_version` moves to 10. `convert` copies leases in both directions.
- **Layout 3 → 4:** layout 4 adds the four peer-sync tables and `seal_key` above and `meta.origin` (absent means 0); a layout 3 file gains them in place on open and its `meta.format_version` moves to 9. `convert` copies them, and the sealing keys, in both directions.
- **Layout 2 → 3:** layout 2 added `lineage` ([[branching#Files Have An Identity And A Lineage]]). Layout 3 adds `merge_map`, `merge_cursor`, `merge_source`, `merge_source_tx` and `rebase_map` (`meta.format_version` moves to 7, `info.layout` becomes 3). Layout-1 and layout-2 files upgrade in place on open inside one write transaction without touching any graph row. The UUID for layout-1 upgrades comes from the `getrandom` crate.
- **redb version:** redb 5 since 0.13.0 (releases 0.8.0–0.12.0 shipped 4.4.0). Every table is a byte string, `&[u8; N]`, `&str`, an integer or `()`, never an `Option` or a custom `Value`, so redb 5's new `Option` encoding does not affect the layout. Files from earlier releases open unchanged, still at layout 1; a file written by redb 4.4 is kept as a test fixture (OpenSpec change `upgrade-redb`). The file is opened read-write in redb's default `ExclusiveWriter` mode, so a second process, of this or an older release, is refused.
- **Durability:** `OpenOptions::durability` ([[backends#Durability Modes]]): `Normal` commits non-durably and a flusher makes the file durable within `flush_interval` (50 ms) or every `flush_commits` (1000) commits; `Immediate` fsyncs every commit; `None` only on `Db::sync` and close. A crash returns the file to its last durable commit.

### Conversion

`tiramemsu::convert(src, dst, backend)` copies a database between backends losslessly through the storage traits ([[crates/tiramemsu/src/backend.rs#convert]]).

It replays the history in transaction order (terms, then per transaction its row, additions and retractions), so SQLite's date-guard triggers accept every write; counters with burned ids come last, and the destination rebuilds its text index. A SQLite file is read and written through `tm_core::sqlstore::SqlStore`.
