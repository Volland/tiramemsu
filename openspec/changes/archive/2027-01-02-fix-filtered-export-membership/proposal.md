## Why

Merging a filtered export into a fresh peer (Credenza `m0-tiramemsu-contract`) showed two gaps in `add-filtered-export`: the `sys:inGraph` membership rows were filtered out, so the receiver held the statements but not their graph, and a statement retracted inside the range was no longer a live member, so its retraction never traveled.

## What Changes

- The membership rows that place an exported statement in a named graph travel with it.
- A statement retracted together with its membership (a cascade) still belongs to the graph for the range; one whose membership was retracted on its own has left the graph and does not.

## Impact

`tm-core::merge::export_changes`, spec `memory-merge` (`Filtered export by graph`).
