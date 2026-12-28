# Project memory

This project keeps its decisions in a tiramemsu memory, served by the `memory` MCP server (`.mcp.json`). The memory never forgets: a correction is a `supersede`, a mistake is a retraction, and the history of both stays.

- **Record a decision** when you or the user settle how something is done: `assert` it as `(v:project v:decision "<the decision>")`, then `assert` two layers on the statement it returns, `({"stmt": eid} v:author "<who>")` and `({"stmt": eid} v:reason "<why>")`.
- **Check before answering** a question about how this project works: `recall` with the question's words and `expand: 2`, so each hit comes with its author and reason. Say which statement you relied on.
- **Correct, never re-assert**: when a decision changes, `supersede` the old statement and record the new reason.
- **Work on a task in a fork**: `fork` with the task as `label`, pass `branch: "<label>"` to every write and read for that task, and call `merge_back` only when the user has reviewed the work. A merge that conflicts is recorded as a request instead of applied.
