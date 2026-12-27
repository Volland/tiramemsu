# framework-memory Specification

## Purpose

The rules every Python framework memory adapter over tiramemsu follows: how a framework record is stored, how its deletes, embeddings and search results map onto the store, and how the past is read.

## Requirements

### Requirement: Records are nodes with statements
A framework memory record SHALL be stored as a node named by the record id (`urn:tiramemsu:memory:record:<id>`), with one statement per field: content, scope, each category, importance, source, private flag, creation time and each scalar metadata entry. A metadata value that is not a string, number, boolean or date SHALL be stored as one JSON text literal. Reading a record back SHALL return the fields it was saved with.

#### Scenario: Round trip
- **WHEN** a record with content "Ana prefers window seats", scope `/travel`, categories `pref` and `seat`, importance 0.7 and metadata `{"trip": "lisbon", "tags": ["a"]}` is saved and read by id
- **THEN** every field equals what was saved, `tags` decoded from its JSON literal

#### Scenario: One statement per field
- **WHEN** that record is saved
- **THEN** a SPARQL query on the now view finds the record node with its content statement, two category statements and a metadata statement for `trip`

### Requirement: Scopes are named graphs
Every statement of a record SHALL be a member of the named graph for its scope path (`urn:tiramemsu:memory:scope:<path>`). A search, listing, count or delete restricted to a scope prefix SHALL cover exactly the records whose scope equals the prefix or lies below it.

#### Scenario: Prefix covers sub-scopes
- **WHEN** records exist in `/project`, `/project/alpha` and `/projects`, and records are counted under `/project`
- **THEN** the count is the records of `/project` and `/project/alpha` only

### Requirement: Deletes are retractions with a reason
Every framework operation that removes, resets, archives or replaces memory SHALL commit as retractions or supersedes, never as a physical delete, in one transaction whose metadata carries `sys:reason` (the operation and its criteria) and `sys:author` (the configured author). The removed statements SHALL stay readable in the history view and in an as-of view before the removal.

#### Scenario: Forgotten record stays in history
- **WHEN** a record is deleted by id
- **THEN** it is absent from the now view, present in an as-of view at the transaction before, and the retracting transaction has a `sys:reason` naming the delete and the record id

#### Scenario: Reset of a scope
- **WHEN** a scope is reset
- **THEN** every record in it is retracted in one transaction with reason `reset <scope>`, and records outside the scope are untouched

### Requirement: Embeddings are supplied by the caller
An adapter SHALL store only vectors handed to it by the framework or the caller, under an embedding model IRI the caller configures, and SHALL NOT call an embedding or language model itself. A record saved without a vector SHALL be stored without one and SHALL be reported by the adapter's `unembedded` listing. A vector whose length differs from the model's dimensions SHALL fail with a dimension error and write nothing.

#### Scenario: No vector, no embedding
- **WHEN** a record is saved without an embedding
- **THEN** the record is stored, vector search does not return it, and `unembedded()` lists its content statement

#### Scenario: Wrong dimension
- **WHEN** a 1536-dimension vector is saved under a model configured with 3072 dimensions
- **THEN** the save fails with a dimension error and no statement of that record is written

### Requirement: Results carry evidence
Every search or recall result SHALL carry the store's evidence for the hit: the content statement's eid, the similarity or fused score as the store reported it, confidence (absent as absent), confirmations, distinct authors and the transaction that added it. The adapter SHALL NOT invent or combine scores.

#### Scenario: Evidence on a hit
- **WHEN** a search returns a record whose content statement was confirmed once by another author
- **THEN** the result's evidence shows its eid, its similarity, confirmations 1, authors 2 and its adding transaction

### Requirement: Past views are read-only
An adapter SHALL offer `as_of(tx | tag)` returning an adapter of the same type that reads an as-of view. Every write method on it SHALL raise `PermissionError` before any transaction starts.

#### Scenario: Read the past, refuse writes
- **WHEN** a record is updated after tag `before-trip`, and `as_of(tag="before-trip")` is searched and then asked to save
- **THEN** the search returns the old content, and the save raises `PermissionError` and the store's latest transaction number is unchanged
