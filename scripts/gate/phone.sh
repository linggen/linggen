#!/usr/bin/env bash
# Release gate — the phone ↔ Mac lane (doc/test-design.md § 4, "Phone ↔ Mac"). Sourced by gate.sh, or run alone:
#
#   bash scripts/gate/phone.sh [--app <linggen-X-darwin-arm64.tar.gz>] [--keep]
#
# One run brings up, all on this Mac and all torn down at the end:
#   - a LOCAL linggensite (`wrangler dev --local`, its own D1 + KV under the run folder) with test accounts A and B
#     made fresh — never the live site, never a real account. It gives the relay's signaling and its vouch; it has no
#     TURN, so the link must come up on host candidates.
#   - a fresh Tart VM with the release Linggen.app (the tarball the mirror holds, or --app), signed in to A on the local
#     site (LINGGEN_SITE_URL through a reverse tunnel; linggen.dev itself is blocked in the VM's /etc/hosts).
#   - a new iOS simulator with a DEBUG build of the phone (simdrive needs the VM service's expression compiler) pointed
#     at the local site (SITE_URL) and the fake model (LLM_BASE_URL), LINGJING_CLOUD=0.
# Then journey B2 (pair by code as A) through the pair sheet, and B1's discovery as a reading. Rows go to the gate's
# results.tsv (phase "phone"); screenshots and the Mac's device list to $RUN/phone/shots. In the gate it runs after the
# first install, on the mirror's Linggen.app (`--skip-phone` is a GAP); the phone's release declaration points its
# `pair` test here (lane "phone").
#
# The phone's side (which library holds what, the sheet's labels) is the mobile repo's tool/regress/phone.py and
# tool/simdrive.py, from the mobile checkout under test; the Mac's side (its code, its device list, its log) is read
# here. Limits: a simulator is not a phone; the sim's address is the VM's gateway, which macOS's Local Network privacy
# lets through, so a Mac app that may not reach the local network still links here (the B1 and Local Network rows say
# what the VM shows); the Mac's own screen is not captured (no screen recording over SSH).

PHONE_SRC="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  PHONE_ALONE=1
  set -uo pipefail
  . "$PHONE_SRC/lib.sh"
else
  PHONE_ALONE=0
fi
CLEANUP_HOOKS+=(phone_teardown)

SITE_REPO="${GATE_SITE_REPO:-$WS/linggensite}"
WRANGLER="${GATE_WRANGLER:-$GATE_HOME/wrangler/node_modules/.bin/wrangler}"
PHONE_FLUTTER="${FLUTTER:-$(command -v flutter || echo "$HOME/dev/flutter/bin/flutter")}"
# The phone build's simulator: a new device each run (never a person's simulator, which may be signed in).
PHONE_SIM_TYPE="${GATE_SIM_TYPE:-com.apple.CoreSimulator.SimDeviceType.iPhone-16-Pro-Max}"
PHONE_SIM_RUNTIME="${GATE_SIM_RUNTIME:-}"
VM_SITE_PORT=18767
PHONE_VM=gate-phone
PHONE_WRANGLER_PID="" PHONE_FLUTTER_PID="" PHONE_TUNNEL_PID="" PHONE_SIM="" PHONE_MOB="" PHONE_SITE=""

# ── Teardown: what lib.sh's cleanup does not know ────────────────────────────
phone_teardown() {
  local p
  [ -n "$PHONE_FLUTTER_PID" ] && { pkill -P "$PHONE_FLUTTER_PID" 2>/dev/null; kill "$PHONE_FLUTTER_PID" 2>/dev/null; }
  [ -n "$PHONE_TUNNEL_PID" ] && kill "$PHONE_TUNNEL_PID" 2>/dev/null
  # wrangler runs workerd as its child: stop the children, then wrangler.
  if [ -n "$PHONE_WRANGLER_PID" ]; then
    for p in $(pgrep -P "$PHONE_WRANGLER_PID" 2>/dev/null); do pkill -P "$p" 2>/dev/null; kill "$p" 2>/dev/null; done
    kill "$PHONE_WRANGLER_PID" 2>/dev/null
  fi
  if [ -n "$PHONE_SIM" ]; then
    xcrun simctl shutdown "$PHONE_SIM" >/dev/null 2>&1
    [ "${PHONE_KEEP:-0}" = 1 ] || xcrun simctl delete "$PHONE_SIM" >/dev/null 2>&1
  fi
  [ -n "$PHONE_MOB" ] && git -C "$MOBILE_REPO" worktree remove --force "$PHONE_MOB" >/dev/null 2>&1
  [ -n "$PHONE_SITE" ] && git -C "$SITE_REPO" worktree remove --force "$PHONE_SITE" >/dev/null 2>&1
  PHONE_WRANGLER_PID="" PHONE_FLUTTER_PID="" PHONE_TUNNEL_PID="" PHONE_SIM="" PHONE_MOB="" PHONE_SITE=""
}

phone_gap() { record GAP "$1" "$2"; return 1; }

# ── Preflight ────────────────────────────────────────────────────────────────
phone_preflight() {
  local t
  for t in tart xcrun python3 openssl node; do command -v "$t" >/dev/null || { phone_gap "phone: preflight" "no $t"; return 1; }; done
  [ -x "$PHONE_FLUTTER" ] || { phone_gap "phone: preflight" "no flutter (FLUTTER=…)"; return 1; }
  [ -x "$WRANGLER" ] || { phone_gap "phone: preflight" "no wrangler at $WRANGLER (npm install --prefix $GATE_HOME/wrangler wrangler@4)"; return 1; }
  [ -d "$SITE_REPO/functions" ] && [ -d "$SITE_REPO/node_modules" ] \
    || { phone_gap "phone: preflight" "no linggensite checkout with node_modules at $SITE_REPO (GATE_SITE_REPO)"; return 1; }
  [ -e "$MOBILE_REPO/.git" ] || { phone_gap "phone: preflight" "no $MOBILE_REPO (GATE_MOBILE_REPO)"; return 1; }
  [ -x "$LLMPOSTER" ] || { phone_gap "phone: preflight" "no llmposter at $LLMPOSTER"; return 1; }
  python3 -c 'import websocket' 2>/dev/null || { phone_gap "phone: preflight" "python3 has no websocket-client (pip install websocket-client)"; return 1; }
  [ -n "$(vm_state "$BASE_IMAGE")" ] || { phone_gap "phone: preflight" "no VM image $BASE_IMAGE"; return 1; }
  [ -f "$PHONE_APP" ] || { phone_gap "phone: preflight" "no Linggen.app tarball (--app, or the mirror's)"; return 1; }
  record PASS "phone: preflight" "app $(basename "$PHONE_APP") · site $(git -C "$SITE_REPO" rev-parse --short HEAD) · phone ${GATE_MOBILE_REF:-HEAD}"
}

# ── The local site ───────────────────────────────────────────────────────────
phone_site_up() {
  local dir="$RUN/phone" st="$RUN/phone/site-state" me i
  PHONE_SITE="$dir/site"
  git -C "$SITE_REPO" worktree add -q --detach "$PHONE_SITE" HEAD >/dev/null 2>&1 \
    || { record FAIL "phone: local site" "git worktree add failed"; PHONE_SITE=""; return 1; }
  ln -s "$SITE_REPO/node_modules" "$PHONE_SITE/node_modules"
  if [ -d "$SITE_REPO/dist" ]; then ln -s "$SITE_REPO/dist" "$PHONE_SITE/dist"; else mkdir -p "$PHONE_SITE/dist"; fi
  mkdir -p "$st"
  # --local always: wrangler.jsonc names the live D1 and KV; nothing here may reach them.
  (cd "$PHONE_SITE" && CI=1 WRANGLER_SEND_METRICS=false "$WRANGLER" d1 migrations apply linggen_analytics --local --persist-to "$st") \
    >"$dir/site-migrate.log" 2>&1 || { record FAIL "phone: local site" "migrations failed (see $dir/site-migrate.log)"; return 1; }
  # Accounts are rows: the site's token lookup falls back to users.api_token, so no sign-in provider is needed.
  TOKEN_A="gate-a-$(openssl rand -hex 16)" TOKEN_B="gate-b-$(openssl rand -hex 16)"
  ACCOUNT_A=gate-a ACCOUNT_B=gate-b
  (cd "$PHONE_SITE" && CI=1 WRANGLER_SEND_METRICS=false "$WRANGLER" d1 execute linggen_analytics --local --persist-to "$st" --command \
    "INSERT INTO users (id, display_name, email, api_token) VALUES ('$ACCOUNT_A','Gate A','a@gate.invalid','$TOKEN_A'),('$ACCOUNT_B','Gate B','b@gate.invalid','$TOKEN_B');") \
    >>"$dir/site-migrate.log" 2>&1 || { record FAIL "phone: local site" "seeding accounts failed (see $dir/site-migrate.log)"; return 1; }
  SITE_PORT="$(free_port)"
  (cd "$PHONE_SITE" && CI=1 WRANGLER_SEND_METRICS=false exec "$WRANGLER" dev --local --persist-to "$st" --ip 127.0.0.1 --port "$SITE_PORT" \
    --inspector-port 0 --show-interactive-dev-session=false \
    --var "API_KEY:gate-$(openssl rand -hex 8)" --var "IP_HASH_SALT:gate-$(openssl rand -hex 8)") \
    >"$dir/site.log" 2>&1 </dev/null &
  PHONE_WRANGLER_PID=$!
  for ((i = 0; i < 90; i++)); do
    me="$(curl -fsS -m 2 "http://127.0.0.1:$SITE_PORT/api/auth/me" -H "authorization: Bearer $TOKEN_A" 2>/dev/null)" && break
    sleep 1
  done
  [ "$(jq -r '.id // empty' <<<"$me" 2>/dev/null)" = "$ACCOUNT_A" ] \
    || { record FAIL "phone: local site" "no /api/auth/me for A after 90 s (see $dir/site.log)"; return 1; }
  record PASS "phone: local site" "wrangler dev --local on 127.0.0.1:$SITE_PORT, accounts $ACCOUNT_A and $ACCOUNT_B"
}

# ── The Mac: a fresh VM with the release app, signed in to A on the local site ──
phone_vm_up() {
  local dir="$RUN/phone" ip line
  vm_clone "$BASE_IMAGE" "$PHONE_VM" || return 1
  vm_boot "$PHONE_VM"
  ip="$(vm_ip "$PHONE_VM")"
  PHONE_VM_IP="$ip"
  # The live site is out of reach before the app ever starts: a launch that missed the env must fail, not sign in.
  vm_ssh "$PHONE_VM" 'printf "127.0.0.1 linggen.dev www.linggen.dev\n::1 linggen.dev www.linggen.dev\n" | sudo -n tee -a /etc/hosts >/dev/null && sudo -n dscacheutil -flushcache && sudo -n killall -HUP mDNSResponder' \
    || { record FAIL "phone: VM blocks linggen.dev" "could not edit /etc/hosts"; return 1; }
  line="$(vm_ssh "$PHONE_VM" "dscacheutil -q host -a name linggen.dev | awk '/address:/{print \$2}' | sort -u | tr '\n' ' '")"
  case " $line" in
    " 127.0.0.1 "|" ::1 "|" 127.0.0.1 ::1 "|" ::1 127.0.0.1 ") ;;
    *) record FAIL "phone: VM blocks linggen.dev" "linggen.dev resolves to '${line}' in the VM"; return 1 ;;
  esac
  vm_scp "$PHONE_VM" "$PHONE_APP" "~/app.tar.gz" || { record FAIL "phone: Mac app installed" "scp failed"; return 1; }
  sed -e "s#{{MODEL_URL}}#http://127.0.0.1:$VM_MODEL_PORT#g" -e 's#^url = "127.0.0.1:9527"#url = "0.0.0.0:9527"#' \
    "$GATE_SRC/vm/gate.runtime.toml" >"$dir/vm-runtime.toml"
  vm_scp "$PHONE_VM" "$dir/vm-runtime.toml" "~/runtime.toml" || { record FAIL "phone: Mac app installed" "scp failed"; return 1; }
  vm_ssh "$PHONE_VM" "set -e; cd ~; tar -xzf app.tar.gz; rm -rf /Applications/Linggen.app; mv Linggen.app /Applications/; rm app.tar.gz
    mkdir -p ~/.linggen/config; touch ~/.linggen/no-telemetry; mv ~/runtime.toml ~/.linggen/config/linggen.runtime.toml
    printf 'api_token = \"%s\"\nuser_id = \"%s\"\nuser_name = \"Gate A\"\n' '$TOKEN_A' '$ACCOUNT_A' > ~/.linggen/account.toml; chmod 600 ~/.linggen/account.toml" \
    || { record FAIL "phone: Mac app installed" "install over ssh failed"; return 1; }
  # The VM's loopback: the local site and the fake model, through one SSH connection.
  ssh "${ssh_opts[@]}" -N -o ExitOnForwardFailure=yes \
    -R "127.0.0.1:$VM_SITE_PORT:127.0.0.1:$SITE_PORT" -R "127.0.0.1:$VM_MODEL_PORT:127.0.0.1:$MODEL_PORT" \
    "admin@$ip" >"$dir/tunnel.log" 2>&1 </dev/null &
  PHONE_TUNNEL_PID=$!
  sleep 2
  vm_ssh "$PHONE_VM" "curl -fsS -m 5 http://127.0.0.1:$VM_SITE_PORT/api/auth/me -H 'authorization: Bearer $TOKEN_A' >/dev/null" \
    || { record FAIL "phone: VM reaches the local site" "tunnel down (see $dir/tunnel.log)"; return 1; }
  # As a person opens it: LaunchServices, so the engine is the app's child (the app's privacy, not SSH's). `open --env`
  # is the one way an env reaches it — `launchctl setenv` over SSH does not.
  vm_ssh "$PHONE_VM" "open --env LINGGEN_SITE_URL=http://127.0.0.1:$VM_SITE_PORT --env LINGGEN_NO_TELEMETRY=1 /Applications/Linggen.app; \
    for i in \$(seq 90); do curl -fsS -m 2 http://127.0.0.1:9527/api/health >/dev/null 2>&1 && exit 0; sleep 1; done; exit 1" \
    || { record FAIL "phone: Mac app runs" "no engine health 90 s after opening Linggen.app"; return 1; }
  sleep 5
  line="$(vm_ssh "$PHONE_VM" "sed 's/\x1b\[[0-9;]*m//g' ~/.linggen/logs/linggen.* 2>/dev/null | grep -m1 'Configured Models' -A3 | grep -o 'URL: [^ ]*' | tr '\n' ' '")"
  # The env reached the engine: nothing in its log names the live site.
  if vm_ssh "$PHONE_VM" "sed 's/\x1b\[[0-9;]*m//g' ~/.linggen/logs/linggen.* | grep -q 'https://linggen\.dev'"; then
    record FAIL "phone: Mac signed in to A on the local site" "the engine names https://linggen.dev — LINGGEN_SITE_URL did not reach it ($line)"; return 1
  fi
  if vm_ssh "$PHONE_VM" "sed 's/\x1b\[[0-9;]*m//g' ~/.linggen/logs/linggen.* | grep -q 'refused the account key\|registration failed'"; then
    record FAIL "phone: Mac signed in to A on the local site" "the engine's account calls failed — $line"; return 1
  fi
  grep -q "POST /api/instances 200" "$dir/site.log" \
    || { record FAIL "phone: Mac signed in to A on the local site" "no instance registration at the local site — $line"; return 1; }
  PHONE_MAC_NAME="$(vm_ssh "$PHONE_VM" 'curl -fsS -m 5 http://127.0.0.1:9527/api/pair/info' | jq -r '.mac_name // empty')"
  record PASS "phone: Mac signed in to A on the local site" "Linggen.app $(vm_ssh "$PHONE_VM" 'plutil -extract CFBundleShortVersionString raw /Applications/Linggen.app/Contents/Info.plist') at $ip as '$PHONE_MAC_NAME'"
}

# ── The phone: a new simulator, a debug build of the phone under test ─────────
phone_sim_up() {
  local dir="$RUN/phone" log rt i
  PHONE_MOB="$dir/mobile"
  git -C "$MOBILE_REPO" worktree add -q --detach "$PHONE_MOB" "${GATE_MOBILE_REF:-HEAD}" >/dev/null 2>&1 \
    || { record FAIL "phone: build" "git worktree add failed"; PHONE_MOB=""; return 1; }
  # The generated asset packs the build ships (never committed), from the skills under test: every tool/*_assets.sh
  # the phone has (no list of apps here — parts.sh is the one that knows them).
  (cd "$PHONE_MOB" && for a in tool/*_assets.sh; do "$a" "$SKILLS_REPO" || exit 1; done) >"$dir/assets.log" 2>&1 \
    || { record FAIL "phone: build" "asset packs failed (see $dir/assets.log)"; return 1; }
  rt="$PHONE_SIM_RUNTIME"
  [ -n "$rt" ] || rt="$(xcrun simctl list runtimes -j | jq -r '[.runtimes[] | select(.platform == "iOS" and .isAvailable)] | sort_by(.version | split(".") | map(tonumber)) | first | .identifier')"
  PHONE_SIM_NAME="Gate phone $(basename "$RUN")"
  PHONE_SIM="$(xcrun simctl create "$PHONE_SIM_NAME" "$PHONE_SIM_TYPE" "$rt" 2>"$dir/sim.err")" \
    || { record FAIL "phone: simulator" "simctl create failed: $(head -c 200 "$dir/sim.err")"; PHONE_SIM=""; return 1; }
  xcrun simctl boot "$PHONE_SIM" && xcrun simctl bootstatus "$PHONE_SIM" -b >/dev/null 2>&1 \
    || { record FAIL "phone: simulator" "did not boot"; return 1; }
  log="$dir/flutter-run.log"
  (cd "$PHONE_MOB" && "$PHONE_FLUTTER" pub get >"$dir/pub-get.log" 2>&1 && exec "$PHONE_FLUTTER" run -d "$PHONE_SIM" --debug \
    --dart-define=SITE_URL="http://127.0.0.1:$SITE_PORT" --dart-define=LINGJING_CLOUD=0 --dart-define=LANGUAGE=zh \
    --dart-define=LLM_BASE_URL="http://127.0.0.1:$MODEL_PORT/v1" --dart-define=LLM_MODEL=gate-fake-1) >"$log" 2>&1 </dev/null &
  PHONE_FLUTTER_PID=$!
  for ((i = 0; i < 900; i++)); do
    PHONE_WS="$(grep -m1 -o 'Dart VM Service on .* is available at: http://127.0.0.1:[0-9]*/[A-Za-z0-9_=-]*/' "$log" 2>/dev/null | grep -o 'http://.*')"
    [ -n "$PHONE_WS" ] && break
    kill -0 "$PHONE_FLUTTER_PID" 2>/dev/null || break
    sleep 1
  done
  [ -n "$PHONE_WS" ] || { record FAIL "phone: build" "no VM service after 15 min (see $log)"; return 1; }
  PHONE_WS="ws://${PHONE_WS#http://}ws"
  phone_py ready --timeout 120 >/dev/null || { record FAIL "phone: build" "the app never answered (see $log)"; return 1; }
  record PASS "phone: debug build runs in the simulator" "$PHONE_SIM_NAME ($rt) · SITE_URL 127.0.0.1:$SITE_PORT"
}

phone_py() { python3 "$PHONE_MOB/tool/regress/phone.py" "$PHONE_WS" "$@"; }
phone_shot() { xcrun simctl io "$PHONE_SIM" screenshot "$RUN/phone/shots/$1.png" >/dev/null 2>&1; }
vm_log_lines() { vm_ssh "$PHONE_VM" "sed 's/\x1b\[[0-9;]*m//g' ~/.linggen/logs/linggen.* 2>/dev/null | wc -l" | tr -d ' '; }
vm_log_since() { vm_ssh "$PHONE_VM" "sed 's/\x1b\[[0-9;]*m//g' ~/.linggen/logs/linggen.* 2>/dev/null | tail -n +$(( $1 + 1 ))"; }
jfield() { jq -r "$1 | if . == null then \"\" else tostring end" <<<"$2" 2>/dev/null; }  # false stays "false"

# ── B2: pair by code as A ────────────────────────────────────────────────────
phone_b2() {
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
  # Invariants for the journey: neither side logged an error or a panic.
  local mac_err phone_err
  mac_err="$(grep -E ' ERROR |panicked' <<<"$mac_from" | head -3 | cut -c1-200 | tr '\n' ' ')"
  [ -z "$mac_err" ] && record PASS "B2: no ERROR or panic in the Mac's log" "" || record FAIL "B2: no ERROR or panic in the Mac's log" "$mac_err"
  phone_err="$(grep -E 'EXCEPTION CAUGHT|FlutterError|overflowed by|Unhandled Exception' "$RUN/phone/flutter-run.log" | head -3 | cut -c1-200 | tr '\n' ' ')"
  [ -z "$phone_err" ] && record PASS "B2: no exception or overflow in the phone's log" "" || record FAIL "B2: no exception or overflow in the phone's log" "$phone_err"
  record INFO "B2: shots" "$RUN/phone/shots (b2-01…05; the Mac's screen is not captured: b2-mac-pair-info.json is its device list)"
}

# ── B1 as a reading, and the Mac app's Local Network standing ─────────────────
phone_b1_and_local_network() {
  local s names trust
  s="$(phone_py discover --log "$RUN/phone/flutter-run.log")"
  names="$(jq -r '[.macs[]? | "\(.name)@\(.ip)"] | join(", ")' <<<"$s" 2>/dev/null)"
  trust="$(vm_ssh "$PHONE_VM" "sudo -n log show --last 30m --info --predicate 'process == \"mDNSResponder\"' 2>/dev/null | grep -m1 -o \"policy '[a-z]*' for (com.linggen.app)\"")"
  if jq -e --arg n "$PHONE_MAC_NAME" '.macs[]? | select(.name == $n)' <<<"$s" >/dev/null 2>&1; then
    record PASS "B1: 查找 Mac lists the VM's Mac by its own name" "$names"
  else
    record GAP "B1: 查找 Mac lists the VM's Mac by its own name" "not listed (seen: ${names:-none}); the Mac app's Bonjour record waits on macOS Local Network permission (${trust:-no mDNSResponder line}) that nobody answers in a VM"
  fi
  [ -n "$trust" ] && record WARN "Mac app: Local Network permission" "$trust in a fresh install until the person answers the prompt; the link here rides the VM's gateway address, which the policy lets through"
}

# The lane: gate.sh calls this; run alone, it is the whole run.
phone_lane() {
  PHASE=phone
  say "Phone ↔ Mac: local site, a fresh VM with the release app, a debug phone in a new simulator"
  phone_preflight || return 0
  [ -n "${MODEL_PORT:-}" ] || start_model
  if phone_site_up && phone_vm_up && phone_sim_up; then
    phone_b2
    phone_b1_and_local_network
  fi
  phone_teardown
  vm_shutdown "$PHONE_VM"
  [ "${PHONE_KEEP:-0}" = 1 ] || tart delete "$PHONE_VM" >/dev/null 2>&1
  SCRATCH_VMS=("${SCRATCH_VMS[@]/$PHONE_VM}")  # stopped, and kept only with --keep: cleanup must not delete it
}

if [ "$PHONE_ALONE" = 1 ]; then
  PHONE_KEEP=0 PHONE_APP="${GATE_PHONE_APP:-}"
  while [ $# -gt 0 ]; do
    case "$1" in
      --app) PHONE_APP="$2"; shift 2 ;;
      --keep) PHONE_KEEP=1; shift ;;
      -h|--help) sed -n '2,24p' "$0"; exit 0 ;;
      *) echo "phone.sh: unknown flag $1" >&2; exit 2 ;;
    esac
  done
  [ "$(printenv LINGGEN_NO_TELEMETRY)" = 1 ] || { echo "phone.sh: export LINGGEN_NO_TELEMETRY=1 first" >&2; exit 2; }
  RUN="$GATE_HOME/runs/phone-$(date +%Y%m%d-%H%M%S)"
  mkdir -p "$RUN/phone"
  RESULTS="$RUN/results.tsv"; : >"$RESULTS"
  ensure_key
  trap cleanup EXIT
  trap 'exit 130' INT TERM
  phone_lane
  PHASE=summary
  summary
fi
