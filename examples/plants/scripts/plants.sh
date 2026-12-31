#!/usr/bin/env bash
# plants.sh list | add <name> | water <name>
# One plant a line in plants.tsv: the day it was last watered (or "never"), a tab, its name.
set -euo pipefail

# Linggen says where this account's data is; by hand, it is the app's own data folder.
data="${LINGGEN_APP_DATA:-$(cd "$(dirname "$0")/.." && pwd)/data}"
file="$data/plants.tsv"
mkdir -p "$data"
touch "$file"

fail() { echo "$1" >&2; exit 1; }
has() { cut -f2- "$file" | grep -qxF -- "$1"; }

action="${1:-list}"
# A name is one line, with no tab in it.
name="$(printf '%s' "${2:-}" | tr '\t\n' '  ')"
[ "$action" = list ] || [ -n "$name" ] || fail "Which plant?"

case "$action" in
  list)
    # Days sort as text, and "never" goes before them all.
    { grep '^never' "$file" || true; grep -v '^never' "$file" | sort || true; }
    ;;
  add)
    has "$name" && fail "$name is already on the list."
    printf 'never\t%s\n' "$name" >> "$file"
    echo "Added $name."
    ;;
  water)
    has "$name" || fail "$name is not on the list."
    NAME="$name" DAY="$(date +%F)" awk -F '\t' -v OFS='\t' \
      '$2 == ENVIRON["NAME"] { $1 = ENVIRON["DAY"] } { print }' "$file" > "$file.new"
    mv "$file.new" "$file"
    echo "Watered $name today."
    ;;
  *) fail "plants.sh list | add <name> | water <name>" ;;
esac
