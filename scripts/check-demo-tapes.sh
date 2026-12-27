#!/usr/bin/env bash
# @tg: verifies:: [[openspec:hero-demos#Reproducible recordings#Recorder script checked]] {level: integration}
#
# Checks every demo's recorder script without rendering it: `vhs validate` parses
# each demos/*/demo.tape, and each `python <file>` the tape types must name a file
# in the tape's own directory.
#
# Usage: scripts/check-demo-tapes.sh [root]   (default: the repository root)
set -euo pipefail
root="${1:-$(cd "$(dirname "$0")/.." && pwd)}"
failed=0
shopt -s nullglob
tapes=("$root"/demos/*/demo.tape)
[ ${#tapes[@]} -gt 0 ] || { echo "no demo tapes under $root/demos" >&2; exit 1; }
vhs validate "${tapes[@]}" >/dev/null || failed=1
for tape in "${tapes[@]}"; do
  dir="$(dirname "$tape")"
  typed="$(sed -n -E 's/^Type "python ([^" ]+)".*/\1/p' "$tape")"
  if [ -z "$typed" ]; then
    echo "${tape#"$root"/}: types no python command" >&2; failed=1
  fi
  for file in $typed; do
    if [ ! -f "$dir/$file" ]; then
      echo "${tape#"$root"/}: types python $file, which is not in ${dir#"$root"/}" >&2; failed=1
    fi
  done
done
[ "$failed" -eq 0 ] && echo "demo tapes: ${#tapes[@]} valid, each names its demo"
exit "$failed"
