# Home Page Simplification Implementation Plan

**Goal:** A six-section home page in the agent's voice, with the depth on dedicated pages.
**Architecture:** Plain HTML in `site/`, one stylesheet. Existing sections move verbatim; only the home page, integration pages and intros are new copy.
**Spec:** `docs/superpowers/specs/2026-12-28-home-page-simplification-design.md`

## Global Constraints
- No scripts, external loads or build step. AI SDK reads "landing on npm soon", never a bare install command.
- Every claim matches the package READMEs and `features.html`.

## Review Focus
- An old link such as `/#start` from an article: repointed, and the home page keeps an element with that id.
- Dark mode, and a 390 px wide screen: no horizontal page scroll.
- A quoted block that leaves the home page: `check-template-docs.sh` still checks it.

## Tasks
- [x] 1. Move sections: `quickstart.html`, `use-cases.html`, `sensitive-domains.html`, `how-it-works.html`.
- [x] 2. Write `integrations/index.html`, `memory.html`, `ai-sdk.html`; run the Memory and AI SDK samples.
- [x] 3. Rewrite `index.html`; extend `style.css`.
- [x] 4. Repoint menus and anchors in all pages and in both `build-site.py` generators; extend the docs check to `quickstart.html`.
- [x] 5. Verify: link and anchor checker, `check-template-docs.sh`, screenshots (desktop, mobile, dark).
- [x] 6. Update `lat.md/`; run `lat check`, `tg check`, `tg ontology check`.
