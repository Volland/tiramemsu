## ADDED Requirements

### Requirement: Filtered export by graph
`export_changes` with a graph filter SHALL return the range `(since_t, last_t]` and exactly the statements and retractions of that range that are members of the named graphs, none of any other graph and none of the default graph. A closure that contains a statement outside the named graphs SHALL be excluded whole, and its ids SHALL be reported in `ChangeSet.excluded`, which is not part of the wire form. It SHALL behave the same on SQLite and redb.

#### Scenario: Owner-custody graph excluded
- **WHEN** a file holds graphs G1 and G2 and default-graph statements, and changes are exported for G1
- **THEN** the export contains the changes of G1 in the range and no statement of G2 or of the default graph

#### Scenario: Closure spanning two graphs
- **WHEN** a statement of G1 references a statement of G2 and changes are exported for G1
- **THEN** the whole closure is excluded, its ids are in `excluded`, and no statement of G2 is in the export

#### Scenario: Incremental cursor
- **WHEN** changes for G1 are exported from `since_t` and G1 changed twice in the range while G2 changed in between
- **THEN** the export covers `(since_t, last_t]` and contains exactly the two G1 events
