# Release gate — inside the Linux container (linux.sh): a person's first install and first start, on a home that was
# never used. Env from the host: ARCH, LING_VERSION, LING_SHA (the binary in the release's archive), GATE_SOURCE,
# MIRROR. RESULT lines and the exit line as in the Mac VM (vm/common.sh).
p="linux $ARCH"
[ ! -e "$HOME/.linggen" ]; FRESH=$?
# What a person has before `curl … | bash`; jq is the checks' own.
{ apt-get update && apt-get install -y --no-install-recommends curl ca-certificates jq procps lsof; } >/tmp/apt.log 2>&1 \
  || { printf 'RESULT\tGAP\t%s: the container has curl\tapt-get: %s\n' "$p" "$(tail -1 /tmp/apt.log)"; printf 'GATE_EXIT\t0\n'; exit 0; }
. ./common.sh
sha() { sha256sum "$1" 2>/dev/null | awk '{print $1}'; }

check "$p: fresh home (no ~/.linggen)" "$FRESH" "~/.linggen is there before the install"
gate_prepare_vm_telemetry
install_app_release "$OUT/install.log"
check "$p: install.sh exits 0" $? "$(tail -3 "$OUT/install.log")" "$(. /etc/os-release; echo "$PRETTY_NAME")"
LING="$(command -v ling)"
[ -n "$LING" ] && [ "$(sha "$LING")" = "$LING_SHA" ]
check "$p: the installed ling is the release's" $? "at ${LING:-nowhere}: sha $(sha "${LING:-/none}" | cut -c1-12), want ${LING_SHA:0:12}" "$LING, sha ${LING_SHA:0:12}"
v="$(ling --version 2>"$OUT/version.err" | awk '{print $2}')"
[ "$v" = "$LING_VERSION" ]
check "$p: ling runs" $? "--version says '${v:-nothing}', want $LING_VERSION — $(tail -2 "$OUT/version.err")" "v$v on $(uname -m)"
[ -n "$v" ] || exit 0  # it does not run: nothing below can say more

# The engine starts without the network: its start would fetch a gigabyte of models, and none is needed here.
export https_proxy=http://127.0.0.1:9 HTTPS_PROXY=http://127.0.0.1:9 no_proxy=127.0.0.1,localhost
start_engine 180
check "$p: ling starts the engine" $? "no health on $EP — $(tail -2 "$OUT/ling-start.log") $(tail -2 "$LG/ling.log" 2>/dev/null)"
health="$(curl -fsS -m 5 "http://127.0.0.1:$EP/api/health")"
[ "$(jq -r .version <<<"$health")" = "$LING_VERSION" ] && [ "$(jq -r .exe <<<"$health")" = "$(realpath "$LING")" ]
check "$p: health names this release and this binary" $? "$health" "$(jq -r '"v\(.version) · \(.exe) · \(.commit)"' <<<"$health")"
page="$(curl -fsS -m 10 "http://127.0.0.1:$EP/")"
js="$(grep -oE 'src="/[^"]+\.js"' <<<"$page" | head -1 | cut -d'"' -f2)"
[ -n "$js" ] && [ "$(curl -fsS -m 20 "http://127.0.0.1:$EP$js" | wc -c)" -gt 10000 ]
check "$p: the page and its script are served" $? "script '${js:-none}' in: $(head -c 120 <<<"$page")" "$js"
engine_mem_health 60
check "$p: memory answers through the engine" $? "no ok from $ENGINE_MEM/api/health"
schema="$(ling mem stats 2>"$OUT/stats.err" | jq -r .schema_version)"
[[ "$schema" =~ ^[0-9]+$ ]]
check "$p: ling mem reads the store" $? "$(tail -2 "$OUT/stats.err")" "schema v$schema"
! grep -hE 'panicked at|SIGILL|Illegal instruction' "$LG/ling.log" "$OUT"/*.log "$LG"/logs/* >"$OUT/panics.txt" 2>/dev/null
check "$p: no panic in the logs" $? "$(head -2 "$OUT/panics.txt")"
ling stop >"$OUT/stop.log" 2>&1; sleep 2
! curl -fsS -m 2 "http://127.0.0.1:$EP/api/health" >/dev/null 2>&1
check "$p: ling stop stops it" $? "$EP still answers — $(tail -1 "$OUT/stop.log")"

if [ "$GATE_SOURCE" != public ]; then
  unset https_proxy HTTPS_PROXY
  before="$(sha "$LING")"
  curl -fsSL "$BAD/install.sh" | env LINGGEN_RELEASE_BASE="$BAD" bash >"$OUT/install-bad.log" 2>&1
  rc=$?
  [ "$rc" != 0 ] && grep -q 'SHA-256 mismatch' "$OUT/install-bad.log" && [ "$(sha "$LING")" = "$before" ]
  check "$p: install.sh refuses a wrong sha256, the installed ling kept" $? "exit $rc — $(tail -1 "$OUT/install-bad.log")" "$(grep -m1 mismatch "$OUT/install-bad.log" | cut -c1-80)"
fi
exit 0
