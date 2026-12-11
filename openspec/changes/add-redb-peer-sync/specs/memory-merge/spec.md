## REMOVED Requirements

### Requirement: Peer sync is SQLite only
**Reason**: the redb layout gains the sync tables and the engine runs over the storage traits.
**Migration**: none; a redb file that answered `Unsupported` now takes part in sync. The test `a_redb_file_refuses_peer_sync` is replaced by the scenarios below.

## ADDED Requirements

### Requirement: Peer sync on both backends
Peer sync (origin numbers, change sets, merge and the origin read policy) SHALL be available on both backends, SQLite and redb, with the same results: two files of different backends that exchange change sets SHALL converge to the same (canonical id, content, retracted) set as two files of one backend. Converting a peer between backends SHALL keep its origin number, registry, inherited ranges, `merged_from` rows and sync cursors.

#### Scenario: A fleet mixes backends
- **WHEN** a SQLite parent makes a redb fork a peer, both write, and they exchange change sets in both directions
- **THEN** both files hold the same set of (canonical id, content, retracted) triples, and a second exchange changes nothing

#### Scenario: Converting a peer keeps its identity
- **WHEN** a peer SQLite file is converted to redb and back
- **THEN** its origin number, registry, ranges, `merged_from` rows and cursors are unchanged

#### Scenario: Origin precedence on redb
- **WHEN** the same `sys:one` data is read through a view with `origin_precedence` on a redb file
- **THEN** SPARQL, Cypher and the Rust API return only the highest-ranked value, as on SQLite
