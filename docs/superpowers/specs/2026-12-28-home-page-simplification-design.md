# Home page simplification

Approved by the owner on 2026-12-28.

**Intent.** A developer who already has an agent should understand in ten seconds: an agent that remembers, whose memory you can rewind and ask why. The agent says it in the first person, with humor.

**Goals.** Six short home sections: hero with the rewind demo; Remember / Rewind / Explain why told as one bug story; other features; integrations (AI SDK and Memory first); invented quotes; start. Everything removed from the home page lives on a dedicated page.

**Pages.** `quickstart.html`, `use-cases.html`, `sensitive-domains.html`, `how-it-works.html` (comparison, architecture, status, limits), `integrations/` with `memory.html` and `ai-sdk.html`. Menu: Why, Integrations, Quick start, Docs, GitHub.

**Non-goals.** New logo or palette, changes to article bodies, publishing packages.

**Constraints.** No scripts, trackers, external loads or build step. Every claim and joke matches the code. The AI SDK is shown as "landing on npm soon" until it is published. Legal, limits and technical text stay plain. Old links to home page anchors are repointed.

**Approaches.** (1) Promote the AI SDK as coming soon, with source links: chosen, no broken install. (2) Promote as released: stronger, but blocks the page on npm.

**Builder's calls.** Page file names, CSS, wording, "Docs" pointing at `articles/`.
