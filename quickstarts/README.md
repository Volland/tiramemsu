# Quickstart templates

Small runnable programs, one per use case. Each starts with one line, runs offline with no API key, prints a transcript, and is run by CI against the packages built from this repository, so what you copy is what was tested.

| Template | Language | Shows | Start |
|---|---|---|---|
| [assistant](assistant/) | Python, Node.js | supersede, source and confidence layers, as-of views, text recall | `uv run https://raw.githubusercontent.com/Volland/tiramemsu/v0.17.0/quickstarts/assistant/assistant.py` |
| [coding-agent](coding-agent/) | MCP | decisions with author and reason, recall, a fork per task, merge-back | `claude mcp add memory -- tiramemsu-mcp --db .tiramemsu/memory.db --text-index --allow-merge` |
| [sanctions-screening](sanctions-screening/) | Python | two clocks, stored Datalog rules, a look-back, a commit guard | `uv run https://raw.githubusercontent.com/Volland/tiramemsu/v0.17.0/quickstarts/sanctions-screening/screening.py` |
| [research-notes](research-notes/) | Node.js | provenance layers, hybrid recall, cited answers, stale checks, signed bundles | `npx degit Volland/tiramemsu/quickstarts/research-notes#v0.17.0 my-notes && cd my-notes && npm install && npm start` |

Python templates are single files with inline dependency metadata (PEP 723), so `uv run` installs `tiramemsu` and runs them. Without `uv`: `pip install "tiramemsu==0.17.*"`, then `python <file>`. Node.js templates are directories; `npx degit` copies one without the rest of the repository. The coding-agent template needs `tiramemsu-mcp` on your `PATH` (`cargo install tiramemsu-mcp --locked`).

The [demos](../demos/) are shorter scripts, one per headline behavior, each the source of a recording.

## How they are kept working

- **Transcripts.** Each template has an `expected.txt`. `quickstarts/tests/test_templates.py` runs every template in a fresh directory against the workspace packages and compares the output; a failure names the template. Transcripts hold transaction numbers and fixed dates, never wall-clock instants.
- **Quotes.** Every code block in a template README is marked with the file and region it shows, and `scripts/check-template-docs.sh` checks it still equals that region. A changed template therefore fails CI until its README is updated in the same pull request.
- **The MCP session** is replayed by `crates/tiramemsu-mcp/tests/templates.rs`.
- **Offline.** On Linux, CI runs the templates in a network namespace with no network and no model credentials.
- **Shipped features only.** `quickstarts/tests/test_shipped_features.py` fails if a template calls ELPI or leases, which the Python and Node.js packages leave out or no template needs.

## Before a release is announced

Run every template against the published packages at the version it pins:

<!-- type -->
```sh
scripts/check-templates-published.sh 0.17.0
```

It runs the Python templates with `uv run` from a clean directory and the Node.js templates after `npm install` from the registry, and compares each transcript.
