# memory-checkpoints Specification

## Purpose

Lets an agent or operator name moments in a memory's transaction history, see the net change between two moments, and return the live state to an earlier moment without deleting or rewriting any stored row.

## Requirements

### Requirement: Tags name committed transactions

The system SHALL let a transaction attach a tag name to any committed transaction, or to itself, by writing an engine-owned statement whose subject is that transaction and whose object is the name.

- **Names:** a tag name SHALL be a string of 1 to 128 Unicode scalar values with no control characters, that does not read as a transaction number or `now`.
- **Uniqueness:** at most one live tag SHALL carry a given name. Tagging with a name that is live fails with `TagExists`, and invalid names fail with `InvalidTag`.
- **Unknown transactions:** tagging a transaction number greater than the last committed one fails with `InvalidTx`.
- **Untag:** untagging SHALL retract the tag statement. An unknown name fails with `TagNotFound`, and a retracted name MAY be used again.
- **History:** tag statements SHALL be ordinary history, so the tags visible in `asOf(t)` are those live at `t`.
- **Reserved predicates:** a user write of the tag predicate, the restored-from predicate or the reverted-to predicate SHALL fail with `ReservedNamespace`.

#### Scenario: Tag the current state
- **WHEN** transactions 1–5 are committed and a transaction tags transaction 5 as `before-import`
- **THEN** listing tags returns `before-import` → 5, with the transaction that created the tag

#### Scenario: Duplicate live name
- **WHEN** `before-import` is live and another transaction tags transaction 3 as `before-import`
- **THEN** it fails with `TagExists` and nothing is written

#### Scenario: Reuse after untag
- **WHEN** `before-import` is untagged and transaction 7 is then tagged `before-import`
- **THEN** the tag resolves to 7 now, and to 5 in a view as of the transaction before the untag

#### Scenario: Future transaction
- **WHEN** the last committed transaction is 9 and a transaction tags transaction 12
- **THEN** it fails with `InvalidTx`

#### Scenario: Users cannot forge tags
- **WHEN** a user asserts a statement with the tag predicate directly
- **THEN** it fails with `ReservedNamespace`

### Requirement: References resolve to transactions

Every operation that takes a moment SHALL accept a reference: a live tag name, a committed transaction number, or `now`, where `now` is the last committed transaction. It SHALL resolve the reference to a transaction number before reading.

- **Unknown tag:** an unknown tag name fails with `TagNotFound`.
- **View at a tag:** a view at a tag SHALL equal the `asOf` view of the tagged transaction.

#### Scenario: View at a tag equals asOf
- **WHEN** `v1` tags transaction 4 and later transactions change the data
- **THEN** every query on the view at `v1` returns the same rows as on `asOf(4)`

#### Scenario: Unknown reference
- **WHEN** a diff is requested from `nope` to `now` and no live tag is named `nope`
- **THEN** it fails with `TagNotFound`

### Requirement: Net diff between two moments

A diff from reference `a` to reference `b` SHALL report:

- `added`: the statements live in `asOf(b)` and not in `asOf(a)`;
- `removed`: the statements live in `asOf(a)` and not in `asOf(b)`;
- `superseded`: pairs from `removed` and `added` linked by a supersede.

Each reported statement SHALL carry its eid, content, valid time, asserting transaction, and for removed statements its retracting transaction and retraction kind. A statement asserted and retracted within the range SHALL be omitted, unless the caller asks for transient statements, which are then reported in their own list.

Bookkeeping SHALL be left out unless the caller asks for it. Bookkeeping is:

- statements whose subject is a transaction (tags and transaction metadata);
- restored-from links;
- statements that stand on those in subject or object position.

- **Reversed range:** when `a` is later than `b`, the result SHALL equal the diff from `b` to `a` with `added` and `removed` exchanged.
- **Content mode:** in content mode, a removed and an added statement with equal subject, predicate, object and valid time SHALL cancel each other and be reported in neither list.
- **Diff is a read:** it SHALL honor query budgets and a result limit, and report whether it is complete.
- **Consistency:** applying `added` and `removed` to the statement set of `asOf(a)` SHALL yield the statement set of `asOf(b)`.

#### Scenario: Assert, retract and supersede in range
- **WHEN** after tag `a` a transaction asserts `e5`, retracts `e2`, and supersedes `e3` with `e6`
- **THEN** the diff from `a` to `now` lists `added` = {e5, e6}, `removed` = {e2 (Explicit), e3 (Supersede)}, and `superseded` = {(e3, e6)}

#### Scenario: Transient statement
- **WHEN** a statement is asserted and retracted between `a` and `b`
- **THEN** it appears in no list by default, and in the transient list when transient statements are requested

#### Scenario: Reversed range
- **WHEN** the diff from `now` to `a` is requested
- **THEN** `added` and `removed` are exchanged relative to the diff from `a` to `now`

#### Scenario: Content mode hides a revert
- **WHEN** a statement is retracted after `a` and the memory is then reverted to `a`
- **THEN** the statement-mode diff from `a` to `now` lists the old eid as removed and the new eid as added, and the content-mode diff lists neither

#### Scenario: Diff replays exactly
- **WHEN** random operation sequences are generated and diffs are taken between random pairs of transactions
- **THEN** applying each diff to the earlier statement set yields the later one

### Requirement: Revert restores content without deleting history

A revert to reference `r` SHALL run inside one transaction and make the live statements, compared by content, equal to those of `asOf(r)`.

- **Retract the new.** It SHALL retract every statement live now and not live at `r`, as an explicit retraction, so that dependents cascade as usual.
- **Restore the old.** It SHALL assert again every statement live at `r` and not live now, with a fresh eid, its original subject, predicate, object and valid time, and a link from the new eid to the original eid.
  - References in subject or object position to other restored statements SHALL point to their new eids.
  - References to statements live both now and at `r` SHALL keep their eids.
  - Statements that were derived at `r` SHALL be restored as derived statements with their supports remapped.
- **Leave the rest.** It SHALL NOT change any stored row other than setting the retraction of retracted statements. It SHALL neither retract nor restore bookkeeping (tags, transaction metadata, restored-from links and statements standing on them), and SHALL NOT change volatile values or embeddings.
- **Record the revert.** The reverting transaction SHALL carry metadata naming the transaction it reverted to.
- **Tag before.** When a tag-before name is given, the transaction before the revert SHALL be tagged with that name in the same transaction.
- **Report.** The revert SHALL report:
  - the retracted eids;
  - the restored pairs (original eid, new eid);
  - the transaction number.
- **No-op.** A revert to a moment whose content equals the current content SHALL write nothing but its transaction, and report empty lists.

#### Scenario: Undo a bad import
- **WHEN** tag `clean` is taken, a bundle import adds 40 statements and retracts 3 by supersede, and the memory is reverted to `clean`
- **THEN** the 40 statements and their dependents are retracted, the 3 statements are live again under new eids with `restoredFrom` links, and a content-mode diff from `clean` to `now` is empty

#### Scenario: Layers and graph memberships come back
- **WHEN** `e1` with layer `e2 = (e1 confidence 0.8)` and membership `(e1 sys:inGraph g)` is retracted after tag `t`, with a cascade, and the memory is reverted to `t`
- **THEN** the new copy of `e1` carries a new confidence layer and a new membership in `g`, both referencing the new eid

#### Scenario: History is kept
- **WHEN** a memory is reverted to `t`
- **THEN** `asOf` of every transaction before the revert returns exactly what it returned before, and no stored row was deleted

#### Scenario: Revert can be undone
- **WHEN** a revert to `t` is run with tag-before `pre-revert`, and the memory is then reverted to `pre-revert`
- **THEN** a content-mode diff between `pre-revert` and `now` is empty

#### Scenario: Revert equals the past
- **WHEN** random operation sequences are generated and the memory is reverted to a random earlier transaction
- **THEN** the live statements, compared by content and ignoring bookkeeping, equal those of `asOf` that transaction

### Requirement: Revert respects constraints and erasure

The result of a revert SHALL pass the checks an ordinary transaction passes:

- schema value types;
- unique and cardinality-one predicates;
- reserved namespaces;
- enforced Datalog and ELPI `error` constraints.

Any failure SHALL fail the whole revert with the underlying error, and nothing SHALL be written. Statements whose content has been erased SHALL NOT be restored. They SHALL be reported as erased, and their absence SHALL NOT fail the revert.

#### Scenario: Unique conflict with a later statement
- **WHEN** `(alice email "a@x")` was live at `t`, was later retracted, and another subject now holds `"a@x"` for the unique predicate `email`, still live, and the memory is reverted to `t`
- **THEN** the second holder is retracted as part of the revert and the original is restored; the revert succeeds, because the second holder was not live at `t`

#### Scenario: Enforced constraint failure
- **WHEN** at `t` the program `owned` (every project has an owner) is enforced and project `P` has owner statement `e4`; after `t`, `P` is retracted and `e4`'s content is erased; and the memory is reverted to `t`
- **THEN** `P` would be restored without an owner, so the revert fails with `ConstraintViolated` for `owned` and the memory is unchanged

#### Scenario: Erased content stays erased
- **WHEN** a statement live at `t` had its content erased after `t`, and the memory is reverted to `t`
- **THEN** that statement is not restored and is listed as erased in the report

### Requirement: Revert preview

A revert preview SHALL run the revert as a dry run and return the report the revert would produce, together with any failure it would hit. It SHALL write nothing, consume no transaction number, and reissue no id it showed.

#### Scenario: Preview matches the revert
- **WHEN** a preview to `t` is followed by a revert to `t` with no other writes between them
- **THEN** both report the same retracted and restored content, the restored eids differing only by burned ids

#### Scenario: Preview reports a failure
- **WHEN** the revert would fail, for example because its tag-before name is already live
- **THEN** the preview returns that failure in its report, and the memory is unchanged

### Requirement: Checkpoint surfaces

Tagging, untagging, listing tags, resolving references, views at a tag, diff, revert and revert preview SHALL be available from:

- the Rust facade;
- the JSON bridge (reads: `tags`, `resolve`, `diff`, `previewRevert`; transaction operations: `tag`, `untag`, `revertTo`; `asOf` accepts `tag`);
- the Node and Python wrappers;
- the `tm` command-line tool, as `tag`, `untag`, `tags`, `diff` and `revert` with `--dry-run`.

The results SHALL be equal on the SQLite and redb backends.

#### Scenario: Bridge round trip
- **WHEN** a JSON transaction tags `v1`, and a JSON read diffs from `v1` to `now` after further writes
- **THEN** the diff JSON lists the same eids and contents as the Rust facade

#### Scenario: CLI dry run
- **WHEN** `tm revert mem.db v1 --dry-run` is run
- **THEN** it prints the preview report and the file's last transaction number is unchanged

#### Scenario: Same result on both backends
- **WHEN** the same operation sequence, tags, diffs and revert run on a SQLite file and a redb file
- **THEN** reports and final content are equal

### Requirement: Agent access to revert is opt-in

The MCP server SHALL offer three tools:

- `checkpoint`: tags the last committed transaction, refused in read-only mode;
- `checkpoints`: lists the tags;
- `diff`: a diff between two references, bounded like other query tools.

It SHALL offer a `revert` tool, with a preview argument, only when started with `--allow-revert`. Without that flag no `revert` tool SHALL be listed. In read-only mode, `checkpoint` and `revert` SHALL be refused even when the flag is given.

#### Scenario: Revert hidden by default
- **WHEN** the MCP server starts without `--allow-revert` and a client lists tools
- **THEN** `checkpoint`, `checkpoints` and `diff` are listed and `revert` is not

#### Scenario: Read-only refuses writes
- **WHEN** the server runs with `--read-only --allow-revert` and a client calls `checkpoint`
- **THEN** the call fails with the read-only error and nothing is written

#### Scenario: Agent rolls back
- **WHEN** the server runs with `--allow-revert`, an agent calls `checkpoint` with name `start`, writes facts, then calls `revert` to `start`
- **THEN** the facts written after `start` are no longer live and the result reports them as retracted
