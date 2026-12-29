# Demos

Short scripts that show one behavior each, in under ten seconds, one numbered step per line. Each is the source of a 60 to 90 second recording, made by its `demo.tape` with [VHS](https://github.com/charmbracelet/vhs). Run one with the Python package installed (`pip install "tiramemsu==0.17.*"`):

<!-- type -->
```sh
python demos/rewind/demo.py
```

| Demo | Shows |
|---|---|
| [rewind](rewind/) | a corrected fact and its embedding; recall as of before the correction finds the old fact with its old vector score |
| [branch-and-review](branch-and-review/) | a sub-agent's fork and the parent change one fact; preview with conflict and digest, merge request, approval, merge, undo |
| [provable-erasure](provable-erasure/) | `erase_subject`: sealed values read `sys:Erased`, embeddings and text hits are gone, bundles withhold, the file holds no plaintext |
| [stale-answer](stale-answer/) | a saved answer reports itself stale when its evidence is superseded, and a refresh gives the new answer |

Planned:

<!-- @tg: implements:: [[openspec:hero-demos#Poisoned-memory demo waits for taint trace]] -->
- **poisoned-memory**: trace everything one bad source contributed and roll it back in one transaction. It waits for the 0.17 taint-trace change, which adds the trace by source; until that change is released there is no script for it.

## Recordings

`scripts/record-demos.sh` renders every `demo.tape` to `site/assets/demos/<name>.mp4`. It needs `vhs` and the Python package; the `record-demos` workflow runs it on a clean runner and uploads the files. CI checks each tape with `vhs validate` and that the command it types names a file in its directory, but does not render on every push.

Each demo's transcript is in its `expected.txt`, checked by CI like the templates'. Here is the rewind demo's:

<!-- from: demos/rewind/expected.txt -->
```text
1 remember: statement 4 'Ada works from the Lisbon office on the river', embedded, tx 1
2 correct: statement 4 superseded by 5 'Ada works from the Porto office by the bridge', embedded, tx 2
3 vector recall as of tx 1: statement 4 'Ada works from the Lisbon office on the river', similarity 0.684
3 vector recall now: statement 5 'Ada works from the Porto office by the bridge', similarity 0.456
4 hybrid recall as of tx 1: statements [4]
4 hybrid recall now: statements [5]
```
