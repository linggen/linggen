#!/bin/sh
# The table as JSON: Ling's guide first, then the facts others may read.
# The engine says where this account's table is (LINGGEN_APP_DATA); a new
# account's table is empty until its first roll.
dir="${LINGGEN_APP_DATA:-$(dirname "$0")/../data}"
if [ -f "$dir/table.json" ]; then
  cat "$dir/table.json"
else
  printf '{"guide":"No roll yet: ask what they roll.","table":{"name":"Harbor Table"},"player":{"name":"Alex"},"last_roll":null}\n'
fi
