---
type: Decision
openspec: [quickstart-templates, hero-demos]
---
# Quick-Start Templates And Demos

Decisions Q1–Q16 of the OpenSpec change `add-quickstart-templates` (2026-12-27): four runnable templates in `quickstarts/` and four hero demos in `demos/`, each checked in CI against the workspace packages.

The owner settled the design's open questions on 2026-12-27: `assistant` ships in Python and Node.js, Node.js templates start with `npx degit`, `tiramemsu-mcp` is installed with `cargo install` and the README states the time, and the notes template stays `research-notes`. The other open questions took the design's defaults: the pin is `tiramemsu==0.16.*`, a release-checklist step runs the templates against the published packages, erasure is shown by a Python byte scan, recordings live in `site/assets/demos/`, and time to first recall is measured by hand. Q13–Q16 were decided while implementing.

## Layout In Quickstarts And Demos

Q1: each template is a directory under `quickstarts/` with a README, its program and `expected.txt`; each demo is `demos/<name>/` with `demo.py`, `expected.txt` and `demo.tape`.

- motivated_by:: [[bindings#Test Strategy]] {weight: primary, note: "templates are tested where they live, against the workspace"}
- introduced_by:: [[changes#Add Quickstart Templates]] {date: 2026-12-27}

`quickstarts/README.md` and `demos/README.md` list them, and a test checks that every directory is listed. Rejected: an `examples/` folder inside each binding (build outputs live there, and a user copies a template, not a package); a separate repository (CI could not test it against the same commit); Rust templates (a cold crate build breaks the five-minute target).

## Quickstarts Not Templates

Q13: the directory is `quickstarts/`, not the `templates/` the design named, because the repository already tracks `Templates/` (tg's starting notes) and macOS and Windows treat the two names as one folder.

- introduced_by:: [[changes#Add Quickstart Templates]] {date: 2026-12-27}

The owner chose the name on 2026-12-27; the OpenSpec change was updated to match. The capability keeps its name, `quickstart-templates`.

## Language Per Template

Q2: `assistant` in Python and Node.js, `coding-agent` as MCP configuration, `sanctions-screening` in Python, `research-notes` in Node.js.

- introduced_by:: [[changes#Add Quickstart Templates]] {date: 2026-12-27}

The assistant matches the home-page tabs; both programs print one transcript, which a test compares. Rejected: every template in both languages (the JSON bridge already makes the packages behave alike, so a second copy adds little coverage).

## Datalog For Sanctions

Q3: the sanctions template states the screening policy as a stored Datalog program and the guard as an enforced `error` constraint, keeping the article's cast and dates; its README maps each step to the article and names the ELPI-only sections.

- motivated_by:: [[architecture#Long-Read Article#Sanctions Audit Article]] {note: "same story, runnable from a package"}
- motivated_by:: [[elpi]] {note: "ELPI links libleanelpi, which Node and Python leave out"}
- introduced_by:: [[changes#Add Quickstart Templates]] {date: 2026-12-27}

Rejected: a Rust template with ELPI (needs the lean-elpi library and a cargo build), and waiting for ELPI in the packages (no change plans it).

## The Guard Compares Record Times

Q14: the template's guard refuses a payment recorded after its payee was known to be blocked (`added`, `tx_instant`), and follows ownership two hops with non-recursive relations.

- motivated_by:: [[datalog]] {weight: primary, note: "an enforced error constraint may not read a recursive relation"}
- introduced_by:: [[changes#Add Quickstart Templates]] {date: 2026-12-27}

A guard over valid time alone would refuse the sanctions feed's own write, which turns an earlier payment into a violation, and enforcing it after the listing would be refused because live data violates it. Transaction instants are strictly increasing ([[time-model]]), so comparing them orders the two writes. Comparing transaction terms directly is false, as a comparison of the wrong kind of value is.

## One-Line Start

Q4: a Python template is one file with PEP 723 metadata run by `uv run <url>`; a Node.js template is copied with `npx degit` and started with `npm install && npm start`; the coding-agent README starts with `claude mcp add`.

- introduced_by:: [[changes#Add Quickstart Templates]] {date: 2026-12-27}

READMEs link the release tag (`v0.17.0` since 0.17.0) so the fetched code matches its pin. The first recall of `uv run` on the assistant took 2.9 s from an empty cache on an Apple M2 Max (0.15.1 wheel); `cargo install tiramemsu-mcp` took 47 s there, 356 CPU-seconds. Rejected: `uvx` (needs a published console script), a `create-tiramemsu` package, `git clone` plus `pip install`.

## CI Against The Workspace

Q5: the `templates` CI job builds both packages, runs `quickstarts/tests` (each template and demo in a fresh directory, compared with `expected.txt`), the doc check and the tape check; on Linux the template tests run again under `unshare -rn`.

- motivated_by:: [[bindings#Test Strategy]] {weight: primary}
- introduced_by:: [[changes#Add Quickstart Templates]] {date: 2026-12-27}

Node.js templates run with their dependency rewritten to `file:bindings/node` and `npm install --offline`. Python runs strip model credentials and refuse sockets through a `sitecustomize`. The coding-agent seed session is replayed by `cargo test` ([[crates/tiramemsu-mcp/tests/templates.rs#coding_agent_seed_session_replays]]). `scripts/check-templates-published.sh` runs the templates against the published packages before a release is announced. Rejected: testing only against published packages.

## Transcripts Hold No Instants

Q6: templates and demos print transaction numbers, eids, values and fixed valid dates, never a transaction instant, and take as-of views by transaction number.

- introduced_by:: [[changes#Add Quickstart Templates]] {date: 2026-12-27}

A changed eid or rank fails CI, and the fix updates `expected.txt` and the README together. The seed session records partial responses and leaves out instants, UUIDs, scores and digests. Rejected: masking instants with regular expressions.

## Offline Embeddings By Feature Hashing

Q7: a template that recalls by vector ships a function that hashes lowercased words with FNV-1a into 64 dimensions and normalizes; its README shows where to put a real model.

- motivated_by:: [[query#Vector Recall#Embeddings And Models]] {weight: primary, note: "the store never calls a model"}
- introduced_by:: [[changes#Add Quickstart Templates]] {date: 2026-12-27}

The rewind demo uses the same function in Python. Rejected: an API model (a key and the network, vectors that change between versions) and a bundled local model (a download of tens of megabytes).

## Quoted Regions

Q8: source files mark regions with `# region: name` and `endregion`; a README block after `<!-- from: path#region -->` must equal it, as `scripts/check-template-docs.sh` checks in each template README, `README.md`, the home page and quick start.

- motivated_by:: [[architecture#Project Website]] {note: "the site has no build step, so quotes are checked, not generated"}
- introduced_by:: [[changes#Add Quickstart Templates]] {date: 2026-12-27}

Commands the reader types are marked `<!-- type -->`. In a template README an unmarked block fails; in `README.md` and the site only marked blocks are compared, the site's as text with tags stripped. Rejected: line ranges and generated READMEs.

## Coding-Agent Scope

Q9: the coding-agent template is `.mcp.json`, a `CLAUDE.md` snippet, `session.jsonl` and a README, using tools the server already has; memory per git branch stays with the Claude Code plugin ([[plugins]]).

- introduced_by:: [[changes#Add Quickstart Templates]] {date: 2026-12-27}

Rejected: the plugin's worktree behavior in the template.

## Author And Reason As Layers Over MCP

Q15: the MCP `assert` tool takes no transaction metadata, so the template records a decision's author and reason as `v:author` and `v:reason` layers on the decision statement, which `recall` with `expand` returns with the hit.

- introduced_by:: [[changes#Add Quickstart Templates]] {date: 2026-12-27}

The change was not to touch the server. A later server change could add `sys:author` and `sys:reason` arguments to the write tools.

## A Cited Answer Is A Derived Belief

Q16: `research-notes` stores its answer with `derive` from the notes it cites, so retracting a cited note retracts the answer, and the answer's bundle carries its evidence, which is how the note set is shared signed.

- motivated_by:: [[constraints#Grounded Memory]] {weight: primary}
- introduced_by:: [[changes#Add Quickstart Templates]] {date: 2026-12-27}

A bundle holds one root with its layers and evidence, so a belief's bundle is the natural unit for "the answer and what it rests on".

## VHS Recordings

Q10: each demo has a VHS `demo.tape` that types `python demo.py`; `scripts/record-demos.sh` runs each in a fresh directory with a pacing function and writes `site/assets/demos/<name>.mp4`.

- motivated_by:: [[architecture#Project Website]] {note: "no scripts, no external loads; datenschutz.html stays true"}
- introduced_by:: [[changes#Add Quickstart Templates]] {date: 2026-12-27}

The pace spreads about 70 seconds over the transcript's lines, at least 5 seconds a line, so each recording lands near the 60 to 90 seconds the strategy asks for. CI runs `scripts/check-demo-tapes.sh` (`vhs validate`, and the typed file exists) but does not render; the `record-demos` workflow renders on demand. `site/articles/demos.html` plays them with plain `<video>`. Rejected: asciinema, hand capture, rendering in every CI run.

## Poisoned Memory Deferred

Q11: `demos/README.md` lists `poisoned-memory` as planned and names the 0.17 taint-trace change; no partial demo ships.

- introduced_by:: [[changes#Add Quickstart Templates]] {date: 2026-12-27}

Rejected: a demo built on `dependents` and `revert_to`, which undoes a time range rather than one source's contributions.

## No Leases In Templates

Q12: no template uses a lease, and a test fails on any ELPI or lease call in a template or demo.

- introduced_by:: [[changes#Add Quickstart Templates]] {date: 2026-12-27}

The packages expose leases since 0.15, so the reason is no longer availability: no template needs one. A team-of-agents template with task claims can follow.
