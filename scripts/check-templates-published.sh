#!/usr/bin/env bash
# Runs every template against the published packages, before a release is announced.
#
#   scripts/check-templates-published.sh [version]
#
# With no version, each template runs with the pin it carries (tiramemsu==0.16.*,
# @tiramemsu/node ~0.16.0). With a version, the pin is replaced by exactly that
# version, so a template can be tried against an earlier release. Each run happens
# in an empty directory and is compared with the template's expected.txt. Needs
# uv, npm and the network.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
version="${1:-}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
failed=0

compare() { # name output expected
  if diff -u "$3" "$2" >"$work/diff.txt"; then
    echo "ok   $1"
  else
    echo "FAIL $1"; sed 's/^/     /' "$work/diff.txt"; failed=1
  fi
}

# @tg: verifies:: [[openspec:quickstart-templates#Templates use only shipped features#Pinned release exposes every call]] {level: e2e}
# @tg: verifies:: [[openspec:quickstart-templates#One-line start#Python template from a URL]] {level: e2e}
# Python: `uv run` reads the inline metadata and installs the pinned package from
# PyPI into a cache, as it does for a raw URL.
for program in quickstarts/assistant/assistant.py quickstarts/sanctions-screening/screening.py; do
  name="$(basename "$(dirname "$program")")"
  dir="$work/py-$name"; mkdir -p "$dir"
  cp "$root/$program" "$dir/"
  file="$dir/$(basename "$program")"
  if [ -n "$version" ]; then
    sed -i.bak -E "s/\"tiramemsu==[^\"]*\"/\"tiramemsu==$version\"/" "$file"
  fi
  if ! (cd "$dir" && uv run --no-project --quiet "$file") >"$dir/out.txt" 2>"$dir/err.txt"; then
    echo "FAIL $name (Python, PyPI): the run failed"; sed 's/^/     /' "$dir/err.txt"; failed=1; continue
  fi
  compare "$name (Python, PyPI)" "$dir/out.txt" "$root/$(dirname "$program")/expected.txt"
done

# @tg: verifies:: [[openspec:quickstart-templates#One-line start#Node.js template after copy]] {level: e2e}
# Node.js: copy the directory as `npx degit` would, install from the registry, start.
for template in quickstarts/assistant/node quickstarts/research-notes; do
  name="$(echo "$template" | sed 's#quickstarts/##; s#/#-#g')"
  dir="$work/js-$name"
  cp -R "$root/$template" "$dir"
  rm -rf "$dir/node_modules"
  if [ -n "$version" ]; then
    sed -i.bak -E "s/\"@tiramemsu\/node\": \"[^\"]*\"/\"@tiramemsu\/node\": \"$version\"/" "$dir/package.json"
  fi
  expected="$root/$template/expected.txt"
  [ -f "$expected" ] || expected="$root/$(dirname "$template")/expected.txt"
  if ! (cd "$dir" && npm install --no-audit --no-fund --silent >/dev/null && npm start --silent) >"$dir/out.txt" 2>"$dir/err.txt"; then
    echo "FAIL $name (Node.js, npm): install or run failed"; sed 's/^/     /' "$dir/err.txt" | head -5; failed=1; continue
  fi
  compare "$name (Node.js, npm)" "$dir/out.txt" "$expected"
done

exit "$failed"
