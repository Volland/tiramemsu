# llamaindex-memory Specification

## Purpose

A LlamaIndex chat store and memory block over tiramemsu, so an agent's short-term history and long-term recall live in one tiramemsu file that keeps every message and answers with evidence.

## Requirements

### Requirement: Chat store keeps every message
The chat store SHALL implement every method of LlamaIndex's `AsyncDBChatStore` with its signature. Each message SHALL be stored as a node with its session key, position, role, content blocks as text and additional kwargs as JSON. `delete_messages`, `delete_message`, `delete_oldest_messages` and `set_messages` SHALL retract the removed messages with a reason; the removed messages SHALL stay in history.

#### Scenario: Ordered history
- **WHEN** three messages are added to key `s1` and read with `get_messages("s1")`
- **THEN** they come back in the order added, with their roles and contents

#### Scenario: Deleted message in history
- **WHEN** `delete_oldest_messages("s1", 1)` runs
- **THEN** it returns the first message, `get_messages("s1")` no longer includes it, and the history view still holds it with a retraction reason naming the operation

### Requirement: Archive is a status change
`archive_oldest_messages(key, n)` SHALL supersede the status of the `n` oldest active messages from `active` to `archived`, and `get_messages` and `count_messages` SHALL filter by status as the interface defines.

#### Scenario: Archived messages
- **WHEN** five active messages exist and the two oldest are archived
- **THEN** `count_messages(key)` is 3, `count_messages(key, status=ARCHIVED)` is 2, and the status statements of the two show `active` superseded by `archived`

### Requirement: Memory block recalls with evidence
The memory block's `aget(messages)` SHALL run one hybrid recall in the configured scope, with the latest user message as text and, when an embedding function is configured, its vector, and SHALL return the hits as text with each hit's evidence (source, confidence, confirmations, when it was recorded). `atruncate` SHALL drop the lowest-ranked hits first.

#### Scenario: Recall shows provenance
- **WHEN** the block holds "Ana is vegetarian" recorded from session `s7` with confidence 0.9, and the user asks "what does Ana eat?"
- **THEN** the returned text contains that fact with source `s7`, confidence 0.9 and its recording time

#### Scenario: Truncate by rank
- **WHEN** the block's text exceeds its token share by the size of its last hit
- **THEN** truncation removes the last-ranked hit and keeps the rest unchanged

### Requirement: Memory block stores flushed messages
The memory block's `aput(messages)` SHALL store each message as a memory record in the block's scope, with the message's session and role as layers and the vector from the configured embedding function when one is given. When a writer callable is configured, `aput` SHALL pass the messages to it instead and store nothing itself.

#### Scenario: Flushed messages become records
- **WHEN** LlamaIndex flushes two messages from short-term memory into the block
- **THEN** two records exist in the block's scope with session and role layers, each embedded when an embedding function is configured

#### Scenario: Writer hook
- **WHEN** a writer callable is configured and messages are flushed
- **THEN** the callable receives the messages and the block writes no statement
