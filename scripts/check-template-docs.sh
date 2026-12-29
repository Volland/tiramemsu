#!/usr/bin/env bash
# @tg: implements:: [[openspec:quickstart-templates#Documentation quotes the tested files]]
#
# Checks that documentation quotes the template and demo files it shows.
#
# A code block preceded by `<!-- from: path#region -->` must equal the lines of
# `path` between `# region: name` (or `// region: name`) and the next
# `# endregion` (or `// endregion`); one preceded by `<!-- from: path -->` must
# equal the whole file. Paths are relative to the repository root. A block
# preceded by `<!-- type -->` is a command the reader types and is not compared.
#
# Checked: quickstarts/**/README.md, demos/README.md, README.md and
# site/{index,quickstart}.html. In a template or demo README every code block needs one of
# the two markers; in README.md and the site only marked blocks are compared.
# In HTML a block is the <pre> element after the marker, compared as text (tags
# stripped, entities decoded).
#
# Usage: scripts/check-template-docs.sh [root]   (default: the repository root)
set -euo pipefail
root="${1:-$(cd "$(dirname "$0")/.." && pwd)}"
exec python3 - "$root" <<'PY'
from __future__ import annotations

import html
import re
import sys
from pathlib import Path

root = Path(sys.argv[1])
MARK = re.compile(r"<!--\s*(from:\s*(?P<src>[^\s>]+)|(?P<type>type))\s*-->")
FENCE = re.compile(r"^```[^\n`]*\n(?P<body>.*?)^```[ \t]*$", re.S | re.M)
PRE = re.compile(r"<pre[^>]*>(?P<body>.*?)</pre>", re.S)
errors: list[str] = []


def region(path: Path, name: str) -> str | None:
    lines = path.read_text(encoding="utf-8").splitlines(keepends=True)
    start = re.compile(rf"^\s*(#|//)\s*region:\s*{re.escape(name)}\s*$")
    end = re.compile(r"^\s*(#|//)\s*endregion\b")
    for i, line in enumerate(lines):
        if start.match(line):
            body = []
            for line2 in lines[i + 1 :]:
                if end.match(line2):
                    return "".join(body)
                body.append(line2)
    return None


def quoted(src: str) -> str | None:
    file, _, name = src.partition("#")
    path = root / file
    if not path.is_file():
        return None
    return region(path, name) if name else path.read_text(encoding="utf-8")


def check(doc: Path, strict: bool) -> None:
    text = doc.read_text(encoding="utf-8")
    is_html = doc.suffix == ".html"
    blocks = PRE if is_html else FENCE
    for m in blocks.finditer(text):
        line = text.count("\n", 0, m.start()) + 1
        where = f"{doc.relative_to(root)}:{line}"
        # the marker is the last comment between the previous block and this one
        before = text[: m.start()]
        prev_end = max((b.end() for b in blocks.finditer(before)), default=0)
        marks = list(MARK.finditer(text, prev_end, m.start()))
        if not marks:
            if strict:
                errors.append(f"{where}: code block with neither a <!-- from: --> nor a <!-- type --> marker")
            continue
        mark = marks[-1]
        if mark.group("type"):
            continue
        body = m.group("body")
        if is_html:
            body = html.unescape(re.sub(r"<[^>]+>", "", body))
            if not body.endswith("\n"):
                body += "\n"
        src = mark.group("src")
        want = quoted(src)
        if want is None:
            errors.append(f"{where}: quotes {src}, which does not exist")
        elif body != want:
            errors.append(f"{where}: block differs from {src}")


docs = sorted((root / "quickstarts").glob("**/README.md")) if (root / "quickstarts").is_dir() else []
docs = [d for d in docs if "node_modules" not in d.parts]
if (root / "demos" / "README.md").is_file():
    docs.append(root / "demos" / "README.md")
for d in docs:
    check(d, strict=True)
for d in (root / "README.md", root / "site" / "index.html", root / "site" / "quickstart.html"):
    if d.is_file():
        check(d, strict=False)

for e in errors:
    print(e, file=sys.stderr)
if errors:
    sys.exit(1)
print(f"template docs: {len(docs)} READMEs and the site quote their files")
PY
