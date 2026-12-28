# Design: quick-start templates and hero demos

## Context

See proposal.md for why. What exists today:

- One Rust example per topic in `crates/tiramemsu/examples/` (`quickstart.rs`, `time_travel.rs`, `write_gate.rs`, ...), compiled by `cargo clippy --all-targets`. The home-page Python and Node.js tabs were run once by hand against the built packages ([[architecture#Project Website]]).
- The binding tests run the time-travel article's story against a real file (`bindings/python/tests/test_tiramemsu.py`, `bindings/node/test/tiramemsu.test.ts`), and `crates/tiramemsu/tests/elpi_sanctions.rs` pins every claim of the sanctions article ([[bindings#Test Strategy]], [[architecture#Sanctions Audit Article]]).
- The Python and Node.js packages are built with features `n3`, `datalog` and `signing` (`bindings/python/Cargo.toml`, `bindings/node/Cargo.toml`). They expose saved answers, hybrid recall, checkpoints, forks and merge-back, `erase_subject` and `seal_key_status`, Datalog `store_program`/`enforce`/`check`, and `sign_bundle`/`verify_bundle`. They leave out ELPI (it links the native libleanelpi) and leases (Rust only, `add-volatile-leases`).
- `tiramemsu-mcp` is installed with `cargo install tiramemsu-mcp` (`crates/tiramemsu-mcp/README.md`); it has `fork`, `forks` and `merge_back` (behind `--allow-merge`) in `src/branches.rs`, and `tests/server.rs` already drives the server in-process with `rpc_call`.
- CI has a `python` job (`maturin develop`, `pytest`, `mypy --strict`) and a `node` job (`npm run build:native`, `npm run build`, `npm test`) on Linux and macOS (`.github/workflows/ci.yml`).

## Goals / Non-Goals

**Goals:**
- A template per use case that a user can start with one line and read in ten minutes.
- No template or demo can change behavior or output without CI noticing.
- A recording can be made again from the repository alone.

**Non-Goals:**
- A scaffolding tool or generator.
- Framework integrations; the templates call the packages directly.
- Measuring time to first recall in CI (see open questions).

## Decisions

Every decision below is proposed and awaits the owner's agreement.

### Layout: `quickstarts/<name>/` and `demos/<name>/` at the root

Status: proposed.

Each template directory holds a `README.md`, the program, and `expected.txt` (the transcript). Node.js templates add a `package.json` with a `start` script. Each demo directory holds the script, `expected.txt` and `demo.tape` (the recorder script). `quickstarts/README.md` and `demos/README.md` list them.

- motivated_by:: [[bindings#Test Strategy]] {weight: primary, note: "templates are tested where they live, against the workspace"}

Rejected: an `examples/` folder inside each binding (bindings hold build outputs such as `*.node`, `dist/` and `.venv`, and a user copies a template, not a package); a separate templates repository (CI could not test it against the packages built from the same commit, which is the point of the change); Rust templates in `crates/tiramemsu/examples/` (building the crate takes longer than five minutes on a cold machine, and those examples already exist).

### Language per template

Status: proposed.

| Template | Language | Reason |
|---|---|---|
| `assistant` | Python and Node.js | The front door; matches the home-page quick-start tabs, which show both |
| `coding-agent` | MCP configuration | Coding agents talk MCP; no program is needed |
| `sanctions-screening` | Python | Compliance and data teams work in Python; Datalog is in the package |
| `research-notes` | Node.js | The TypeScript agent stack; `sign_bundle` is in the package |

Rejected: every template in both languages (two programs and two transcripts per template, while the JSON bridge already makes both packages behave the same, so the second copy adds little coverage).

### The sanctions template uses Datalog, not ELPI

Status: proposed.

The template states the screening rule as a stored Datalog program over valid time, enforces a `constraint ... error :- ...` rule at commit, and runs the look-back as a Datalog query in an as-of view. It keeps the article's cast and dates so a reader recognizes the story, and its README says which article sections it covers (decision record, two clocks, look-back, guard) and which need ELPI (what-if with `=>`, rule properties with `pi`, the policy change replayed against both rule versions).

- motivated_by:: [[architecture#Sanctions Audit Article]] {note: "same story, runnable from a package"}
- motivated_by:: [[elpi]] {note: "ELPI links libleanelpi, which Node and Python leave out"}

Rejected: a Rust template with ELPI (needs the lean-elpi release library through `LEANELPI_DIST` and a cargo build, which breaks the five-minute target); waiting for ELPI in the packages (no change plans it).

### One-line start: `uv run` for Python, `npx degit` for Node.js

Status: proposed.

A Python template is one file with PEP 723 inline metadata (`# /// script`, `dependencies = ["tiramemsu==0.16.*"]`), so `uv run https://raw.githubusercontent.com/Volland/tiramemsu/v0.16.0/quickstarts/assistant/assistant.py` installs and runs it. A Node.js template is copied with `npx degit Volland/tiramemsu/quickstarts/research-notes#v0.16.0 my-notes`, then `npm install && npm start`. The `coding-agent` README starts with the `claude mcp add` line from `crates/tiramemsu-mcp/README.md`. READMEs link the release tag, not `main`, so the code a user fetches matches the version it pins.

Rejected: `uvx` (it runs a package's console script, so each template would have to be a published package); a `create-tiramemsu` npm package (another package to version and publish; it can come later and wrap the same directories); `git clone` plus `pip install` (more steps, and the whole repository with its build outputs).

### CI runs templates against the workspace packages

Status: proposed.

A `templates` job on Linux and macOS builds both packages as the `python` and `node` jobs do, then runs each Python template and demo with `python <file>` inside the venv where `maturin develop` installed the workspace package (plain `python` ignores the inline metadata), and each Node.js template after pointing `@tiramemsu/node` at `bindings/node` with an npm override. It diffs each run's output with `expected.txt`. The `coding-agent` session is replayed by `crates/tiramemsu-mcp/tests/templates.rs`, which feeds `quickstarts/coding-agent/session.jsonl` through the in-process server the way `tests/server.rs` does; each recorded response is a partial JSON object, and every key it has must match, so instants and other unstable fields are left out of the file instead of masked.

- motivated_by:: [[bindings#Test Strategy]] {weight: primary}

Rejected: testing against the published packages on every push (a fix in the workspace would fail CI until it is released, and a regression would show only after release); masking instants with regular expressions (it hides real changes; templates print transaction numbers and fixed valid dates instead).

### Transcripts hold no wall-clock instants

Status: proposed.

Templates and demos print transaction numbers, eids, values and fixed valid dates, never the transaction instant. As-of views are taken by transaction number or tag. A changed eid or rank fails CI, and the fix is to update `expected.txt` and the README in the same pull request.

Rejected: printing instants and normalizing them in the test (see above).

### Offline embeddings by feature hashing

Status: proposed.

A template that uses vector recall ships a function of about twenty lines that hashes lowercased word tokens with FNV-1a into a 64-dimension vector and normalizes it. It needs no network, no key and no model download, and two runs give the same ranking. The README shows the one function to replace with a real model and says that a different model is a new embedding index.

- motivated_by:: [[query#Vector Recall#Embeddings And Models]] {weight: primary, note: "the store never calls a model"}

Rejected: an API model (needs a key and the network, and its vectors change between model versions, so the transcript could not be checked); a bundled local model such as fastembed or transformers.js (a download of tens of megabytes, which breaks the offline run and the five-minute target).

### README blocks are quoted from named regions

Status: proposed.

Source files mark regions with comments (`# region: correct` ... `# endregion`, `// region: recall` ... `// endregion`). A README block is preceded by `<!-- from: quickstarts/assistant/assistant.py#correct -->` or `<!-- from: quickstarts/assistant/expected.txt -->`, and `scripts/check-template-docs.sh` checks that the block equals the region. Shell lines the user types are marked `<!-- type -->`. The same markers apply to template snippets in `README.md` and `site/index.html`.

- motivated_by:: [[architecture#Project Website]] {note: "the site has no build step, so quotes are checked, not generated"}

Rejected: line ranges (they drift with every edit); generating READMEs and site snippets from the sources (adds a build step the site does not have).

### Coding-agent template: plain MCP, a fork per task

Status: proposed.

The template is `.mcp.json` (`tiramemsu-mcp --db .tiramemsu/memory.db --text-index --allow-merge`), a `CLAUDE.md` snippet (record decisions with `assert` and a reason; check with `recall` before answering about the project; work on a task in a `fork` and `merge_back` when it is reviewed), `session.jsonl` and a README. It uses tools that exist in `crates/tiramemsu-mcp/src/tools.rs` and `branches.rs` only. Memory per git worktree, merged when the branch merges, belongs to the Claude Code plugin item of 0.16 and is not built here.

Rejected: shipping the plugin's worktree behavior in the template (it needs hooks and git integration that the plugin change will design).

### Hero demos in Python; recordings with VHS

Status: proposed.

The four demos are Python scripts, one numbered step per printed line. Each has a VHS `demo.tape` that types `python demo.py` in a fixed terminal size and theme and writes `site/assets/demos/<name>.mp4`. `scripts/record-demos.sh` renders all of them; a `workflow_dispatch` job can run it on a clean runner. CI runs `vhs validate` on each tape but does not render. The site embeds the files with a plain `<video>` element, which loads nothing external.

- motivated_by:: [[architecture#Project Website]] {note: "no scripts, no external loads; datenschutz.html stays true"}

Rejected: asciinema (records a live session, so timing and typing vary between takes, and playing a cast on the site needs a script); screen capture by hand (not reproducible); rendering in every CI run (slow, and a binary diff per push).

### Poisoned memory is deferred, not approximated

Status: proposed.

`demos/README.md` lists `poisoned-memory` as planned and names the 0.17 taint-trace change.

Rejected: a partial demo with `dependents` and `revert_to` (it undoes a time range, not one source's contributions; the recording would show behavior the 0.17 feature replaces, and the strategy's demo text promises a trace by source).

### No leases in this change

Status: proposed.

No template needs a lease. A team-of-agents template with task claims can follow once the lease surfaces change exposes `claim_lease`, `release_lease` and `leases` in the bindings and MCP.

## Constraints

- [[constraints#Never Forget]] constrains every template and demo: corrections are `supersede`, removals are retractions, erasure is key destruction; no template shows a delete.
  - constrains:: [[openspec:quickstart-templates#Four use-case templates]] {strength: must}
  - constrains:: [[openspec:hero-demos#Demo scripts]] {strength: must}
- Embeddings come from the application ([[query#Vector Recall#Embeddings And Models]]); binds [[openspec:quickstart-templates#Templates run offline without keys]].
- The published packages leave out ELPI and leases (`bindings/*/Cargo.toml`, `README.md`); binds [[openspec:quickstart-templates#Templates use only shipped features]].
- The site has no build step, no scripts and no external loads ([[architecture#Project Website]]); binds [[openspec:quickstart-templates#Documentation quotes the tested files]] and [[openspec:hero-demos#Reproducible recordings]].

## Risks / Trade-offs

- [The coding-agent template misses five minutes: `cargo install tiramemsu-mcp` compiles the server] → The README says so and gives the time; a prebuilt binary is an open question below.
- [`uv run <url>` needs a recent `uv`] → The README also gives `curl -O` followed by `uv run assistant.py`, and `pip install tiramemsu` followed by `python assistant.py`.
- [A README links a tag whose template uses a feature the pinned package lacks] → The release checklist runs the templates against the published packages before the tag is announced; see open questions.
- [The sanctions template and the article tell slightly different stories (Datalog against ELPI)] → The template README maps each step to the article section and names what it leaves out.
- [Transcripts fail on harmless output changes, such as eid numbering after an engine change] → Intended; the same pull request updates `expected.txt` and the README, and the doc check keeps them together.
- [Recordings in `site/assets/` grow the repository] → MP4 at 1200×700 for 60–90 s is a few hundred kilobytes each; GIF is not used.

## Migration Plan

Additive. No format, API or package changes. Rollback is removing the directories and the CI job.

## Open questions

1. Should `assistant` ship in both Python and Node.js, or Python only with Node.js left to the home-page tab?
2. Node.js start: `npx degit` now, or a `create-tiramemsu` package from the start?
3. Pinning: `tiramemsu==0.16.*` at a release tag, or `>=0.15` so a template keeps working across releases?
4. How should `tiramemsu-mcp` reach a user in under five minutes: prebuilt binaries on GitHub releases, an npm package that wraps them (`npx @tiramemsu/mcp`), or a Python wheel runnable with `uvx`? This may belong to the 0.15 registry item.
5. Should a scheduled job run the templates against the published packages after each release, or is a release-checklist step enough?
6. `research-notes` has no demand evidence in the strategy, while legal research does and uses the same features (saved answers, citations by statement id). Rename and reframe it as `legal-research`?
7. Should `provable-erasure` use `tm erase` and a `grep` of the file in the terminal, which reads better on a recording, instead of a Python byte scan?
8. Where do rendered recordings live: `site/assets/demos/` in the repository, or release assets linked from the site?
9. How is time to first recall measured and published: by hand on macOS and Linux at each release, or by a timed CI job on a clean runner?
