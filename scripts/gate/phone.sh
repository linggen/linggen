#!/usr/bin/env bash
# Release gate — the phone ↔ Mac lane (doc/test-design.md § 4, "Phone ↔ Mac"). Sourced by gate.sh, or run alone:
#
#   bash scripts/gate/phone.sh [--app <linggen-X-darwin-arm64.tar.gz>] [--keep] [--cases A1,B2,…] [--hold]
#                              [--quick | --explore full|quick|none|<cells>]
#   bash scripts/gate/phone.sh --attach <run folder> --cases <ids>      (cases against a setup another run holds)
#
# One run brings up, all on this Mac and all torn down at the end:
#   - a LOCAL linggensite (`wrangler dev --local`, its own D1 + KV under the run folder) with test accounts A, B
#     and C made fresh (C is never signed in anywhere before the run) — never the live site, never a real account. It gives the relay's signaling and its vouch; it has no
#     TURN, so the link must come up on host candidates.
#   - a fresh Tart VM with the release Linggen.app (the tarball the mirror holds, or --app), signed in to A on the local
#     site (LINGGEN_SITE_URL through a reverse tunnel; linggen.dev itself is blocked in the VM's /etc/hosts).
#   - a new iOS simulator with a DEBUG build of the phone (simdrive needs the VM service's expression compiler) pointed
#     at the local site (SITE_URL) and the fake model (LLM_BASE_URL), LINGJING_CLOUD=0.
# Then the journeys of cases.md, in phone-cases.sh's order (first run, pairing by each road, after connecting by level,
# data by account, apps across the two, releases); each case's rows carry a shot of its end state and the phone's
# and the Mac's log lines for it (shots/<id>.png, logs/<id>-*.log). Rows go to the gate's results.tsv (phase
# "phone"). After them the explorer (phone-explore.sh): every declared screen and the controls it can reach, in each cell
# of the matrix, the invariants checked after every step of both. --quick: the journeys and one cell; --cases alone
# runs no explorer. Screenshots and the Mac's device list to $RUN/phone/shots. In the gate it runs after the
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
  . "$PHONE_SRC/playbot.sh"   # review_status, the one reading of a review folder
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
PHONE_BUNDLE=dev.linggen.linggenMobile
VM_SITE_PORT=18767
PHONE_VM="${GATE_PHONE_VM:-gate-phone}"   # another name lets two lanes run side by side (Apple's limit: two macOS VMs)
PHONE_WRANGLER_PID="" PHONE_FLUTTER_PID="" PHONE_TUNNEL_PID="" PHONE_SIM="" PHONE_MOB="" PHONE_SITE="" PHONE_SIZE=6.9
PHONE_MAC_LOG="" PHONE_MACLOG_PID=""

# ── Teardown: what lib.sh's cleanup does not know ────────────────────────────
phone_teardown() {
  local p
  [ -n "$PHONE_MACLOG_PID" ] && kill "$PHONE_MACLOG_PID" 2>/dev/null
  [ -n "$PHONE_TUNNEL_PID" ] && kill "$PHONE_TUNNEL_PID" 2>/dev/null
  # wrangler runs workerd as its child: stop the children, then wrangler.
  if [ -n "$PHONE_WRANGLER_PID" ]; then
    for p in $(pgrep -P "$PHONE_WRANGLER_PID" 2>/dev/null); do pkill -P "$p" 2>/dev/null; kill "$p" 2>/dev/null; done
    kill "$PHONE_WRANGLER_PID" 2>/dev/null
  fi
  phone_sim_down
  [ -n "$PHONE_MOB" ] && git -C "$MOBILE_REPO" worktree remove --force "$PHONE_MOB" >/dev/null 2>&1
  [ -n "$PHONE_SITE" ] && git -C "$SITE_REPO" worktree remove --force "$PHONE_SITE" >/dev/null 2>&1
  PHONE_WRANGLER_PID="" PHONE_TUNNEL_PID="" PHONE_MACLOG_PID="" PHONE_MOB="" PHONE_SITE=""
}
# The phone alone: its app and its simulator (teardown, and before a phone of another size).
phone_sim_down() {
  [ -n "$PHONE_FLUTTER_PID" ] && { pkill -P "$PHONE_FLUTTER_PID" 2>/dev/null; kill "$PHONE_FLUTTER_PID" 2>/dev/null; }
  if [ -n "$PHONE_SIM" ]; then
    pkill -f "idb_companion --udid $PHONE_SIM" 2>/dev/null   # idb starts one per simulator and never ends it
    xcrun simctl shutdown "$PHONE_SIM" >/dev/null 2>&1
    [ "${PHONE_KEEP:-0}" = 1 ] || xcrun simctl delete "$PHONE_SIM" >/dev/null 2>&1
  fi
  PHONE_FLUTTER_PID="" PHONE_SIM=""
}

token_hash() { printf %s "$1" | shasum -a 256 | cut -d' ' -f1; }  # as the site keeps a device's token
phone_gap() { record GAP "$1" "$2"; return 1; }

# ── Preflight ────────────────────────────────────────────────────────────────
phone_preflight() {
  local t
  for t in tart xcrun python3 openssl node; do command -v "$t" >/dev/null || { phone_gap "phone: preflight" "no $t"; return 1; }; done
  command -v idb >/dev/null || { phone_gap "phone: preflight" "no idb (pip install fb-idb; brew install idb-companion): an iOS alert in the simulator cannot be answered"; return 1; }
  [ -x "$PHONE_FLUTTER" ] || { phone_gap "phone: preflight" "no flutter (FLUTTER=…)"; return 1; }
  [ -d "$SITE_REPO/node_modules/stripe" ] || { phone_gap "phone: preflight" "the site's packages are not installed (npm ci in $SITE_REPO, or GATE_SITE_REPO)"; return 1; }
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
  # Accounts are rows, each signed in on one device whose token this run holds, so no sign-in provider is needed. Never users.api_token:
  # an account with the old shared token is one the phone rightly knows already, and gets no introduction.
  # A owns the Mac; B is another person of the household; C has never signed in anywhere before this run.
  TOKEN_A="gate-a-$(openssl rand -hex 16)" TOKEN_B="gate-b-$(openssl rand -hex 16)" TOKEN_C="gate-c-$(openssl rand -hex 16)"
  ACCOUNT_A=gate-a ACCOUNT_B=gate-b ACCOUNT_C=gate-c
  (cd "$PHONE_SITE" && CI=1 WRANGLER_SEND_METRICS=false "$WRANGLER" d1 execute linggen_analytics --local --persist-to "$st" --command \
    "INSERT INTO users (id, display_name, email) VALUES ('$ACCOUNT_A','Gate A','a@gate.invalid'),('$ACCOUNT_B','Gate B','b@gate.invalid'),('$ACCOUNT_C','Gate C','c@gate.invalid'); INSERT INTO device_tokens (id, user_id, token_hash, device_name) VALUES ('dev-a','$ACCOUNT_A','$(token_hash "$TOKEN_A")','Gate A'),('dev-b','$ACCOUNT_B','$(token_hash "$TOKEN_B")','Gate B'),('dev-c','$ACCOUNT_C','$(token_hash "$TOKEN_C")','Gate C');") \
    >>"$dir/site-migrate.log" 2>&1 || { record FAIL "phone: local site" "seeding accounts failed (see $dir/site-migrate.log)"; return 1; }
  SITE_PORT="$(free_port)"
  (cd "$PHONE_SITE" && CI=1 WRANGLER_SEND_METRICS=false exec "$WRANGLER" dev --local --persist-to "$st" --ip 127.0.0.1 --port "$SITE_PORT" \
    --inspector-port 0 --show-interactive-dev-session=false \
    --var "API_KEY:gate-$(openssl rand -hex 8)" --var "IP_HASH_SALT:gate-$(openssl rand -hex 8)" \
    --var "JWT_SECRET:gate-$(openssl rand -hex 16)") \
    >"$dir/site.log" 2>&1 </dev/null &
  PHONE_WRANGLER_PID=$!
  for ((i = 0; i < 90; i++)); do
    me="$(curl -fsS -m 2 "http://127.0.0.1:$SITE_PORT/api/auth/me" -H "authorization: Bearer $TOKEN_A" 2>/dev/null)" && break
    sleep 1
  done
  [ "$(jq -r '.id // empty' <<<"$me" 2>/dev/null)" = "$ACCOUNT_A" ] \
    || { record FAIL "phone: local site" "no /api/auth/me for A after 90 s (see $dir/site.log)"; return 1; }
  record PASS "phone: local site" "wrangler dev --local on 127.0.0.1:$SITE_PORT, accounts $ACCOUNT_A, $ACCOUNT_B and $ACCOUNT_C"
}

# ── The Mac: a fresh VM with the release app, signed in to A on the local site ──
phone_vm_up() {
  local dir="$RUN/phone" ip line
  vm_clone "$BASE_IMAGE" "$PHONE_VM" || return 1
  vm_boot "$PHONE_VM"
  ip="$(vm_ip "$PHONE_VM")"
  PHONE_VM_IP="$ip"
  # A name of its own: every clone of the base image has the image's, and the phone pairs by name (<name>.local) — with
  # another clone on this network it would ask that Mac.
  vm_ssh "$PHONE_VM" "sudo -n scutil --set LocalHostName $PHONE_VM-$$ && sudo -n scutil --set ComputerName $PHONE_VM-$$" \
    || { record FAIL "phone: the Mac's own name on the network" "scutil refused"; return 1; }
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
  phone_mac_open || { record FAIL "phone: Mac app runs" "no engine health 90 s after opening Linggen.app"; return 1; }
  phone_mac_is_current || return 1
  sleep 5
  line="$(vm_ssh "$PHONE_VM" "sed 's/\x1b\[[0-9;]*m//g' ~/.linggen/logs/linggen.* 2>/dev/null | grep -m1 'Configured Models' -A3 | grep -o 'URL: [^ ]*' | tr '\n' ' '")"
  if phone_mac_names_live_site; then
    record FAIL "phone: Mac signed in to A on the local site" "the engine names https://linggen.dev — LINGGEN_SITE_URL did not reach it ($line)"; return 1
  fi
  if vm_ssh "$PHONE_VM" "sed 's/\x1b\[[0-9;]*m//g' ~/.linggen/logs/linggen.* | grep -q 'refused the account key\|registration failed'"; then
    record FAIL "phone: Mac signed in to A on the local site" "the engine's account calls failed — $line"; return 1
  fi
  grep -q "POST /api/instances 200" "$dir/site.log" \
    || { record FAIL "phone: Mac signed in to A on the local site" "no instance registration at the local site — $line"; return 1; }
  # The Mac's log as it is written, on this side: the invariants read what each step added.
  PHONE_MAC_LOG="$dir/mac.log"
  # A file a day, by UTC: one that appears during the run is read from its first line.
  ssh "${ssh_opts[@]}" "admin@$ip" 'cd ~/.linggen/logs || exit; seen=" "; from=0
    while :; do for f in linggen.*; do case "$seen" in *" $f "*) ;; *) seen="$seen$f "; tail -n $from -F "$f" 2>/dev/null & ;; esac; done; from=+1; sleep 2; done' \
    >"$PHONE_MAC_LOG" 2>/dev/null </dev/null &
  PHONE_MACLOG_PID=$!
  PHONE_MAC_NAME="$(vm_ssh "$PHONE_VM" 'curl -fsS -m 5 http://127.0.0.1:9527/api/pair/info' | jq -r '.mac_name // empty')"
  record PASS "phone: Mac signed in to A on the local site" "Linggen.app $(vm_ssh "$PHONE_VM" 'plutil -extract CFBundleShortVersionString raw /Applications/Linggen.app/Contents/Info.plist') at $ip as '$PHONE_MAC_NAME'"
}

# The app's engine is the one under test: an app from an older build fails cases that are fixed since (2026-12-22: the
# mirror's was six days old, three false FAILs after two hours). In the gate it ends the lane; alone (an app picked by hand) it warns.
phone_mac_is_current() {
  local at n verdict=FAIL; [ "$PHONE_ALONE" = 1 ] && verdict=WARN
  at="$(vm_ssh "$PHONE_VM" 'curl -fsS -m 5 http://127.0.0.1:9527/api/health' | jq -r '.commit // empty')"
  n="$(git -C "$PHONE_SRC" rev-list --count "${at:-none}..HEAD" -- ':/src' ':/crates' ':/ui/src' 2>/dev/null)"
  [ "$n" = 0 ] && { record PASS "phone: the Mac app is the engine under test" "$at"; return 0; }
  record "$verdict" "phone: the Mac app is the engine under test" "its engine is ${at:-of no known commit}, ${n:-?} code commits behind — make one with app-with-ling.sh and set GATE_PHONE_APP"
  [ "$verdict" = WARN ]
}

# As a person opens it: LaunchServices, so the engine is the app's child (the app's privacy, not SSH's). `open --env` is
# the one way an env reaches it — `launchctl setenv` over SSH does not. The first open and every reopen (C4, G1) go here.
phone_mac_open() {
  vm_ssh "$PHONE_VM" "open --env LINGGEN_SITE_URL=http://127.0.0.1:$VM_SITE_PORT --env LINGGEN_NO_TELEMETRY=1 /Applications/Linggen.app; \
    for i in \$(seq 90); do curl -fsS -m 2 http://127.0.0.1:9527/api/health >/dev/null 2>&1 && exit 0; sleep 1; done; exit 1"
}
# The env reached the engine: true when anything in its log names the live site (asked again after every restart).
phone_mac_names_live_site() {
  vm_ssh "$PHONE_VM" "sed 's/\x1b\[[0-9;]*m//g' ~/.linggen/logs/linggen.* | grep -q 'https://linggen\.dev'"
}

# ── The phone: a new simulator, a debug build of the phone under test ─────────
phone_source_up() {
  local dir="$RUN/phone"
  PHONE_MOB="$dir/mobile"
  git -C "$MOBILE_REPO" worktree add -q --detach "$PHONE_MOB" "${GATE_MOBILE_REF:-HEAD}" >/dev/null 2>&1 \
    || { record FAIL "phone: build" "git worktree add failed"; PHONE_MOB=""; return 1; }
  # The generated asset packs the build ships (never committed), from the skills under test: every tool/*_assets.sh
  # the phone has (no list of apps here — parts.sh is the one that knows them).
  (cd "$PHONE_MOB" && for a in tool/*_assets.sh; do "$a" "$SKILLS_REPO" || exit 1; done) >"$dir/assets.log" 2>&1 \
    || { record FAIL "phone: build" "asset packs failed (see $dir/assets.log)"; return 1; }
}
phone_sim_up() {
  local dir="$RUN/phone" log rt i
  rt="$PHONE_SIM_RUNTIME"
  [ -n "$rt" ] || rt="$(xcrun simctl list runtimes -j | jq -r '[.runtimes[] | select(.platform == "iOS" and .isAvailable)] | sort_by(.version | split(".") | map(tonumber)) | first | .identifier')"
  PHONE_SIM_NAME="Gate phone $(basename "$RUN") $PHONE_SIZE"
  PHONE_SIM="$(xcrun simctl create "$PHONE_SIM_NAME" "$PHONE_SIM_TYPE" "$rt" 2>"$dir/sim.err")" \
    || { record FAIL "phone: simulator" "simctl create failed: $(head -c 200 "$dir/sim.err")"; PHONE_SIM=""; return 1; }
  xcrun simctl boot "$PHONE_SIM" && xcrun simctl bootstatus "$PHONE_SIM" -b >/dev/null 2>&1 \
    || { record FAIL "phone: simulator" "did not boot"; return 1; }
  # The library holds one picture of this run's own beside the simulator's samples, for the backup cases (access to
  # it is given when iOS asks, as a person does: phone-cases.sh, sim_alert).
  python3 -c 'import sys,zlib,struct
def c(t,d): return struct.pack(">I",len(d))+t+d+struct.pack(">I",zlib.crc32(t+d)&0xffffffff)
w=h=64; raw=b"".join(b"\0"+b"".join(bytes((x*4%256,y*4%256,160)) for x in range(w)) for y in range(h))
open(sys.argv[1],"wb").write(b"\x89PNG\r\n\x1a\n"+c(b"IHDR",struct.pack(">IIBBBBB",w,h,8,2,0,0,0))+c(b"IDAT",zlib.compress(raw))+c(b"IEND",b""))' "$dir/gate-photo.png" \
    && xcrun simctl addmedia "$PHONE_SIM" "$dir/gate-photo.png" >/dev/null 2>&1
  # SILENT: a simulator's speaker is this Mac's; the build plays everything at no volume (the phone's services/silent.dart).
  log="$dir/flutter-run.log"
  [ -f "$log" ] && mv "$log" "$dir/flutter-run-before-$PHONE_SIZE.log" && rm -f "$dir/invariants.jsonl.at"   # the phone before this one
  (cd "$PHONE_MOB" && "$PHONE_FLUTTER" pub get >"$dir/pub-get.log" 2>&1 && exec "$PHONE_FLUTTER" run -d "$PHONE_SIM" --debug \
    --dart-define=SITE_URL="http://127.0.0.1:$SITE_PORT" --dart-define=LINGJING=1 --dart-define=LINGJING_CLOUD=0 --dart-define=LANGUAGE=zh --dart-define=SILENT=1 \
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

. "$PHONE_SRC/phone-cases.sh"
. "$PHONE_SRC/phone-explore.sh"

# ── Holding the setup for a person or an agent working on a case ─────────────
# --hold: after the setup (and the cases asked for, none by default), write what the cases need to held.env and wait
# until $RUN/phone/release exists; then tear down as usual. --attach <run>: run cases against a held setup, rows into
# that run's attach-<time>.tsv; nothing is started or stopped. PHONE_DRIVER may name another phone.py meanwhile.
PHONE_HELD_VARS="RUN SITE_PORT MODEL_PORT TOKEN_A TOKEN_B TOKEN_C ACCOUNT_A ACCOUNT_B ACCOUNT_C PHONE_VM PHONE_VM_IP PHONE_MAC_NAME PHONE_SIM PHONE_SIM_NAME PHONE_WS PHONE_MOB PHONE_APP PHONE_MAC_LOG PHONE_SIZE"
phone_hold() {
  local f="$RUN/phone/held.env" v
  : >"$f"; chmod 600 "$f"
  for v in $PHONE_HELD_VARS; do printf '%s=%q\n' "$v" "${!v:-}" >>"$f"; done
  say "Held: bash $PHONE_SRC/phone.sh --attach $RUN --cases <ids>   ·   stop: touch $RUN/phone/release"
  while [ ! -e "$RUN/phone/release" ]; do sleep 5; done
}

# The lane: gate.sh calls this; run alone, it is the whole run.
phone_lane() {
  PHASE=phone
  say "Phone ↔ Mac: local site, a fresh VM with the release app, a debug phone in a new simulator"
  phone_preflight || return 0
  [ -n "${MODEL_PORT:-}" ] || start_model
  if phone_site_up && phone_vm_up && phone_source_up && phone_sim_up; then
    phone_cases
    phone_explore
  else
    phone_cases_not_run "the lane's setup failed (rows above)"
  fi
  [ "${PHONE_HOLD:-0}" = 1 ] && phone_hold
  phone_teardown
  vm_shutdown "$PHONE_VM"
  [ "${PHONE_KEEP:-0}" = 1 ] || tart delete "$PHONE_VM" >/dev/null 2>&1
  SCRATCH_VMS=("${SCRATCH_VMS[@]/$PHONE_VM}")  # stopped, and kept only with --keep: cleanup must not delete it
}

if [ "$PHONE_ALONE" = 1 ]; then
  PHONE_KEEP=0 PHONE_HOLD=0 PHONE_APP="${GATE_PHONE_APP:-}" attach=""
  while [ $# -gt 0 ]; do
    case "$1" in
      --app) PHONE_APP="$2"; shift 2 ;;
      --keep) PHONE_KEEP=1; shift ;;
      --cases) PHONE_CASES="$2"; PHONE_EXPLORE="${PHONE_EXPLORE:-none}"; shift 2 ;;
      --explore) PHONE_EXPLORE="$2"; shift 2 ;;
      --quick) PHONE_EXPLORE=quick; shift ;;
      --hold) PHONE_HOLD=1; PHONE_CASES="${PHONE_CASES:-none}"; PHONE_EXPLORE="${PHONE_EXPLORE:-none}"; shift ;;
      --attach) attach="$2"; shift 2 ;;
      -h|--help) sed -n '2,30p' "$0"; exit 0 ;;
      *) echo "phone.sh: unknown flag $1" >&2; exit 2 ;;
    esac
  done
  [ "$(printenv LINGGEN_NO_TELEMETRY)" = 1 ] || { echo "phone.sh: export LINGGEN_NO_TELEMETRY=1 first" >&2; exit 2; }
  ensure_key
  if [ -n "$attach" ]; then
    [ -f "$attach/phone/held.env" ] && [ ! -e "$attach/phone/release" ] || { echo "phone.sh: no held setup at $attach" >&2; exit 2; }
    . "$attach/phone/held.env"
    RESULTS="$RUN/attach-$(date +%H%M%S).tsv"; : >"$RESULTS"
    PHASE=phone
    phone_cases
    phone_explore
    PHASE=summary
    summary
    exit $?
  fi
  RUN="${GATE_PHONE_RUN:-$GATE_HOME/runs/phone-$(date +%Y%m%d-%H%M%S)}"   # named by a caller that reads it after
  mkdir -p "$RUN/phone"
  RESULTS="$RUN/results.tsv"; : >"$RESULTS"
  trap cleanup EXIT
  trap 'exit 130' INT TERM
  phone_lane
  PHASE=summary
  summary
  exit $?   # bash reads a script as it runs: stop here, so an edit made during a long run is never executed
fi
