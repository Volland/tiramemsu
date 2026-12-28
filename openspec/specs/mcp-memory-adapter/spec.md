# mcp-memory-adapter Specification

## Purpose
TBD - created by archiving change add-mcp-adapter. Update Purpose after archive.

## Requirements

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

### Requirement: Typed existing semantics
Tools SHALL use existing assertion, confirmation, supersede, dependents, and bundle semantics with structured term validation and stable errors.

#### Scenario: Repeated assertion
- **WHEN** the same overlapping-valid-time fact is asserted twice
- **THEN** the second call identifies the existing statement

#### Scenario: Invalid bundle
- **WHEN** import_bundle receives a malformed bundle
- **THEN** the tool returns a structured argument error and commits nothing

### Requirement: Bounded auditable query results
Query tools SHALL apply configured budgets and include the selected view and provenance coverage. Unsupported query forms SHALL be reported as errors rather than retried as another operation.

#### Scenario: Incomplete provenance
- **WHEN** a recursive-path query returns endpoints without supporting statement ids
- **THEN** the response marks provenance coverage as incomplete

#### Scenario: Limit exceeded
- **WHEN** a query exceeds its execution or result budget
- **THEN** the response is a structured error and the next request can run

### Requirement: Saved answers as resources
The adapter SHALL serve every saved answer as an MCP resource of MIME type `application/json`: `tiramemsu://answers/<name>` on the configured database and `tiramemsu://branches/<label>/answers/<name>` on a live fork. Reading one SHALL return the record the `saved_answers` tool returns for that name, plus `pending`: true when a check could mark it, that is, a `mutableView` answer whose cursor is behind the head, or a `clock` answer.

#### Scenario: List saved answers
- **WHEN** a client calls `resources/list` on a database with saved answers `owner` and `team`
- **THEN** the result lists `tiramemsu://answers/owner` and `tiramemsu://answers/team`, and `resources/templates/list` lists the answer and branch-answer URI templates

#### Scenario: Read an answer
- **WHEN** a client reads `tiramemsu://answers/owner`
- **THEN** the contents are the saved query, view, result, cited statements, coverage, checkpoint and status of `owner`, with `pending`

#### Scenario: Pending after a write
- **WHEN** an answer on the now view is saved, a statement is then asserted, and the answer is read before anyone calls `check_answers`
- **THEN** its status is still `fresh` and `pending` is true

#### Scenario: Fixed historical view is never pending
- **WHEN** an answer on an as-of view already in the past is saved and statements are then asserted
- **THEN** a read shows `pending` false

#### Scenario: Unknown answer
- **WHEN** a client reads `tiramemsu://answers/missing`
- **THEN** the request fails with the JSON-RPC resource-not-found error and the server keeps serving

### Requirement: Resource change notifications
The adapter SHALL advertise resource subscriptions and list changes, and SHALL send `notifications/resources/list_changed` when the set of answer names changes and `notifications/resources/updated` for a subscribed answer when it becomes pending, when its status changes, or when it is saved again or refreshed. Detecting a change SHALL only read; the adapter SHALL NOT run the saved-answer check on its own.

#### Scenario: Subscribed answer turns pending
- **WHEN** a client subscribes to `tiramemsu://answers/owner` and then asserts a statement through the same server
- **THEN** the server sends `notifications/resources/updated` for that URI after the tool result

#### Scenario: Status change after a check
- **WHEN** a subscribed answer cites a statement that is superseded and the client then calls `check_answers`
- **THEN** the server sends `notifications/resources/updated` for the answer, and a read shows `stale`

#### Scenario: New answer name
- **WHEN** `save_answer` saves a name that did not exist
- **THEN** the server sends `notifications/resources/list_changed`

#### Scenario: Write by another process
- **WHEN** the server runs with `--watch-ms 500`, a client subscribed to an answer, and another process commits to the same file
- **THEN** the server sends `notifications/resources/updated` for the answer without waiting for a client request

#### Scenario: No subscription
- **WHEN** a client has not subscribed to an answer and a write makes it pending
- **THEN** the server sends no `notifications/resources/updated` for it

### Requirement: Memory prompts
The adapter SHALL offer MCP prompts that teach the memory verbs: `record-what-you-learned`, `check-before-you-answer`, `work-on-a-branch` and `review-a-merge`. A prompt's text SHALL name only tools the server lists under its configuration, and a prompt given a `branch` argument SHALL pass that `branch` in every tool step it describes.

#### Scenario: List prompts
- **WHEN** a client calls `prompts/list` on a read-write server
- **THEN** the result lists the four prompts with their arguments

#### Scenario: Get a prompt
- **WHEN** a client calls `prompts/get` for `check-before-you-answer` with `question` set
- **THEN** the result is user-role text that includes the question and tells the agent to recall, inspect conflicts, cite statement ids and consult saved answers

#### Scenario: Prompt on a branch
- **WHEN** a client gets `record-what-you-learned` with `branch` set to `feature-x`
- **THEN** every tool step in the text passes `branch: "feature-x"`

#### Scenario: Merge tool not listed
- **WHEN** a client gets `work-on-a-branch` from a server without `--allow-merge`
- **THEN** the text tells the agent to preview and request a merge-back and does not mention `merge_back`

#### Scenario: Missing required argument
- **WHEN** a client calls `prompts/get` for `check-before-you-answer` without `question`
- **THEN** the request fails with JSON-RPC invalid params

### Requirement: Resources and prompts follow the server policy
Resources and prompts SHALL follow the same configuration as tools: read-only mode SHALL leave out the prompts that write, a branch in a resource URI or prompt argument SHALL be a live fork's label or UUID, a URI SHALL NOT name a file, and a resource read SHALL be bounded by the configured byte limit. No resource read, subscription or prompt SHALL write.

#### Scenario: Read-only prompts
- **WHEN** the server runs with `--read-only` and a client calls `prompts/list`
- **THEN** only `check-before-you-answer` and `review-a-merge` are listed, and both read in read-only mode

#### Scenario: Read-only resources
- **WHEN** the server runs with `--read-only` and a client reads and subscribes to an answer
- **THEN** both succeed and no transaction is committed

#### Scenario: Unknown branch in a URI
- **WHEN** a client reads `tiramemsu://branches/nope/answers/owner` and no live fork is labelled `nope`
- **THEN** the request fails with an error naming `UnknownFork` and no file is opened

#### Scenario: Path in a URI
- **WHEN** a client reads `file:///etc/passwd` or `tiramemsu://answers/../x`
- **THEN** the request fails and no file is opened

#### Scenario: Oversized answer
- **WHEN** a saved answer's JSON is larger than `--max-bytes`
- **THEN** the read fails with an error naming `ResultLimitExceeded` and the server keeps serving
