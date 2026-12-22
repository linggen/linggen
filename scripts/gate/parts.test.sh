#!/usr/bin/env bash
# The parts runner (scripts/gate/parts.sh) on a made-up skills repo, the lock that keeps it the one place that
# discovers parts, and the phone lane's exit with its world stubbed. Offline, no VM, nothing outside its own temp folder: bash scripts/gate/parts.test.sh
# (check.sh runs it as `gate`).
set -uo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"
T="$(cd "$(mktemp -d "${TMPDIR:-/tmp}/parts-test.XXXXXX")" && pwd -P)"
[ -n "${KEEP_T:-}" ] || trap 'rm -rf "$T"' EXIT
fails=0
ok() { printf 'ok   %s\n' "$1"; }
no() { printf 'FAIL %s\n' "$1"; fails=$((fails + 1)); }
check() { # name command…
  local name="$1"; shift
  if "$@"; then ok "$name"; else no "$name"; fi
}

# ── 1. The lock: only parts.sh discovers parts ─────────────────────────────
# Another gate file that reads a declaration, looks for SKILL.md, or names two apps of the skills repo is a second
# list of parts. Today's app names; a new app needs no change here to be found, only to be caught if listed twice.
APPS="apple-shifu cfo dj health lingjing lingyu pulse"
lock_ok=1
for f in "$HERE"/*.sh "$HERE"/vm/* "$REPO_ROOT/justfile"; do
  case "$f" in "$HERE/parts.sh"|"$HERE/parts.test.sh") continue ;; esac
  if grep -q 'release-test\.json\|SKILL\.md' "$f"; then no "lock: $(basename "$f") reads declarations (only parts.sh may)"; lock_ok=0; fi
  # A list is two apps on one line ("for a in dj cfo"), or two apps' folders anywhere in the file ("…/dj/", "…/cfo/").
  # One app alone is fine: the play bot's lane names lingjing; "health" is also a word of the engine's.
  line="$(awk -v apps="$APPS" 'BEGIN { n = split(apps, A, " ") }
    { c = 0; for (i = 1; i <= n; i++) if ($0 ~ ("(^|[^a-z-])" A[i] "([^a-z-]|$)")) c++; if (c >= 2) { print FNR; exit } }' "$f")"
  dirs=0
  for a in $APPS; do grep -q "/$a/" "$f" && dirs=$((dirs + 1)); done
  if [ -n "$line" ] || [ "$dirs" -ge 2 ]; then
    no "lock: $(basename "$f") lists apps (${line:+line $line}${line:+ }$dirs app folders) — a second list of parts (parts.sh discovers them)"; lock_ok=0
  fi
done
[ "$lock_ok" = 1 ] && ok "lock: parts.sh is the one place that discovers parts"
check "lock: gate.sh runs the parts lane" grep -q '^\. "\$GATE_SRC/parts\.sh"' "$HERE/gate.sh"
check "lock: gate.sh runs the phone lane" grep -q '^\. "\$GATE_SRC/phone\.sh"' "$HERE/gate.sh"

# ── 2. The runner on a made-up skills repo ─────────────────────────────────
S="$T/skills"
mkdir -p "$S/good" "$S/nofile" "$S/bad" "$S/notapp"
for a in good nofile bad; do printf -- '---\nname: %s\n---\n' "$a" >"$S/$a/SKILL.md"; done
cat >"$S/good/release-test.json" <<'EOF'
{ "part": "good", "tests": [
  { "id": "pass", "kind": "logic", "run": "true", "where": "host", "timeout_s": 30 },
  { "id": "fail", "kind": "logic", "run": "echo boom; exit 3", "where": "host", "timeout_s": 30 },
  { "id": "notyet", "kind": "journey", "run": null, "where": "sim", "timeout_s": 30, "gap": "no journey yet" },
  { "id": "invm", "kind": "journey", "run": "true", "where": "vm", "timeout_s": 30 },
  { "id": "slow", "kind": "logic", "run": "sleep 30 & echo $! >\"$OUT/child\"; wait", "where": "host", "timeout_s": 2 },
  { "id": "notool", "kind": "logic", "run": "echo 'no frobnicator here'; exit 77", "where": "host", "timeout_s": 30 },
  { "id": "walk", "kind": "journey", "run": "true", "where": "host", "timeout_s": 30 },
  { "id": "laned", "kind": "logic", "run": "true", "where": "host", "timeout_s": 30, "lane": "playbot" },
  { "id": "aloneonly", "kind": "journey", "run": "true", "where": "host", "timeout_s": 30, "gate": false },
  { "id": "vmlane", "kind": "journey", "run": null, "where": "vm", "timeout_s": 30, "lane": "upgrade" },
  { "id": "scratch", "kind": "logic", "where": "host", "timeout_s": 30,
    "run": "read -t 1 x; [ \"$HOME\" != \"$REAL\" ] && [ \"$LINGGEN_HOME\" = \"$HOME/.linggen\" ] && [ -d \"$OUT\" ] && [ \"$PART\" = good ] && [ \"$LINGJING_CLOUD\" = 0 ] && [ \"$CHECK_JOBS\" = 2 ] && [ \"$(pwd -P)\" = \"$SKILLS_REPO/good\" ]" }
] }
EOF
mkdir -p "$S/rev"; printf -- '---\nname: rev\n---\n' >"$S/rev/SKILL.md"
cat >"$S/rev/release-test.json" <<'EOF'
{ "part": "rev", "tests": [
  { "id": "shots", "kind": "journey", "where": "host", "timeout_s": 30, "report": "$OUT",
    "run": "echo '{\"findings\":[]}' >\"$OUT/findings.json\"; printf '{\"run_id\":\"%s\",\"verdict\":\"pending\"}' \"$RUN_ID\" >\"$OUT/review.json\"" }
] }
EOF
printf '{ "part": "wrong", "tests": [ { "id": "x", "kind": "logic", "run": null, "where": "host", "timeout_s": 1 } ] }\n' >"$S/bad/release-test.json"

GH="$T/gate"
run_rt() { # out-file args…
  local out="$1"; shift
  REAL="$HOME" LINGGEN_GATE_HOME="$GH" GATE_SKILLS_REPO="$S" GATE_MOBILE_REPO="$T/no-phone" GATE_LING_BIN=/nonexistent \
    bash "$HERE/parts.sh" "$@" >"$out" 2>&1
}
row() { # results status part check → the row is there
  awk -F'\t' -v s="$2" -v p="$3" -v c="$4" '$1==p && $2==c && $3==s { f=1 } END { exit !f }' "$1"
}

run_rt "$T/list.txt" --list
check "--list: the apps with a SKILL.md, not the folder without" bash -c "grep -q '^good ' '$T/list.txt' && grep -q '^nofile ' '$T/list.txt' && ! grep -q notapp '$T/list.txt'"
check "--list: the engine and the phone are parts" bash -c "grep -q '^engine ' '$T/list.txt' && grep -q '^phone ' '$T/list.txt'"

run_rt "$T/alone.txt" --part good,nofile,bad,phone
rc=$?
R="$(ls -dt "$GH"/release-test/*/ | head -1)results.tsv"
check "exit 1 when a test fails" [ "$rc" = 1 ]
check "pass → PASS" row "$R" PASS good pass
check "exit 3 → FAIL with its output" bash -c "awk -F'\t' '\$1==\"good\" && \$2==\"fail\" && \$3==\"FAIL\" && \$4 ~ /boom/' '$R' | grep -q ."
check "run null → GAP with the reason" bash -c "awk -F'\t' '\$2==\"notyet\" && \$3==\"GAP\" && \$4 ~ /no journey yet/' '$R' | grep -q ."
check "where=vm with a command → GAP (host tests only)" row "$R" GAP good invm
check "past timeout_s → FAIL timed out" bash -c "awk -F'\t' '\$2==\"slow\" && \$3==\"FAIL\" && \$4 ~ /timed out/' '$R' | grep -q ."
check "exit 77 → GAP with its last line" bash -c "awk -F'\t' '\$2==\"notool\" && \$3==\"GAP\" && \$4 ~ /frobnicator/' '$R' | grep -q ."
check "a journey runs when not --quick" row "$R" PASS good walk
check "alone, a test another lane runs is run here" row "$R" PASS good laned
check "a lane test with no command points to the gate" row "$R" INFO good vmlane
check "scratch home, closed stdin, the declared env, the part's folder" row "$R" PASS good scratch
check "no release-test.json → GAP" row "$R" GAP nofile release-test.json
check "a declaration of the wrong shape → FAIL" row "$R" FAIL bad release-test.json
check "a missing checkout → GAP" row "$R" GAP phone release-test.json
check "a timed-out test's children are stopped too" bash -c "c=\$(cat '$GH'/release-test/*/parts/good-slow/child) && [ -n \"\$c\" ] && ! kill -0 \"\$c\" 2>/dev/null"

# A test with a report: its review is a row of its own, pending until reviewed, and --verdict can re-read it.
run_rt "$T/rev.txt" --part rev
rc=$?
D="$(ls -dt "$GH"/release-test/*/ | head -1)"
check "a report: PASS for the run, REVIEW for its pending review" bash -c "awk -F'\t' '\$2==\"shots\" && \$3==\"PASS\"' '${D}results.tsv' | grep -q . && awk -F'\t' '\$2==\"review: rev/shots\" && \$3==\"REVIEW\"' '${D}results.tsv' | grep -q ."
check "a pending review keeps the run from green (exit 1)" [ "$rc" = 1 ]
check "the review is listed for --verdict (label, folder, run id, check)" bash -c "awk -F'\t' 'NF==4 && \$1==\"rev/shots\" && \$3 ~ /^rt-/ && \$4==\"review: rev/shots\"' '${D}reviews.tsv' | grep -q ."

run_rt "$T/quick.txt" --part good --quick
R="$(ls -dt "$GH"/release-test/*/ | head -1)results.tsv"
check "--quick: a journey is not run" row "$R" INFO good walk
check "--quick: a gap is still shown" row "$R" GAP good notyet

# Inside the gate: a lane's test is a pointer, never a second run.
(
  RESULTS="$T/gate.tsv"; : >"$RESULTS"
  export LINGGEN_GATE_HOME="$GH" GATE_SKILLS_REPO="$S" GATE_MOBILE_REPO="$T/no-phone"
  . "$HERE/lib.sh"; . "$HERE/playbot.sh"; . "$HERE/parts.sh"
  RUN="$T/gate-run"; mkdir -p "$RUN"; RESULTS="$T/gate.tsv"; PHASE=x
  PARTS_MODE=gate PARTS_QUICK=1 PARTS_ONLY=good
  parts_lane >/dev/null
  [ "$PHASE" = x ]
) || no "gate mode: the lane keeps the gate's PHASE"
check "gate mode: a release-test-only test (gate: false) is one INFO row, not run" bash -c "awk -F'\t' '\$2==\"aloneonly\" && \$3==\"INFO\" && \$4 ~ /release-test only/' '$T/gate.tsv' | grep -q ."
check "alone: a gate:false test runs as usual" row "$(ls -dt "$GH"/release-test/*/ | tail -1)results.tsv" PASS good aloneonly
check "a gate field that is not a boolean is refused" bash -c ". '$HERE/parts.sh'; printf '{\"part\":\"x\",\"tests\":[{\"id\":\"a\",\"kind\":\"logic\",\"run\":\"true\",\"where\":\"host\",\"timeout_s\":1,\"gate\":\"no\"}]}' >'$T/g.json'; parts_shape_errors '$T/g.json' x | grep -q 'gate must be'"
check "gate mode: a test another lane runs is an INFO pointer" bash -c "awk -F'\t' '\$2==\"laned\" && \$3==\"INFO\" && \$4 ~ /playbot lane/' '$T/gate.tsv' | grep -q ."

# ── 3. The phone lane: what it finds is what the gate exits with ───────────
# The lane with its world (site, VM, simulator) and its explorer stubbed: the rows it records, and `summary`, which is
# gate.sh's last word.
phone_run() { # name explorer-output [review verdict] [the invariants' line a cell's setup leaves]
  (
    export LINGGEN_GATE_HOME="$GH" GATE_SKILLS_REPO="$T/no-skills" GATE_MOBILE_REPO="$T/no-phone" PHONE_EXPLORE=quick
    . "$HERE/lib.sh"; . "$HERE/playbot.sh"; . "$HERE/phone.sh"
    RUN="$T/phone-$1"; mkdir -p "$RUN/phone"; RESULTS="$RUN/results.tsv"; : >"$RESULTS"; MODEL_PORT=1
    ACCOUNT_A=a ACCOUNT_B=b ACCOUNT_C=c PHONE_CASES=none PHONE_WS=ws
    for f in phone_preflight phone_site_up phone_vm_up phone_source_up phone_sim_up phone_sim_down phone_py mac_sleeps mac_wakes mac_pages vm_shutdown tart xcrun; do eval "$f() { :; }"; done
    phone_cell_ready() { [ -z "$SETUP" ] || printf '%s\n' "$SETUP" >>"$RUN/phone/invariants.jsonl"; }
    [ "$1" = nosetup ] && phone_sim_up() { record FAIL "phone: build" "stub"; return 1; }
    phone_explorer() {
      [ "$1" = cell ] && { printf '%b' "$OUTPUT"; return 0; }
      echo '{"run_id":"x","findings":[]}' >"$RUN/playbot-explorer/findings.json"
      printf '{"run_id":"gate-%s-explorer","verdict":"%s","reviewer":"t","notes":[],"shots_answered":1,"shots_total":1}' "$(basename "$RUN")" "$VERDICT" >"$RUN/playbot-explorer/review.json"
    }
    OUTPUT="$2" VERDICT="${3:-pass}" SETUP='{"verb":"relink","found":[]}'; [ $# -lt 4 ] || SETUP="$4"
    phone_lane >/dev/null 2>&1
    PHASE=summary; summary >/dev/null
  )
}
if phone_run green 'RESULT\tPASS\texplore canary: B\t\n'; then ok "phone lane: all PASS and reviewed → the gate exits 0"; else no "phone lane: all PASS and reviewed → the gate exits 0"; fi
if phone_run red 'RESULT\tFAIL\texplore canary: B\tseen\n'; then no "phone lane: a FAIL of the explorer stops the gate"; else ok "phone lane: a FAIL of the explorer stops the gate"; fi
check "phone lane: the explorer's line is a row of the gate's" row "$T/phone-red/results.tsv" FAIL phone "explore canary: B"
if phone_run unread 'RESULT\tPASS\texplore canary: B\t\n' pending; then no "phone lane: a review not done keeps it from green"; else ok "phone lane: a review not done keeps it from green"; fi
check "phone lane: the review is listed for --verdict" bash -c "awk -F'\t' 'NF==4 && \$4==\"review: phone explorer\"' '$T/phone-unread/reviews.tsv' | grep -q ."
phone_run dirty 'RESULT\tPASS\texplore canary: B\t\n' pass '{"verb":"sign-in","found":[{"kind":"canary","detail":"A seen"}]}' && no "phone lane: what a cell's setup brought up stops the gate" || ok "phone lane: what a cell's setup brought up stops the gate"
check "phone lane: … as a row that says what" row "$T/phone-dirty/results.tsv" FAIL phone "explore setup: B-chat-up-6.9"
phone_run unwatched 'RESULT\tPASS\texplore canary: B\t\n' pass '' && no "phone lane: a setup nothing checked is no PASS" || ok "phone lane: a setup nothing checked is no PASS"
check "phone lane: a cell's name misspelt is a FAIL, not a cell less" bash -c "$(printf '. %q; PHONE_EXPLORE=B-chat-up-6.9,B-chat-pu-6.9; phone_cells_wanted | grep -qx "unknown:B-chat-pu-6.9"' "$HERE/phone-explore.sh")"
if phone_run nosetup ''; then no "phone lane: a setup that fails stops the gate"; else ok "phone lane: a setup that fails stops the gate"; fi
check "phone lane: 42 cells, and the quick one is among them" bash -c "$(printf '. %q; PHONE_EXPLORE=full; [ "$(phone_cells_wanted | sort -u | wc -l | tr -d " ")" = 42 ] && phone_cells | grep -qxF "$PHONE_QUICK_CELLS"' "$HERE/phone-explore.sh")"
check "lock: gate.sh's last word is summary, whose exit is the gate's" [ "$(grep -v '^[[:space:]]*$' "$HERE/gate.sh" | tail -1)" = summary ]

# A redirect at the end of a check_row call drops the row it prints, FAIL and all (results.tsv alone had it).
check "phone: no check hides its own row" python3 - "$HERE/phone-cases.sh" "$HERE/phone-explore.sh" <<'PY'
import re, sys
calls = [c for f in sys.argv[1:] for c in re.sub(r"\\\n", " ", open(f).read()).splitlines() if c.lstrip().startswith("check_row ")]
sys.exit(not calls or any(re.search(r">\s*/dev/null\s*$", c) for c in calls))
PY

# ── 4. Nothing the gate starts is heard on this Mac ─────────────────────────
check "silent: the phone's build" grep -q -- '--dart-define=SILENT=1' "$HERE/phone.sh"
check "silent: every VM" bash -c "! grep -hE '^[^#]*tart run ' '$HERE'/*.sh | grep -v parts.test | grep -v -- --no-audio | grep -q ."
check "silent: every browser" bash -c "! grep -hE 'chromium\.launch\(' '$HERE'/*.mjs | grep -v -- --mute-audio | grep -q ."

# The real declarations of this repo, read by the one reader.
. "$HERE/parts.sh"
errs="$(parts_shape_errors "$REPO_ROOT/release-test.json" engine)"
check "the engine's release-test.json is sound${errs:+: $errs}" [ -z "$errs" ]

echo
[ "$fails" = 0 ] && echo "parts: all passed" || echo "parts: $fails failed"
exit "$fails"
