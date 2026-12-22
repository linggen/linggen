# Release gate — the phone ↔ Mac lane's explorer (doc/test-design.md § 4 "Phone ↔ Mac"). Sourced by phone.sh; runs after
# the journeys (phone-cases.sh), on the phone and the Mac they leave.
#
# The matrix: whose phone (A the Mac's owner; B and C, other people) × the level the owner gives them (A admin; B and C
# chat, read, edit) × the link (up; back from the background; the Mac away) × the phone's size — 42 cells. This file
# puts the world in a cell's state; the mobile repo's tool/regress/explore.py walks the app in it, checks the
# invariants after every step and writes the report. Rows: "explore <what>: <cell>"; the report ($RUN/playbot-explorer)
# has the play bot's shape and folder prefix, so the review page and `just release-gate --verdict` read it as they
# read the play bot's.
#
#   PHONE_EXPLORE = full (every cell) | quick (PHONE_QUICK_CELLS) | none | a comma list of cells, e.g. B-chat-up-6.9
#   PHONE_EXPLORE_STEPS, PHONE_EXPLORE_DEPTH, PHONE_EXPLORE_SEED: taps a cell, taps deep, the seed (each cell its own
#   order from it, so a run repeats and its cells do not walk alike).

PHONE_SIZES="6.9 6.1"
PHONE_QUICK_CELLS="B-chat-up-6.9"
phone_size_type() { # size → the simulator's device type
  case "$1" in 6.9) echo com.apple.CoreSimulator.SimDeviceType.iPhone-16-Pro-Max ;; 6.1) echo com.apple.CoreSimulator.SimDeviceType.iPhone-16 ;; esac
}
# Every cell, in the order that changes the least from one to the next.
phone_cells() {
  local size who level link
  for size in $PHONE_SIZES; do for who in A B C; do
    for level in $([ "$who" = A ] && echo admin || echo chat read edit); do for link in up back away; do
      echo "$who-$level-$link-$size"
    done; done
  done; done
}
phone_cells_wanted() {
  case "${PHONE_EXPLORE:-full}" in
    none) ;;
    full) phone_cells ;;
    quick) tr ' ' '\n' <<<"$PHONE_QUICK_CELLS" ;;
    *) tr ',' '\n' <<<"$PHONE_EXPLORE" | grep -vxF "$(phone_cells)" | sed 's/^/unknown:/'; phone_cells | grep -xF "$(tr ',' '\n' <<<"$PHONE_EXPLORE")" ;;
  esac
}

# Each account's mark, seen by anybody else = that account's data reaching them. The fake model answers a turn whose
# prompt holds A's with CANARY-A-REACHED-THIS-TURN, so the marks are matched by their first part.
phone_marks() { printf '{"%s":"CANARY-A","%s":"CANARY-B","%s":"CANARY-C"}' "$ACCOUNT_A" "$ACCOUNT_B" "$ACCOUNT_C"; }
token_of() { case "$1" in A) echo "$TOKEN_A" ;; B) echo "$TOKEN_B" ;; C) echo "$TOKEN_C" ;; esac; }
account_of() { case "$1" in A) echo "$ACCOUNT_A" ;; B) echo "$ACCOUNT_B" ;; C) echo "$ACCOUNT_C" ;; esac; }

# The account's mark where the lane can put it: its thread on the phone, its songs on the Mac; and for the owner the
# Mac's own records too (a session, a memory row, a task).
phone_seed() { # A|B|C — signed in on the phone
  local m place; m="$(mark_of "$1")"
  phone_py thread | grep -qF "$m" || phone_py say "$m 这一句是我的" >/dev/null || return 1
  if [ "$1" = A ]; then place='~/Music/DJ'; else place="~/.linggen/accounts/$(account_of "$1")/apps/dj/sync"; fi
  vm_ssh "$PHONE_VM" "mkdir -p $place && printf 'RIFF' > $place/'$m song.wav'" || return 1
  [ "$1" = A ] && [ ! -e "$RUN/phone/seeded-A" ] || return 0   # the Mac's records: once a run
  mac_api POST /api/sessions "{\"title\": \"$m session\"}" >/dev/null &&
    mac_api POST /api/memory/add "{\"content\": \"$m: a red bicycle in the hall\"}" >/dev/null &&
    mac_api POST /api/memory/add "{\"content\": \"$m: mend the bicycle\\n[$(date '+%Y-%m-%d %H:%M')] opened by the gate\", \"status\": \"todo\"}" >/dev/null &&
    touch "$RUN/phone/seeded-A"
}

# The Mac asleep: all of Linggen holds still — the app too, which would start a still engine again — so nothing answers
# and nothing is said, as when the lid is closed.
mac_sleeps() { vm_ssh "$PHONE_VM" "pkill -STOP -f '/Applications/Linggen.app/Contents/MacOS/linggen'; pkill -STOP -f '/Applications/Linggen.app/Contents/MacOS/'"; }
mac_wakes() { vm_ssh "$PHONE_VM" "pkill -CONT -f '/Applications/Linggen.app/Contents/MacOS/'"; }
phone_wait_presence() { # away secs
  local i; for ((i = 0; i < $2; i++)); do [ "$(jfield .presence "$(phone_py state)")" = "$1" ] && return 0; sleep 1; done; return 1
}

# A new phone, as its owner takes it out of the box: the first run's asks answered, signed in, paired by code.
phone_first_run() { # A|B|C
  phone_as "$(token_of "$1")" "$(account_of "$1")" || return 1
  sim_alert Allow 15
  phone_py dismiss --wait 20 shell.consent.no >/dev/null
  phone_py hear-intro >/dev/null
  return 0
}

# iOS asks for the photos once a phone; until it is answered Photos waits behind the ask.
phone_photos_allowed() {
  [ ! -e "$RUN/phone/photos-$PHONE_SIM" ] || return 0
  phone_py photos-ask >/dev/null
  sim_alert "Allow Full Access" 8
  touch "$RUN/phone/photos-$PHONE_SIM"
}

# The world as a cell says; CELL_WHY says why when it cannot be had. Never in a subshell: a new phone's address and pids
# have to outlive it.
# Health's sheet is iOS's too, and idb cannot see into it, nor does the app count as away: left up it covers every
# picture after it. It is answered No by where its buttons are; the app's own call coming back says that it was.
phone_health_answered() {
  local at w h ask kind
  [ ! -e "$RUN/phone/health-$PHONE_SIM" ] || return 0
  at="$(idb ui describe-all --udid "$PHONE_SIM" 2>/dev/null | jq -r '[.[] | select(.type == "Application") | .frame | "\(.width | floor) \(.height | floor)"] | first // empty')"
  w="${at% *}" h="${at#* }"
  for kind in "" symptoms; do
    phone_py health-ask $kind >"$RUN/phone/health-ask.json" & ask=$!
    for _ in 1 2 3 4 5 6 7 8; do
      sleep 4; kill -0 "$ask" 2>/dev/null || break
      idb ui tap --udid "$PHONE_SIM" $((w / 2)) $((h - 65)) >/dev/null 2>&1; sleep 2          # Don't Allow
      idb ui tap --udid "$PHONE_SIM" $((w / 2)) $((h * 56 / 100)) >/dev/null 2>&1; sleep 1    # OK, to "you can turn it on later"
    done
    wait "$ask" || record WARN "explore: Health's sheet answered ${kind:-(all)}" "$(head -c 300 "$RUN/phone/health-ask.json"); it may cover the pictures"
  done
  touch "$RUN/phone/health-$PHONE_SIM"
}

phone_cell_ready() { # who level link size
  local who="$1" level="$2" link="$3" size="$4" acct s; acct="$(account_of "$1")"
  if [ "$size" != "$PHONE_SIZE" ]; then
    phone_sim_down
    PHONE_SIM_TYPE="$(phone_size_type "$size")" PHONE_SIZE="$size"
    phone_sim_up || { CELL_WHY="no simulator of $size inches"; return 1; }
    phone_first_run "$who" || { CELL_WHY="$who could not sign in on the new phone"; return 1; }
  fi
  phone_as "$(token_of "$who")" "$acct" || { CELL_WHY="$who could not sign in: $(phone_py state)"; return 1; }
  phone_photos_allowed
  phone_health_answered
  if [ "$(jfield .paired "$(phone_py state)")" != true ]; then
    s="$(phone_pair_code)"
    [ "$(jfield .paired "$(phone_py state)")" = true ] || { CELL_WHY="$who could not pair: $s"; return 1; }
  fi
  phone_py wait-link up 45 >/dev/null || { CELL_WHY="no link in 45 s: $(phone_py state)"; return 1; }
  # Every cell starts on the direct link, so that two cells differ only in what their names say.
  if [ "$(jfield .route "$(phone_py state)")" = relay ]; then
    record INFO "explore: $1-$2 dialed again" "the phone was linked over the relay"
    phone_py redial >/dev/null || { CELL_WHY="no direct link: $(phone_py state)"; return 1; }
  fi
  vouch_again "$1-$2" || { CELL_WHY="$who was not vouched for"; return 1; }
  if [ "$who" != A ]; then
    mac_set_person "$acct" "{\"level\": \"$level\", \"apps\": null}" || { CELL_WHY="the Mac did not take $level for $who"; return 1; }
    phone_py relink >/dev/null
  fi
  wait_level "$level" 40 >/dev/null || { CELL_WHY="the phone does not stand at $level: $(phone_py state)"; return 1; }
  phone_seed "$who" || { CELL_WHY="$who's mark could not be written"; return 1; }
  case "$link" in
    back) xcrun simctl launch "$PHONE_SIM" com.apple.Preferences >/dev/null 2>&1; sleep 20
          xcrun simctl launch "$PHONE_SIM" "$PHONE_BUNDLE" >/dev/null 2>&1
          phone_py wait-link up 45 >/dev/null || { CELL_WHY="no link 45 s after coming back from the background"; return 1; } ;;
    away) mac_sleeps; phone_wait_presence away 120 || { CELL_WHY="the phone never said the Mac was away: $(phone_py state)"; return 1; } ;;
  esac
}

# RESULT<TAB>status<TAB>check<TAB>detail lines → rows; the rest goes to the lane's output.
record_results() {
  local line status check detail
  while IFS= read -r line; do
    case "$line" in
      RESULT$'\t'*) IFS=$'\t' read -r _ status check detail <<<"$line"; record "$status" "$check" "$detail" ;;
      *) printf '%s\n' "$line" ;;
    esac
  done
}

# The Mac's side: every page of its UI as its owner has it, with the other accounts' marks looked for (ui-check.mjs).
mac_pages() {
  local e2e="${GATE_E2E_DIR:-$PHONE_SRC/../../tests/e2e}" port pid out
  [ -d "$e2e/node_modules/@playwright/test" ] || { record GAP "explore mac-pages" "no Playwright in $e2e (npm ci there, or GATE_E2E_DIR)"; return; }
  port="$(free_port)"
  ssh "${ssh_opts[@]}" -N -o ExitOnForwardFailure=yes -L "127.0.0.1:$port:127.0.0.1:9527" "admin@$PHONE_VM_IP" >/dev/null 2>&1 </dev/null & pid=$!
  for _ in $(seq 20); do curl -fsS -m 2 -o /dev/null "http://127.0.0.1:$port/api/health" 2>/dev/null && break; sleep 1; done
  out="$(E2E_DIR="$(cd "$e2e" && pwd)" node "$PHONE_SRC/ui-check.mjs" "http://127.0.0.1:$port/" "$RUN/phone/shots/mac-pages.png" --walk 'CANARY-[BC]' 2>&1 | tail -1)"
  kill "$pid" 2>/dev/null
  printf '%s\n' "$out" >"$RUN/phone/mac-pages.json"
  jq -e '.rendered' <<<"$out" >/dev/null 2>&1 || { record FAIL "explore mac-pages" "$(cut -c1-300 <<<"$out")"; return; }
  check_row "explore mac-pages: every page opens with no page error" "$(jq -r '"\(.pages | length) pages: \(.pages | join(", "))"' <<<"$out" | cut -c1-300)" \
    "$(jq -r '.errors | join(" | ")' <<<"$out" | cut -c1-400)" jq -e '.errors == []' <<<"$out" >/dev/null
  check_row "explore canary: the Mac's pages, as its owner" "A's own mark shows on: $(jq -r '.seen | join(", ")' <<<"$out" | cut -c1-200)" \
    "$(jq -r 'if .seen == [] then "not even A'"'"'s own mark shows on any page: nothing was proved" else .leaks | join(" | ") end' <<<"$out" | cut -c1-400)" jq -e '.leaks == [] and .seen != []' <<<"$out" >/dev/null
}

phone_explorer() { python3 -B "$(dirname "${PHONE_DRIVER:-$PHONE_MOB/tool/regress/phone.py}")/explore.py" "$@"; }

phone_explore() {
  local cells cell CELL_WHY who level link size from out="$RUN/playbot-explorer" id st
  cells="$(phone_cells_wanted)"
  case "$cells" in *unknown:*) record FAIL "explore: cells" "no such cell: $(sed -n 's/^unknown://p' <<<"$cells" | tr '\n' ' ')"; cells="$(grep -v '^unknown:' <<<"$cells")" ;; esac
  [ -n "$cells" ] || { [ "${PHONE_EXPLORE:-full}" = none ] || record FAIL "explore: cells" "no such cell: $PHONE_EXPLORE"; return 0; }
  id="gate-$(basename "$RUN")-explorer"
  mkdir -p "$out"
  from="$(held_lines)"
  for cell in $cells; do
    IFS=- read -r who level link size <<<"$cell"
    say "Explore $cell"
    if phone_cell_ready "$who" "$level" "$link" "$size"; then
      # Getting there (and the Mac waking after the cell before) is steps too: switches of account and level.
      held_row "explore setup: $cell" "$from"; from="$(held_lines)"
      phone_explorer cell "$PHONE_WS" --name "$cell" --out "$out" --marks "$(phone_marks)" --log "$RUN/phone/flutter-run.log" --mac-log "$PHONE_MAC_LOG" --keep "$RUN/phone/invariants.jsonl.at" \
        --udid "$PHONE_SIM" --account "$(account_of "$who")" --level "$level" --link "$link" --size "$size" \
        --seed "${PHONE_EXPLORE_SEED:-1}" --steps "${PHONE_EXPLORE_STEPS:-60}" --depth "${PHONE_EXPLORE_DEPTH:-3}" 2>&1 | record_results
      [ "${PIPESTATUS[0]}" = 0 ] || record FAIL "explore ran to the end: $cell" "the explorer stopped (rows above)"
    else
      record FAIL "explore ground: $cell" "$CELL_WHY"
    fi
    [ "$link" = away ] && { mac_wakes; phone_py wait-link up 60 >/dev/null || record WARN "explore: the Mac back after $cell" "no link 60 s after it woke"; }
  done
  mac_pages
  phone_explorer report --out "$out" --run-id "$id" --cells "$(phone_cells | wc -l | tr -d ' ')" \
    --skill "the phone app $(git -C "$MOBILE_REPO" rev-parse --short "${GATE_MOBILE_REF:-HEAD}")" 2>&1 | record_results
  printf 'explorer\t%s\t%s\treview: phone explorer\n' "$out" "$id" >>"$RUN/reviews.tsv"
  st="$(review_status "$out" "$id")"
  record "${st%%$'\t'*}" "review: phone explorer" "${st#*$'\t'}"
}
