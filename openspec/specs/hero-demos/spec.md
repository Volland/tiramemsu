# hero-demos Specification

## Purpose

Short runnable scripts that show the headline behaviors of tiramemsu, each the source of a 60 to 90 second recording, tested in CI so that a recording can be made again from the current code at any time.

## Requirements

### Requirement: Demo scripts
The repository SHALL ship four demo scripts under `demos/`: `rewind`, `branch-and-review`, `provable-erasure` and `stale-answer`. Each SHALL run in under ten seconds on a fresh file, print one numbered step per line, and run in CI with a transcript check like the templates.

#### Scenario: Rewind includes vectors
- **WHEN** `rewind` runs
- **THEN** a fact and its embedding are stored, the fact is superseded and the new fact embedded, and recall in an as-of view before the correction returns the old fact with its old vector score while recall now returns the new fact

#### Scenario: Branch and review
- **WHEN** `branch-and-review` runs
- **THEN** a sub-agent's fork changes a fact that the parent also changed, the merge-back preview reports the conflict and a digest, a merge request is approved with that digest, the merge applies, and undoing the merge restores the parent's earlier answer while both transactions stay in history

#### Scenario: Provable erasure
- **WHEN** `provable-erasure` runs on a sealing file with a sensitive predicate, an embedded statement about the subject, and a bundle export
- **THEN** after `erase_subject` the sealed value reads as `sys:Erased`, text recall finds no hit for the old plaintext, the subject's embeddings are gone, the bundle withholds the sealed statements, and a byte scan of the database file and its WAL finds no plaintext of the sealed values

#### Scenario: Stale answer
- **WHEN** `stale-answer` runs
- **THEN** an answer is saved, the fact it rests on is superseded, the next check reports the answer stale with cause `supportRetracted` and an event that names the superseded statement, and a refresh returns the new answer

### Requirement: Poisoned-memory demo waits for taint trace
The `poisoned-memory` demo SHALL NOT be shipped until a released change provides a trace of everything a source contributed and a rollback of it in one transaction. Until then `demos/README.md` SHALL list it as planned and name the change it depends on.

#### Scenario: Listed, not shipped
- **WHEN** the taint-trace change is not released
- **THEN** `demos/` has no `poisoned-memory` script and `demos/README.md` lists the demo as planned with its dependency

### Requirement: Reproducible recordings
Each demo SHALL have a checked-in recorder script that types the demo's commands and produces its recording. Making a recording SHALL need only the recorder, the built packages and the script, with no manual steps. The recorder scripts SHALL be checked in CI for parse errors but SHALL NOT render recordings on every push.

#### Scenario: Recording after an API change
- **WHEN** a demo script changes and the recording command runs for that demo
- **THEN** a new recording is written to the demo's output path with no other input

#### Scenario: Recorder script checked
- **WHEN** a recorder script refers to a command or file that the demo does not have
- **THEN** the `ci` workflow fails
