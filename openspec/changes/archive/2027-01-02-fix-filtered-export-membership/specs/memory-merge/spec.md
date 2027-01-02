## ADDED Requirements

### Requirement: Filtered export carries graph membership
A graph-filtered export SHALL carry the `sys:inGraph` rows that place each exported statement in a named graph of the set, so a receiver that merges it holds the statements in those graphs. A statement retracted together with its membership SHALL still belong to the graph for its retraction, and a statement whose membership was retracted on its own SHALL NOT.

#### Scenario: Membership travels
- **WHEN** a statement in G1 is exported for G1 and merged into a peer
- **THEN** the change set carries its membership row and the peer exports the statement for G1

#### Scenario: Retraction of a member travels
- **WHEN** a member of G1 is retracted within the range
- **THEN** the export for G1 carries the retraction

#### Scenario: Statement that left the graph
- **WHEN** a statement is moved from G1 to G2 within the range
- **THEN** the export for G1 does not carry it
