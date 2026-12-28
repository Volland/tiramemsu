---
name: merge-memory
description: Merge the memory fork of a merged git branch back into the main tiramemsu memory, through the server's review gate. Use when the session context reports a fork whose branch was merged, or when the user asks to merge branch memory.
disable-model-invocation: true
---

<!-- @tg: implements:: [[openspec:claude-code-plugin#Merge-back follows the branch]] {confidence: partial} -->

# Merge branch memory back

Memory forks are merged back only through the `memory` server, under the merge policy the user configured. You never merge any other way, and you never discard a fork. Tools are `mcp__plugin_tiramemsu_memory__<tool>`.

The fork to merge is the label named in the session context or by the user (`$ARGUMENTS` if given). Below it is `<label>`.

1. **Preview.** Call `preview_merge_back` with `branch: "<label>"`. Report to the user: `insertedTotal`, `retractedTotal`, `conflictsTotal`, `cascadedTotal`, `layersLostTotal`, every entry of `reviewReasons`, and the `digest`.
2. **Apply only through the gated tool.** If the `merge_back` tool is listed (the user enabled merge-back), and the preview has `clean: true` and no `reviewReasons`, call `merge_back` with `branch: "<label>"`. If its result has `applied: true`, report `mergeT` (the merge transaction) and `tag` (the tag set before merging) and stop.
3. **Otherwise request it.** If `merge_back` returned `needsReview: true`, the server has already recorded a merge request: do not record a second one; call `merge_requests` and report it. If `merge_back` is not listed, the preview is not clean, or it has review reasons (so you did not call `merge_back`), call `request_merge_back` with `branch: "<label>"` and `note: "git branch <git branch> merged at <merge commit sha>"` (find the sha with `git log --merges -1 --format=%H <default branch>` or `git rev-parse <default branch>`).
4. **Hand the apply to a person.** Call `forks` to find the fork's `uuid`. The fork file is `<fork dir>/<label>-<first 8 characters of uuid>.tm` and the memory is `<memory dir>/memory.tm`, both named in the session context. Print, for the user to run after reviewing:

   ```sh
   tm merge-back <memory dir>/memory.tm <fork dir>/<label>-<uuid8>.tm --expect <digest>
   ```

   `--expect` makes the apply refuse anything other than what was previewed. For a fork that has expired, add `--allow-expired`.

Never pass a merge policy, a preference or a digest to `merge_back`; the server's configuration decides.
