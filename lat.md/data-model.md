---
openspec: [derived-beliefs]
---
# Data Model

Everything is a triple with its own identity (eid). Properties, relationships, labels, schema, provenance and bookkeeping are all triples; eids can be the subject or object of other triples.

This is MillenniumDB's domain graph, with its separate Properties table dropped so that every property is addressable too. See [[prior-art#MillenniumDB]] and [[prior-art#Neptune OneGraph]].

## Statements

A statement is one row `(eid, s, p, o)` plus its lifetime and valid time. The eid is its address. Content `(s, p, o, v_from, v_to)` never changes after insert.

| Field | Kind | Meaning |
|---|---|---|
| `eid` | `STMT` ObjectId | Identity of this occurrence of the fact. Never reused. See [[storage#Triple Table]] |
| `s` | `IRI`, `NODE`, `BNODE`, `STMT`, `TX` | Subject. May be another statement (layers) or a transaction (tx metadata) |
| `p` | `IRI` | Predicate |
| `o` | any ObjectId | Object: a node, a literal, or another statement |
| `t_add`, `t_ret` | tx numbers | Transaction-time lifetime. See [[time-model#Transaction Time]] |
| `v_from`, `v_to` | epoch ms or NULL | Valid-time interval, half-open. See [[time-model#Valid Time]] |
| `ret_kind` | small int | Why `t_ret` was set: explicit, cascade, supersede or cardinality. See [[time-model#Event Log]] |

A statement whose object is a literal is a **property** of its subject. A statement whose object is a node or a statement is a **relationship**. `sys:isEdge` overrides this per predicate. See [[query#Front Ends#Cypher Dual View]].

```plantuml
@startuml statement-model
skinparam shadowing false
hide empty methods

class Statement {
  eid : ObjectId <<STMT>>
  s : ObjectId
  p : ObjectId <<IRI>>
  o : ObjectId
  t_add : Tx
  t_ret : Tx?
  v_from : EpochMs?
  v_to : EpochMs?
  ret_kind : RetKind?
}
class Node {
  id : ObjectId <<IRI|NODE|BNODE>>
}
class Literal {
  id : ObjectId <<INT|BOOL|DATE|DATETIME|SHORT_STR|STR|LANG_STR|TYPED|DOUBLE|DECIMAL>>
}
class Transaction {
  t : Tx <<TX>>
  instant : EpochMs
}
class Term {
  id : payload
  tag : Tag
  lex : text
  dt : ObjectId?
  lang : text?
  num : real?
}

Statement --> "s" Node
Statement --> "s" Statement : layer
Statement --> "s" Transaction : tx metadata
Statement --> "o" Node
Statement --> "o" Literal
Statement --> "o" Statement : reference
Statement --> "t_add / t_ret" Transaction
Literal ..> Term : non-inline values
Node ..> Term : IRIs
@enduml
```

## Layers

Layers are built by attaching triples to eids of lower layers: confidence, provenance, validity, beliefs about facts. Nesting has no depth limit, and it is how "layered" is meant.

```plantuml
@startuml layers-example
skinparam shadowing false
object "e1" as e1 {
  s = :alice
  p = :worksAt
  o = :acme
}
object "e2" as e2 {
  s = e1
  p = :confidence
  o = 0.8
}
object "e3" as e3 {
  s = e1
  p = sys:confirmedBy
  o = tx42
}
object "e7" as e7 {
  s = :belief9
  p = :supportedBy
  o = e1
}
object "e8" as e8 {
  s = e7
  p = :method
  o = "llm-extraction"
}
e2 --> e1 : subject
e3 --> e1 : subject
e7 --> e1 : object
e8 --> e7 : subject
@enduml
```

Rules:
- A statement may not use its own eid as its subject or object. Longer cycles (e7 about e8 about e7) are allowed, and the cascade handles them with a visited set. See [[time-model#Cascade]].
- There is no named-graph column. Context, source, session or agent membership is itself a layer triple on the eid, e.g. `(e1 sys:inGraph :session12)`, which is how [[data-model#Named Graphs]] work. Physical isolation per agent means one SQLite file per agent.
- Transactions are subjects too: `(tx205 sys:reason "user correction")`, `(tx205 sys:author :agent7)`.
- **Typed layers:** a layer predicate can be declared to annotate only statements with `(v:confidence sys:subjectType sys:STMT)`. Then `(e1 v:confidence 0.8)` is accepted and `(v:alice v:confidence 0.8)` fails with `SubjectTypeMismatch`, so a query reading `?e v:confidence ?c` sees only statement annotations. See [[data-model#Predicate Schema]].

### Ingest Layers

The ingest companion writes three typed layers on every fact it asserts: `ingest:confidence`, `ingest:source` and `ingest:quote`, all under `urn:tiramemsu:ingest:` ([[ingest#Layers On Statements And Metadata On The Transaction]]).

The source layer points at a source node `ingest:source:<source id>/<message id or offsets>`, which carries `ingest:document` and `ingest:messageId` or `ingest:offsets`. The three predicates are declared `sys:subjectType sys:STMT` on first use, so `View.conflicts(confidence=, source=)` reads them. A project can rename every predicate.

## Named Graphs

A named graph is a node, and membership is a layer statement `(e sys:inGraph g)` on a statement's eid. Graphs are tags on statements, not containers, and they need no column, no table and no format change (D28).

```sparql
INSERT DATA { GRAPH v:session12 { v:alice v:worksAt v:acme } }   # statement + membership
INSERT DATA { v:session12 v:startedBy v:agent7 }                  # metadata: an ordinary triple
```

- **Graph names:** an `IRI`, `NODE`, `BNODE` or `STMT` id. A literal or transaction is `InvalidGraphName`. A statement name makes an edge a container; see [[data-model#Named Graphs#Statement Graphs]]. A graph exists in a view while at least one membership of a visible statement is visible; `CREATE GRAPH` also declares it with `(g rdf:type sys:Graph)`, so empty graphs can be listed.
- **Tags, not containers:** one statement keeps one eid however many graphs it is in, so assert stays idempotent and confidence on a fact belongs to the fact. `INSERT DATA` into two graphs gives one statement and two memberships.
- **Membership is a statement:** it has its own eid, transaction time and valid time, accepts layers (`{| v:addedBy … |}`), and is read in the pattern's own view, so `asOf` shows the graph as it was and `validAt` honours a bounded membership. SPARQL memberships have unbounded valid time; `Tx::add_to_graph` can bound it.
- **Engine-owned:** only `GRAPH` blocks, `WITH` and the `Tx` methods write `sys:inGraph`; a direct assert is `ReservedNamespace`. A statement whose predicate is in `sys:` (schema flags, bookkeeping) belongs to no graph.
- **Delete is membership-only:** `DELETE … { GRAPH <g> { t } }`, `Tx::remove_from_graph`, `CLEAR GRAPH` and `DROP GRAPH` retract memberships and never the member statement. A plain delete retracts the statement, and the cascade retracts its memberships (`ret_kind` cascade). Superseding a member statement drops its own memberships; the writer adds the replacement to graphs explicitly.
- **Default graph is the union** of every visible statement (Decision D28, a deviation from W3C SPARQL, where it holds only triples outside named graphs). `FROM <g>` narrows it to members of `g`; `FROM NAMED` limits `GRAPH`. See [[query#Front Ends#SPARQL]].
- **Paths inside a graph:** a path is in a graph set when every statement it traverses is a member of one of the graphs in the hop's view, so `GRAPH <g> { :a :knows+ ?x }` follows only `g`'s statements and `asOf` follows `g` as it was. See [[query#Physical Planning#Path Engine]].
- **Metadata about a graph** is ordinary triples with the graph as subject. They are not members of the graph merely because of their subject.
- **Use graphs or plain layers:** use graphs for dataset syntax and interchange; use a plain layer triple such as `(e v:session :s12)` when a query never needs `GRAPH`. Both are layers underneath.
- **Cost:** one extra row and its nine index entries per membership, about 1.9 times the file for a store where every live statement has one membership ([[storage#Graph Memberships]]). `GRAPH <g>` seeks `(p = sys:inGraph, o = g)` on the live `(p, o)` index and costs the size of the graph.

Implementation: `crates/tm-core/src/engine/graph.rs` holds the `Tx` operations, [[crates/tm-core/src/read.rs#graph_members]] the reads behind `View::graphs` and `View::graph_members`, and the graph selector on `TriplePattern` lowers to a membership join in `tm-exec`.

### Statement Graphs

A statement eid can name a graph, so an edge holds a subgraph of its own: the second metagraph power, a vertex or edge as container (D36).

```sparql
INSERT DATA { v:p7 v:enrolledIn v:trial3 }                               # eid 1
INSERT DATA { GRAPH <urn:tiramemsu:stmt:1> { v:drSmith v:role v:investigator } }
SELECT ?s WHERE { v:p7 v:enrolledIn v:trial3 ~ ?e . GRAPH ?e { ?s ?p ?o } }
```

- **Liveness:** adding a membership needs the graph statement to be live, else `NotLive(graph)`. A membership's object is its graph, so retracting the edge cascades to every membership in it and leaves the members live: the container goes, the facts stay.
- **Time:** transaction-time views agree without a join, because the edge and its memberships retract in one transaction. Valid time is not clamped: a membership keeps its own interval, like any layer.
- **Supersede:** a membership whose graph is in the cascade set is replayed with its graph mapped through σ, so a corrected edge keeps its contents and the members keep their eids. A member's own memberships in other graphs are still dropped. See [[time-model#Operations#Supersede]].
- **Everything else is unchanged:** `GRAPH ?g`, `FROM`, `WITH`, `CLEAR`, `DROP`, paths and `View::graphs` work as for node graphs; a statement graph renders as `urn:tiramemsu:stmt:<n>`.


## Fact Bundles

A fact bundle moves a belief with its evidence from one database file to another (one file per agent). `View::bundle(root)` builds it from a view; `Tx::import_bundle` writes it with assert semantics.

`View::bundle_with(root)` also returns the eids withheld because their object is sealed (crypto-shredding) or they reference such a statement; sealed plaintext never leaves the file, and the JSON bridge adds a `withheld` array when it is non-empty. See [[time-model#Erasure]].

Eids, node ids and transaction numbers are local to a file, so a bundle names its statements by bundle-local ids and travels as values. The type is [[crates/tm-core/src/bundle.rs#Bundle]]: ordered statements `{local, s, p, o, valid}` where a position is a `Value`, a local statement id or a local anonymous-node label, plus the root's local id.

- **Members:** the root's [[time-model#Cascade#Dependents]] in the view (its layers, the beliefs that cite it, its memberships), plus the downward closure: every visible statement a member references in `s` or `o`, transitively, so no imported layer dangles. The dependents of that evidence are not taken, or the bundle would grow into the whole connected component.
- **Left out, with whatever references them:** statements whose `s` or `o` is a transaction (numbers are local to a file: `sys:confirmedBy`, tx metadata); predicates a user write cannot repeat, i.e. engine bookkeeping such as `sys:supersedes` (`sys:inGraph` is kept, import writes it through `add_to_graph`; `sys:derivedFrom` is kept, import writes it through `derive`); statements that reference a statement outside the view. A root that falls under these rules is `Unsupported`; an invisible root is `NotLive`.
- **Order:** references first, ties by source eid, reference-cycle members last; local ids are positions. The same view of the same data gives an equal bundle, so output is stable.
- **Anonymous nodes:** `NODE` and `BNODE` ids become bundle-local labels, never skolem IRIs (`urn:tiramemsu:node:5` would name node 5 of the target). Import mints one fresh `NODE` per label, so a node shared by two statements stays shared. As with RDF blank nodes, importing twice mints twice; the `NODE`/`BNODE` distinction is not carried.
- **Import:** references first (a derived statement after its supports), `sys:inGraph` through `add_to_graph`, a statement with support links through `derive` with its supports mapped to their eids here ([[data-model#Derived Beliefs]]), everything else through `assert` with its valid time, in the caller's transaction. So a second import changes nothing, a root fact already present (same content, overlapping valid time) takes the layers on its existing eid, parallel edges with equal content collapse into one statement, schema checks of the target apply, and any failure rolls the whole transaction back. The report maps each local id to `(eid, new)`.
- **Cycles:** a reference cycle (e7 about e8 about e7) is exported but import fails with `Unsupported("bundle with a reference cycle")` before writing. Supersede replays cycles by pre-allocating eids, but that is create semantics, and finding an equal cycle in the target is a subgraph-isomorphism question.
- **Not carried:** transaction time (imported statements get the importing transaction), lifetimes and history, and transaction metadata.

The walk and exclusions are [[crates/tm-core/src/bundle.rs#export]]; import is `crates/tm-core/src/engine/bundle.rs`. The JSON bridge has the read `bundle` and the transaction op `importBundle` ([[bindings#JSON Bridge#Operations]]).

- **Bundles vs merge-back vs sync:** a fact bundle exports one belief and its evidence as standalone values between unrelated files (no shared history, no retractions, `assert` semantics). Squash merge-back ([[branching#Two Merge Modes]]) replays a fork's net change (insertions, retractions, derivations, provenance) back into its parent using inherited ids and a persistent `merge_map`, with policy gates, preview digests and selective undo. Peer sync (`add-memory-merge`) will exchange change sets across long-lived peers using origin bits without remapping ids.

### Bundle Formats

The facade trait `BundleFormat` gives a bundle a versioned JSON form and an RDF 1.2 N-Triples export; `tm-core` stays free of a JSON dependency.

- **JSON** (`tiramemsu-bundle/1`): `{"format", "root", "statements": [{"id", "s", "p", "o", "validFrom"?, "validTo"?}]}` with terms `{"iri"}`, `{"ref": id}`, `{"blank": label}`, `{"lex", "datatype"}` or `{"lex", "lang"}`, and times in epoch ms. Literals always carry their datatype, so `from_json(to_json(b)) == b`. `from_json` refuses another version and checks the structure (`InvalidTerm`).
- **Signed envelopes**: `tiramemsu-signed-bundle/1` is Ed25519 over the RFC 8785 canonical JSON of `{alg, bundle, keyId, signedAt}`. With feature `signing-pq`, `tiramemsu-signed-bundle/2` carries `alg: "Ed25519+ML-DSA-65"` (RFC 10073, context `tiramemsu-signed-bundle/2`, module `signing_pq`): both halves must verify, the key id is the SHA-256 of the two public keys, and each parser refuses the other version.
- **N-Triples** (export only): per statement its triple, `_:s<id> rdf:reifies <<( s p o )>>`, and `tm:validFrom` / `tm:validTo` on the reifier; a statement in a position is its reifier, so a layer reads as an RDF 1.2 annotation. Written by the `tm-sparql` N-Triples writer.

- **Signed** (`tiramemsu-signed-bundle/1`, cargo feature `signing`): `{"format", "bundle", "signature": {"alg": "Ed25519", "publicKey", "keyId", "signedAt", "sig"}}`. The signature covers the RFC 8785 canonical JSON of `{"alg", "bundle", "keyId", "signedAt"}`, so key order and whitespace do not matter; the key id is `urn:tiramemsu:key:ed25519:<hex of the public key>`. [[crates/tiramemsu/src/signing.rs#SignedBundle]] signs and verifies, and a `TrustPolicy` (trusted keys, `require_signature`) is applied before the writer is taken, so a forged bundle (`SignatureInvalid`), an untrusted signer (`UntrustedSigner`) or an unsigned one under a requiring policy (`SignatureRequired`) costs no transaction and no id. `Db::import_signed_bundle` imports with ordinary bundle semantics and records the signer as the transaction's `sys:source`, which conflict review and text-recall evidence already count; with `confirm_existing`, statements the import found in place are confirmed too. `Db::preview_signed_bundle` names the signer. The JSON bridge has `signBundle`, `verifyBundle` and the `signed`, `trustedKeys`, `requireSignature` and `confirmExisting` fields of `importBundle` and `previewBundle`; Node and Python wrap them, and the MCP server takes the policy from `--trusted-key` and `--require-signed-bundles`. The store never holds a private key, and there is no key management or revocation.

See [[crates/tiramemsu/src/bundle.rs#BundleFormat]].

### Import Preview

`Db::preview_bundle(&bundle)` shows what importing a bundle would do before anything is written: the import runs as a dry run with full semantics and is discarded.

- **Same semantics:** it is `Tx::import_bundle` inside `TxOptions { dry_run: true }` ([[time-model#Speculative Transactions]]), so validation, idempotent reuse, schema checks and cardinality-one replacement are exactly those of a real import.
- **Result** `BundlePreview`: `import` (each local id with its eid and `new`: proposed or reused), the dry-run `report` (proposed `asserted`, reused `existing`, `retracted` by cardinality-one replacement, `memberships`), `failure` (a schema or write-semantics error such as `UniqueViolation`, reported rather than raised), `burned` (`IdUsage`: the statement eids, nodes, blank nodes and terms the dry run allocated, never issued again) and `scope` (`basis`, the last committed transaction it read, the would-be `t` and instant).
- **Nothing committed:** no `triple`, `tx` or event row; only the id counters advance over the burned ids. A malformed bundle (`InvalidTerm`) is refused before the writer is taken, and a reference cycle stays `Unsupported`.
- **Explicit application:** a preview reserves nothing. Applying is the ordinary write `tx.import_bundle(&bundle)`, which revalidates against the database as it is then and either commits atomically or fails with the schema error. No source is chosen silently, and bundles remain interchange, not replica-log synchronization.

The facade code is [[crates/tiramemsu/src/review.rs#Db#preview_bundle]]; `Tx::id_usage` reports the allocated ids.

## Derived Beliefs

A derived belief is an ordinary statement `D` written with one engine-owned link `(D sys:derivedFrom e)` per supporting statement, so retracting or correcting any support retracts the belief in the same transaction.

`Tx::derive(s, p, o, valid, support)` writes it; the decisions behind it are [[derived-beliefs]].

- **Support:** non-empty, every member a live statement (`InvalidTerm`, `NotLive` otherwise). Supports may themselves be derived, so beliefs chain. Links are valid always and written in ascending support order after `D`.
- **Conjunctive and disjunctive:** one derivation falls when any support goes; the same content derived twice from different supports is two statements, and stays live while one derivation stands ([[derived-beliefs#Conjunctive Within A Derivation]]).
- **Idempotent per support set:** deriving the same content with an overlapping interval from exactly the same live supports returns `Existing(D)`; anything else creates a statement, also over an identical fact asserted independently, which never acquires links ([[derived-beliefs#Idempotent Per Support Set]]). Schema checks apply to `D` as to `create`.
- **Engine-owned links:** asserting, creating or superseding `sys:derivedFrom` directly is `ReservedNamespace`. SPARQL and Cypher read the links like any `sys:` predicate, by name.
- **Cascade and supersede:** see [[time-model#Cascade]] and [[time-model#Operations#Supersede]]. Correcting a support drops the belief (not replayed); correcting the belief, for example widening its interval, replays its links.
- **Derived keys:** `Tx::upsert_derived(p, o, support)` returns the node of a live key `(n p o)` derived from exactly `support`, or a new node whose key is written through `derive`, so a rule engine's invented nodes are reused across runs and their keys fall with their support ([[derived-beliefs#Derived Upsert For Invented Nodes]]).
- **Surfaces:** the facade `Tx::derive` and `Tx::upsert_derived`, the JSON bridge transaction op `derive` (`support` is a list of eids or refs), Node `tx.derive`, Python `tx.derive` and the MCP write tool `derive`, hidden in read-only mode ([[bindings#JSON Bridge#Operations]]).

Both engines implement it, the SQL engine in `crates/tm-core/src/engine/derive.rs` and the trait engine in `crates/tm-store/src/engine/derive.rs` ([[derived-beliefs#Both Engines One Oracle]]).

Rule languages write them through one commit core: N3 rule sets and stored Datalog programs derive each conclusion with its premises and the rules' statement as support ([[reasoning#Rules Are Support]], [[datalog#Shared Materialization With Reconciliation]]).

## ObjectId

Every value in `s`, `p`, `o` and `eid` is a signed 64-bit integer: a 60-bit payload shifted left by 4, OR-ed with a 4-bit tag in the low bits.

`id = (payload << 4) | tag`. Low-bit tagging keeps small ids small, because SQLite stores integers as 1–8 byte varints. It also keeps signed order within a tag, which SQLite's signed comparison needs. MillenniumDB's high-byte tag would break both. See [[prior-art#MillenniumDB]].

| Tag | Name | Storage | Payload |
|---|---|---|---|
| 0 | `IRI` | dictionary | term id |
| 1 | `NODE` | inline | origin and counter (anonymous LPG node) |
| 2 | `BNODE` | inline | origin and counter (RDF blank node, skolemised on export) |
| 3 | `STMT` | inline | origin and statement counter (the eid) |
| 4 | `TX` | inline | origin and transaction number `t` |
| 5 | `INT` | inline | 60-bit signed integer |
| 6 | `BOOL` | inline | 0 or 1 |
| 7 | `DATETIME` | inline | `(epoch_ms << 11) \| tz`: signed epoch milliseconds (49 bits) and an 11-bit timezone code |
| 8 | `DATE` | inline | signed days since 1970-01-01 |
| 9 | `SHORT_STR` | inline | UTF-8 string of ≤ 7 bytes plus a 4-bit length |
| 10 | `STR` | dictionary | term id (plain string > 7 bytes) |
| 11 | `LANG_STR` | dictionary | term id (language-tagged string) |
| 12 | `TYPED` | dictionary | term id (any other datatype, or an out-of-range integer) |
| 13 | `DOUBLE` | dictionary | term id, with `num` set |
| 14 | `DECIMAL` | dictionary | term id, with `num` set |
| 15 | `SEALED` (reserved) | dictionary | term id of a crypto-shredded literal. Reserved for M6; format 1 rejects it. See [[time-model#Erasure]] |

### Canonical Encoding

Every value has exactly one ObjectId, so equality is always integer equality and idempotent assert can compare ids.

- An integer inside the 60-bit range is always `INT`. It is never a dictionary entry.
- A plain string of ≤ 7 UTF-8 bytes is always `SHORT_STR`.
- Numbers and booleans collapse to their value. This is a deliberate deviation from RDF term identity: `"01"^^xsd:integer` and `"1"^^xsd:integer` become the same value, and are returned in canonical form. Idempotent assert then matches by value.
- `xsd:dateTime` keeps its timezone. The payload is `(epoch_ms << 11) | tz`, where `tz` 0 means no timezone and 1–1681 is the offset in minutes plus 841 (−14:00 to +14:00). Digits below a millisecond are truncated, and instants beyond ±2⁴⁸ ms (about ±8 900 years) are `TYPED`.
- Two date-times are the same term only if both the instant and the offset match, as in RDF: `12:00+02:00` and `10:00Z` are two terms. Value comparison (`=`, `<`, ordering, Cypher equality) compares the instant, `id >> 15`, which needs no dictionary and no UDF. A date-time without a timezone is ordered as if it were UTC. Idempotent assert matches by term, so re-stating the same instant with another offset is a new fact (Cypher `SET` supersedes rather than no-ops).
- The offset is kept because a local time is part of what an agent remembers ("the meeting is at 09:00 Kyiv time"), and because SPARQL `TIMEZONE`/`TZ` and Cypher's zoned versus local date-times need it. `xsd:date` still drops a timezone suffix.

### Range Scans

A range filter on one predicate seeks from `(v << 4) | TAG` and keeps rows with `o & 15 = TAG`. A predicate usually holds a single datatype, so little is scanned in vain.

For `DATETIME` the bound is `(ms << 15) | 7` (any offset), since the instant is the high part of the payload.

Doubles and decimals are not inline. Their range queries go through the indexed `term.num` column and join back by id. See [[storage#Term Dictionary]].

### Origin Bits

The payload of the allocated tags `NODE`, `BNODE`, `STMT` and `TX` is `(origin << 48) | counter`: a 12-bit origin above a 48-bit counter. Format 1 writes only origin 0.

The origin is reserved for merging agent files later without rewriting ids: a statement would keep one id, and one skolem IRI, in every file that holds it. Reserving it now is free, while adding it after files exist would need the eid rewrite that [[time-model#Never Forget]] forbids. Merging is proposed in [[branching]]: squash merge-back needs no origin, and only sync peers take one, assigned by the parent they forked from.

- **Same ids today:** an origin 0 id equals the id of the layout without origins, so it has the same value, the same varint size and the same skolem IRI.
- **Accessors:** [[crates/tm-core/src/id.rs#ObjectId#origin]] and [[crates/tm-core/src/id.rs#ObjectId#counter]] split the payload, and return `None` for the other tags.
- **Foreign origins are accepted only when registered:** in a file that is a peer, an id whose origin is in its origin registry and is not its own number is accepted, and its skolem IRI is `urn:tiramemsu:stmt:<origin>.<n>` (likewise `node:`, `bnode:`, `tx:`); `<own>.<n>`, or an id an inherited range maps to an ancestor, parses to the local id. The context is entered per operation ([[crates/tm-core/src/sync.rs#OriginScope]]). The decimal form with the origin folded in is accepted only under the same registration.
- **Everything else is rejected:** an id with origin ≠ 0 fails with `Unsupported { feature }` naming the origin, the way tag 15 `SEALED` does. This covers a skolem IRI such as `urn:tiramemsu:stmt:281474976710661` (origin 1, counter 5), a `Value::Stmt`/`Node`/`BNode`/`Tx`, a raw ObjectId or eid passed to any write operation, a read lookup, and a fact bundle on import ([[data-model#Fact Bundles]]). The check is [[crates/tm-core/src/id.rs#ObjectId#check_origin]].
- **Bounded counters:** the largest number allocated per kind is 2⁴⁸ − 1 (about 2.8 × 10¹⁴, far beyond the 10⁴–10⁷ statements of D1). The next allocation fails the transaction with `IdSpaceExhausted { kind }` and leaves no trace, so a counter never spills into the origin bits. See [[storage#Triple Table]].

## Nodes and Identity

Across peers a node keeps one canonical name `(origin, counter)`; local ids stay origin 0 on disk and map to their canonical form through the inherited ranges ([[branching#Sync Origins Come From The Parent]]).

Cypher and SPARQL share one id space. A node is an `IRI`, an anonymous `NODE`, or a `BNODE`, and both languages see every node.

- A node created from SPARQL, or by IRI from Cypher, is an `IRI`.
- A node created by Cypher `CREATE (n)` without an IRI gets a `NODE` id. It is exported to RDF as `urn:tiramemsu:node:<n>`, and parsing that IRI returns the same `NODE` id, so the round trip is exact.
- A blank node from RDF input gets a `BNODE` id. It is exported as `urn:tiramemsu:bnode:<n>` (skolemised), including in SPARQL JSON results.
- Statement eids and transactions render as `urn:tiramemsu:stmt:<n>` and `urn:tiramemsu:tx:<t>`. All four skolem forms round-trip to the same ObjectId.
- Nodes have no lifetime. A node exists while any triple mentions it. Only statements are asserted and retracted.
- Cypher `@id` accepts a declared CURIE, an absolute IRI or one of the skolem forms ([[crates/tm-core/src/mapping.rs#Vocab#resolve_id]]); `elementId()` renders them back and `id()` returns the raw ObjectId.

## Vocabulary Mapping

Cypher names and RDF IRIs map through one configurable `@vocab` base plus a prefix table. Both are stored as `sys:` triples, so the mapping is versioned.

- **Cypher → IRI:** a bare name (label, relationship type, property key) resolves to `@vocab` + name, verbatim with no case change. A backticked CURIE such as `` `schema:name` `` resolves through the prefix table.
- **IRI → Cypher:** an IRI under `@vocab` shows as its local name. Otherwise it shows as a CURIE if a prefix matches, else as the full IRI in backticks.
- **Labels:** a Cypher label is an `rdf:type` triple. `labels(n)` returns the objects of `rdf:type` for `n`, without duplicates, in ascending order. `Statement` and `Predicate` are implicit labels: `:Statement` matches statements, `:Predicate` matches subjects of a schema flag, and a user class of the same local name is reachable through its CURIE or full IRI.
- **Resolution:** a name with `:` is a declared CURIE (`sys`, `tm`, `rdf`, `rdfs`, `xsd`, `v` and the table) or an absolute IRI, else a `Parse` error. Characters not allowed in an IRI are percent-encoded. See [[crates/tm-core/src/mapping.rs#Vocab#resolve_text]].
- **Rendering:** an IRI under `@vocab` whose local name has no `:` shows percent-decoded; otherwise the longest matching prefix wins (ties: smallest prefix name); otherwise the full IRI. Rendered names round-trip. See [[crates/tm-core/src/mapping.rs#Vocab#render]].
- **Configuration:** `Tx::set_vocab` replaces the live vocab statement, and `Tx::set_prefix` declares or redeclares a prefix; redeclaring a built-in name fails with `ReservedNamespace`. See [[crates/tm-core/src/engine/config.rs#BUILTIN_PREFIXES]].
- SPARQL predeclares `rdf`, `rdfs`, `xsd`, `sys`, `tm`, `dl`, `v` (the `@vocab`) and every prefix of the table, so `v:name` needs no `PREFIX`. A `PREFIX` in the query overrides a predeclared one.
- The default `@vocab` is `urn:tiramemsu:v:`. It is set per database as `(sys:db sys:vocab <iri>)`. Prefixes are `(sys:db sys:prefix [sys:prefixName "schema"; sys:prefixIri <https://schema.org/>])`, stored as a small layer.

### Reserved Namespaces

These namespaces belong to the engine. User data cannot assert `sys:` predicates, except schema flags, vocab/prefix settings and tx metadata, nor any `tm:` predicate.

| Prefix | IRI | Use |
|---|---|---|
| `sys:` | `urn:tiramemsu:sys:` | Engine bookkeeping: `supersedes`, `confirmedBy`, `inGraph`, `derivedFrom`, `tag`, `restoredFrom`, `revertedTo` ([[time-model#Checkpoints]]), `Graph`, `reason`, `author`, schema flags, vocab, prefixes, virtual `subject`/`object` hops |
| `tm:` | `urn:tiramemsu:tm:` | Time IRIs and functions in queries: `tm:asOf/…`, `tm:validAt/…`, `tm:history`, `tm:txAdded` |
| `v:` | `urn:tiramemsu:v:` (default) | User vocabulary |
| — | `urn:tiramemsu:node:` / `urn:tiramemsu:bnode:` | Skolem IRIs for anonymous nodes |
| — | `urn:tiramemsu:stmt:<n>` / `urn:tiramemsu:tx:<t>` | Skolem IRIs for statement eids and transactions in query results. They parse back to the same `STMT`/`TX` id |

`sys:` triples are hidden from Cypher `labels()`, `keys()`, `properties()`, node and relationship values, untyped relationship patterns, the unlabelled node scan, `:Statement` enumeration and the name procedures. Explicit access by CURIE (``n.`sys:reason` ``, ``-[:`sys:supersedes`]->``) still matches them.

## Predicate Schema

Predicates may carry optional schema flags, stored as `sys:` triples with the predicate IRI as subject. Unknown predicates default to cardinality many, no constraints.

| Flag | Values | Effect |
|---|---|---|
| `sys:cardinality` | `sys:one` / `sys:many` | `one`: asserting a new object retracts live objects with overlapping valid time. See [[time-model#Operations#Cardinality One]] |
| `sys:unique` | `true` | At most one live subject per object value. Enables upsert and Cypher `MERGE` on that key. See [[time-model#Operations#Unique Upsert]] |
| `sys:valueType` | a tag or datatype IRI | Asserts with any other object type are rejected |
| `sys:subjectType` | a subject tag IRI: `sys:IRI`, `sys:NODE`, `sys:BNODE`, `sys:STMT`, `sys:TX` | Asserts whose subject has another kind fail with `SubjectTypeMismatch`. Several values mean any-of |
| `sys:isEdge` | `true` / `false` | Forces the relationship or property view in Cypher, whatever the object kind |
| `sys:sensitive` | `true` | Objects of this predicate are sealed with the data subject's key (a literal only; never IRIs). Only an unused predicate can take the flag, it is permanent, and it does not combine with `sys:unique`. A build without sealing refuses it. See [[time-model#Erasure]] |

- Schema triples are ordinary triples, so they are versioned and queryable (`MATCH (p:Predicate)`).
- Each flag holds one live value, and a new value retracts the old one with kind `cardinality`, except `sys:subjectType`, whose values accumulate.
- A schema change that live data already violates is rejected, and the error lists the violating eids. For `sys:subjectType` the check uses the set the change leaves: retracting or superseding one of several values narrows it and is checked too, while retracting the last value lifts the constraint.
- Checks on a write run in the order value type, subject type, uniqueness, cardinality-one replacement ([[time-model#Operations#Assert]]). The flags in force are read into [[crates/tm-core/src/engine/schema.rs#PredicateSchema]].
- Schema checks run inside the writer transaction. See [[architecture#Connections and Concurrency]]. Constraints that the flags cannot state are written in Datalog and enforced at commit ([[datalog#Warn And Error Constraints]]); the flags stay the fast path for their shapes.
