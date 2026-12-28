# langgraph-checkpointer Specification

## Purpose

`TiramemsuSaver` is a LangGraph `BaseCheckpointSaver` that keeps thread state in the same tiramemsu file as the store, so each checkpoint is tied to a transaction and the memory can be read as it was at that step.

## Requirements

### Requirement: Package implements BaseCheckpointSaver
The package SHALL provide a `BaseCheckpointSaver` subclass implementing `get_tuple`, `list` (with `filter`, `before` and `limit`), `put`, `put_writes`, `delete_thread`, `delete_for_runs`, `copy_thread` and `prune`, and their async variants. It SHALL serialize with the saver's `serde` and SHALL be usable as the `checkpointer` of a compiled graph, including interrupts, resume and replay from an earlier `checkpoint_id`.

#### Scenario: Resume after interrupt
- **WHEN** a graph with the saver is interrupted before a node and invoked again with the same `thread_id`
- **THEN** it resumes from the saved checkpoint with the same state

#### Scenario: Replay from an earlier checkpoint
- **WHEN** `update_state` is called with the config of an earlier checkpoint and the graph is invoked from the returned config
- **THEN** a new checkpoint is saved whose parent is that earlier checkpoint, and `list` for the thread returns both branches

#### Scenario: List with filter and limit
- **WHEN** a thread has five checkpoints and `list(config, filter={"source": "loop"}, limit=2)` is called
- **THEN** at most two checkpoints with metadata source `loop` are returned, newest first

### Requirement: Checkpoints are statements in one transaction
Each `put` SHALL write the checkpoint, its metadata, its parent link and the channel values whose versions are new as statements in one transaction, and each `put_writes` SHALL write its pending writes in one transaction. Channel values SHALL be stored per thread, namespace, channel and version, so an unchanged channel is not written again.

#### Scenario: Unchanged channel
- **WHEN** two consecutive checkpoints change channel `a` and leave channel `b` at the same version
- **THEN** the second `put` writes a new value for `a` only, and `get_tuple` of either checkpoint returns both channels

#### Scenario: Pending writes survive
- **WHEN** `put_writes` stores writes for a task and the process reopens the file
- **THEN** `get_tuple` returns them in `pending_writes`, in LangGraph's write order

### Requirement: A checkpoint reads the store as it was
The saver SHALL record the transaction of each checkpoint, and `saver.store_view(config)`, given a store on the same file, SHALL return a read-only store as of that transaction. The documentation SHALL state that this holds only when the store and saver share one file.

#### Scenario: Memory at a past step
- **WHEN** a node puts a store item after checkpoint C1 is saved and before C2
- **THEN** `store_view` of C1 does not return the item and `store_view` of C2 does

#### Scenario: Different files
- **WHEN** the store and saver were opened on different files
- **THEN** `store_view` raises `ValueError` naming both files

### Requirement: Thread deletion retracts
`delete_thread`, `delete_for_runs` and `prune` SHALL retract the selected checkpoints, channel values and writes, recording `sys:reason` (`"langgraph delete_thread"`, `"langgraph delete_for_runs"`, `"langgraph prune"`). Retracted checkpoints SHALL not be returned by `get_tuple` or `list` and SHALL remain in history. `prune` with `keep_latest` SHALL keep, per namespace, the latest checkpoint and every ancestor and write needed to rebuild its delta channels.

#### Scenario: Deleted thread
- **WHEN** `delete_thread("t1")` runs
- **THEN** `list` for `t1` returns nothing, and a SPARQL query on the history view finds its checkpoints retracted with reason `"langgraph delete_thread"`

#### Scenario: Prune keeps what the latest needs
- **WHEN** a thread with a delta channel is pruned with `keep_latest`
- **THEN** `get_tuple` of its latest checkpoint returns the same state as before the prune

### Requirement: Copying a thread copies its checkpoint tree
`copy_thread(source, target)` SHALL write, in one transaction, the target thread's copy of every live checkpoint of the source with its parent links, metadata, channel values and writes, so the target lists the same checkpoint ids in the same tree.

#### Scenario: Copy then diverge
- **WHEN** thread `t1` is copied to `t2` and `t2` continues with one more step
- **THEN** `list` for `t1` is unchanged and `list` for `t2` has the copied checkpoints plus the new one
