# Release gate — the phone ↔ Mac lane's cases (the case list: doc/test-design.md § 4 "Phone ↔ Mac"; the agreed cases are
# A phone alone, B find and pair, C the link, D after connecting by level, E data follows the account, F apps across the
# two, G releases). Sourced by phone.sh, which brings the site, the VM and the simulator up and tears them down.
#
# One run is one story on one phone and one Mac: each case starts from the state the case before it left (said at each
# case), so PHONE_CASE_ORDER is the order they must run in. A case that finds its starting state missing writes one GAP
# row ("not run: …") instead of a row of FAILs. Every case leaves its evidence under $RUN/phone: shots/<id>.png (the
# phone's screen at its end), logs/<id>-phone.log and logs/<id>-mac.log (the lines each side's log gained during it),
# and three rows: the invariants held after every step (the mobile repo's invariants.py), and on those lines no ERROR or
# panic on the Mac, no exception or overflow on the phone.
#
# The phone's side (what the app holds, its labels and routes) is the mobile repo's tool/regress/phone.py; the Mac's is
# read here, over SSH on the VM's own loopback — which is "at this Mac" for the engine, so the owner's settings routes
# answer there. Every turn on either side runs on the gate's fake model (scripts/gate/fake-model.yaml): its words are
# fixed, so a case checks what Ling was given and what each side did, never what she says.

PHONE_CASE_ORDER="A1 A3 A2 A4 B2 D6 F1 F3 F2 C1 C2 C4 E3 B6 B5 B4 B3 D1 D3 E1 E2 D4 D5 E4 F4 G2 B1 C3 G1"

phone_py() { PHONE_LOG="$RUN/phone/flutter-run.log" PHONE_MAC_LOG="$PHONE_MAC_LOG" PHONE_INVARIANTS="$RUN/phone/invariants.jsonl" PHONE_MARKS="$(phone_marks)" python3 -B "${PHONE_DRIVER:-$PHONE_MOB/tool/regress/phone.py}" "$PHONE_WS" "$@"; }
phone_shot() { mkdir -p "$RUN/phone/shots"; xcrun simctl io "$PHONE_SIM" screenshot "$RUN/phone/shots/$1.png" >/dev/null 2>&1; }
vm_log_lines() { vm_ssh "$PHONE_VM" "sed 's/\x1b\[[0-9;]*m//g' ~/.linggen/logs/linggen.* 2>/dev/null | wc -l" | tr -d ' '; }
vm_log_since() { vm_ssh "$PHONE_VM" "sed 's/\x1b\[[0-9;]*m//g' ~/.linggen/logs/linggen.* 2>/dev/null | tail -n +$(( $1 + 1 ))"; }
jfield() { jq -r "$1 | if . == null then \"\" else tostring end" <<<"$2" 2>/dev/null; }  # false stays "false"
# The Mac's own routes, as someone at the Mac: the VM's loopback. Prints the body; fails on an HTTP error.
mac_api() { # method path [json body]
  vm_ssh "$PHONE_VM" "curl -fsS -m 20 -X $1 'http://127.0.0.1:9527$2' -H 'content-type: application/json' ${3:+--data-binary @-}" <<<"${3:-}"
}
# A memory row through the Mac's own route. An engine just started answers 502 until its embedder is warm: a minute and
# a half on a busy host (seen 2026-12-22).
mac_remember() { # json body
  local i; for ((i = 0; i < 18; i++)); do mac_api POST /api/memory/add "$1" >/dev/null 2>&1 && return 0; sleep 10; done; return 1
}
# The row for a check: PASS when the test command holds, else FAIL with the detail.
check_row() { # check detail-on-pass detail-on-fail command… (its output is dropped here: a redirect at the call would drop the row)
  local name="$1" good="$2" bad="$3"; shift 3
  if "$@" >/dev/null; then record PASS "$name" "$good"; else record FAIL "$name" "$bad"; fi
}
# Not run: the state this case starts from is not there. One GAP row; the case returns 2.
not_run() { record GAP "$CASE: not run" "$1"; return 2; }
# This run's own mark in A's data: seen anywhere B or C can look, it is A's data reaching them.
mark_of() { printf 'CANARY-%s-%s' "$1" "$(basename "$RUN" | tr -cd '0-9')"; }   # A|B|C
canary_a() { mark_of A; }

phone_wanted() { # id
  case "${PHONE_CASES:-all}" in
    all) return 0 ;;
    none) return 1 ;;
  esac
  case ",$PHONE_CASES," in *",$1,"*) return 0 ;; esac
  return 1
}

# What the invariants (invariants.py, after every verb) found since line [from] of their file, as one row [name]; the
# logs' own findings are the caller's when it has rows for them ([skip], a jq list of kinds). No step checked, or a
# file that cannot be read, is a FAIL: neither says anything held.
held_lines() { cat "$RUN/phone/invariants.jsonl" 2>/dev/null | wc -l | tr -d ' '; }
held_row() { # name from [skip]
  local steps held
  steps=$(( $(held_lines) - $2 ))
  [ "$steps" -gt 0 ] || { record FAIL "$1" "no step was checked"; return; }
  held="$(tail -n +"$(($2 + 1))" "$RUN/phone/invariants.jsonl" | jq -rs --argjson skip "${3:-[]}" \
    '[.[] | .verb as $v | .found[] | select(.kind as $k | $skip | index($k) | not) | "\(.kind) after \($v): \(.detail)"] | unique | .[:3] | join(" | ")' 2>&1)" \
    || held="invariants.jsonl could not be read: $held"
  held="$(tr '\n\t' '  ' <<<"$held")"; held="${held% }"
  if [ -z "$held" ]; then record PASS "$1" "$steps steps"; else record FAIL "$1" "$(cut -c1-600 <<<"$held") (invariants.jsonl)"; fi
}

# One case: its body (case_<id>), then its shot, its log lines and the two log rows.
phone_case() { # id
  local id="$1" dir="$RUN/phone" pfrom mfrom hfrom rc mac_err phone_err
  CASE="$id"
  mkdir -p "$dir/shots" "$dir/logs"
  pfrom="$(wc -l <"$dir/flutter-run.log" | tr -d ' ')"
  mfrom="$(vm_log_lines)"
  hfrom="$(held_lines)"
  say "Case $id"
  "case_$id"
  rc=$?
  [ "$rc" = 2 ] || phone_py look >/dev/null   # the screen the case ends on is checked too, whatever its verbs were
  phone_shot "$id"
  tail -n +"$((pfrom + 1))" "$dir/flutter-run.log" >"$dir/logs/$id-phone.log"
  mac_err=""
  [ "${mfrom:-0}" -gt 0 ] && vm_log_since "$mfrom" >"$dir/logs/$id-mac.log" 2>/dev/null || mac_err="the Mac's log could not be read"
  [ "$rc" = 2 ] && return 0
  # What the step checks of the phone's verbs found (invariants.py); the logs have the two rows below.
  held_row "$id: the invariants held after every step" "$hfrom" '["exception", "mac-error"]'
  [ -n "$mac_err" ] || mac_err="$(grep -E ' ERROR |panicked' "$dir/logs/$id-mac.log" | head -3 | cut -c1-200 | tr '\n' ' ')"
  [ -z "$mac_err" ] && record PASS "$id: no ERROR or panic in the Mac's log" "" || record FAIL "$id: no ERROR or panic in the Mac's log" "$mac_err (logs/$id-mac.log)"
  phone_err="$( { python3 -B "$(dirname "${PHONE_DRIVER:-$PHONE_MOB/tool/regress/phone.py}")/invariants.py" exceptions "$dir/logs/$id-phone.log" || echo "invariants.py could not read it"; } | head -3 | cut -c1-200 | tr '\n' ' ')"
  [ -z "$phone_err" ] && record PASS "$id: no exception or overflow in the phone's log" "" || record FAIL "$id: no exception or overflow in the phone's log" "$phone_err (logs/$id-phone.log)"
}

phone_cases() { local id; for id in $PHONE_CASE_ORDER; do phone_wanted "$id" && phone_case "$id"; done; return 0; }
phone_cases_not_run() { local id; for id in $PHONE_CASE_ORDER; do phone_wanted "$id" && record GAP "$id: not run" "$1"; done; return 0; }

# Answer the iOS alert on screen (not the app's: taps through the VM service pass under it) by its button's label,
# through idb's accessibility tree. Waits up to [secs] for it; false when none showed.
sim_alert() { # label [secs]
  local at i
  for ((i = 0; i < ${2:-10}; i++)); do
    at="$(idb ui describe-all --udid "$PHONE_SIM" 2>/dev/null | jq -r --arg l "$1" \
      '[.[] | select(.AXLabel == $l) | .frame | "\((.x + .width / 2) | floor) \((.y + .height / 2) | floor)"] | first // empty')"
    [ -n "$at" ] && { idb ui tap --udid "$PHONE_SIM" ${at% *} ${at#* } >/dev/null 2>&1; sleep 1; return 0; }
    sleep 1
  done
  return 1
}

# iOS asks for the photos once a phone; until it is answered Photos waits behind the ask. The alert took past ten seconds
# on a busy host (2026-12-22, D6), so an ask nobody saw is said, not taken for access given.
phone_photos_allowed() {
  [ ! -e "$RUN/phone/photos-$PHONE_SIM" ] || return 0
  phone_py photos-ask >/dev/null
  if sim_alert "Allow Full Access" 60; then touch "$RUN/phone/photos-$PHONE_SIM"
  else record WARN "phone: the photo access ask" "no iOS alert in 60 s"; fi
}

# The phone signed in as an account, switching to it when it is another (the token seam stands in for the sheets).
phone_as() { # token account
  local s
  [ "$(jfield .account "$(phone_py state)")" = "$2" ] && return 0
  s="$(phone_py sign-in "$1")"
  [ "$(jfield .account "$s")" = "$2" ]
}

# ═══ A. Phone alone (no Mac) ════════════════════════════════════════════════

# A1 — fresh install, signed in as C (never signed in anywhere): no card; Ling introduces herself in the thread by
# itself and asks the name; with the name given and a question asked, the survey. (The card is for an account new to a
# phone already used: A2, E3.) Starts from the fresh simulator; leaves C signed in, mid-welcome.
# She is introducing herself, or her welcome card stands: one new here (since 2026-12-24 she begins by herself after a sign-in).
welcomed() { jq -e '.stage == "welcome" and (.introducing or .card == "newcomer")' <<<"$1" >/dev/null; }
case_A1() {
  local s w
  s="$(phone_py state)"
  [ "$(jfield .signed_in "$s")" = false ] || { not_run "the phone is not a fresh install (signed in as $(jfield .account "$s"))"; return; }
  s="$(phone_py sign-in "$TOKEN_C")"
  [ "$(jfield .account "$s")" = "$ACCOUNT_C" ] || { record FAIL "A1: C signs in on a fresh install" "$s"; return 1; }
  # A first run's own asks, as a person meets them: iOS's notification alert, then the usage question (declined).
  sim_alert Allow 15 || record INFO "A1: the notification ask" "no iOS alert showed after the sign-in"
  s="$(phone_py dismiss --wait 20 shell.consent.no)"
  [ "$(jq '.closed | length' <<<"$s")" = 1 ] || record INFO "A1: the usage question" "did not show within 20 s"
  sleep 2
  w="$(phone_py welcome)"
  phone_shot A1-01-opening
  check_row "A1: a first install opens on the thread, no welcome card" "card $(jfield .card "$w"), stage $(jfield .stage "$w")" "$w" \
    [ "$(jfield .card_on_screen "$w")" = false ]
  s="$(phone_py hear-intro)"
  phone_shot A1-02-intro
  check_row "A1: Ling introduces herself by herself" "stage $(jfield .stage "$s") · $(jq -c '[.lines[]? | select(.role != "user") | .speaker] ' <<<"$s")" "$s" \
    jq -e '.stage == "asking" and .tapped == false and ([.lines[]? | select(.role == "yinyue" and (.speaker // "ling") == "ling")] | length) >= 1' <<<"$s"
  w="$(phone_py welcome)"
  # The first day is one question about them; their name is a row of a later day (newcomer.dart nameOffered).
  check_row "A1: then one question about them, and no name asked on the first day" "" "$w" jq -e '.survey_offered == true and .name_offered == false' <<<"$w"
  phone_py tap-label welcome.skip >/dev/null
  for _ in 1 2 3 4 5; do w="$(phone_py welcome)"; [ "$(jfield .survey_offered "$w")" = false ] && break; sleep 2; done
  phone_shot A1-03-skipped
  check_row "A1: the question skipped is not asked again" "questions left $(jq -c .strip <<<"$w")" "$w" jq -e '.survey_offered == false' <<<"$w"
}

# A3 — Start over on C: the thread empties and the welcome does not come back. Leaves C with an empty thread.
case_A3() {
  local s w
  [ "$(jfield .account "$(phone_py state)")" = "$ACCOUNT_C" ] || { not_run "the phone is not signed in as C (A1)"; return; }
  s="$(phone_py start-over)"
  check_row "A3: Start over empties C's thread" "" "$s" [ "$(jfield .ok "$s")" = true ]
  w="$(phone_py welcome)"
  check_row "A3: no welcome again after Start over" "card $(jfield .card "$w"), stage $(jfield .stage "$w")" "$w" \
    jq -e '.card != "newcomer" and .card_on_screen == false' <<<"$w"
}

# A2 — accounts on one phone. A arrives on the phone C has used: new on this phone, A is welcomed (the welcome is the
# account's, not the phone's). A writes its first line (A's mark) → A has history. Back to C → C's thread, nothing of
# A's, no welcome. Back to A → no welcome, A's line is A's. Leaves A signed in, A's mark in A's thread.
case_A2() {
  local s w t mark; mark="$(canary_a)"
  [ "$(jfield .account "$(phone_py state)")" = "$ACCOUNT_C" ] || { not_run "the phone is not signed in as C (A1)"; return; }
  phone_as "$TOKEN_A" "$ACCOUNT_A" || { record FAIL "A2: switch to A" "$(phone_py state)"; return 1; }
  sleep 2
  w="$(phone_py welcome)"
  phone_shot A2-01-a-arrives
  check_row "A2: A, new on this phone, is welcomed (not C's record)" "card $(jfield .card "$w")" "$w" \
    welcomed "$w"
  s="$(phone_py say "$mark 记住这一句")"
  t="$(phone_py thread)"
  check_row "A2: A's own line is in A's thread" "" "$s" jq -e --arg m "$mark" '[.lines[] | select(.text | contains($m))] | length >= 1' <<<"$t"
  phone_as "$TOKEN_C" "$ACCOUNT_C" || { record FAIL "A2: switch back to C" "$(phone_py state)"; return 1; }
  t="$(phone_py thread)"; w="$(phone_py welcome)"
  phone_shot A2-02-back-to-c
  check_row "A2: back on C, nothing of A's in C's thread" "$(jq '.lines | length' <<<"$t") lines" "$(jq -c '.lines' <<<"$t" | cut -c1-200)" \
    jq -e --arg m "$mark" '.ok and ([.lines[] | select(.text | contains($m))] | length == 0)' <<<"$t"
  check_row "A2: back on C, no welcome" "card $(jfield .card "$w")" "$w" jq -e '.card != "newcomer"' <<<"$w"
  phone_as "$TOKEN_A" "$ACCOUNT_A" || { record FAIL "A2: switch back to A" "$(phone_py state)"; return 1; }
  t="$(phone_py thread)"; w="$(phone_py welcome)"
  check_row "A2: back on A, no welcome and A's thread is A's" "card $(jfield .card "$w") · A's line kept" "$w $(jq -c '.lines' <<<"$t" | cut -c1-160)" \
    jq -e --arg m "$mark" --argjson w "$w" '$w.card != "newcomer" and ([.lines[] | select(.text | contains($m))] | length >= 1)' <<<"$t"
}

# A4 — build N over build N-1 with data.
case_A4() {
  record GAP "A4: install over the last phone build keeps data" "no N-1 phone build at hand in the lane (a debug build of the last TestFlight's commit, installed and used before this one, is not made yet)"
  return 2
}

# ═══ B. Find and pair ══════════════════════════════════════════════════════

# B2 — pair by code as A. Starts from any account on an unpaired phone; leaves A paired at admin, linked.
case_B2() {
  local s target from code codes info dev mac_from i
  mkdir -p "$RUN/phone/shots"
  s="$(phone_py sign-in "$TOKEN_A")"
  [ "$(jfield .account "$s")" = "$ACCOUNT_A" ] || { record FAIL "B2: phone signed in as A" "$s"; return 1; }
  record PASS "B2: phone signed in as A" "account $ACCOUNT_A through the local site (the token seam stands in for the Apple/Google sheet)"
  phone_py dismiss >/dev/null
  phone_shot b2-01-signed-in
  phone_py open-pair >/dev/null || { phone_shot b2-02-no-sheet; record FAIL "B2: pair sheet opens" "no sheet (shots/b2-02-no-sheet.png)"; return 1; }
  phone_shot b2-02-pair-sheet
  # Pair with the VM by its address only — never with anything on this Mac (its own engine answers on 9527 too).
  target="$PHONE_VM_IP:9527"
  if ifconfig | awk '/inet /{print $2}' | grep -qxF "$PHONE_VM_IP"; then
    record FAIL "B2: pair target is the VM" "$PHONE_VM_IP is this Mac's own address"; return 1
  fi
  from="$(vm_log_lines)"
  s="$(phone_py pair-address "$target")"
  phone_shot b2-03-code-step
  if [ "$(jfield .needs_code "$s")" != true ] || [ "$(jfield .pending_mac "$s")" != "$PHONE_MAC_NAME" ]; then
    record FAIL "B2: the Mac asks for a code" "$s"; return 1
  fi
  record PASS "B2: the Mac asks for a code" "the sheet names '$(jfield .pending_mac "$s")' · $(jfield .pending_account "$s")"
  codes="$(vm_log_since "$from" | grep -o '\[pair\] code [0-9]*' | awk '{print $3}')"
  code="$(head -1 <<<"$codes")"
  [ -n "$code" ] || { record FAIL "B2: the Mac shows the code" "no [pair] code line in the Mac's log"; return 1; }
  s="$(phone_py enter-code "$code")"
  phone_shot b2-04-after-code
  [ "$(jfield .paired "$s")" = true ] && [ -z "$(jfield .error "$s")" ] \
    || { record FAIL "B2: paired by the code" "$s"; return 1; }
  record PASS "B2: paired by the code" "host $(jfield .host "$s")"
  # The link and the phone's standing, within the link budget (MacDial's 30 s).
  for ((i = 0; i < 30; i++)); do
    s="$(phone_py state)"
    [ "$(jfield .link "$s")" = true ] && [ "$(jfield .level "$s")" = admin ] && [ "$(jfield .unverified "$s")" = false ] && break
    sleep 1
  done
  phone_shot b2-05-connected
  [ "$(jfield .link "$s")" = true ] && [ "$(jfield .level "$s")" = admin ] \
    && record PASS "B2: link up, the phone stands at admin" "${i}s · level $(jfield .level "$s"), unverified $(jfield .unverified "$s")" \
    || record FAIL "B2: link up, the phone stands at admin" "after 30 s: $s"
  # One go: one code, and no second code step after it.
  codes="$(vm_log_since "$from" | grep -c '\[pair\] code [0-9]*')"
  [ "$codes" = 1 ] && [ "$(jfield .needs_code "$s")" = false ] \
    && record PASS "B2: connected in one go" "one code" \
    || record FAIL "B2: connected in one go" "$codes codes shown; needs_code $(jfield .needs_code "$s")"
  # The relay vouched for A through the local site.
  mac_from="$(vm_log_since "$from")"
  grep -q 'account vouched: true' <<<"$mac_from" && grep -q "POST /api/signaling/.*/offer 200" "$RUN/phone/site.log" \
    && record PASS "B2: the relay vouched for A" "paired-device offer through the local site, account vouched" \
    || record FAIL "B2: the relay vouched for A" "no vouched offer (Mac log / $RUN/phone/site.log)"
  # The Mac's side: it lists the phone, A's, standing at admin.
  info="$(vm_ssh "$PHONE_VM" 'curl -fsS -m 5 http://127.0.0.1:9527/api/pair/info')"
  printf '%s\n' "$info" | jq . >"$RUN/phone/shots/b2-mac-pair-info.json" 2>/dev/null
  dev="$(jq -c --arg n "$PHONE_SIM_NAME" '[.devices[] | select(.name == $n)]' <<<"$info" 2>/dev/null)"
  if [ "$(jq length <<<"$dev")" = 1 ] && [ "$(jq -r '.[0].level' <<<"$dev")" = admin ] && [ "$(jq -r '.[0].whose' <<<"$dev")" = owner ] \
     && [ "$(jq -r '.[0].verified' <<<"$dev")" = true ] && [ "$(jq -r '.[0].account.id' <<<"$dev")" = "$ACCOUNT_A" ]; then
    record PASS "B2: the Mac lists the phone as A's, at admin" "$(jq -r '.[0] | "\(.name) · \(.whose) · \(.level) · verified \(.verified)"' <<<"$dev")"
  else
    record FAIL "B2: the Mac lists the phone as A's, at admin" "$(head -c 240 <<<"$dev") (shots/b2-mac-pair-info.json)"
  fi
  record INFO "B2: shots" "$RUN/phone/shots (b2-01…05, B2.png; the Mac's screen is not captured: b2-mac-pair-info.json is its device list)"
}

# ── B1 as a reading, and the Mac app's Local Network standing ─────────────────
case_B1() {
  local s names trust
  s="$(phone_py discover)"
  names="$(jq -r '[.macs[]? | "\(.name)@\(.ip)"] | join(", ")' <<<"$s" 2>/dev/null)"
  trust="$(vm_ssh "$PHONE_VM" "sudo -n log show --last 30m --info --predicate 'process == \"mDNSResponder\"' 2>/dev/null | grep -m1 -o \"policy '[a-z]*' for (com.linggen.app)\"")"
  if jq -e --arg n "$PHONE_MAC_NAME" '.macs[]? | select(.name == $n)' <<<"$s" >/dev/null 2>&1; then
    record PASS "B1: 查找 Mac lists the VM's Mac by its own name" "$names"
  else
    record GAP "B1: 查找 Mac lists the VM's Mac by its own name" "not listed (seen: ${names:-none}); the Mac app's Bonjour record waits on macOS Local Network permission (${trust:-no mDNSResponder line}) that nobody answers in a VM"
  fi
  [ -n "$trust" ] && record WARN "Mac app: Local Network permission" "$trust in a fresh install until the person answers the prompt; the link here rides the VM's gateway address, which the policy lets through"
}



# ── Shared steps ─────────────────────────────────────────────────────────────
# The Mac's device row for this simulator, or nothing.
mac_phone_row() { mac_api GET /api/pair/info | jq -c --arg n "$PHONE_SIM_NAME" '[.devices[]? | select(.name == $n)] | first // empty'; }
# The Mac's person id for an account (People's own key), once a phone of that account has been seen: the account's own
# id once the relay vouched for it, else its device's ("device:<row id>").
mac_person_of() { # account
  local rows; rows="$(mac_api GET /api/pair/info | jq -c --arg a "$1" '[.devices[]? | select(.account.id == $a) | .id]')"
  mac_api GET /api/people | jq -r --arg a "$1" --argjson rows "${rows:-[]}" \
    '[.people[]? | select((.id | contains($a)) or ([.devices[]?.id] - ($rows) | length) < ([.devices[]?.id] | length)) | .id] | first // empty'
}
# Set what the owner allows a person at this Mac (Settings → People's route).
mac_set_person() { # account json
  local id; id="$(mac_person_of "$1")"
  [ -n "$id" ] || return 1
  mac_api PUT "/api/people/$(jq -rn --arg i "$id" '$i|@uri')" "$2" >/dev/null
}
# Count of files under a place in the VM (a person's backup place), or of those whose name holds a word.
mac_files() { vm_ssh "$PHONE_VM" "find $1 -type f -name '*${2:-}*' -not -name '.*' 2>/dev/null | wc -l" | tr -d ' '; }
# Where a person's Photos backup sits on the Mac (storage-spec.md § Accounts): the home account's in the Media pipeline's
# own folder and the originals' folder; any other account's in its own accounts/<id>/media.
PHOTOS_APP=apple-shifu
A_MEDIA="~/.linggen/skills/$PHOTOS_APP/data/media ~/Pictures/iPhone\\ Backup"
media_of() { printf '~/.linggen/accounts/%s/media' "$1"; }

# Pair by code with the VM, as whoever is signed in (no rows: B2 is the journey that checks each step).
# Pair by the code the Mac shows; how many codes the Mac made meanwhile goes to $RUN/phone/pair-codes.
phone_pair_code() {
  local s from code
  phone_py open-pair >/dev/null || { echo '{"error":"no pair sheet"}'; return 1; }
  from="$(vm_log_lines)"
  s="$(phone_py pair-address "$PHONE_VM_IP:9527")"
  [ "$(jfield .needs_code "$s")" = true ] || { echo "$s"; return 1; }
  code="$(vm_log_since "$from" | grep -o '\[pair\] code [0-9]*' | awk '{print $3}' | tail -1)"
  [ -n "$code" ] || { echo '{"error":"no [pair] code line in the Mac log"}'; return 1; }
  phone_py enter-code "$code"
  sleep 8   # a new code right after a good one is what B3 looks for
  vm_log_since "$from" | grep -c '\[pair\] code [0-9]*' >"$RUN/phone/pair-codes"
}
# Wait until the phone is linked at a level, vouched for (the Mac has checked its account); prints the last state with
# how long it took.
wait_level() { # level|any secs
  local t0=$SECONDS s
  while :; do
    s="$(phone_py state)"
    jq -e --arg l "$1" '.link and .level != null and ($l == "any" or .level == $l) and (.unverified | not)' <<<"$s" >/dev/null && break
    ((SECONDS - t0 >= $2)) && { echo "$s"; return 1; }
    sleep 1
  done
  jq -c --argjson w $((SECONDS - t0)) '. + {waited: $w}' <<<"$s"
}
# A phone paired again in the same app run is not vouched for again (RelayVouch asks once per run and account; the
# B5/B3 "vouched" rows say so). So later cases still run on a vouched phone, ask once more as a fresh start would, and
# say so in an INFO row.
vouch_again() { # case
  [ "$(jfield .unverified "$(phone_py state)")" = true ] || return 0
  record INFO "$1: asked the relay again" "the phone was paired again in this app run and not vouched for; asked as a fresh start would"
  phone_py vouch-again >/dev/null
  local i; for ((i = 0; i < 40; i++)); do [ "$(jfield .unverified "$(phone_py state)")" = false ] && return 0; sleep 1; done
  return 1
}
linked_as() { # account [level] — the phone is linked, signed in as this account (at this level)
  local s; s="$(phone_py state)"
  [ "$(jfield .account "$s")" = "$1" ] && [ "$(jfield .link "$s")" = true ] && { [ -z "${2:-}" ] || [ "$(jfield .level "$s")" = "$2" ]; }
}

# ═══ D. After connecting, by level (A) ═══════════════════════════════════════

# D6 — A at admin: photo backup, DJ and Ling's Mac tools all work. Starts from B2 (A linked at admin).
case_D6() {
  local s n
  linked_as "$ACCOUNT_A" admin || { not_run "the phone is not linked as A at admin (B2)"; return; }
  sleep 5
  n="$(phone_py notices)"
  check_row "D6: right after connecting at admin, no permission line" "" "$(jq -c .notices <<<"$n")" [ "$(jfield .count "$n")" = 0 ]
  s="$(phone_py state)"
  check_row "D6: no app of the owner's is held back as not A's" "" "held back: $(jq -r '.not_yours | join(", ")' <<<"$s")" \
    jq -e '.not_yours | length == 0' <<<"$s"
  # A phone of 3.2 or older is made to connect again once its account is vouched for (`greet_again`): it has them after that.
  for _ in $(seq 1 20); do
    s="$(phone_py mac-tools)"
    jq -e '.tools | length > 0' <<<"$s" >/dev/null && break
    sleep 2
  done
  check_row "D6: Ling is offered the Mac's tools" "$(jq -r '.tools | length' <<<"$s") tools: $(jq -r '.tools[:6] | join(", ")' <<<"$s")" "$s" \
    jq -e '.tools | length > 0' <<<"$s"
  # The roll, opened as the Photos screen does: iOS asks the first time, and the person allows full access.
  phone_photos_allowed
  s="$(phone_py photos-sync)"
  n="$(mac_files "$A_MEDIA" gate-photo)"
  check_row "D6: photo sync puts this run's picture in A's place on the Mac" "phase $(jfield .phase "$s"), $(jfield .indexed "$s") on the roll, $(jfield .uploaded "$s") sent · in A's place: $n" "$s · in A's place: $n" \
    jq -e --argjson n "${n:-0}" '.phase == "done" and .error == null and $n >= 1' <<<"$s"
  s="$(phone_py mac-get /api/skill-sync/dj/items)"
  check_row "D6: the DJ library lists for A" "HTTP $(jfield .status "$s"), $(jq -r '.body.items | length' <<<"$s" 2>/dev/null) items" "$(head -c 240 <<<"$s")" \
    [ "$(jfield .status "$s")" = 200 ]
}

# ═══ C. The link ══════════════════════════════════════════════════════════════

# The engine is back, at this run's site (the env reached the new process too). Rows under the case's name.
mac_back_at_local_site() { # what came back
  if phone_mac_names_live_site; then
    record FAIL "$CASE: the Mac is back on the local site" "after $1 the engine's log names https://linggen.dev"; return 1
  fi
  record PASS "$CASE: the Mac is back on the local site" "after $1, nothing names the live site"
}

# C1 — restart the Mac's engine (its own restart route, as an in-place update does): the phone reconnects by itself
# within 30 s.
# Starts and leaves A linked.
case_C1() {
  local s pid0 pid1 i
  linked_as "$ACCOUNT_A" || { not_run "the phone is not linked as A"; return; }
  pid0="$(vm_ssh "$PHONE_VM" "lsof -nP -iTCP:9527 -sTCP:LISTEN -t | head -1")"
  # The engine's own restart onto the app's binary: what an in-place update does (the shell does not restart an engine
  # that dies; the new process is the restart helper's, not the shell's).
  mac_api POST /api/engine/restart '{"binary": "/Applications/Linggen.app/Contents/MacOS/ling"}' >/dev/null
  for ((i = 0; i < 90; i++)); do
    pid1="$(vm_ssh "$PHONE_VM" "lsof -nP -iTCP:9527 -sTCP:LISTEN -t | head -1")"
    [ -n "$pid1" ] && [ "$pid1" != "$pid0" ] && vm_ssh "$PHONE_VM" "curl -fsS -m 2 http://127.0.0.1:9527/api/health >/dev/null" && break
    sleep 1
  done
  [ -n "$pid1" ] && [ "$pid1" != "$pid0" ] || { record FAIL "C1: the Mac's engine restarts" "pid $pid0 → ${pid1:-none} after 90 s"; return 1; }
  record PASS "C1: the Mac's engine restarts" "pid $pid0 → $pid1 in ${i}s"
  mac_back_at_local_site "the restart"
  s="$(phone_py wait-link up 30)"
  check_row "C1: the phone reconnects by itself within 30 s" "$(jfield .waited "$s")s after the engine answered · level $(jfield .level "$s")" "$s" \
    [ "$(jfield .ok "$s")" = true ]
}

# C2 — the phone app in the background 2 min and back: reconnected, and chat still works. Starts and leaves A linked.
case_C2() {
  local s
  linked_as "$ACCOUNT_A" || { not_run "the phone is not linked as A"; return; }
  xcrun simctl launch "$PHONE_SIM" com.apple.Preferences >/dev/null 2>&1 \
    || { record FAIL "C2: the app goes to the background" "simctl could not bring Settings to the front"; return 1; }
  sleep 120
  xcrun simctl launch "$PHONE_SIM" "$PHONE_BUNDLE" >/dev/null 2>&1
  s="$(phone_py wait-link up 30)"
  check_row "C2: back from 2 min in the background, the link is up" "$(jfield .waited "$s")s · level $(jfield .level "$s")" "$s" \
    [ "$(jfield .ok "$s")" = true ]
  s="$(phone_py say gate-ping)"
  check_row "C2: chat still works" "Ling answered" "$(head -c 300 <<<"$s")" \
    jq -e '[.lines[]? | select(.text == "GATE-PONG-7731")] | length >= 1' <<<"$s"
  s="$(phone_py mac-get /api/health)"
  check_row "C2: the Mac answers over the link" "HTTP $(jfield .status "$s")" "$(head -c 200 <<<"$s")" [ "$(jfield .status "$s")" = 200 ]
}

# C4 — quit the Mac app: the phone says the Mac is away; reopen it: back, with no new pairing. Starts and leaves A
# linked. Quitting Linggen.app may leave its engine running (the engine is a background service by design); the row
# says so, and the engine is then stopped too, so the Mac is away as when the person quits and the Mac sleeps.
case_C4() {
  local s host0 from i
  linked_as "$ACCOUNT_A" || { not_run "the phone is not linked as A"; return; }
  host0="$(jfield .host "$(phone_py state)")"
  vm_ssh "$PHONE_VM" "osascript -e 'tell application \"Linggen\" to quit' >/dev/null 2>&1; sleep 5; \
    pgrep -f '/Applications/Linggen.app/Contents/MacOS/' >/dev/null && pkill -TERM -f '/Applications/Linggen.app/Contents/MacOS/linggen' ; sleep 3; true"
  if vm_ssh "$PHONE_VM" "curl -fsS -m 2 http://127.0.0.1:9527/api/health >/dev/null"; then
    record INFO "C4: quitting Linggen.app" "its engine kept running; stopping it too"
    vm_ssh "$PHONE_VM" "pkill -TERM -f '/Applications/Linggen.app/Contents/MacOS/ling' ; sleep 3; pkill -KILL -f '/Applications/Linggen.app/Contents/MacOS/' ; true"
  else
    record INFO "C4: quitting Linggen.app" "the engine stopped with it"
  fi
  for ((i = 0; i < 120; i++)); do
    s="$(phone_py state)"
    [ "$(jfield .presence "$s")" = away ] && break
    sleep 1
  done
  phone_shot C4-01-away
  check_row "C4: the phone says the Mac is away" "${i}s after the quit" "after 120 s: presence $(jfield .presence "$s"), link $(jfield .link "$s")" \
    [ "$(jfield .presence "$s")" = away ]
  from="$(vm_log_lines)"
  phone_mac_open || { record FAIL "C4: reopen the Mac app" "no engine health 90 s after opening Linggen.app"; return 1; }
  mac_back_at_local_site "the reopen"
  s="$(phone_py wait-link up 60)"
  check_row "C4: reopened, the phone is back with no new pairing" "$(jfield .waited "$s")s · host $(jfield .host "$s") · no code shown" \
    "$(head -c 300 <<<"$s") · codes shown: $(vm_log_since "$from" | grep -c '\[pair\] code')" \
    test "$(jfield .ok "$s")" = true -a "$(jfield .host "$s")" = "$host0" -a "$(vm_log_since "$from" | grep -c '\[pair\] code')" = 0
}

# C3 — one of the phone's addresses is one the Mac cannot answer (a second network, a cellular address): the link holds on
# the other. The phone's own checks reach the VM a second time, from an address the VM has no way back to (far_sender).
# Starts from any linked phone and leaves it linked. The relay half is a GAP.
case_C3() {
  local s
  [ "$(jfield .link "$(phone_py state)")" = true ] || { not_run "the phone is not linked"; return; }
  vm_ssh "$PHONE_VM" "sudo -n route -n add -host $PHONE_FAR 127.0.0.1 -reject" >/dev/null || { record FAIL "C3: the VM's route" "could not be set"; return 1; }
  vm_ssh "$PHONE_VM" "cat >/tmp/far-sender.pl" <<<"$FAR_SENDER"
  s="$(phone_py redial "$(printf '%q ' ssh "${ssh_opts[@]}" "admin@$PHONE_VM_IP" "sudo -n perl /tmp/far-sender.pl $PHONE_FAR $PHONE_VM_IP")")"
  vm_ssh "$PHONE_VM" "sudo -n route -n delete -host $PHONE_FAR" >/dev/null
  check_row "C3: control — the Mac was asked from an address it cannot answer" "$(jfield .sent "$s") checks from $PHONE_FAR" "$(head -c 400 <<<"$s")" \
    [ "$(jfield .sent "$s")" -gt 0 ]
  check_row "C3: an address the Mac cannot reach does not end the link" "one link, still up 20 s later" "$(jfield .error "$s") · links made: $(jfield .links "$s")" \
    [ "$(jfield .ok "$s")" = true ]
  phone_py redial >/dev/null
  record GAP "C3: LAN path refused → the link comes over the relay" "the local site has no TURN, so a relay path cannot be told from the LAN's"
}
PHONE_FAR=203.0.113.9   # TEST-NET-3: nobody's address
# In the VM, as root: each line `port hex` on stdin goes to this Mac's own port as a datagram from the first address.
FAR_SENDER='use Socket; my ($from, $to) = @ARGV; $| = 1;
socket(my $s, PF_INET, SOCK_RAW, 255) or die "socket: $!"; setsockopt($s, 0, 2, pack("i", 1)) or die "hdrincl: $!";
while (<STDIN>) { my ($port, $hex) = split; my $d = pack("H*", $hex); my $n = 28 + length $d;
  my $ip = pack("CCSnSCCna4a4", 0x45, 0, $n, 7, 0, 64, 17, 0, inet_aton($from), inet_aton($to));
  send($s, $ip . pack("nnnn", 50000, $port, 8 + length $d, 0) . $d, 0, sockaddr_in(0, inet_aton($to))) or print STDERR "send: $!\n"; }'

# ═══ E. Data follows the account (switching on a linked phone) ══════════════

# E3 — on one phone linked as A, switch to B: the Mac's standing, tools and readings of A are gone at once; B, new on
# this phone, is welcomed though the phone is paired to A's Mac (a Mac ends the welcome only when it is the account's
# own). Switch back: A's return. First it seeds A's mark on the Mac (a session titled with it, a memory row) and
# checks A may open that session — the control for E1/E2. Starts and leaves A linked.
case_E3() {
  local s mark a_tools b_tools w i; mark="$(canary_a)"
  linked_as "$ACCOUNT_A" admin || { not_run "the phone is not linked as A at admin"; return; }
  # A's mark on the Mac: a session of A's (its id kept for E2) and a memory row, through the Mac's own routes.
  s="$(mac_api POST /api/sessions "{\"title\": \"$mark A's session\"}")"
  jfield .id "$s" >"$RUN/phone/a-session"
  mac_remember "{\"content\": \"$mark: A keeps a red bicycle in the hall\"}" \
    || record WARN "E3: A's mark on the Mac" "could not write A's memory row through the Mac's own route"
  s="$(phone_py mac-get "/api/sessions/permission?session_id=$(cat "$RUN/phone/a-session")")"
  check_row "E3: control — A's phone may open A's session on the Mac" "HTTP $(jfield .status "$s")" "$(head -c 200 <<<"$s")" [ "$(jfield .status "$s")" = 200 ]
  a_tools="$(phone_py mac-tools | jq -c '.tools | sort')"
  s="$(phone_py state)"
  check_row "E3: control — as A the phone stands as the Mac's owner" "own Mac · admin · $(jq length <<<"$a_tools") Mac tools" "$s" \
    [ "$(jfield .own_mac "$s")" = true ]
  phone_as "$TOKEN_B" "$ACCOUNT_B" || { record FAIL "E3: switch to B while linked" "$(phone_py state)"; return 1; }
  for ((i = 0; i < 15; i++)); do s="$(phone_py state)"; [ "$(jfield .level "$s")" != admin ] && [ "$(jfield .own_mac "$s")" = false ] && break; sleep 1; done
  check_row "E3: switched to B, A's standing is gone at once" "${i}s · level $(jfield .level "$s"), own Mac false, link $(jfield .link "$s")" "$s" \
    test "$(jfield .own_mac "$s")" = false -a "$(jfield .level "$s")" != admin
  sleep 3
  b_tools="$(phone_py mac-tools | jq -c '.tools | sort')"
  check_row "E3: switched to B, A's Mac tools are not B's" "A had $(jq length <<<"$a_tools"), B is offered $(jq length <<<"$b_tools"): $(jq -r 'join(", ")' <<<"$b_tools" | cut -c1-120)" \
    "B is offered A's whole set: $b_tools" test "$b_tools" != "$a_tools" -o "$(jq length <<<"$a_tools")" = 0
  s="$(phone_py mac-get "/api/sessions/permission?session_id=$(cat "$RUN/phone/a-session")")"
  check_row "E3: switched to B, A's session on the Mac is refused" "HTTP $(jfield .status "$s") $(jq -c .body <<<"$s" | cut -c1-80)" "$(head -c 200 <<<"$s")" \
    [ "$(jfield .status "$s")" = 403 ]
  w="$(phone_py welcome)"
  phone_shot E3-01-b-on-a-mac
  check_row "E3: B, new on this phone, is welcomed though paired to A's Mac" "card $(jfield .card "$w")" "$w" welcomed "$w"
  phone_as "$TOKEN_A" "$ACCOUNT_A" || { record FAIL "E3: switch back to A" "$(phone_py state)"; return 1; }
  for ((i = 0; i < 20; i++)); do s="$(phone_py state)"; [ "$(jfield .level "$s")" = admin ] && [ "$(jfield .own_mac "$s")" = true ] && break; sleep 1; done
  check_row "E3: back to A, A's standing returns" "${i}s · admin, own Mac" "$s" test "$(jfield .own_mac "$s")" = true -a "$(jfield .level "$s")" = admin
  sleep 3
  s="$(phone_py mac-tools | jq -c '.tools | sort')"
  check_row "E3: back to A, A's Mac tools return" "$(jq length <<<"$s") tools" "A had $a_tools, now $s" [ "$s" = "$a_tools" ]
}

# ═══ B. Find and pair (again, by the other roads) ════════════════════════════

# B6 — unpair from the phone: the Mac no longer lists it; the phone says not connected. Starts from A linked; leaves A
# unpaired ("pairing again works" is B5's last step).
case_B6() {
  local s row i
  [ "$(jfield .paired "$(phone_py state)")" = true ] || { not_run "the phone is not paired"; return; }
  s="$(phone_py unpair)"
  check_row "B6: the phone unpairs from its pair sheet" "" "$s" [ "$(jfield .paired "$s")" = false ]
  for ((i = 0; i < 15; i++)); do row="$(mac_phone_row)"; [ -z "$row" ] && break; sleep 1; done
  check_row "B6: the Mac no longer lists the phone" "${i}s" "still listed: $row" [ -z "$row" ]
  s="$(phone_py state)"
  check_row "B6: the phone says not connected" "presence $(jfield .presence "$s")" "$s" \
    test "$(jfield .presence "$s")" = unpaired -a "$(jfield .link "$s")" = false
}

# B5 — an expired code, then a wrong code: one plain line each; the right code after works. Starts from A unpaired
# (B6); leaves A linked. One wrong guess only: wrong guesses lock out across codes.
case_B5() {
  local s from code want
  [ "$(jfield .paired "$(phone_py state)")" = false ] || { not_run "the phone is paired (B6 did not unpair)"; return; }
  phone_py open-pair >/dev/null
  from="$(vm_log_lines)"
  s="$(phone_py pair-address "$PHONE_VM_IP:9527")"
  code="$(vm_log_since "$from" | grep -o '\[pair\] code [0-9]*' | awk '{print $3}' | tail -1)"
  [ "$(jfield .needs_code "$s")" = true ] && [ -n "$code" ] || { record FAIL "B5: the Mac asks for a code" "$s"; return 1; }
  sleep 125   # the Mac's code lives 120 s (CODE_TTL)
  s="$(phone_py enter-code "$code")"
  want="$(jfield .text "$(phone_py label pair.err.expired)")"
  phone_shot B5-01-expired
  check_row "B5: an expired code → one plain line" "「$(jfield .error "$s")」" "$s (wanted 「${want}」)" \
    test "$(jfield .paired "$s")" = false -a "$(jfield .error "$s")" = "$want"
  phone_py cancel-code >/dev/null
  phone_py open-pair >/dev/null
  from="$(vm_log_lines)"
  s="$(phone_py pair-address "$PHONE_VM_IP:9527")"
  code="$(vm_log_since "$from" | grep -o '\[pair\] code [0-9]*' | awk '{print $3}' | tail -1)"
  [ "$(jfield .needs_code "$s")" = true ] && [ -n "$code" ] || { record FAIL "B5: a new code after the expired one" "$s"; return 1; }
  s="$(phone_py enter-code "$(printf '%06d' $(( (10#$code + 1) % 1000000 )))")"
  want="$(jfield .text "$(phone_py label pair.err.wrongCode)")"
  phone_shot B5-02-wrong
  check_row "B5: a wrong code → one plain line" "「$(jfield .error "$s")」" "$s (wanted 「${want}」)" \
    test "$(jfield .paired "$s")" = false -a "$(jfield .error "$s")" = "$want"
  s="$(phone_py enter-code "$code")"
  check_row "B5: the right code after it pairs" "host $(jfield .host "$s")" "$s" test "$(jfield .paired "$s")" = true -a -z "$(jfield .error "$s")"
  s="$(wait_level admin 45)"
  check_row "B5: pairing again works (B6): linked as A at admin, vouched" "$(jfield .waited "$s")s" "$s" jq -e '.waited' <<<"$s"
  # What the Mac refused before the vouch is not held against the owner after it (MacGreeting.notYours).
  check_row "B5: re-paired, no app of the owner's is held back as not A's" "" "held back: $(jq -r '.not_yours | join(", ")' <<<"$s")" \
    jq -e '.not_yours | length == 0' <<<"$s"
}

# B4 — pair by QR (the Mac's own QR, redeemed as the camera would): as A → linked at admin, the Mac lists it as A's;
# then as B → linked at B's role, the Mac lists it as B's. Starts from A linked; leaves B signed in, unpaired.
case_B4() {
  local s url row who
  [ "$(jfield .account "$(phone_py state)")" = "$ACCOUNT_A" ] || { not_run "the phone is not signed in as A"; return; }
  for who in A B; do
    [ "$(jfield .paired "$(phone_py state)")" = true ] && phone_py unpair >/dev/null
    if [ "$who" = B ]; then phone_as "$TOKEN_B" "$ACCOUNT_B" || { record FAIL "B4: switch to B" "$(phone_py state)"; return 1; }; fi
    url="$(mac_api GET '/api/pair/qr?new=true' | jq -r '.url // empty')"
    [ -n "$url" ] || { record FAIL "B4: the Mac shows a QR" "no url from /api/pair/qr"; return 1; }
    s="$(phone_py pair-qr "$url")"
    check_row "B4: QR as $who → paired" "host $(jfield .host "$s")" "$(head -c 300 <<<"$s")" [ "$(jfield .paired "$s")" = true ]
    if [ "$who" = A ]; then
      # The vouch is a row of its own, so the QR road is judged on its own after it (vouch_again).
      s="$(wait_level admin 45)" && record PASS "B4: QR as A → vouched for" "$(jfield .waited "$s")s" \
        || { record FAIL "B4: QR as A → vouched for" "$s"; vouch_again B4; sleep 3; s="$(phone_py state)"; }
    else
      s="$(phone_py wait-link up 30)"
    fi
    phone_shot "B4-$who"
    row="$(mac_phone_row)"
    if [ "$who" = A ]; then
      check_row "B4: QR as A → linked at admin, the Mac lists it as A's" "$(jfield .waited "$s")s · $(jq -r '"\(.whose) · \(.level) · verified \(.verified)"' <<<"$row")" "$s · Mac: $row" \
        test "$(jfield .level "$s")" = admin -a "$(jfield .whose "$row")" = owner -a "$(jfield .account.id "$row")" = "$ACCOUNT_A"
    else
      b_stands "B4: QR as B" "$s" "$row"
    fi
  done
  phone_py unpair >/dev/null
}

# B, paired: the phone stands at the level the Mac gives B, below admin, and the Mac lists the phone as B's. A person
# nobody set anything for is a Guest (chat) since household roles (doc/permission-spec.md § People); a Mac from before
# them gives read — said in an INFO row, not failed.
b_stands() { # label state row
  local s="$2" row="$3"
  check_row "$1: B stands at the Mac's level for B, the Mac lists it as B's" "level $(jfield .level "$s") · Mac: $(jq -r '"\(.whose) · \(.level)"' <<<"$row")" "$s · Mac: $row" \
    test -n "$(jfield .level "$s")" -a "$(jfield .level "$s")" = "$(jfield .level "$row")" -a "$(jfield .level "$s")" != admin -a "$(jfield .account.id "$row")" = "$ACCOUNT_B"
  [ "$(jfield .level "$s")" = chat ] || record INFO "$1: B's level" "$(jfield .level "$s"), not chat (Guest): this Mac predates household roles, or B was set otherwise"
}

# B3 — pair by code as B: connected in one go (no new code after a good one); B stands at its role (Guest: chat). The
# chat is on screen while it connects (D1 reads its lines next). Starts from B signed in, unpaired (B4); leaves B
# linked at chat.
case_B3() {
  local s row
  s="$(phone_py state)"
  [ "$(jfield .account "$s")" = "$ACCOUNT_B" ] && [ "$(jfield .paired "$s")" = false ] || { not_run "the phone is not B, unpaired (B4)"; return; }
  phone_py thread >/dev/null || { not_run "B's chat has not built"; return; }
  s="$(phone_pair_code)"
  phone_shot B3-01-after-code
  check_row "B3: B pairs by the code" "host $(jfield .host "$s")" "$(head -c 300 <<<"$s")" test "$(jfield .paired "$s")" = true -a -z "$(jfield .error "$s")"
  local codes; codes="$(cat "$RUN/phone/pair-codes" 2>/dev/null)"
  s="$(phone_py state)"
  check_row "B3: connected in one go — one code, no new code step" "${codes:-?} code(s)" "${codes:-?} codes; needs_code $(jfield .needs_code "$s"), error $(jfield .error "$s")" \
    test "${codes:-0}" = 1 -a "$(jfield .needs_code "$s")" = false -a "$(jfield .paired "$s")" = true
  s="$(wait_level any 45)"
  check_row "B3: B is vouched for (the Mac checked its account)" "$(jfield .waited "$s")s" "$s" jq -e '.waited' <<<"$s"
  row="$(mac_phone_row)"
  b_stands "B3" "$s" "$row"
}

# D1 — right after connecting, no permission line on the chat page. Read on B's chat at chat level (B3), where the
# phone's own reads above its level are refused: the lines they once put up for nothing the person did.
case_D1() {
  local n
  linked_as "$ACCOUNT_B" || { not_run "the phone is not linked as B (B3)"; return; }
  sleep 10   # the reads a new link makes
  n="$(phone_py notices)"
  check_row "D1: right after connecting at $(jfield .level "$(phone_py state)"), no permission line on the chat" "" "$(jq -c .notices <<<"$n")" \
    [ "$(jfield .count "$n")" = 0 ]
}

# ═══ D. After connecting, by level (B) ═══════════════════════════════════════

# D3 — B at chat (Guest): chat with Ling works on the phone's own model; 灵境 opens; a tap on photo sync is refused with
# ONE plain line and nothing else. Starts and leaves B linked at chat.
case_D3() {
  local s n i
  linked_as "$ACCOUNT_B" || { not_run "the phone is not linked as B (B3)"; return; }
  vouch_again D3 || { record FAIL "D3: B vouched for after asking again" "$(phone_py state)"; return 1; }
  # B as a Guest: what a Mac with household roles gives a person nobody set anything for, set here for one without.
  mac_set_person "$ACCOUNT_B" '{"level": "chat", "apps": ["lingjing"]}' || { record FAIL "D3: B set to Guest (chat, 灵境) at the Mac" "PUT /api/people failed"; return 1; }
  # The Mac holds B to chat at once; the phone's own word for it waits for the Mac's next greeting (as in D4/D5).
  for ((i = 0; i < 10; i++)); do linked_as "$ACCOUNT_B" chat && break; sleep 1; done
  linked_as "$ACCOUNT_B" chat || record INFO "D3: the phone's shown level" "still $(jfield .level "$(phone_py state)") — the Mac greets again only when a channel opens"
  s="$(phone_py say gate-ping)"
  check_row "D3: chat with Ling works (the phone's own model)" "Ling answered" "$(head -c 300 <<<"$s")" \
    jq -e '[.lines[]? | select(.text == "GATE-PONG-7731")] | length >= 1' <<<"$s"
  s="$(phone_py lingjing open)"
  phone_shot D3-01-lingjing
  check_row "D3: 灵境 opens" "" "$s" [ "$(jfield .ok "$s")" = true ]
  phone_py lingjing close >/dev/null
  s="$(phone_py photos-sync)"
  n="$(phone_py notices)"
  phone_shot D3-02-photos-refused
  check_row "D3: photo sync is refused at chat" "phase $(jfield .phase "$s")" "$s" test "$(jfield .phase "$s")" != done
  check_row "D3: the refusal is ONE plain line, nothing else" "「$(jq -r '.notices[0].text' <<<"$n")」" "$(jq -c .notices <<<"$n")" \
    jq -e '.count == 1 and .notices[0].kind == "beyond_level"' <<<"$n"
}

# D4 — B at read (set at the Mac): a sync folder lists (DJ's library, B's own); photo sync is still refused, and told
# no second time. Starts from B linked; leaves B linked at read with every app.
case_D4() {
  local s n i
  linked_as "$ACCOUNT_B" || { not_run "the phone is not linked as B"; return; }
  mac_set_person "$ACCOUNT_B" '{"level": "read", "apps": null}' || { record FAIL "D4: B set to read at the Mac" "PUT /api/people failed ($(mac_api GET /api/people | head -c 200))"; return 1; }
  # The Mac holds B to the new level at once (the rows below); the phone's own word for it comes with the Mac's next
  # greeting (sent when a channel opens, not when the owner changes a level) — said here, not failed.
  sleep 2; s="$(phone_py state)"
  [ "$(jfield .level "$s")" = read ] || record INFO "D4: the phone's shown level" "still $(jfield .level "$s") — the Mac greets again only when a channel opens"
  s="$(phone_py mac-get /api/skill-sync/dj/items)"
  check_row "D4: a sync folder lists at read (DJ's library)" "HTTP $(jfield .status "$s") · $(jq -r '.body.items | length' <<<"$s" 2>/dev/null) items" "$(head -c 240 <<<"$s")" \
    [ "$(jfield .status "$s")" = 200 ]
  s="$(phone_py photos-sync)"; n="$(phone_py notices)"
  check_row "D4: photo sync is still refused at read" "phase $(jfield .phase "$s")" "$s" test "$(jfield .phase "$s")" != done
  check_row "D4: …and told once in all (no second line)" "$(jfield .count "$n") line(s)" "$(jq -c .notices <<<"$n")" \
    jq -e '.count <= 1' <<<"$n"
}

# D5 — B at edit: photo sync lands in B's own place on the Mac, not A's; B's DJ library is B's (not A's songs). Starts
# from B linked; leaves B linked at edit.
case_D5() {
  local s i a0 a1 b0 b1
  linked_as "$ACCOUNT_B" || { not_run "the phone is not linked as B"; return; }
  mac_set_person "$ACCOUNT_B" '{"level": "edit", "apps": null}' || { record FAIL "D5: B set to edit at the Mac" "PUT /api/people failed"; return 1; }
  # The Mac holds B to the new level at once (the rows below); the phone's own word for it comes with the Mac's next
  # greeting (sent when a channel opens, not when the owner changes a level) — said here, not failed.
  sleep 2; s="$(phone_py state)"
  [ "$(jfield .level "$s")" = edit ] || record INFO "D5: the phone's shown level" "still $(jfield .level "$s") — the Mac greets again only when a channel opens"
  a0="$(mac_files "$A_MEDIA")"; b0="$(mac_files "$(media_of "$ACCOUNT_B")" gate-photo)"
  s="$(phone_py photos-sync)"
  a1="$(mac_files "$A_MEDIA")"; b1="$(mac_files "$(media_of "$ACCOUNT_B")" gate-photo)"
  phone_shot D5-01-photos
  check_row "D5: photo sync works at edit" "phase $(jfield .phase "$s"), $(jfield .uploaded "$s") sent" "$s" \
    jq -e '.phase == "done" and .error == null' <<<"$s"
  check_row "D5: B's photo lands in B's own place, not A's" "this run's picture in B's place: $b0 → $b1 · files in A's place $a0 → $a1" "this run's picture in B's place: $b0 → $b1 · files in A's place $a0 → $a1" \
    test "$b1" -ge 1 -a "$a1" = "$a0"
  vm_ssh "$PHONE_VM" "mkdir -p ~/Music/DJ ~/.linggen/accounts/$ACCOUNT_B/apps/dj/sync && \
    printf 'RIFF' > ~/Music/DJ/'$(canary_a) song.wav' && printf 'RIFF' > ~/.linggen/accounts/$ACCOUNT_B/apps/dj/sync/'Gate B song.wav'"
  s="$(phone_py mac-get /api/skill-sync/dj/items)"
  check_row "D5: B's DJ library lists B's song and none of A's" "$(jq -c '[.body.items[]?.name]' <<<"$s")" "$(head -c 300 <<<"$s")" \
    jq -e --arg m "$(canary_a)" '.status == 200 and ([.body.items[]?.name] | (any(. == "Gate B song.wav") and (map(contains($m)) | any | not)))' <<<"$s"
}

# ═══ E. Data follows the account (as B) ══════════════════════════════════════

# E1 — as B, ask Ling about the Mac's disk: she has no reading of the Mac and nothing of A's. The fake model answers
# the same whatever is asked, so the rows check what she was given: no Mac host tool in B's offer, and a turn whose
# prompt carried A's mark would have answered CANARY-A-REACHED-THIS-TURN. Starts and leaves B linked.
case_E1() {
  local s tools
  linked_as "$ACCOUNT_B" || { not_run "the phone is not linked as B"; return; }
  s="$(phone_py say '我的 Mac 磁盘还剩多少')"
  check_row "E1: B's turn was given nothing of A's" "her answer: $(jq -r '[.lines[]? | select(.role != "user") | .text] | last' <<<"$s" | cut -c1-60)" "$(head -c 300 <<<"$s")" \
    jq -e '.ok and ([.lines[]? | select(.text | contains("CANARY-A"))] | length == 0)' <<<"$s"
  tools="$(phone_py mac-tools)"
  check_row "E1: B is offered no tool of the Mac's own host" "$(jq -r '.tools | join(", ")' <<<"$tools" | cut -c1-160)" "$(jq -c .tools <<<"$tools")" \
    jq -e '[.tools[] | select(test("^(mac_|shifu|apple|system|disk|bash|shell|files?_)"; "i"))] | length == 0' <<<"$tools"
}

# E2 — as B, the phone shows none of A's sessions, memory, tasks or app data. Starts and leaves B linked.
case_E2() {
  local s mark; mark="$(canary_a)"
  linked_as "$ACCOUNT_B" || { not_run "the phone is not linked as B"; return; }
  s="$(phone_py thread)"
  check_row "E2: B's thread holds nothing of A's" "$(jq '.lines | length' <<<"$s") lines" "$(jq -c '[.lines[] | select(.text | contains("CANARY-A"))]' <<<"$s")" \
    jq -e '[.lines[] | select(.text | contains("CANARY-A"))] | length == 0' <<<"$s"
  s="$(phone_py mac-get "/api/sessions/permission?session_id=$(cat "$RUN/phone/a-session" 2>/dev/null)")"
  check_row "E2: B cannot open A's session on the Mac" "HTTP $(jfield .status "$s")" "$(head -c 200 <<<"$s")" [ "$(jfield .status "$s")" = 403 ]
  s="$(phone_py mac-get '/api/memory/search')"
  check_row "E2: B's memory on the Mac holds none of A's rows" "HTTP $(jfield .status "$s")" "$(head -c 300 <<<"$s")" \
    bash -c '! grep -q "CANARY-A" <<<"$1"' _ "$s"
  s="$(phone_py mac-get /api/activity)"
  check_row "E2: B's activity on the Mac holds none of A's" "HTTP $(jfield .status "$s")" "$(head -c 300 <<<"$s")" \
    bash -c '! grep -q "CANARY-A" <<<"$1"' _ "$s"
}

# E4 — B's backups on the Mac sit under B; A's own view of the Mac does not show them. Starts after D5 (B's photo in
# B's place).
case_E4() {
  local b s
  b="$(mac_files "$(media_of "$ACCOUNT_B")")"
  [ "${b:-0}" -gt 0 ] || { not_run "no backup of B's on the Mac (D5)"; return; }
  record PASS "E4: B's backups sit under B" "$b file(s) in B's place"
  s="$(mac_api POST /api/media/manifest '{"items": []}' 2>&1; mac_api GET /api/media/pending-deletes 2>&1)"
  check_row "E4: A's view of Photos on the Mac holds nothing of B's place" "" "$(head -c 300 <<<"$s")" \
    bash -c '! grep -q "accounts/'"$ACCOUNT_B"'" <<<"$1"' _ "$s"
}

# ═══ F. Apps across the two (as A) ═══════════════════════════════════════════

# F1 — 灵境 as A: the phone's save reaches the Mac's 灵境 by its sync, and the two hold the same save after it. Starts
# and leaves A linked.
case_F1() {
  local s mac app=lingjing
  phone_py wait-link up 30 >/dev/null
  linked_as "$ACCOUNT_A" || { not_run "the phone is not linked as A"; return; }
  phone_py lingjing open >/dev/null; sleep 3; phone_py lingjing close >/dev/null
  s="$(phone_py lingjing-sync)"
  check_row "F1: 灵境's save syncs with the Mac" "$(jfield .outcome "$s")" "$s" \
    jq -e '.ok and ((.outcome // "") | test("^(pushed|pulled|nothing)"))' <<<"$s"
  # The Mac's side as it keeps it (the home account's save is the app's own data folder); its save route answers
  # devices only.
  mac="$(vm_ssh "$PHONE_VM" "cat ~/.linggen/skills/$app/data/state.json 2>/dev/null")"
  s="$(phone_py mac-get "/api/skill-save/$app")"
  check_row "F1: the phone's save and the Mac's are one (state.json)" "$(printf %s "$mac" | wc -c | tr -d ' ') bytes alike" \
    "the Mac's state.json: $(head -c 120 <<<"$mac") · what the Mac serves the phone: $(head -c 160 <<<"$s")" \
    test -n "$mac" -a "$(jq -r '.body.body.files["data/state.json"].text // empty' <<<"$s")" = "$mac"
}

# F2 — DJ as A: the Mac's library syncs to the phone; a song plays offline.
case_F2() {
  record GAP "F2: the Mac's DJ library syncs to the phone and plays offline" "the phone fetches only the songs its own view names (added on the phone), and the lane has no step that adds one yet; playing needs audio out of the simulator. D5/D6 check the library's listing per account"
  return 2
}

# F3 — Photos as A: a picture on the phone is backed up to the Mac (Back up to Mac: the Mac archives it). Deleting it
# on the phone after is not run: iOS's delete confirmation and the backup rule's ledger are a later step.
case_F3() {
  local s n
  linked_as "$ACCOUNT_A" || { not_run "the phone is not linked as A"; return; }
  s="$(phone_py photos-sync)"
  s="$(phone_py photos-sync backup)"
  n="$(vm_ssh "$PHONE_VM" "find ~/Pictures/iPhone\\ Backup -type f -name '*gate-photo*' 2>/dev/null | wc -l" | tr -d ' ')"
  check_row "F3: Back up to Mac archives this run's picture in A's backup" "phase $(jfield .phase "$s") · in ~/Pictures/iPhone Backup: $n" "$s · in the backup: $n" \
    jq -e --argjson n "${n:-0}" '.phase == "done" and .error == null and $n >= 1' <<<"$s"
  record GAP "F3: deleting it on the phone follows the backup rule" "not run yet: the delete goes through iOS's own confirmation and the backup's ledger"
}

# Who a Mac session belongs to: the meta of the session that last took a line (session.yaml's user_id; none is the
# Mac's owner's own use).
mac_session_with() { # text → "<session dir> user_id=<id>"
  vm_ssh "$PHONE_VM" "f=\$(grep -rl --include=messages.jsonl -F '$1' ~/.linggen/sessions ~/.linggen/accounts 2>/dev/null | xargs ls -t 2>/dev/null | head -1); \
    [ -n \"\$f\" ] && d=\$(dirname \"\$f\") && echo \"\$d user_id=\$(sed -n 's/^user_id: *//p' \"\$d/session.yaml\" | tr -d '\"')\""
}

# F4 — a turn handed from the phone to the Mac (Ling's continue_on_mac): as A it lands in A's own day there; as B, whose
# Mac it is not, nothing is handed over (AppTool.requiresOwnMac, 2026-12-24; phone doc/ling.md), whatever level and model the
# owner gave B. The fake model answers "gate-handoff" with the hand-off (scripts/gate/fake-model.yaml). Starts from B
# linked; leaves A linked.
case_F4() {
  local s where
  linked_as "$ACCOUNT_B" || { not_run "the phone is not linked as B"; return; }
  vouch_again F4 || { record FAIL "F4: B vouched for after asking again" "$(phone_py state)"; return 1; }
  mac_set_person "$ACCOUNT_B" '{"models": ["gate-fake"]}' || record WARN "F4: a Mac model for B" "PUT /api/people failed"
  s="$(phone_py say gate-handoff)"
  sleep 5
  where="$(mac_session_with relayed-step-7731)"
  check_row "F4: as B, the hand-off was tried and nothing of it is on A's Mac" "refused on the phone" "$(head -c 300 <<<"$s") · Mac: ${where:-no session holds it}" \
    bash -c '[ -z "$1" ] && jq -e "[.lines[]? | select(.text == \"continue_on_mac\")] | length >= 1" <<<"$2" >/dev/null' _ "$where" "$s"
  phone_as "$TOKEN_A" "$ACCOUNT_A" && phone_py wait-link up 30 >/dev/null || { record FAIL "F4: switch to A" "$(phone_py state)"; return 1; }
  vouch_again F4 || { record FAIL "F4: A vouched for after asking again" "$(phone_py state)"; return 1; }
  s="$(phone_py say gate-handoff)"
  sleep 5
  where="$(mac_session_with relayed-step-7731)"
  check_row "F4: as A, the hand-off lands in A's own day on the Mac" "$where" "$(head -c 200 <<<"$s") · Mac: ${where:-no session holds it}" \
    bash -c '[ -n "$1" ] && [[ "$1" != *"user_id=gate-"* || "$1" == *"user_id="*"$2"* ]]' _ "$where" "$ACCOUNT_A"
}

# ═══ G. Releases ═════════════════════════════════════════════════════════════

# G1 — upgrade the Mac (N-1 → N) with a paired phone: the phone reconnects with no new pairing.
case_G1() {
  record GAP "G1: the Mac upgraded under a paired phone reconnects with no new pairing" "not built: the N-1 Mac lives in the gate's upgrade lane (linggen-prev) and runs its engine from the CLI, not Linggen.app signed in on the local site; joining the two is a later step"
  return 2
}

# G2 — a phone one contract behind the Mac stands at chat at most and is told once to update.
case_G2() {
  record GAP "G2: a phone one contract behind stands at chat and is told once to update" "needs a phone build that speaks an older contract (its number is a compile-time constant); not built"
  return 2
}
