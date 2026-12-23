#!/usr/bin/env bash
# Release test — every part of Linggen runs the tests it declares (doc/test-design.md § 4, "Parts").
# Sourced by gate.sh as its parts lane; run alone by `just release-test`.
#
#   just release-test                     every part, every test this runner can run
#   just release-test --part dj --part phone
#                                         only those parts (repeatable, or a comma list)
#   just release-test --quick             logic tests only (kind "logic"; SLOW=0 unless set)
#   just release-test --list              the parts and their declared tests; runs nothing
#
# THE one place that discovers parts (a lock test, scripts/gate/parts.test.sh, fails if another gate file lists
# apps or reads a declaration): the engine (this repo), the phone (GATE_MOBILE_REPO, else ../linggen-mobile), the
# skills repo's own repo-wide tests (GATE_SKILLS_REPO, else ../skills), and every skills/<app>/ that holds a SKILL.md.
# Each declares its tests in release-test.json at its root:
#
#   { "part": "dj", "tests": [
#     { "id": "logic", "kind": "logic", "run": "bash ../scripts/check.sh --skill dj", "where": "host", "timeout_s": 900 },
#     { "id": "mac-screens", "kind": "journey", "run": null, "where": "vm", "timeout_s": 900,
#       "gap": "no screen journey yet" } ] }
#
#   kind   logic | journey        where  host | vm (a fresh Mac, the release app) | sim (the phone) | pair (sim ↔ vm)
#   run    a bash command, run in the part's folder; null = not built yet, and `gap` says why
#   lane   the gate lane that already runs this test (one of PARTS_LANES): inside the gate the row only points to it
#   gate   false = release-test only: inside the gate one INFO row, run by `just release-test` (e.g. a tool's own selftest)
#   report a folder in the review shape (findings.json, shots/, review.json) — its review becomes a row
#
# A test runs on a scratch home (never ~/.linggen; ports 9527/9528 untouched), stdin closed, its own process group
# killed at timeout_s. Its environment: PART, OUT (its own empty folder), RUN_ID, ENGINE_REPO, SKILLS_REPO,
# MOBILE_REPO, FLUTTER, LING_BIN (may be empty), CHECK_JOBS=2 (node --test-concurrency, flutter -j), SLOW,
# LINGJING_CLOUD=0. Exit 0 PASS · 77 GAP (its last line says why: a tool or binary is missing) · else FAIL.
# One row per test into the gate's results.tsv: part · test id · PASS/FAIL/GAP/INFO/REVIEW · detail.

# The gate lanes a declaration may point to (gate.sh: host suites, play bot, the VM halves, phone ↔ Mac).
PARTS_LANES="host-checks playbot first-install upgrade phone linux"
PARTS_KINDS="logic journey"
PARTS_WHERE="host vm sim pair"

# Every declaration problem of one part, one per line; nothing when it is sound. The ONE reading of the shape —
# the skills repo's lock (tests/release-test.test.mjs) checks the same and points here.
parts_shape_errors() { # file expected-part-name
  jq -r --arg part "$2" --arg lanes "$PARTS_LANES" --arg kinds "$PARTS_KINDS" --arg where "$PARTS_WHERE" '
    def among($s): . as $v | ($s | split(" ") | index($v)) != null;
    def str: type == "string" and length > 0;
    (if .part != $part then "part is \(.part | tojson), not \"\($part)\"" else empty end),
    (if (.tests | type) != "array" or (.tests | length) == 0 then "tests is not a non-empty list" else
      ([.tests[].id] | group_by(.) | map(select(length > 1) | .[0]) | .[] | "test id \(tojson) twice"),
      (.tests | to_entries[] | .key as $i | .value as $t | ($t.id // "#\($i)") as $n |
        (if ($t.id | str) and ($t.id | test("^[a-z0-9][a-z0-9-]*$")) then empty else "test \($n): id must be lower-case words joined by -" end),
        (if ($t.kind | among($kinds)) then empty else "test \($n): kind must be one of \($kinds)" end),
        (if ($t.where | among($where)) then empty else "test \($n): where must be one of \($where)" end),
        (if ($t.timeout_s | type) == "number" and $t.timeout_s > 0 then empty else "test \($n): timeout_s must be a positive number" end),
        (if $t.run == null or ($t.run | str) then empty else "test \($n): run must be a command or null" end),
        (if $t.lane == null or ($t.lane | among($lanes)) then empty else "test \($n): lane must be one of \($lanes)" end),
        (if $t.gate == null or ($t.gate | type) == "boolean" then empty else "test \($n): gate must be true or false" end),
        (if $t.run != null or ($t.gap | str) or ($t.lane | str) then empty else "test \($n): run is null, so gap must say why" end))
    end)' "$1" 2>&1 || echo "not JSON"
}

# The parts, one "name<TAB>folder" per line, in a fixed order: engine, phone, skills, then the apps by name.
parts_discover() {
  local d
  printf 'engine\t%s\n' "$REPO"
  printf 'phone\t%s\n' "$MOBILE_REPO"
  printf 'skills\t%s\n' "$SKILLS_REPO"
  for d in "$SKILLS_REPO"/*/; do
    [ -f "$d/SKILL.md" ] && printf '%s\t%s\n' "$(basename "$d")" "${d%/}"
  done
}

# A command with a time limit, in its own process group (node --test and flutter spawn children); stdin closed.
# Exit 124 = timed out.
parts_timed() { # seconds log command…
  local secs="$1" log="$2"; shift 2
  perl -e '
    my $t = shift; my $pid = fork();
    if (!$pid) { setpgrp(0, 0); open(STDIN, "<", "/dev/null"); exec @ARGV or exit 127; }
    my $stop = sub { kill "TERM", -$pid; sleep 3; kill "KILL", -$pid; };
    $SIG{INT} = $SIG{TERM} = sub { $stop->(); exit 130; };
    $SIG{ALRM} = sub { $stop->(); waitpid($pid, 0); exit 124; };
    alarm $t; waitpid($pid, 0); my $s = $?;
    kill "KILL", -$pid;   # what the command left running in its group
    exit($s & 127 ? 128 + ($s & 127) : $s >> 8);' "$secs" "$@" >"$log" 2>&1 </dev/null
}

# The scratch home a test runs on, with the caches that are only speed kept where they are. gate.sh's host_env
# does the same for check.sh all + e2e; keep the two alike.
parts_env() { # home part out run-id
  local real="$PARTS_REAL_HOME"
  mkdir -p "$1/.linggen/skills" "$1/.cache"
  [ -d "$real/.cache/huggingface" ] && [ ! -e "$1/.cache/huggingface" ] && ln -s "$real/.cache/huggingface" "$1/.cache/huggingface"
  PARTS_ENV=(HOME="$1" LINGGEN_HOME="$1/.linggen" LINGGEN_DATA_DIR="$1/.linggen"
    LINGGEN_NO_BONJOUR=1 LINGGEN_NO_TELEMETRY=1 LING_MEM_NO_TELEMETRY=1 LINGJING_CLOUD=0
    CARGO_HOME="${CARGO_HOME:-$real/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$real/.rustup}"
    PLAYWRIGHT_BROWSERS_PATH="${PLAYWRIGHT_BROWSERS_PATH:-$real/Library/Caches/ms-playwright}"
    PUB_CACHE="${PUB_CACHE:-$real/.pub-cache}" npm_config_cache="${npm_config_cache:-$real/.npm}"
    CHECK_JOBS=2 SLOW="$PARTS_SLOW" FLUTTER="$PARTS_FLUTTER" LING_BIN="$PARTS_LING"
    ENGINE_REPO="$REPO" SKILLS_REPO="$SKILLS_REPO" MOBILE_REPO="$MOBILE_REPO"
    PART="$2" OUT="$3" RUN_ID="$4")
}

# The last line worth reading of a log: a FAILED line, else the last non-empty one.
parts_tail() { # log
  local l
  l="$(grep -m3 -E '^(FAILED|not ok|✖|Error|error)' "$1" | tr '\n' ' ')"
  [ -n "$l" ] || l="$(grep -v '^[[:space:]]*$' "$1" | tail -1)"
  printf '%s' "$l" | cut -c1-160
}

parts_wanted() { # name — no --part given, or this one named
  [ -z "$PARTS_ONLY" ] && return 0
  case ",$PARTS_ONLY," in *",$1,"*) return 0 ;; esac
  return 1
}

# One test: run it, or say why not. Reads PARTS_MODE (gate | alone) and PARTS_QUICK.
parts_one() { # part dir file index
  local part="$1" dir="$2" f="$3" i="$4" id kind where secs run lane gap report out rid home log rc st
  id="$(jq -r ".tests[$i].id" "$f")"; kind="$(jq -r ".tests[$i].kind" "$f")"
  where="$(jq -r ".tests[$i].where" "$f")"; secs="$(jq -r ".tests[$i].timeout_s" "$f")"
  run="$(jq -r ".tests[$i].run // empty" "$f")"; lane="$(jq -r ".tests[$i].lane // empty" "$f")"
  gap="$(jq -r ".tests[$i].gap // empty" "$f")"; report="$(jq -r ".tests[$i].report // empty" "$f")"
  if [ "$PARTS_MODE" = gate ] && [ "$(jq -r ".tests[$i].gate" "$f")" = false ]; then
    record INFO "$id" "release-test only — not in the gate"; return
  fi
  if [ -n "$lane" ] && { [ "$PARTS_MODE" = gate ] || [ -z "$run" ]; }; then
    record INFO "$id" "run by the gate's $lane lane$([ "$PARTS_MODE" = gate ] || echo ' — just release-gate')"; return
  fi
  [ -n "$run" ] || { record GAP "$id" "$where: $gap"; return; }
  [ "$where" = host ] || { record GAP "$id" "where=$where: this runner runs host tests only — not run"; return; }
  [ "$PARTS_QUICK" = 1 ] && [ "$kind" != logic ] && { record INFO "$id" "$kind — not run (--quick)"; return; }
  out="$RUN/parts/$part-$id"; rid="rt-$(basename "$RUN")-$part-$id"; home="$RUN/parts/home-$part-$id"; log="$out.log"
  rm -rf "$out" "$home"; mkdir -p "$out"
  parts_env "$home" "$part" "$out" "$rid"
  say "$part: $id ($kind, ≤ ${secs}s)"
  local t0=$SECONDS
  (cd "$dir" && parts_timed "$secs" "$log" env "${PARTS_ENV[@]}" bash -c "$run")
  rc=$?
  local took="$((SECONDS - t0))s"
  case "$rc" in
    0) record PASS "$id" "$took" ; rm -rf "$home" ;;
    77) record GAP "$id" "$(parts_tail "$log")" ;;
    124) record FAIL "$id" "timed out after ${secs}s (see $log)" ;;
    *) record FAIL "$id" "exit $rc after $took: $(parts_tail "$log") (see $log)" ;;
  esac
  [ -n "$report" ] && [ "$rc" != 77 ] || return 0
  report="$(cd "$dir" && OUT="$out" RUN_ID="$rid" eval "printf '%s' \"$report\"")"
  case "$report" in /*) ;; *) report="$dir/$report" ;; esac
  printf '%s\t%s\t%s\t%s\n' "$part/$id" "$report" "$rid" "review: $part/$id" >>"$RUN/reviews.tsv"
  st="$(review_status "$report" "$rid")"
  record "${st%%$'\t'*}" "review: $part/$id" "${st#*$'\t'}"
}

# The lane: every wanted part, its declaration read, each test run or accounted for.
parts_lane() {
  local name dir f n i errs keep_phase="$PHASE"
  PARTS_REAL_HOME="${PARTS_REAL_HOME:-$HOME}"
  PARTS_FLUTTER="${FLUTTER:-$(command -v flutter || echo "$PARTS_REAL_HOME/dev/flutter/bin/flutter")}"
  PARTS_LING="${GATE_LING_BIN:-$REPO/target/release/ling}"; [ -x "$PARTS_LING" ] || PARTS_LING=""
  [ -n "${PARTS_SLOW:-}" ] || PARTS_SLOW="${SLOW:-$([ "$PARTS_QUICK" = 1 ] && echo 0 || echo 1)}"
  mkdir -p "$RUN/parts"
  PHASE=parts
  record INFO "heads" "$(for r in "$REPO" "$SKILLS_REPO" "$MOBILE_REPO"; do
    h="$(git -C "$r" rev-parse --short=10 HEAD 2>/dev/null || echo none)"
    c="$(git -C "$r" status --porcelain --untracked-files=no 2>/dev/null | wc -l | tr -d ' ')"
    printf '%s %s%s · ' "$(basename "$r")" "$h" "$([ "${c:-0}" = 0 ] || echo "+$c")"; done | sed 's/ · $//')"
  record INFO "mode" "$PARTS_MODE$([ "$PARTS_QUICK" = 1 ] && echo ', --quick') · SLOW=$PARTS_SLOW · ling ${PARTS_LING:-none}"
  while IFS=$'\t' read -r name dir; do
    parts_wanted "$name" || continue
    PHASE="$name"
    f="$dir/release-test.json"
    [ -d "$dir" ] || { record GAP "release-test.json" "no checkout at $dir"; continue; }
    [ -f "$f" ] || { record GAP "release-test.json" "none — $name declares no release tests"; continue; }
    errs="$(parts_shape_errors "$f" "$name")"
    [ -z "$errs" ] || { record FAIL "release-test.json" "$(printf '%s' "$errs" | tr '\n' ';' | cut -c1-200)"; continue; }
    n="$(jq '.tests | length' "$f")"
    for ((i = 0; i < n; i++)); do parts_one "$name" "$dir" "$f" "$i"; done
  done < <(parts_discover)
  PHASE="$keep_phase"
}

parts_list() {
  local name dir f
  while IFS=$'\t' read -r name dir; do
    parts_wanted "$name" || continue
    f="$dir/release-test.json"
    if [ ! -f "$f" ]; then printf '%-12s (no release-test.json at %s)\n' "$name" "$dir"; continue; fi
    jq -r --arg p "$name" '.tests[] | [$p, .id, .kind, .where, (if .run then .run elif .lane then "(lane \(.lane))" else "GAP: \(.gap)" end)] | @tsv' "$f" \
      | awk -F'\t' '{ printf "%-12s %-16s %-8s %-5s %s\n", $1, $2, $3, $4, substr($5, 1, 90) }'
  done < <(parts_discover)
}

parts_main() {
  PARTS_MODE=alone PARTS_QUICK=0 PARTS_ONLY="" local_list=0
  while [ $# -gt 0 ]; do
    case "$1" in
      --part) [ -n "${2:-}" ] || { echo "release-test: --part needs a name" >&2; exit 2; }
              PARTS_ONLY="${PARTS_ONLY:+$PARTS_ONLY,}$2"; shift 2 ;;
      --quick) PARTS_QUICK=1; shift ;;
      --list) local_list=1; shift ;;
      -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
      *) echo "release-test: unknown flag $1" >&2; sed -n '2,10p' "$0" >&2; exit 2 ;;
    esac
  done
  local known p
  known="$(parts_discover | cut -f1 | tr '\n' ' ')"
  for p in ${PARTS_ONLY//,/ }; do
    case " $known" in *" $p "*) ;; *) echo "release-test: no part $p (parts: $known)" >&2; exit 2 ;; esac
  done
  [ "$local_list" = 1 ] && { parts_list; exit 0; }
  mkdir -p "$GATE_HOME/release-test"
  RUN="$(mktemp -d "$GATE_HOME/release-test/$(date +%Y%m%d-%H%M%S)-XXXX")"
  RESULTS="$RUN/results.tsv"; : >"$RESULTS"
  say "Release test ($RUN)"
  parts_lane
  PHASE=summary
  summary
}

# Run alone (`just release-test`): the gate's helpers, without its preflight or VMs.
if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  set -uo pipefail
  . "$(dirname "$0")/lib.sh"
  . "$GATE_SRC/playbot.sh"
  parts_main "$@"
fi
