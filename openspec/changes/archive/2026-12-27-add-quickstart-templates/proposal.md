# Quick-start templates and hero demos

## Why

A new user has the README quick start (`crates/tiramemsu/examples/quickstart.rs`), the home-page tabs and the binding READMEs, and none of them is a working application for a use case. The site lists six use cases (`site/index.html#usecases`) and the sanctions long read (`article/sanctions-audit/`), but a reader who wants to try one has to assemble it from the API reference. The 0.16 roadmap item "Quick-start templates" (`docs/feature-roadmap.md` on the `product-strategy` branch) sets the target: time to first recall under five minutes. The product strategy also asks for five hero demos, each a 60 to 90 second recording and a runnable script.

Examples drift. The bindings already guard against this by running the time-travel article's story in each package ([[bindings#Test Strategy]]), and the sanctions article by one Rust test per section (`crates/tiramemsu/tests/elpi_sanctions.rs`). Templates and demos need the same guard, or the first thing a new user runs is the first thing that is broken.

## What Changes

- **Four templates** under `quickstarts/`, each a small runnable program with a README, using only features on this branch:
  - `assistant` (Python and Node.js): a correctable assistant. Remember a fact with source and confidence, correct it with `supersede`, answer "what did you think last month?" from an as-of view, recall by words.
  - `coding-agent` (MCP, no language): project memory for Claude Code or any MCP client. A `.mcp.json`, a `CLAUDE.md` snippet that tells the agent when to record and when to check, and a seed session; a fork per task with merge-back behind `--allow-merge`.
  - `sanctions-screening` (Python): screening with both clocks and Datalog rules stored beside the facts, a commit constraint that refuses a payment to a listed party, a look-back after a late listing, and the decision record as of the payment.
  - `research-notes` (Node.js): notes with provenance layers (source, page, confidence), hybrid recall with an offline embedding function, answers that cite statement ids, a saved answer that turns stale when a source is retracted, and a signed bundle to share a note set.
- **Four hero-demo scripts** under `demos/`: `rewind` (as-of recall, vectors included), `branch-and-review` (fork, conflicting preview, approval digest, merge, undo), `provable-erasure` (`erase_subject`, then text index, vectors, bundles and file bytes hold no plaintext), `stale-answer` (a saved answer flags itself when its evidence is superseded). The fifth, `poisoned-memory`, needs the 0.17 taint trace and is not in this change.
- **Recordings** produced from checked-in scripts by a terminal recorder, so a recording can be made again after an API change.
- **One-line start** for each template: Python templates are single files with inline dependency metadata, run with `uv run <url>`; Node.js templates are copied with `npx degit` and started with `npm start`; the MCP template needs `tiramemsu-mcp` on the path.
- **CI.** A `templates` job runs every template and demo against the packages built from the workspace and compares each run with a checked-in transcript, and checks that each README quotes the code and output it shows from those files. The coding-agent seed session is replayed by a Rust test through the MCP server.
- **Site and README.** The home-page use-case cards and the README link the templates; the quick start says how long the first recall takes and on what.

Not in this change: the `poisoned-memory` demo (needs the 0.17 taint trace and rollback); a `create-tiramemsu` npm package; framework adapters (Vercel AI SDK, LangGraph, CrewAI, LlamaIndex), which are their own 0.16 changes; ELPI in a template (Node and Python leave ELPI out); leases in a template (Rust only until the lease surfaces change lands); any change to the core, the bridge or the MCP server.

## Capabilities

### New Capabilities

- `quickstart-templates`: the use-case templates: what each must show, which features it may use, how it is started, and the CI checks that keep templates, READMEs and code in step.
- `hero-demos`: the demo scripts and their recordings: what each demo must show, the deferral of the poisoning demo, and how recordings are reproduced.

### Modified Capabilities

None. The CI requirement of `binding-release` is unchanged; the templates job is a new job owned by `quickstart-templates`.

## Impact

- Code: new `quickstarts/` and `demos/` trees; `.github/workflows/ci.yml` (a `templates` job); `crates/tiramemsu-mcp/tests/templates.rs` (seed-session replay); `scripts/check-template-docs.sh` (README quotes match files); no change to any crate's source.
- Packages used: `tiramemsu` (PyPI) and `@tiramemsu/node` (npm) at the first release that carries crypto-shredding and signed bundles (0.15); `tiramemsu-mcp` from crates.io.
- Site and docs: `README.md` (quick start), `site/index.html` (use-case cards, quick start), `site/articles/index.html` ("Start here"), `article/sanctions-audit/README.md` ("Try it" points to the template and says how it differs).
- lat.md: [[bindings#Test Strategy]] (templates join the drift guard), [[architecture#Project Website]] (use-case cards link templates), [[architecture#Sanctions Audit Article]] (template as the runnable companion), a new section for templates and demos in `lat.md/architecture.md`, [[query#Saved Answers]], [[query#Hybrid Recall]] and [[query#Vector Recall#Embeddings And Models]] (the offline embedding function), [[branching#One Merge-Back Can Be Undone]], [[checkpoints#Erased Content Stays Erased]].
- Binding decisions and constraints: [[constraints#Never Forget]] constrains every template (corrections and erasure are shown as supersede, retraction and key destruction, never as deletes); the store never calls a model ([[query#Vector Recall#Embeddings And Models]]), so templates compute embeddings themselves and must run without a network model or API key.
- Dependencies: the lease surfaces change (in progress) must land before any template uses leases; the 0.17 taint-trace change before `poisoned-memory`; the MCP Registry listing and a prebuilt `tiramemsu-mcp` binary before the coding-agent template can meet five minutes (see design, open questions).
- Requirements added: [[openspec:quickstart-templates#Four use-case templates]], [[openspec:quickstart-templates#Templates use only shipped features]], [[openspec:quickstart-templates#Templates run offline without keys]], [[openspec:quickstart-templates#One-line start]], [[openspec:quickstart-templates#Templates run in CI against workspace packages]], [[openspec:quickstart-templates#Documentation quotes the tested files]], [[openspec:hero-demos#Demo scripts]], [[openspec:hero-demos#Poisoned-memory demo waits for taint trace]], [[openspec:hero-demos#Reproducible recordings]].
