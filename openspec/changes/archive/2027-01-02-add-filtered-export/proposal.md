## Why

A peer that holds several named graphs sometimes must send only some of them: an owner's relay may hold the node-custody graphs and never the owner-custody ones. `export_changes` filtered by graph already keeps whole closures, but it pulled in referenced statements from other graphs and did not say what it cut. Credenza's `m0-tiramemsu-contract` (prerequisite P1) needs an export that is exact to a set of named graphs and reports what its boundary excluded.

## What Changes

- With a graph filter, a statement referenced by a selected statement travels only when it is a member of the named graphs; otherwise the whole closure is left out.
- `ChangeSet.excluded` lists, by canonical id, what the boundary cut off. It is the exporter's report and not part of the wire form.
- The default graph is never exported under a graph filter (unchanged; now specified and tested on SQLite and redb).

## Impact

`tm-core::merge::export_changes`, `ChangeSet` (new field `excluded`), spec `memory-merge`.
