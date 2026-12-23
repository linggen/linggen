#!/usr/bin/env bash
# The rollback across a schema step (vm/takeover.sh takeover_refused) and "the old daemon is gone" (old_daemon_alive),
# each with a stand-in for the old ling-mem that does the right thing and ones that do not: the check must go red on
# every fault. Offline, no VM, its own temp folder and port: bash scripts/gate/takeover.test.sh (check.sh runs it as `gate`).
set -uo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
T="$(cd "$(mktemp -d "${TMPDIR:-/tmp}/takeover-test.XXXXXX")" && pwd -P)"
SLEEPER=""
trap '[ -z "$SLEEPER" ] || kill "$SLEEPER" 2>/dev/null; rm -rf "$T"' EXIT
fails=0

# What takeover.sh takes from vm/common.sh, which cannot be sourced outside the VM: a row per check, the port, a version.
HOME="$T/home" LG="$T/home/.linggen" OUT="$T/out" LP=9599 EP=9598 LING=/nonexistent
mkdir -p "$HOME/.local/bin" "$OUT" "$LG/memory/memory.lancedb"
check() { [ "$2" = 0 ] && echo "PASS $1" || echo "FAIL $1"; }
ver_of() { "$1" --version 2>/dev/null | awk '{print $2}'; }
nothing_on() { PORT_DETAIL="port $1"; [ ! -e "$T/listening" ]; }
. "$HERE/vm/takeover.sh"

expect() { # name wanted-verdicts command…  — one P or F per row the command prints, in order
  local name="$1" want="$2" got; shift 2
  got="$("$@" | grep -oE '^(PASS|FAIL)' | cut -c1 | tr -d '\n')"
  if [ "$got" = "$want" ]; then printf 'ok   %s\n' "$name"; else printf 'FAIL %s: rows %s, wanted %s\n' "$name" "${got:-none}" "$want"; fails=$((fails + 1)); fi
}
# The old ling-mem, as `serve` behaves in each case. The rows: refuses and says so · nothing serves · the store unchanged.
case_of() { # serve's body
  rm -f "$T/listening"; echo rows >"$LG/memory/memory.lancedb/data"; echo 3 >"$LG/memory/SCHEMA_VERSION"
  printf '#!/bin/bash\n[ "$1" = --version ] && { echo "ling-mem 1.13.0"; exit; }\n%s\n' "$1" >"$STANDIN"
  chmod +x "$STANDIN"
  tk_store_print >"$OUT/before.txt"
  takeover_refused old 3 "$OUT/before.txt"
}
SAYS='echo "{\"error\":\"opening memory store under $HOME\"}"'
expect "a plain refusal is green" PPP case_of "$SAYS; exit 1"
expect "a refusal that says nothing is red" FPP case_of "exit 1"
expect "an old program that exits 0 is red" FPP case_of "$SAYS; exit 0"
expect "an old daemon that serves the newer store is red" FFP case_of "$SAYS; touch '$T/listening'; exit 0"
expect "a refusal that changed a row file is red" PPF case_of "echo x >>'$LG/memory/memory.lancedb/data'; $SAYS; exit 1"
expect "a refusal that stepped the schema mark back is red" PPF case_of "echo 2 >'$LG/memory/SCHEMA_VERSION'; $SAYS; exit 1"
expect "a refusal that left a new file is red" PPF case_of "echo x >'$LG/memory/memory.lancedb/new'; $SAYS; exit 1"
expect "a refusal that removed the store is red" PPF case_of "rm -r '$LG/memory/memory.lancedb'; $SAYS; exit 1"

alive() { OLD_DAEMON_PID="$1"; old_daemon_alive; check alive $?; }
sleep 60 & SLEEPER=$!
expect "an old daemon still running is alive" P alive "$SLEEPER"
expect "no pid: none ran, none is alive" F alive ""
kill "$SLEEPER"; wait "$SLEEPER" 2>/dev/null
expect "an old daemon that ended is gone" F alive "$SLEEPER"
SLEEPER=""

[ "$fails" = 0 ] || { echo "takeover.test: $fails failed"; exit 1; }
echo "takeover.test: all ok"
