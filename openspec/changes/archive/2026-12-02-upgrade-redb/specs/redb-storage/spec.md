## ADDED Requirements

### Requirement: Files from earlier redb versions
A redb database written by an earlier tiramemsu release SHALL open without a migration step, with the same rows, events, graphs, text recall and numbering as a new database built from the same history, and SHALL accept writes and compaction afterwards.

#### Scenario: A redb 4.4 file opens unchanged
- **WHEN** a file written by redb 4.4.0 (the version of releases 0.8.0 to 0.12.0) is opened by the current build
- **THEN** the history view, the event log, the graphs and text recall in the now and history views equal those of a new file with the same history, the next transaction gets the same `t` and eids on both, and the rows are unchanged after `Db::compact()`
