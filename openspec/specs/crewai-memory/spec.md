# crewai-memory Specification

## Purpose

A CrewAI memory storage backend over tiramemsu, so a crew's unified `Memory` keeps its records in one tiramemsu file with history, retraction reasons and evidence.

## Requirements

### Requirement: StorageBackend protocol
The backend SHALL implement every method of CrewAI's `StorageBackend` protocol with its signature and return type: `save`, `search`, `delete`, `update`, `get_record`, `list_records`, `get_scope_info`, `list_scopes`, `list_categories`, `count`, `reset` and the async `asave`, `asearch`, `adelete`. `list_records` SHALL order newest first by creation time, then by record id.

#### Scenario: Protocol conformance
- **WHEN** the backend is passed as `Memory(storage=...)` and a crew remembers, recalls and forgets
- **THEN** every call succeeds and `isinstance` checks against the protocol pass

#### Scenario: Async mirrors
- **WHEN** `asave`, `asearch` and `adelete` are awaited with the same arguments as their synchronous forms
- **THEN** they return the same results and leave the same store state

### Requirement: Vector search within a scope
`search(query_embedding, scope_prefix, categories, metadata_filter, limit, min_score)` SHALL return up to `limit` `(record, score)` pairs whose content similarity is at least `min_score`, ordered as the store ranks them, restricted to the scope prefix, to records having every given category and to records matching every metadata filter entry. A filter SHALL NOT cause a matching record ranked within the limit to be dropped.

#### Scenario: Filters do not lose hits
- **WHEN** 50 records are stored, 3 of them in category `pref`, and search asks for 3 hits in category `pref`
- **THEN** all 3 `pref` records are returned, whatever their rank among the 50

#### Scenario: Score is the store's similarity
- **WHEN** search returns a record
- **THEN** its score equals the similarity the store reports for the content statement under the configured model

### Requirement: Update supersedes
`update(record)` SHALL supersede each changed field's statement, leave unchanged fields untouched and write nothing when nothing changed. A changed content without a new vector SHALL leave the new content unembedded. Updating an unknown id SHALL raise `KeyError` and write nothing.

#### Scenario: Content change keeps the old value
- **WHEN** a record's content changes from "Lisbon in May" to "Lisbon in June" with a new vector
- **THEN** the now view reads "Lisbon in June", the history view also holds "Lisbon in May" superseded by it, and only the new statement has the new vector

#### Scenario: No change, no transaction
- **WHEN** a record is updated with identical fields
- **THEN** no transaction is committed

### Requirement: Access time is volatile
A record's `last_accessed` SHALL be kept as a volatile value of the record node, so updating it writes no statement and no history. A record that never had it set SHALL read its creation time.

#### Scenario: Touch without history
- **WHEN** CrewAI updates only `last_accessed` of a record
- **THEN** the record reads the new time and the event log and history are unchanged

### Requirement: Storage spec string
Registering the package's storage factory SHALL make `Memory(storage="tiramemsu:<path>")` open the file at `<path>` with the backend's defaults, and SHALL leave every other spec string to CrewAI's own selection.

#### Scenario: String selects the backend
- **WHEN** the factory is registered and `Memory(storage="tiramemsu:./crew.db")` is created
- **THEN** its storage is a tiramemsu backend on `./crew.db`, and `Memory(storage="lancedb")` still gets CrewAI's LanceDB storage
