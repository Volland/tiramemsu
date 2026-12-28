#!/usr/bin/env bash
# @tg: implements:: [[openspec:hero-demos#Reproducible recordings]]
# @tg: verifies:: [[openspec:hero-demos#Reproducible recordings#Recording after an API change]] {level: manual}
#
# Renders each demo's recording from its demo.tape with VHS:
#
#   scripts/record-demos.sh [name ...]     (default: every demo under demos/)
#
# Each tape runs in a fresh directory holding a copy of demo.py and pace.sh, a shell
# function that prints the demo's output one step at a time, about 70 seconds spread
# over the lines of its expected.txt (at least 5 seconds a line). The result is
# written to site/assets/demos/<name>.mp4. Needs vhs (with ttyd and ffmpeg) and a
# python3 that imports tiramemsu; nothing else, and no manual step.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
out="$root/site/assets/demos"
mkdir -p "$out"
python3 -c "import tiramemsu" || { echo "python3 cannot import tiramemsu" >&2; exit 1; }
command -v vhs >/dev/null || { echo "vhs is not installed" >&2; exit 1; }

names=("$@")
if [ ${#names[@]} -eq 0 ]; then
  for d in "$root"/demos/*/demo.tape; do names+=("$(basename "$(dirname "$d")")"); done
fi
for name in "${names[@]}"; do
  work="$(mktemp -d)"
  cp "$root/demos/$name/demo.py" "$work/"
  lines="$(wc -l <"$root/demos/$name/expected.txt")"
  pace=$(( 70 / lines )); [ "$pace" -ge 5 ] || pace=5
  cat >"$work/pace.sh" <<PACE
python() { command python3 "\$@" | while IFS= read -r line; do printf '%s\\n' "\$line"; sleep $pace; done; }
PACE
  (cd "$work" && vhs -q "$root/demos/$name/demo.tape")
  mv "$work/demo.mp4" "$out/$name.mp4"
  rm -rf "$work"
  echo "wrote site/assets/demos/$name.mp4"
done
