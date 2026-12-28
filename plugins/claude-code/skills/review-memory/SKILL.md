---
name: review-memory
description: Review what an agent recorded in a branch's memory fork before it is merged back. Use when the user asks to review branch memory or a merge request.
disable-model-invocation: true
---

# Review branch memory

Read-only: this skill writes nothing. Tools are `mcp__plugin_tiramemsu_memory__<tool>`. The fork is `$ARGUMENTS` if given, else the current branch's label from the session context; below it is `<label>`.

1. `preview_merge_back` with `branch: "<label>"`: list what merging would insert and retract, the conflicts, cascades, lost layers and every review reason, and give the `digest`.
2. `merge_requests`: say whether a merge-back of this fork was requested, when, and with which note and digest. A request whose digest differs from the preview's is stale.
3. `conflicts` with `branch: "<label>"` for each subject the preview touches: show disagreeing values and their sources.
4. `query` with `branch: "<label>"` and `provenance: true` for anything that needs a closer look, citing eids.

End with a verdict: safe to merge, merge after the listed fixes, or do not merge, with the reasons. In reviewer mode (read-only server) this is all the plugin can do; a person applies with `tm merge-back ... --expect <digest>`.
