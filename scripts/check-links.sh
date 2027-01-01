#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

broken=0
while IFS= read -r file; do
  while IFS= read -r link; do
    target="${link%%#*}"
    if [[ -n "$target" && ! -e "$(dirname "$file")/$target" ]]; then
      echo "$file links to $link, which does not exist"
      broken=1
    fi
  done < <(grep -oE '\]\([^)]+\)' "$file" | sed -E 's/^\]\((.*)\)$/\1/' | grep -vE '^[a-z]+:' || true)
done < <(git ls-files --cached --others --exclude-standard '*.md')
exit "$broken"
