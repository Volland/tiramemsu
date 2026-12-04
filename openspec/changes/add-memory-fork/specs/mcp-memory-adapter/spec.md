## MODIFIED Requirements

### Requirement: Explicit local configuration
The adapter SHALL open only its configured database and forks of that database inside its configured fork directory, and SHALL offer a read-only mode that rejects every write tool before starting a transaction. A fork SHALL be selected only by the tool argument `branch`, a fork label or UUID, and never by a path.

#### Scenario: Read-only mutation
- **WHEN** supersede is called in read-only mode
- **THEN** the call fails without modifying graph rows or counters

#### Scenario: Path injection
- **WHEN** a tool request includes an alternate database path
- **THEN** the request is rejected and the configured file remains the only target

#### Scenario: Branch selects a fork
- **WHEN** a tool request includes `branch` with the label of a live fork of the configured database
- **THEN** the tool runs on that fork's file in the fork directory, and the response names the branch

#### Scenario: Branch outside the fork directory
- **WHEN** a tool request includes `branch` with a value that is not the label or UUID of a live fork
- **THEN** the request fails with `UnknownFork` and no file is opened
