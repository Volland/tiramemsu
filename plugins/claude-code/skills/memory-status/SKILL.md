---
name: memory-status
description: Show the state of the project's tiramemsu memory: where it lives, which fork this branch uses, all forks with their branches and expiry, and pending merge requests. Use when the user asks about memory status or forks.
disable-model-invocation: true
---

# Memory status

Read-only. Tools are `mcp__plugin_tiramemsu_memory__<tool>`.

1. From the session context: the memory file, the fork directory, the current git branch and its label, and whether calls are routed to a fork.
2. `forks`: list every fork with `label`, `state` and `expires` (milliseconds since the epoch; give the date). Warn about forks that expire within 7 days: an expired fork can no longer be written, and can be merged only with `tm merge-back --allow-expired` until its file is deleted.
3. For each fork, say whether a local git branch with that label still exists (`git branch --list`), so the user can merge back or discard the forks of merged and deleted branches.
4. `merge_requests`: pending requests with their note and digest.
5. If `forks` shows the fork limit is close, say so: a new `fork` beyond it fails with `ForkLimit`.

Suggest the `merge-memory` skill for merged branches; never discard a fork yourself.
