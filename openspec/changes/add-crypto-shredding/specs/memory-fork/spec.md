## ADDED Requirements

### Requirement: Erasure reports forks holding a key
`erase_subject` SHALL report every fork of the file that is not discarded and was forked before the transaction that destroys the key, since the fork still holds a copy of that key. A host given the fork directory SHALL erase the subject in every such fork it can open and SHALL report those it could not.

#### Scenario: Fork made before erasure
- **WHEN** a parent forks, then erases subject S
- **THEN** the erase report lists the fork as holding S's key

#### Scenario: Erasure reaches the fork directory
- **WHEN** `tm erase --with-forks <dir>` erases subject S and one of the two forks holding S's key cannot be opened
- **THEN** S's key is destroyed in the parent and the other fork, and the report names the fork that still holds it
