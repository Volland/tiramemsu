# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
Entries before 0.4.0 were reconstructed from the git history and the archived
OpenSpec changes in `openspec/changes/archive/`.

## [Unreleased]

## [0.17.0] - 2026-12-29

eyeron 0.9.4 from crates.io (`publish-eyeron-dependency`, archived) and fixes to `tiramemsu-ingest`, the MCP prompts and the Claude Code plugin. A minor release, not a patch, because the `tiramemsu` crate's public Rust API changed with the `n3` feature: `ReasonLimit` gained the variant `SchedulingSearch`, so an exhaustive `match` on it needs a new arm, and `n3_engine::eyeron` re-exports eyeron 0.9 instead of 0.8. Python, Node.js, `tm` and the MCP server's flags are unchanged. No storage format change: SQLite stays at format 10 and redb at layout 5. The Python companions pin `tiramemsu>=0.17.0,<0.18`, the templates `0.17.*`, and the Claude Code plugin requires `tiramemsu-mcp` 0.17.0.

### Changed

- **eyeron 0.9.4** (`publish-eyeron-dependency`, archived). `time:localTime` now reads the view's pinned clock through eyeron's `ReasonerOptions::now`, and `tm-n3` runs the stored rules unchanged: the `tm:run tm:now` rewrite is gone. eyeron prints the instant as `…T00:00:00.000+00:00`, which is the same value as the `Z` form. The reasoner now trips an inference fuse on a negative cycle through `log:notIncludes` and yields no conclusions; the conformance example `variable-predicate-dependency` follows eyeron's new golden.

### Added

- `Limit::SchedulingSearch` (`schedulingSearch` in JSON): eyeron's new step limit on ordering rules that introduce existentials.
- A `tm-n3` test that fails if `cargo tree -e normal -p tm-n3` lists an HTTP client or `ring`.
- `tiramemsu-ingest`: `IngestPlan.replan()` plans the same sources again after `StalePlan` with the run's recorded model responses, and `RecordedModel(record, match="chunk")` matches a request by its chunk, ignoring the known facts in the system prompt.

### Fixed

- `tiramemsu-ingest`: re-ingesting a source plans nothing even after one of its values was superseded or retracted; before, the old values came back as conflict items.
- `tiramemsu-ingest`: `apply(into_fork=..., fork_dir=...)` creates `fork_dir` when it is missing.
- `tiramemsu-mcp`: the `check-before-you-answer` prompt's `save_answer` step passes the required `language`. A test now checks that every prompt step passes the arguments its tool requires.
- Claude Code plugin: the `memory` skill suggests IRIs without `/`, which the `v:` short form in SPARQL cannot carry, and `merge-memory` no longer records a second merge request after `merge_back` returned `needsReview`.
- `tiramemsu-mcp` README: MSRV 1.90, eyeron from crates.io, and the fork, merge, lease and signed-bundle flags in the option table.

## [0.16.0] - 2026-12-27

Agent frameworks and getting started: MCP resources and prompts (`add-mcp-prompts-resources`), the Claude Code plugin (`add-claude-code-plugin`), memory for the Vercel AI SDK (`add-vercel-ai-memory-provider`), LangGraph (`add-langgraph-store`), CrewAI and LlamaIndex (`add-python-framework-memory`), the ingest companion (`add-ingest-companion`), and quick-start templates and demos (`add-quickstart-templates`). The changes are archived in `openspec/changes/archive/`. No storage format change: SQLite stays at format 10 and redb at layout 5. The Python companions `tiramemsu-langgraph`, `tiramemsu-memory` and `tiramemsu-ingest` pin `tiramemsu>=0.16.0,<0.17`.

### Added

- **Quick-start templates and hero demos** (`quickstarts/`, `demos/`, OpenSpec change `add-quickstart-templates`). Four templates, each started with one line, offline and without an API key: a correctable `assistant` (Python, run with `uv run <url>`, and Node.js), `coding-agent` project memory over MCP (`.mcp.json`, a `CLAUDE.md` snippet and a seed session; `claude mcp add memory -- tiramemsu-mcp ...`), `sanctions-screening` (Python: the sanctions article's cast with the policy as stored Datalog and an enforced guard that refuses a late payment), and `research-notes` (Node.js, `npx degit`: notes with source layers and hashed embeddings, a cited answer stored as a derived belief, a signed bundle, and a saved answer that goes stale). Four demos show one behavior each: rewind with vectors, branch and review, provable erasure (with a byte scan) and a stale answer; their recordings are rendered from VHS tapes by `scripts/record-demos.sh` and shown on `site/articles/demos.html`. A new CI job `templates` runs every template and demo against the packages built from the commit and compares it with its `expected.txt`, checks that READMEs and the home page quote the tested files (`scripts/check-template-docs.sh`) and that the tapes parse; on Linux the template tests run again without a network. The coding-agent session is replayed by `cargo test -p tiramemsu-mcp --test templates`. `scripts/check-templates-published.sh <version>` runs the templates against the published packages before a release is announced.
- **`tiramemsu-ingest`** (`integrations/ingest`, OpenSpec change `add-ingest-companion`): conversations and documents to memory writes with your own model, passed as a function; the package depends only on `tiramemsu`. `ingest()` sends each chunk to the model with the allowed predicates and the known facts, validates every candidate (vocabulary, quote found in the source, confidence, reserved `sys:` terms, live premises), resolves relative times such as "since last March" against the message time, and matches names to existing nodes by label (text search, plus vector search with an `embed` function). Rules, not the model, choose each write: `assert`, `confirm`, `derive`, or a conflict item that is written only when you resolve it (`supersede` with a valid time you confirm, `keep_both`, refused on cardinality-one predicates, or `skip`). The plan is dry-run by default (`plan.preview`); `plan.apply()` writes one transaction, raises `UnresolvedItems` or `StalePlan`, and `apply(into_fork=)` writes into a fork and returns the merge-back preview. Facts carry `ingest:confidence`, `ingest:source` and `ingest:quote` layers, and the transaction `sys:author`, `sys:source` and `sys:reason "ingest <run id>"`; re-ingesting a source plans nothing. Run records keep every model request and response, and `RecordedModel` replays a run without the model. The README has Anthropic, OpenAI, Ollama and LiteLLM wrappers (type-checked, not dependencies). Tested with a scripted model and sockets disabled in the CI `python` job; released on its own tags `tiramemsu-ingest-vX.Y.Z`.
- **`tiramemsu-memory`** (`integrations/memory`, OpenSpec change `add-python-framework-memory`): CrewAI and LlamaIndex memory on tiramemsu, with the extras `crewai` (1.15+) and `llamaindex` (llama-index-core 0.14). `TiramemsuStorage` implements CrewAI's `StorageBackend`, with every method, the async mirrors and `touch_records`; `register()` makes `Memory(storage="tiramemsu:<path>")` open it. `TiramemsuChatStore` is a LlamaIndex `AsyncDBChatStore`, and `TiramemsuMemoryBlock` a long-term memory block that stores flushed messages and recalls them with one hybrid recall, rendering each hit's source, confidence, confirmations and recording time. Both share one record encoding: a record is a node with one statement per field, every statement a member of its scope's named graph, so a scoped search never drops a hit. `forget`, `reset`, consolidation deletes and deleted messages are retractions with `sys:reason` and `sys:author`; `update` and archiving supersede; an unchanged update commits nothing. Search returns the store's similarity, with its evidence under `metadata["tiramemsu"]`. `last_accessed` is a volatile value, vectors come from the framework or the caller, and `as_of(tx | tag)` gives read-only past views. Tested with real CrewAI and LlamaIndex objects in the CI `python` job, and weekly against the newest frameworks; released on its own tags `tiramemsu-memory-vX.Y.Z`. Site article: "CrewAI and LlamaIndex memory that never forgets".
- **`tiramemsu-langgraph`** (`integrations/langgraph`, OpenSpec change `add-langgraph-store`): a LangGraph store and checkpointer on one tiramemsu file. `TiramemsuStore` (`BaseStore`, sync and async) maps a namespace to a named graph and each top-level value field to a statement: a put writes only what changed (an unchanged put commits nothing), `delete` retracts with `sys:reason`, and a search with a query is one hybrid recall over index statements whose vectors come from `IndexConfig.embed` (text-only search allowed); filters take LangGraph's operators, TTL is refused. `store.as_of(tx | tag | instant)`, `store.history(namespace, key)`, `search_with_evidence` and a `provenance(author, source, reason, confidence)` block go beyond `BaseStore`; optional thread forks route a graph thread's writes to a fork and merge it back when clean. `TiramemsuSaver` (`BaseCheckpointSaver`) stores checkpoints, channel values (once per version) and pending writes as statements, one transaction per put, passes `langgraph-checkpoint-conformance` at level FULL, retracts on `delete_thread`, `delete_for_runs` and delta-aware `prune`, and `store_view(config, store)` reads the memory as of a checkpoint's transaction. Pure Python over `tiramemsu`; tested in the CI `python` job and published by `python-wheels.yml` after `tiramemsu`.
- **`@tiramemsu/ai-sdk`** (`integrations/ai-sdk`, OpenSpec change `add-vercel-ai-memory-provider`): tiramemsu memory for the Vercel AI SDK 7. `createTiramemsuMemory({ path | db, author, source, embedding?, branches? })` gives AI SDK tools `recall_memory` (hybrid recall over the scope with each hit's statement id and evidence), `remember` (a fact or a note, with confidence and source layers; remembering again confirms), `correct_memory` (supersede with a required reason) and `forget_memory` (retraction with a required reason; nothing is deleted), the same operations as direct calls with `asOf`, and an opt-in read-only middleware that adds recalled memories to new user turns. Scopes are named graphs per user and thread (not access control); vectors come from an AI SDK embedding model or a function, computed before the write transaction; thread branches fork the file and merge back only when clean, else record a merge request. Tested with AI SDK mock models against a real file in the CI `node` job; staged by the npm release workflow after `@tiramemsu/node`.
- **Claude Code plugin** (`plugins/claude-code`, OpenSpec change `add-claude-code-plugin`), installed with `/plugin marketplace add Volland/tiramemsu` and `/plugin install tiramemsu@tiramemsu`. A launcher finds `tiramemsu-mcp` (a configured path, then `PATH`; never downloaded) and opens `<git common dir>/tiramemsu/memory.tm`, so every worktree shares one memory and nothing lands in the working tree. A `PreToolUse` hook sends memory calls on a feature branch to that branch's fork and refuses writes until the fork exists; a `SessionStart` hook reports forks whose branch was merged, and the `merge-memory` skill previews the merge-back, applies it only through `merge_back` when allowed and clean, and otherwise records a request and prints `tm merge-back --expect <digest>`. Reviewer mode starts the server read-only. Hooks are POSIX `sh` over `git` and `jq` (no Windows yet); a CI job runs their tests under dash.
- **MCP resources, notifications and prompts** (`tiramemsu-mcp`, OpenSpec change `add-mcp-prompts-resources`). Every saved answer is a resource, `tiramemsu://answers/<name>` or `tiramemsu://branches/<fork>/answers/<name>`, whose read is the `saved_answers` record plus `pending` (a check could mark it). The server advertises resource subscriptions and list changes and sends `notifications/resources/updated` and `notifications/resources/list_changed` after the response that caused them; detection only reads and never runs `check_answers`. `--watch-ms <n>` (off by default) also notices writes by other processes. Four prompts (`record-what-you-learned`, `check-before-you-answer`, `work-on-a-branch`, `review-a-merge`) are built from the tools the server lists, so read-only and no-merge servers never name a hidden tool. The library adds `Server::take_notifications`, `Server::tick` and `Server::serve_watching`.

### Fixed

- Node.js typings: `OnConflict` declared `"keep-both" | "prefer-parent" | "prefer-child"`, which the engine refuses; it now declares the wire names `"keep_both" | "prefer_parent" | "prefer_child"`. A test passes each value to `previewMergeBack`.

## [0.15.1] - 2026-12-26

### Fixed

- Forks by full copy failed on Windows with "Access is denied": the copy was synced through a read-only handle, and `FlushFileBuffers` needs write access. This also blocked the 0.15.0 npm package, whose Windows build runs the fork tests.

## [0.15.0] - 2026-12-26

Trust and erasure (`add-crypto-shredding`, `add-redb-sealing`, `add-signed-bundles`), peer sync (`add-memory-merge`, `add-redb-peer-sync`), leases (`add-volatile-leases`) and volatile values and leases on every surface (`add-volatile-surfaces`); the changes are archived in `openspec/changes/archive/`. SQLite upgrades in place from format 7 to 10 and redb from layout 3 to 5 when a file is opened, without touching graph rows.

### Added

- Signed fact bundles (`add-signed-bundles`, cargo feature `signing`, on in the bindings and the MCP server): the envelope `tiramemsu-signed-bundle/1` with an Ed25519 signature over the RFC 8785 canonical bundle, `SignedBundle::sign` and `verify`, and `Tx::import_signed_bundle` under a `TrustPolicy` (trusted keys, `require_signature`). The signer is recorded as the import transaction's `sys:source`, so conflict review and recall evidence count it; with `confirm_existing`, reused statements are confirmed by it. `Db::preview_bundle` reports the verification. New errors `SignatureInvalid`, `UntrustedSigner` and `SignatureRequired`. JSON bridge `signBundle`, `verifyBundle` and `importBundle` with `signature`, `trustedKeys`, `requireSignature` and `confirmExisting`; Node and Python wrappers; MCP `--trusted-key` (repeatable) and `--require-signed-bundles` for `import_bundle` and `preview_bundle`. The store never holds a private key.

- Leases (`add-volatile-leases`, format 10, redb layout 5): exclusive, expiring claims on `(s, key)` beside the volatile table. `Tx::claim_lease(s, key, holder, at, until)` is granted unless another holder's lease is live at `at` (a holder's own claim renews it), `Tx::release_lease`, `Tx::prune_leases(at)`, `Tx::lease`, and `View::lease(s, key, at)` and `View::leases(at)` in a now view. Liveness is judged only at the instant the caller passes (`at < expires_at`), never by a clock. Leases are not statements or volatile values, and are part of their transaction. Format-9 SQLite files and layout-4 redb files gain the empty `lease` table on open; `convert` carries leases. New error `InvalidLease` (JSON code `InvalidLease`). Not in the query languages.
- Volatile values and leases beyond Rust (`add-volatile-surfaces`, no format change):
  - **JSON bridge:** transaction ops `setVolatile`, `clearVolatile`, `claimLease` (`require`), `releaseLease` and `pruneLeases`, and reads `lease` and `leases` in a now view. Instants are required.
  - **Node and Python:** the same on `Tx` / `TxBuilder` and `View`, plus `Database.claimLease` / `claim_lease`.
  - **MCP:** tools `set_volatile`, `clear_volatile`, `claim_lease` (`at` defaults to the server's clock, `ttlMs`, capped by `--max-lease-ttl`, 24 h), `release_lease`, `prune_leases` and `leases` (offered in read-only mode).
  - **CLI:** `tm lease claim|release|list|prune` and `tm volatile set|clear|get`; a claim another holder has exits 3.
  - **New error `LeaseHeld`** (`holder`, `claimedAt`, `expiresAt`): a claim with `require` (bridge), `--require` (CLI) or `require: true` (MCP) that finds the lease held fails, so its whole transaction rolls back.
  - A single claim (MCP, CLI, `Database.claimLease`) that finds the lease held commits no transaction, so polling a busy lease leaves no history.

- Dropping an embedding model from every surface: JSON bridge transaction op `dropEmbeddingModel` (returns `{"dropped": bool}`), MCP write tool `drop_embedding_model`, Node `Tx.dropEmbeddingModel` and Python `TxBuilder.drop_embedding_model`. Same semantics as `Tx::drop_embedding_model`: stored vectors stay, views before the drop still search, a second drop is a no-op and the identical redefinition restores the model.

- Crypto-shredding (`add-crypto-shredding`, SQLite): literals of `sys:sensitive` predicates are sealed per data subject (AES-SIV), `Tx::erase_subject` destroys the key and the value reads as `sys:Erased`, open options `sealing`, `key_encryption_key` and `key_provider`. Queries match a sealed value by constant equality; ranges, functions and ordering on one fail with `Unsupported`. The text index, embeddings, bundles (`View::bundle_with` reports the withheld eids) and saved answers never hold plaintext. `TxReport::forks_holding_key` and `tm erase FILE SUBJECT [--with-forks DIR]` reach the copies of a key that forks hold. The JSON bridge (`eraseSubject`, `sealKeyStatus`, open options `sealing` and `keyEncryptionKey`), Node and Python expose it; every write path seals (the bridge `assert` and `create`, SPARQL updates, Cypher `CREATE`, `MERGE` and `SET`), where the bridge and the two query languages used to intern the plaintext first.
- Merge-back re-seals child-new sealed values under the parent's key, reports the subjects the child erased (`MergeBackReport::erased_in_child`) and, with `propagate_erasure` (`tm merge-back --propagate-erasure`, not through MCP), erases them in the parent.

- Peer sync (`add-memory-merge`, SQLite, format 9): `Db::make_peer` and `Db::set_origin` give files origin numbers, `Db::export_changes` writes a `tiramemsu-changeset/1` change set from the event log, `Db::merge` and `Db::preview_merge` take the union of statements with the earliest retraction of each, so peers converge whatever the order and repetition of merges. Foreign ids render as `urn:tiramemsu:stmt:<origin>.<n>`; authorship travels (`tm:mergedFrom` reads the origin transaction); `max_retracts_local` refuses a merge that retracts a file's own statements; `ConflictQuery::cross_origin` and `View::with_origin_precedence` handle `sys:one` across origins. JSON bridge ops, Node and Python methods, and `tm make-peer`, `tm set-origin`, `tm sync export|preview|apply`. SQLite and redb files take part alike (redb layout 4; a SQLite and a redb peer exchange change sets, and converting a peer keeps its number, registry, ranges and cursors); origin precedence also applies to the native scans.

- Crypto-shredding on redb (`add-redb-sealing`, layout 4): the redb file has the `seal_key` table, `sys:sensitive` is accepted, the storage-trait engine seals on write and `Tx::erase_subject` works. The native runner unseals and matches a constant against a sealed value like the SQL runner, `convert` carries keys and erased subjects both ways, and an erase compacts the file afterwards (a stale page holds the key even when it is wrapped by a key-encryption key, so a failed compaction is an error, not success).

### Changed

- Specs only: `add-memory-fork` is archived (`openspec/specs/memory-fork`). Its one deferred requirement, erasure across forks (D74), moved to `add-crypto-shredding`, which creates `erase_subject`.

## [0.14.0] - 2026-12-06

Branching for agent memory (`add-memory-fork`, `add-memory-merge-back`, and `openspec/changes/archive/2026-12-06-add-memory-rebase`, decisions D61–D72 and D75–D87 in `lat.md/branching.md`), plus storage and query performance optimizations (`openspec/changes/archive/2026-12-05-optimize-storage-and-query-performance`). SQLite upgrades in place from format 5 → 6 → 7 and redb upgrades in place from layout 1/2 → 3 without touching graph rows.

### Added

- **File identity and copy-on-write forks:** `Db::identity`, `Db::fork` (reflink/clonefile or full copy, optional label, expiry and `--at` checkpoint start), `Db::forks`, `Db::fork_status`, `Db::discard_fork`, `Db::scan_forks`, and lineage history statements (`sys:forkedTo`, `sys:forkLabel`, `sys:forkExpires`, `sys:forkedAt`, `sys:mergedBack`, `sys:discarded`).
- **Squash merge-back:** `TxMergeBack::merge_back`, `Db::merge_back`, `Db::preview_merge_back` (with canonical SHA-256 approval digest and `PreviewStale` guard), `Db::merge_back_if_clean` with `MergePolicy`, `Db::request_merge_back`, `Db::merge_requests`, `Db::decline_merge_back`, `Db::undo_merge_back`, `Db::preview_undo_merge_back`, partial `MergeFilter` with referential closure, `View::merge_source`, and `View::resolve_merged` (including pre-rebase ids).
- **Queryable merge provenance:** source transaction metadata written onto `<urn:tiramemsu:fork:UUID/tx/N>`, virtual predicate `tm:mergedFrom` across SQL, native redb, SPARQL, and Cypher (`tiramemsu.mergedFrom(r)`), source authors/sources in conflict and recall evidence, and `ReservedNamespace` protection on `urn:tiramemsu:fork:` subjects.
- **Rebase:** `Db::rebase`, `Db::preview_rebase`, `RebaseOptions`, `RebaseReport`, `View::resolve_rebased`, `ForkState::Rebased`, `ForkStatus.stranded`, label/expiry transfer, composed `rebase_map` across multiple rebases, and original author provenance preservation.
- **Surfaces:**
  - JSON bridge ops `identity`, `forks`, `forkStatus`, `fork`, `discardFork`, `previewMergeBack`, `mergeBack`, `mergeBackIfClean`, `requestMergeBack`, `mergeRequests`, `declineMergeBack`, `mergeSource`, `resolveMerged`, `previewUndoMergeBack`, `undoMergeBack`, `previewRebase`, `rebase`, `resolveRebased`;
  - typed Node (`@tiramemsu/node`) and Python (`tiramemsu`) wrappers;
  - CLI `tm fork|forks|discard-fork|prune-forks|merge-back|merge-requests|decline-merge|undo-merge|rebase`;
  - MCP `branch` parameter on every memory tool, `forks`, `fork`, `discard_fork`, `preview_merge_back`, `merge_requests`, `request_merge_back`, `preview_rebase`, `rebase`, opt-in `merge_back` (`--allow-merge`, `--merge-policy <file>`) and `undo_merge_back` (`--allow-revert`), with bounded reports (`limit` default 50) and `--max-forks`/`--fork-ttl`/`--fork-grace` lifecycle limits.
- **Errors:** `SameIdentity`, `ForkFailed`, `UnknownFork`, `LabelInUse`, `ForkHasUnmergedWork`, `ForkExpired`, `MergeConflictUnresolved`, `PreviewStale`, `ForkRebased`, `ForkHasForks`.

### Changed

- **Storage format 7 (SQLite) and layout 3 (redb):** adds `lineage` (format 6 / layout 2) and `merge_map`, `merge_cursor`, `merge_source`, `rebase_map` (format 7 / layout 3) with append-only triggers; `convert` preserves all branching tables across backends.
- **Storage & query performance:** sharded concurrent term/encode caches, scaled SQLite reader pool, SQLite writer `temp_store = MEMORY` + page cache + reader `mmap_size`, redb lazy table opening, held write tables, buffered predicate stats, single-snapshot native queries, CSR LFTJ trie, and `RedbStore::with_closed` for 12–17× faster redb clone forks.
- **MCP `tools/list`:** includes `forks`, `fork`, `discard_fork`, `preview_merge_back`, `merge_requests`, `request_merge_back`, `preview_rebase`, and `rebase` by default (`merge_back` behind `--allow-merge`, `undo_merge_back` behind `--allow-revert`).

### Not done

- **Erasure across forks:** tasks `7.1` of `add-memory-fork` and `add-memory-merge-back` wait for `add-crypto-shredding`.
- **Peer sync:** `add-memory-merge` (sync over origin bits) is planned for 0.15.

## [0.13.0] - 2026-12-02

Memory checkpoints (`openspec/changes/archive/2026-12-02-add-memory-checkpoints`, decisions D54–D60 in `lat.md/checkpoints.md`) and redb 5 (`openspec/changes/archive/2026-12-02-upgrade-redb`). No file format change: tags and restore links are statements under new engine-owned `sys:` predicates, and redb files written by earlier releases open unchanged.

### Added

- **Tags:** `Tx::tag(name, &at)`, `Tx::untag`, `View::tags`, `Db::tags`, `Db::resolve` and `Db::at_tag`; a moment is a `TxRef` (`now`, a transaction number, or a tag). Tags are history, so `asOf(t)` shows the tags of `t`.
- **Diff:** `Db::diff(from, to, DiffOptions)` reports added, removed (with kind and transaction), superseded pairs and, on request, transient statements. It reads only rows with an event after `from`, through the event indexes. `by_content` sees through reverts.
- **Revert:** `Tx::revert_to(target, RevertOptions)` and `Db::revert_to` retract what the target did not hold and re-assert what it held, with fresh eids, `sys:restoredFrom` links and a `sys:revertedTo` record. Nothing is deleted. `tag_before` makes a revert revertible, and `Db::preview_revert` dry-runs one.
- **Surfaces:**
  - bridge reads `tags`, `resolve`, `diff`, `previewRevert`; ops `tag`, `untag`, `revertTo`; `asOf` with `tag`;
  - Node and Python wrappers;
  - `tm tag|untag|tags|diff|revert`;
  - MCP tools `checkpoint`, `checkpoints`, `diff`, and `revert` behind the new flag `--allow-revert`.
- **Errors:** `TagExists`, `TagNotFound`, `InvalidTag`, `InvalidTx`.
- **`tm-transitional`** (not published): posits and assertions after Rönnbäck's transitional modeling, stored as statements and resolved on read, with the paper's Archie example as tests.

### Changed

- **redb 5.0** (was 4.4.0): 4.6 fixed bugs that could lose data, and 5.0 is the current major version. `tm-redb` is ported to its API; `Db::compact` uses `CompactionMode::Balanced`. No layout change: a fixture written by redb 4.4.0 opens unchanged and is tested. New redb files start at 72 KiB instead of about 1 MiB.
- **MSRV:** `rust-version` is 1.90 (was 1.88, which redb 4.4 already did not build on).
- **Reserved predicates:** `sys:tag`, `sys:restoredFrom` and `sys:revertedTo` are engine-owned, so a user write of any of them is `ReservedNamespace`. `sys:restoredFrom`, like `sys:supersedes`, may name a retracted statement.
- **MCP `tools/list`:** it now includes `checkpoint`, `checkpoints` and `diff`.

### Not done

- **Erasure:** reverting over erased content is specified but untestable until `add-crypto-shredding`. `RevertReport.erased` is always empty.

## [0.12.0] - 2026-11-01

ELPI (λProlog) as a third reasoning language (`openspec/changes/archive/2026-10-31-add-elpi-*`, decisions E1–E13 in `lat.md/elpi.md`). No file format change: programs are ordinary statements. The feature `elpi` is off by default; it uses lean-elpi's `leanelpi` 0.4 from crates.io and links the native `libleanelpi` from a [lean-elpi release](https://github.com/Volland/lean-elpi/releases) (macOS and Linux), found through `LEANELPI_DIST`. `tm-elpi` and `tm-elpi-store` are published to crates.io.

### Added

- **`tm-elpi`:** ELPI programs run by lean-elpi over a view through host builtins (`tm.triple`, `tm.valid`, `tm.added`, `tm.retracted`), typed terms (`(iri …)`, `(num N)`, `(str …)`, …), support stated by `tm.conclude` and checked against what the run read, and pointwise valid time. Its feature `native` links libleanelpi.
- **`tm-elpi-store`:** programs as `elpi:source` statements with `accumulate <iri>.` includes and `ProgramCycle`; `elpi:enforced` with `tm.violation-delta` checks at commit under the constraint budget; materialization plans.
- **Facade feature `elpi`** (off by default): `View::elpi`, `View::elpi_check`, `View::elpi_conclude`, `View::elpi_program_info`, `TxElpi`, `Db::materialize_elpi` (reconciled on every run).
- **Goal calls:** `SERVICE <urn:tiramemsu:elpi:query>` in SPARQL and `CALL tiramemsu.elpi.query` in Cypher, through the same path as Datalog goals (`GoalLanguage`, `GoalProviders`, `QueryEngine::with_elpi_provider`).
- **Surfaces:** bridge ops `elpi`, `elpiCheck`, `elpiConclude`, `elpiProgramInfo`, `storeElpiProgram`, `enforceElpi`, `materializeElpi`; MCP tools `elpi_query`, `elpi_check`, `store_elpi_program`, `enforce_elpi`, `materialize_elpi`; CLI `tm elpi`. All behind `elpi`.
- **Errors:** `ElpiProgram`, `ElpiRun`, `ElpiOutOfFuel`, `ProgramCycle`.

### Changed

- N3 rule sets and Datalog programs refuse a node that holds ELPI text (`RuleLanguageConflict`).

### Not done

- ELPI in the Node, Python and wasm packages; an ELPI benchmark; an N3 oracle for ELPI; static linking of release binaries; finding `libleanelpi` through `pkg-config` or a `download` feature; a CI job with `--features elpi`.

## [0.11.0] - 2026-10-31

Datalog performance, a proven statement-graph export and a publishable N3 stack. No file format change.

### Added

- **`tm export --format sg-nt12`** (OpenSpec change `add-sg-nt12-export`): every statement with its id and both clocks as RDF 1.2, in LeanRDF's proven statement-graph format (checked byte for byte by LeanRDF v0.3.1). Valid time is written as `tm:validFromMs` / `tm:validToMs` (`xsd:integer` epoch milliseconds), export-only; see `docs/statement-graph-export.md`.

### Changed

- **Datalog is faster** (OpenSpec change `tune-datalog-performance`, R1–R7): rank-ordered results, every-instant shortcuts, emit filtering, a row table, resolved accesses and cached plans. Closures are 2.5–4× faster (1.0–1.4× Soufflé's interpreter) and `datalog_reason` on the hub graph 11× faster; the benchmark prints evaluation and result time apart (`bench/datalog/README.md`).
- **eyeron 0.8.25 from crates.io** (`publish-eyeron-dependency`), with `default-features = false`, instead of a git pin. `tm-n3`, the facade with `n3`, `tiramemsu-json`, `tiramemsu-mcp` and `tiramemsu-cli` can be published again, so all crates are on crates.io at 0.11.0 (the facade, the MCP server and the CLI were held at 0.8.1).

## [0.10.0] - 2026-10-28

Datalog (`openspec/changes/add-datalog-engine/`, decisions DL1–DL26 in `lat.md/datalog.md`). No file format change: programs are ordinary statements.

### Added

- **`tm-datalog`:** a semi-naive Datalog engine over the storage traits, publishable (no git dependency), behind the facade feature `datalog` (off by default, independent of `exec`). Soufflé-style text with stored atoms, statement records (`stmt`, `valid`, `added`, `tx_instant`), `in_graph`, stratified negation, aggregates, builtins and `exists` heads.
- **Valid time without segment sweeps:** tuples carry interval sets; the DatalogMTL operators `past`, `always_past`, `future`, `always_future`, `since`, `until` and head `always_*`; the 13 Allen relations; windows for recursion through operators.
- **`View::datalog`** (goal rows with intervals and optional proofs, magic-set rewriting for goals with constants), **`View::datalog_reason`** (conclusions in N3's shape), **`View::check`** (constraint violations with bindings, eids and intervals), **`View::program_info`**, **`View::explain_datalog`** and **`TxDatalog::store_program`** (programs as `dl:source` statements, versioned by supersede; `RuleLanguageConflict` keeps N3 and Datalog on separate nodes).
- **Every surface:** bridge ops `datalog`, `datalogReason`, `programInfo`, `explainDatalog`, `check`, `storeProgram`; Node, Python and wasm; MCP tools `datalog_query`, `check_constraints`, `store_program`; CLI `tm datalog`, `tm check`, `tm program put|show`.
- **`Allen`, `Valid::relate`, `Valid::intersects`** in `tm-core` (tasks 1.1–1.2 of `add-interval-algebra`); `Valid::overlaps` now delegates to `intersects`.
- **Enforced constraints** (`openspec/changes/add-datalog-constraints/`): `TxDatalog::enforce` writes `(program dl:enforced true)`; before every commit the `error` constraints of enforced programs are evaluated from the rows the transaction added and retracted only, and a violation rolls it back with `ConstraintViolated` (bindings, eids, intervals). `warn` violations are listed in the report; dry runs list both; `OpenOptions::constraint_budget` bounds the checks and fails closed. Reports gain `constraint_checks`, `seed_rows` and `constraint_violations`. Bridge op `enforce`, MCP `enforce_program`, CLI `tm program enforce|unenforce`. `TxReport` no longer derives `Eq`.
- **Materialized programs** (`openspec/changes/add-datalog-materialization/`): `Db::materialize_program` evaluates a stored program on a snapshot and writes its IRI-relation conclusions through `derive` (support = premises + the program statement), one statement per interval on which one derivation holds, widening and reusing invented (`exists`) nodes as N3 does; strata with negation or aggregates are reconciled (conclusions no longer derived are retracted, the transaction is labelled `dl:reconciled`), and every run is labelled `dl:materialized`. The commit core is now shared with N3 (`n3_materialize.rs` is an adapter; its tests ran unchanged). Bridge op `materializeProgram`, MCP `materialize_program`, CLI `tm materialize-program`. Incremental runs are not built.
- **Datalog goals inside SPARQL and Cypher** (`openspec/changes/add-datalog-query-calls/`, DL17): `SERVICE <urn:tiramemsu:dl:query> { [] dl:program <iri> | dl:text "…" ; dl:goal "…" ; dl:validFrom ?f ; dl:validTo ?t }` and `CALL tiramemsu.datalog.query(program, goal) YIELD X, validFrom, validTo` join a goal's rows (one per row and maximal interval) with the rest of a query. The call runs once per query execution (a `tm_datalog` table function in an unflattened derived table on SQLite, a native operator on redb, one IR leaf `DatalogPattern`), under the query's budget; the engine reaches Datalog through a `DatalogProvider` trait the facade registers with `exec` + `datalog`, so without `datalog` the call fails with `Unsupported`. `ProvenanceGap::DatalogCall` (`datalogCall`) marks provenance. `dl` is a predeclared SPARQL prefix. A goal value without a dictionary id (a computed string never stored, an invented node) fails the call with `Unsupported`; `View::datalog` returns it.
- **Datalog benchmark** (`cargo run --release -p tm-bench --features datalog,n3 --example datalog`), checked against N3 and Soufflé.

## [0.9.0] - 2026-10-28

Derived beliefs with support (`openspec/changes/archive/2026-10-28-add-derived-beliefs/`). No file format change: support links are ordinary statements. N3 reasoning (`openspec/changes/archive/2026-10-28-add-n3-reasoning/`) builds on it.

### Added

- **`Tx::derive(s, p, o, valid, support)`:** asserts a belief with one engine-owned link `(D sys:derivedFrom e)` per supporting statement. Re-deriving the same content from the same live supports returns `Existing`; any other derive creates a statement, so an independently asserted fact never becomes dependent, and parallel derivations stand for alternative grounds.
- **`Tx::upsert_derived(p, o, support)`:** finds or creates a node by a key derived from `support`, so invented (Skolem) nodes are reused across runs and their key falls with its support.
- **Support cascade:** retracting a support retracts the beliefs derived from it in the same transaction (kind `cascade`), recursively; `View::dependents`, dry runs, `max_cascade` and saved-answer invalidation follow the same rule.
- **Supersede:** correcting a support retracts the beliefs derived from it without replaying them; correcting a belief (for example widening its valid interval) keeps its support links.
- **Bundles** carry derivations and import re-derives them through `derive`.
- **Surfaces:** the JSON bridge transaction op `derive`, Node `tx.derive`, Python `tx.derive` and the MCP write tool `derive` (hidden in read-only mode). Both the SQL engine and the trait engine (redb) implement it, checked by the oracle.
- **N3 reasoning** (facade feature `n3`, off by default; new crate `tm-n3` on [eyeron](https://github.com/eyereasoner/eyeron)): `View::reason` runs N3 rules over a scope of any view, pruned to the predicates the rules use, with pointwise valid time (facts never valid together never combine), the clock pinned to the view's instant, structured proofs and a completion status.
- **Stored rule sets:** `TxN3::store_rules` keeps a rule set as one supersedable `n3:source` statement, so as-of views reason with the rules believed then; `View::rule_set_info` classifies it (monotonic, non-monotonic, clock-dependent, untraced premises).
- **Materialization:** `Db::materialize` writes conclusions as derived beliefs with the premises and the rule-set statement as support, so they fall when a premise or the rules change; re-runs are idempotent, widen intervals and reuse Skolem nodes.
- **JSON bridge** (feature `n3`): the reads `reason` and `ruleSetInfo`, the transaction op `storeRules` and the operation `materialize`, with the error codes `N3Parse`, `UnknownRuleSet`, `N3NotMaterializable`, `N3Contradiction` and `N3Incomplete`.
- **Node and Python:** `reason` and `ruleSetInfo` / `rule_set_info` on views and databases, `materialize` on databases, `storeRules` / `store_rules` on transactions. The wasm package builds the bridge with `n3`.
- **MCP:** the read tool `reason` and the write tools `store_rules` and `materialize`, left out in read-only mode (feature `n3`, on by default).
- **CLI:** `tm reason`, `tm rules put|show` and `tm materialize` (feature `n3`, on by default).
- **Benchmark:** the `tm-bench` reasoning scenario (feature `n3`, `examples/reason.rs`): load, pruning and sweep cost against store size and validity bounds, on SQLite and redb.

### Changed

- **`sys:derivedFrom` is engine-owned:** asserting or creating it directly fails with `ReservedNamespace` (it was already in the reserved `sys:` namespace).

### Publishing

- npm (`@tiramemsu/node`) and PyPI (`tiramemsu`) ship 0.9.0 with N3 reasoning. The tag's linux-aarch64 wheel failed to cross-compile `ring`, which only eyeron's HTTP client pulled in; the wheels were rebuilt from the next commit, which pins eyeron to the branch of eyereasoner/eyeron#25 without that client (no other change).
- On crates.io, 0.9.0 covers the crates below the facade (`tm-core`, `tm-store`, `tm-redb`, `tm-rusqlite`, `tm-ir`, `tm-exec`, `tm-native`, `tm-sparql`, `tm-cypher`, `tm-wasm`). `tiramemsu`, `tiramemsu-json`, `tiramemsu-mcp` and `tiramemsu-cli` depend, at least optionally, on `tm-n3`, whose reasoner eyeron is a git dependency, and Cargo refuses to publish them; they stay at 0.8.1 there until eyeron is on crates.io (proposed upstream in eyereasoner/eyeron#25).
## [0.8.1] - 2026-10-27

Faster native runner on redb (`openspec/changes/archive/2026-10-27-tune-native-runner/`). No file format, API or answer changes.

### Changed

- **redb reads:** fixed-width values are read in place (`&[u8; N]`, the same redb type name as before, so existing files open unchanged); key prefixes are built on the stack.
- **Join engine:** join rows are kept flat in one buffer; hash joins sort their build rows by a fast hash of the shared variables; tries, grouping and merges use Fx hashing; merging with the unit relation no longer copies the other side. `tm-native` depends on `rustc-hash`.
- **Join order:** every pattern is tried as the first access path and the order with the fewest estimated intermediate rows wins. WatDiv F1 at 10⁶ statements: 83 ms → 20 ms (SQLite 23 ms).
- **Constant equalities seek:** a condition `?v = constant` that the evaluator compares by identity binds `?v` before the join, and a lone pattern under filters (an `EXISTS` body, a Cypher property map) is matched through the join. The Cypher two-hop from `{name: 'User 7'}` at 10⁶: 47 ms → 0.38 ms.
- **Benchmarks:** `bench/backends/` rerun at 10⁵ and 10⁶ statements; C1, C2 and S3 1.6–1.7× and every cyclic query about 2× faster at 10⁶. `tm-bench` gains the `probe` example for tuning runs.

### Added

- **Article:** "Why the new engine was not faster, and what made it faster" (`article/redb-backend/making-redb-faster.md`, `site/articles/making-redb-faster.html`); the two redb articles carry the new numbers.

## [0.8.0] - 2026-10-27

Two engines, one memory: an experimental redb backend with its own native query runner, the `tm` command line, and a backend benchmark against SQLite and Oxigraph (`openspec/changes/archive/2026-10-27-*`).

**Upgrade notes**

- No storage format change for SQLite files; SQLite stays the default and keeps its SQL engine.
- The facade's transaction handle is now `tm_core::TxHandle`, re-exported as `tiramemsu::Tx` as before. Code that names `tm_core::Tx` directly in a transaction body should use `tiramemsu::Tx`.
- New error variants: `Storage`, `UnknownFormat`, `BackendMismatch`, `AlreadyExists`, `BackendNotCompiled`. The bindings report them by name.
- `RegionKind::Native` is a new explain region kind (`"native"` in the bridge, Python and Node).

### Added

- **redb backend** (cargo feature `redb`, experimental):
  - `Backend::{Auto, Sqlite, Redb}`, `Db::create`, and detection from the file header (`BackendMismatch` when an explicit choice disagrees).
  - Six live and three history permutations, exact per-predicate statistics, and an FTS5-compatible text index.
  - Durability `Normal` (group commit), `Immediate` or `None` on both backends; `Db::sync`, `Db::compact`.
  - `tiramemsu::convert` replays a whole history into the other backend.
  - Saved answers are not supported on redb yet.
- **Storage traits** `ReadStore`/`WriteStore` (`tm_core::store`) and the transaction engine on them (`tm-store`), checked against the SQL engine by an oracle over random histories, on an in-memory store, on redb and on SQLite (`tm_core::sqlstore::SqlBackend`).
- **Native runner** (`tm-native`): SPARQL, Cypher, `execute_ir`, paths and explain on redb, with:
  - index nested loops, hash joins, and a worst-case-optimal generic join for cyclic cores;
  - conditions applied inside the join and semi-join seeds from `EXISTS`;
  - parallel morsels (`OpenOptions::parallel_threshold`) and budgets;
  - explain that names each step's permutation.
- **`tm` command line** (`tiramemsu-cli`): `create`, `info`, `query` (table, JSON, CSV, TSV, N-Triples; time views; `--explain`; `--timeout`), `import` (N-Triples, N-Quads, Turtle, TriG), `export`, `convert`, `compact` and `bench`. `Db::summary` backs `tm info`.
- **Backend benchmark** (`tm-bench`, `bench/backends/`):
  - WatDiv-style, cyclic, lookup, concurrency, write, Cypher, path and size workloads on SQLite, SQLite with LFTJ, redb and Oxigraph;
  - results checked equal before timing, with a 60 s cap per query;
  - an honest report and two articles: "Two engines, one memory" and "Worst-case-optimal joins on a key-value store".

### Fixed

- `tm-sparql` no longer fails to build when another crate turns on spargebra's optional `LATERAL` and `ADJUST` syntax; both are `Unsupported`.

### Not done

- Moving SQLite onto the trait engine (`move-sqlite-onto-store`) was measured and closed: the trait engine on SQLite writes the same rows but is 70–91 % slower on cardinality replacement and annotated retractions.

## [0.7.0] - 2026-10-14

Valid-time writes from SPARQL Update, and statement ids and transactions in Cypher (`openspec/changes/add-query-statement-metadata`).

**Upgrade notes**

- No storage format change.
- SPARQL Update: `tm:validFrom` / `tm:validTo` triples on a statement now set its valid time instead of failing with `ReservedNamespace`. Transaction-time predicates (`tm:txAdded`, `tm:txRetracted`, `tm:addedAt`, `tm:retractedAt`, `tm:retractKind`) in an update template now fail with `Unsupported` before the transaction opens, instead of `ReservedNamespace`.
- Cypher: a transaction term in node position (a transaction IRI in a `` {`@id`: …} `` map, or the object of `sys:confirmedBy`) is now a `Transaction` node instead of an Integer. `r.txAdded` and `r.txRetracted` are still Integers.

### Added

- SPARQL Update writes valid time:
  - `INSERT DATA { v:a v:p v:b {| tm:validFrom "2020-01-01"^^xsd:date ; tm:validTo … |} }` asserts the statement with that interval.
  - On a stored statement (a bound `?e`, a statement IRI, or a reifier), inserted and deleted bounds become one supersede per statement and operation, and annotations move to the new statement.
  - `DELETE { ?e tm:validTo ?t }` clears a bound.
  - Values are `xsd:dateTime`, `xsd:date` or `xsd:integer` epoch milliseconds.
- Cypher functions:
  - `tiramemsu.statementId(r)`: the statement id, as an Integer.
  - `tiramemsu.transaction(r)` and `tiramemsu.retraction(r)`: the transaction that added or retracted a statement, as a read-only node with the label `Transaction`, its metadata as properties (`` t.`sys:author` ``, `t.reason`), and `number` and `instant`.
- SPARQL statement id and transaction reads (`~ ?e`, `?e tm:txAdded ?tx`, `?tx sys:author ?a`) are now specified and tested as agreeing with Cypher.

## [0.6.0] - 2026-10-12

Vector writes and vector index commands from SPARQL and Cypher (`openspec/changes/add-vector-query-writes`).

**Upgrade notes**

- No storage format change.
- A SPARQL delete of one `sys:dimensions`, `sys:metric` or `sys:vectorEncoding` statement now drops the whole model instead of leaving a half-defined one.
- A model IRI keeps one definition for its whole history: redefining a dropped model differently is `InvalidQuery`.
- Vector search reads the model definition visible in its view, so an as-of search before a model was defined fails with `InvalidQuery`.

### Added

- `Tx::drop_embedding_model`: retracts a model's definition in one step; stored vectors stay, views before the drop still search with it, and an identical redefinition restores it.
- SPARQL Update: `sys:dimensions` / `sys:metric` / `sys:vectorEncoding` templates define a model, deleting a live definition statement drops it, and `tm:vectorEmbedding "[…]" ; tm:vectorModel <m>` on a statement (bound `?e`, statement IRI or reifier, e.g. `{| … |}`) stores its embedding.
- Cypher: `CREATE VECTOR INDEX name [IF NOT EXISTS] OPTIONS {dimensions, metric, encoding}` (also Neo4j `indexConfig`), `DROP [VECTOR] INDEX name [IF EXISTS]`, `SHOW [VECTOR] INDEXES`, and the write procedure `CALL tiramemsu.vector.setEmbedding(r, model, vector) YIELD stored`.

## [0.5.0] - 2026-10-11

Vector and hybrid recall, and the fixes of the 2026-10-10 review (`docs/project-review.md`).

**Upgrade notes**

- **Storage format 5.** Opening a format-4 file adds the empty `embedding` table and its never-forget triggers, in one transaction; no graph row is touched. Older builds refuse a format-5 file with `FormatVersion`.
- New error variant `Error::EmbeddingConflict` (bridge code `EmbeddingConflict`); `Error` is `#[non_exhaustive]`.
- Five more MCP tools are offered (`define_embedding_model`, `set_embedding`, `vector_search`, `recall`, `unembedded`); clients that pin the tool list should refresh it.

### Fixed

- Single-table lookups (`View::triples`, write-path existence and cardinality checks, cascade walks, term dictionary lookups) no longer re-prepare on every call once `ANALYZE` has written STAT4 samples. A point lookup after churn drops from 16.6 µs to 2.7 µs, and SPARQL point and two-hop queries at 10⁵ statements run 2–2.7× faster (55 → 20 µs, 92 → 45 µs).
- `supersede` and retraction cascades load their statements in batched queries instead of one query per member (a 1 000-statement supersede: 83 → 68 ms).
- The writer's term cache is scan-resistant: a bulk chunk of new terms no longer evicts the warm set.
- A budgeted call waiting for the writer sleeps until the writer is released instead of polling every millisecond.
- LFTJ charges its materialised inputs to the operation's byte budget, so `max_bytes` bounds its memory.
- JSON bridge: `newNode` with `as` binds the node, so `{"ref": …}` resolves to it in later ops. Python `TxBuilder.new_node()` now returns a `Ref`, and Node `Tx.newNode()` returns a `Ref` that actually resolves.
- The README quick start compiles as shown.

### Added

- **Vector recall** (`add-vector-recall`): `Tx::define_embedding_model` (dimensions, cosine/dot/L2, f32/f16) and `Tx::set_embedding` store caller-supplied vectors in the write transaction; `View::vector_search` runs an exact, view-aware search (as-of views see only embeddings stored by then) with an optional sign-bit prefilter; `View::unembedded` lists the backlog. Also SPARQL `tm:vectorMatch` / `tm:vectorModel` / `tm:vectorSimilarity` / `tm:vectorRank` / `tm:vectorLimit`, Cypher `CALL tiramemsu.vector.search(...)`, the `tm_vector` table function, bridge ops `defineEmbeddingModel`, `setEmbedding`, `vectorSearch`, `unembedded`, the MCP tools above, and Python and Node methods. No SQLite extension is needed, so it works on WASM too.
- **Hybrid recall** (`add-hybrid-recall`): `View::recall` fuses text and vector recall by reciprocal rank (k = 60) and can expand each hit to its layers and subject facts; SPARQL `tm:recall*` patterns, Cypher `CALL tiramemsu.recall({...})`, the `tm_recall` table function, bridge `recall`, MCP `recall`, Python `View.recall`, Node `View.recall`.
- Vector recall predicate filter in the query languages: Cypher `predicates` option and SPARQL `tm:vectorPredicate`. MCP `unembedded` tool, `confidence` on `vector_search` and `depth` on `recall`.
- `vector_footprint` example measuring bytes per embedding; vector and hybrid recall benchmarks; prefilter quality measured on GloVe-100 (see `crates/tiramemsu/benches/README.md`).
- `vector` benchmark (`cargo bench -p tiramemsu --bench vector`).
- `docs/vector-architecture.md` and the article `site/articles/vector-memory.html`.
- `hotspots` benchmark (`cargo bench -p tiramemsu --bench hotspots`): term cache after a burst, contended budgeted writes, instant- versus transaction-based as-of.
- The Lean model of the store contract moved to `lean/` as a Lake project, built in CI.
- OpenSpec proposals for the next releases under `openspec/changes/`. `add-libsql-host` is deferred: vector recall is host-neutral instead.

## [0.4.0] - 2026-10-04

Conformance repairs for the four integrity gaps found by the paper review
(`lat.md/overview.md#Formal Model`). Published on crates.io (`tiramemsu`,
`tiramemsu-mcp`) and PyPI (`tiramemsu`); `@tiramemsu/node` is not yet on npm.

### Upgrade notes

- **Storage format 4.** Opening a format-3 file migrates it forward automatically, in one transaction. Once migrated, 0.3.0 refuses the file with `FormatVersion`.
- **Writes are stricter.** `assert` and `create` (and the SPARQL and Cypher writes built on them) now fail on a statement endpoint that is retracted or was never allocated. Before, they accepted it.
- **Raw SQL writers** must follow the engine protocol: insert the `tx` row first, and use dates above the committed `meta.last_t`.

### Added

- Transaction-date guard triggers `triple_add_date` and `triple_ret_date` (storage format 4). Statement dates must name the latest transaction, strictly above the committed `meta.last_t`.
- Regression tests for the conformance repairs (`crates/tm-core/tests/conformance.rs`), run on both SQLite hosts.

### Changed

- Statement endpoints in subject or object position must be live: retracted or never-allocated eids are rejected, and the transaction leaves no changes.
- `supersede` keeps a closed retention set: it drops foreign memberships and their layers before copying, so it no longer replays layers onto eids that were never inserted.

### Fixed

- Raw SQL can no longer backdate statement assertions or retractions, or write dates outside an active transaction.

## [0.3.0] - 2026-10-04

Ten features added since 0.2.0. Published on crates.io (including the new
`tiramemsu-mcp` crate and binary) and PyPI.

### Upgrade notes

- **Storage format 1 → 3.** Format 2 adds text-index bookkeeping rows to `meta`. Format 3 adds the derived tables `saved_answer` and `saved_answer_dep`. Older files migrate forward on open, and builds before 0.3.0 refuse the migrated file with `FormatVersion`.
- **Cargo features changed.** `default-features = false` now builds the core tier, with no query engine and no parsers. Dependants that turn off default features and use SPARQL, Cypher or paths must add `features = ["sparql", "cypher"]`, or the subset they use.

### Added

- Query budgets: `QueryBudget`, `View::with_budget`, `Db::transact_budgeted`, `Db::cypher_write_budgeted`, `CancelToken`, `OpenOptions::reader_timeout`. New errors `Cancelled`, `DeadlineExceeded`, `PoolTimeout`, `ResultLimitExceeded`.
- Bulk import sessions: `Db::bulk_import`, `BulkImport::{chunk, progress, finish, cancel}`, `ImportProgress`, `ImportSummary`, `Db::statistics_due`. New error `ImportInProgress`. Planner statistics are refreshed once at the end of the session.
- Text recall: `View::text_search` over an FTS5 index with evidence ranking, `Db::enable_text_index`, `Db::rebuild_text_index`, `OpenOptions::text_index`. New error `TextIndexUnavailable`.
- Text recall from the query languages: SPARQL `tm:textMatch` (plus `tm:textScore`, `tm:textRank`, `tm:textConfidence`) and Cypher `CALL tiramemsu.text.search(...)`.
- `tiramemsu-mcp`: a local stdio MCP memory server. Its tools are `assert`, `confirm`, `supersede`, `query`, `dependents`, `export_bundle`, `import_bundle` and `text_search`, with a read-only mode and query budgets.
- Provenance coverage reporting: `SparqlOptions::query_only`, `Solutions::provenance_gaps`, `provenance_complete()`.
- Saved answers: `Db::save_answer`, `saved_answers`, `check_saved_answers`, `refresh_answer`, `delete_saved_answer`. Stale answers are marked conservatively, driven by events.
- Temporal path syntax: SPARQL `SERVICE <urn:tiramemsu:tm:timeRespecting>` with `tm:arrival`, and Cypher `MATCH TIME RESPECTING [AFTER t] [ARRIVAL AS name]`. Path results report whether they are complete (`PathCompleteness`).
- Opt-in leapfrog triejoin operator for cyclic joins (`OpenOptions::planner.lftj`, `tm_lftj`), with the routing reasons shown in explain output.
- Conflict review: `View::conflicts` with attributed evidence, and `Db::preview_bundle` to preview a bundle import without committing it.
- Cargo features `exec`, `sparql` and `cypher` on `tiramemsu` (default `sparql` + `cypher`). RDF terms and the N-Triples writer moved to `tm_core::rdf`.
- WebAssembly host: crate `tm-wasm` (memory and OPFS storage, journal-mode verification, capability probing, file export and import) and the `tiramemsu-wasm` Web Worker binding.
- Node.js, Python and JSON-bridge operations for all of the above. `tiramemsu-json` can now be published.

### Fixed

- Bundle property test: correction objects are now unique per transaction, and the seed that failed is kept as a regression test.

## [0.2.0] - 2026-10-03

### Upgrade notes

- **Bounded id counters.** `NODE`, `BNODE`, `STMT` and `TX` ids now reserve 12 origin bits. Counters stop at 2⁴⁸ − 1 and then fail with the new `IdSpaceExhausted` error. Existing ids do not change, and the storage format stays at 1.
- Input ids with a non-zero origin are rejected: in skolem IRIs, in `Value::Stmt` and on bundle import.

### Added

- Statement dependents: `View::dependents(eid)` returns the statements a cascade would take, under any view.
- Fact bundles: `View::bundle`, `Tx::import_bundle`, `BundleFormat::to_json` / `from_json` (`tiramemsu-bundle/1`) and `to_ntriples`.
- SPARQL query provenance: `View::sparql_with` with `SparqlOptions { provenance: true }` and `Solutions::provenance(row)`.
- Statement instants: the virtual predicates `tm:addedAt` / `tm:retractedAt`, available in Cypher as `r.addedAt` / `r.retractedAt`.
- Typed layers: schema flag `sys:subjectType` and new error `SubjectTypeMismatch`.
- Graph-scoped paths: property paths inside `GRAPH`, `GRAPH ?g` and `FROM`. Adds `View::path_with` with `PathArgs { graphs, .. }` and a `graphs` argument to `tm_path`.
- Time-respecting (earliest-arrival) paths: `PathArgs.time_respecting`, an `arrival` field on path rows, and `timeRespecting` in the `tm_path` view.
- Statement graphs: a statement eid can name a graph. `supersede` carries a corrected edge's memberships over to the new eid.
- Node.js and Python wrappers for provenance, path `graphs` and `arrival`, `dependents`, `bundle` and `importBundle`.

### Fixed

- `Store::read`, `Store::transact` and speculation recover from a panicking callback: they roll back SQLite and the term dictionary, then re-raise the panic. Speculation also burns the ids it allocated.
- The reader pool gets its executor back after a caught panic, and rolls back a failed read commit before the executor is reused.
- Cypher parses `INF`, `INFINITY` and `NAN` as float literals instead of failing with "invalid float".

## [0.1.0] - 2026-09-30

First release.

### Added

- Core store (`tm-core`, `tm-rusqlite`, facade `tiramemsu`): 64-bit ObjectIds, a term dictionary, a single-writer bitemporal transaction engine, and storage format 1 in WAL mode with never-forget triggers.
- Write operations: `assert`, `create`, `retract` / `retract_matching` with cascade, `supersede`, `confirm`, `upsert`, speculative transactions (`Db::with`) and `dry_run`.
- Views: now, as-of (by transaction or instant), valid-at and history, plus `events_since` and a volatile side table.
- Optional predicate schema: `sys:cardinality`, `sys:unique`, `sys:valueType`, `sys:isEdge`.
- Query IR and SQL planner (`tm-ir`, `tm-exec`): `View::execute_ir`, `View::explain_ir`.
- SPARQL 1.1 / 1.2 front end (`tm-sparql`): `View::sparql`, covering queries, updates, triple terms, reifiers and annotations, with `tm:` time IRIs.
- Cypher front end (`tm-cypher`): `View::cypher`, `Db::cypher_write`, temporal `USE` clauses and statements readable as both relationships and nodes.
- Native path engine: `View::path` and the `tm_path` table function. SPARQL property paths and Cypher variable-length / `shortestPath` patterns run on it.
- Named graphs: `Tx::add_to_graph`, `remove_from_graph`, `clear_graph`, `View::graphs`, `View::graph_members`. SPARQL gains `GRAPH`, `FROM NAMED` and graph management updates.
- JSON bridge (`tiramemsu-json`), Node.js bindings (`@tiramemsu/node`) and Python bindings (`tiramemsu`), with release workflows for PyPI wheels and npm.

[Unreleased]: https://github.com/Volland/tiramemsu/compare/v0.17.0...HEAD
[0.17.0]: https://github.com/Volland/tiramemsu/compare/v0.16.0...v0.17.0
[0.16.0]: https://github.com/Volland/tiramemsu/compare/v0.15.1...v0.16.0
[0.15.1]: https://github.com/Volland/tiramemsu/compare/v0.15.0...v0.15.1
[0.15.0]: https://github.com/Volland/tiramemsu/compare/v0.14.0...v0.15.0
[0.14.0]: https://github.com/Volland/tiramemsu/compare/v0.13.0...v0.14.0
[0.13.0]: https://github.com/Volland/tiramemsu/compare/v0.12.0...v0.13.0
[0.12.0]: https://github.com/Volland/tiramemsu/compare/v0.11.0...v0.12.0
[0.11.0]: https://github.com/Volland/tiramemsu/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/Volland/tiramemsu/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/Volland/tiramemsu/compare/v0.8.1...v0.9.0
[0.8.1]: https://github.com/Volland/tiramemsu/compare/v0.8.0...v0.8.1
[0.8.0]: https://github.com/Volland/tiramemsu/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/Volland/tiramemsu/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/Volland/tiramemsu/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/Volland/tiramemsu/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/Volland/tiramemsu/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/Volland/tiramemsu/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/Volland/tiramemsu/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/Volland/tiramemsu/releases/tag/v0.1.0
