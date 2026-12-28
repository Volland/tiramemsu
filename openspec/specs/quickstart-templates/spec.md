# quickstart-templates Specification

## Purpose

Runnable starter programs for the main use cases of tiramemsu, each tested in CI against the packages built from the workspace, so a new user reaches a first recall in under five minutes and the templates, their READMEs and the code cannot drift apart.

## Requirements

### Requirement: Four use-case templates
The repository SHALL ship four templates under `quickstarts/`: `assistant` (Python and Node.js), `coding-agent` (MCP), `sanctions-screening` (Python) and `research-notes` (Node.js). Each SHALL have a README that names the use case, the features it shows, how to start it and what it prints, and each SHALL end its run by printing at least one recall or query result.

#### Scenario: Assistant correction and rewind
- **WHEN** the `assistant` template runs
- **THEN** it records a fact with a source and a confidence layer, corrects it with supersede, prints the current answer and the answer from an as-of view before the correction, and prints a text-recall hit that names its statement id

#### Scenario: Assistant in both languages
- **WHEN** the Python and the Node.js `assistant` programs run on fresh files
- **THEN** both print the same transcript

#### Scenario: Coding-agent memory over MCP
- **WHEN** the `coding-agent` seed session is replayed against `tiramemsu-mcp` started with the template's `.mcp.json` arguments
- **THEN** a decision recorded with its author and reason is returned by recall, a fork made for a task holds a change that the parent does not see, and after `merge_back` the parent returns it with `tm:mergedFrom` provenance

#### Scenario: Sanctions screening with both clocks
- **WHEN** the `sanctions-screening` template runs
- **THEN** a payment released before a listing was recorded is cleared in the as-of view of its release, flagged by the look-back once the listing is recorded with a valid time before the payment, and a second payment to the listed party is refused at commit by a stored Datalog constraint, leaving no trace

#### Scenario: Research notes cite and go stale
- **WHEN** the `research-notes` template runs
- **THEN** hybrid recall returns notes with their source and page layers, the printed answer cites statement ids, retracting a note that a saved answer cites makes the next check report that answer stale, and a signed bundle of the note set verifies

### Requirement: Templates use only shipped features
A template SHALL call only operations that the package it uses exposes in the release it pins. It SHALL NOT use ELPI from Python or Node.js, leases before the bindings expose them, or any operation behind a feature that the published package leaves out.

#### Scenario: Pinned release exposes every call
- **WHEN** a template is run against the package version its dependency metadata pins
- **THEN** no call fails with an unknown-operation or feature-disabled error

#### Scenario: Lease use waits for the bindings
- **WHEN** the Python and Node.js packages do not expose lease operations
- **THEN** no template calls them

### Requirement: Templates run offline without keys
A template SHALL complete its run with no network access after its dependencies are installed and with no API key. A template that uses vector recall SHALL compute embeddings with a deterministic function shipped in the template, and its README SHALL show where to replace that function with a real model.

#### Scenario: No network during the run
- **WHEN** a template runs after its dependencies are installed, with outbound network access blocked and no model credentials in the environment
- **THEN** it completes and prints its expected transcript

#### Scenario: Embeddings are deterministic
- **WHEN** the `research-notes` template runs twice on fresh files
- **THEN** both runs print the same recall ranking

### Requirement: One-line start
Each Python template SHALL be one file with inline dependency metadata that `uv run` accepts from a URL. Each Node.js template SHALL be a directory that starts with `npm install` and `npm start` after it is copied. The `coding-agent` template SHALL start with one `claude mcp add` line or the checked-in `.mcp.json`. Each README SHALL put this line first.

#### Scenario: Python template from a URL
- **WHEN** `uv run <raw URL of quickstarts/assistant/assistant.py>` is run in an empty directory on a machine with `uv`
- **THEN** it installs the pinned `tiramemsu` package, writes its database file in the current directory and prints its transcript

#### Scenario: Node.js template after copy
- **WHEN** `quickstarts/research-notes` is copied to an empty directory and `npm install && npm start` runs there
- **THEN** it prints its transcript

### Requirement: Templates run in CI against workspace packages
The `ci` workflow SHALL run every template on Linux and macOS for every push and pull request against the Python and Node.js packages built from the workspace, not the published ones, and SHALL compare each run's output with the template's checked-in transcript. A transcript SHALL contain no wall-clock instants. The `coding-agent` seed session SHALL be replayed by a Rust test through the MCP server.

#### Scenario: A binding change breaks a template
- **WHEN** a change to the bridge or a binding changes a template's output or makes a call fail
- **THEN** the `ci` workflow fails and names the template

#### Scenario: Transcript is stable across runs
- **WHEN** a template runs twice on fresh files at different times
- **THEN** both outputs equal the checked-in transcript

#### Scenario: Seed session replayed
- **WHEN** `cargo test -p tiramemsu-mcp` runs
- **THEN** each request of `quickstarts/coding-agent/session.jsonl` is sent to the server and each response matches the recorded one, ignoring wall-clock instants

### Requirement: Documentation quotes the tested files
Every code block and output block in a template README, and every template snippet in `README.md` and `site/index.html`, SHALL be marked with the file it is taken from and SHALL equal the marked lines of that file. A check in CI SHALL fail when one differs.

#### Scenario: Edited template without README
- **WHEN** a template's source or transcript changes and its README still quotes the old lines
- **THEN** the documentation check fails and names the README and the block

#### Scenario: Unmarked block
- **WHEN** a template README has a code block with no source marker
- **THEN** the documentation check fails, unless the block is marked as a shell command to type
