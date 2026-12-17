#!/usr/bin/env bash
# Stop hook (stop-tasks.sh): a session that still holds active tasks is told
# once, with the words the engine sends; a session holding none is told the
# next todo once; the same ids at the next stop, a
# stop that is already a continuation, no held tasks, no session and an
# unreachable engine all stay silent. A fake MCP door (python) stands in for
# the engine and holds the answer in a file.
set -u
here="$(cd "$(dirname "$0")" && pwd)"
plugin="$(cd "$here/../.." && pwd)"
command -v python3 >/dev/null 2>&1 || { echo "skip: no python3"; exit 0; }
tmp="$(mktemp -d "$here/.tmp.XXXXXX")" || exit 1
trap '[ -z "${srv:-}" ] || kill "$srv" 2>/dev/null; rm -rf "$tmp"' EXIT
export HOME="$tmp/home" TMPDIR="$tmp"
mkdir -p "$HOME"
export LINGGEN_DATA_DIR="$tmp/.linggen"
unset LINGGEN_TOKEN LINGGEN_CLIENT
fail() { printf 'FAIL %s\n' "$1" >&2; exit 1; }

cat >"$tmp/door.py" <<'PY'
import http.server, json, sys
log = open(sys.argv[1], "a")
answer = sys.argv[2]
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def _send(self, obj):
        out = json.dumps(obj).encode()
        self.send_response(200); self.send_header("Content-Length", str(len(out))); self.end_headers(); self.wfile.write(out)
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        p = body["params"]
        log.write(json.dumps({"name": p["name"], "args": p["arguments"]}) + "\n"); log.flush()
        text = open(answer).read()
        self._send({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "text", "text": text}]}})
s = http.server.HTTPServer(("127.0.0.1", 0), H)
print(s.server_port, flush=True)
s.serve_forever()
PY
held() { # <id>... — the engine's answer for these held tasks
  printf '%s\n' "$@" | jq -Rnc '[inputs] as $ids | {total: ($ids|length),
    tasks: [$ids[] | {id: ., status: "active", title: ("t " + .)}],
    reminder: ("You still hold these tasks as active:\n" + ([$ids[] | "- \(.) t \(.)"] | join("\n")))}'
}
none='{"total":0,"tasks":[]}'
printf '%s' "$none" >"$tmp/answer"
python3 "$tmp/door.py" "$tmp/calls" "$tmp/answer" >"$tmp/port" & srv=$!
for _ in $(seq 1 50); do [ -s "$tmp/port" ] && break; sleep 0.1; done
port="$(cat "$tmp/port")"; [ -n "$port" ] || fail "the fake door did not start"
export LINGGEN_HOST=127.0.0.1 LINGGEN_PORT="$port"
touch "$tmp/calls"

stop() { # <session> [stop_hook_active]
  jq -nc --arg s "$1" --argjson a "${2:-false}" '{session_id:$s, hook_event_name:"Stop", stop_hook_active:$a}' \
    | bash "$plugin/hooks/stop-tasks.sh"
}

# Nothing held: silent, and the engine was asked for this session.
out="$(stop s1)"; [ -z "$out" ] || fail "no held task, yet: $out"
call="$(tail -n 1 "$tmp/calls")"
[ "$(printf '%s' "$call" | jq -r '.name + "/" + .args.held_by')" = "task_get/s1" ] || fail "wrong call: $call"

# Holding none, with a todo open: one block naming it, the root sent along;
# the same todo at the next stop is silent.
printf '{"total":0,"tasks":[],"next":"nnnnnnnnnn","reminder":"Next todo: nnnnnnnnnn renew the passport — take it"}' >"$tmp/answer"
out="$(jq -nc '{session_id:"s0", hook_event_name:"Stop", cwd:"/somewhere/proj"}' | bash "$plugin/hooks/stop-tasks.sh")"
printf '%s' "$out" | jq -e '.decision == "block" and (.reason | startswith("Next todo: nnnnnnnnnn"))' >/dev/null \
  || fail "the next todo was not told: $out"
call="$(tail -n 1 "$tmp/calls")"
[ "$(printf '%s' "$call" | jq -r '.args.scope_root // empty')" != "" ] || fail "no root sent: $call"
out="$(stop s0)"; [ -z "$out" ] || fail "the same todo was told twice: $out"
printf '%s' "$none" >"$tmp/answer"

# Held: one block, with the engine's words and the ids.
held aaaaaaaaaa bbbbbbbbbb >"$tmp/answer"
out="$(stop s1)"
printf '%s' "$out" | jq -e '.decision == "block" and (.reason | startswith("You still hold these tasks") and contains("aaaaaaaaaa") and contains("bbbbbbbbbb"))' >/dev/null \
  || fail "held tasks were not blocked with the reminder: $out"

# The same ids at the next stop: silent.
out="$(stop s1)"; [ -z "$out" ] || fail "the same ids were told twice: $out"

# A new id blocks again; another session has its own marker.
held aaaaaaaaaa cccccccccc >"$tmp/answer"
out="$(stop s1)"; printf '%s' "$out" | jq -e '.decision == "block"' >/dev/null || fail "a new id was not told: $out"
out="$(stop s2)"; printf '%s' "$out" | jq -e '.decision == "block"' >/dev/null || fail "another session was not told: $out"

# A stop that is a continuation of a block never blocks.
held dddddddddd >"$tmp/answer"
out="$(stop s3 true)"; [ -z "$out" ] || fail "a continuation was blocked: $out"
out="$(stop s3)"; printf '%s' "$out" | jq -e '.decision == "block"' >/dev/null || fail "the held id was not told after a skipped continuation: $out"

# No session id: no ask at all.
: >"$tmp/calls"
out="$(printf '{"hook_event_name":"Stop"}' | bash "$plugin/hooks/stop-tasks.sh")"
[ -z "$out" ] && [ ! -s "$tmp/calls" ] || fail "a stop with no session asked or blocked: $out"

# An answer with tasks but no words, or not JSON: silent.
printf '{"total":1,"tasks":[{"id":"eeeeeeeeee"}]}' >"$tmp/answer"
out="$(stop s4)"; [ -z "$out" ] || fail "blocked with no reminder: $out"
printf 'not json' >"$tmp/answer"
out="$(stop s4)"; [ -z "$out" ] || fail "blocked on a bad answer: $out"

# A marker that cannot be written: no block, never a loop.
held ffffffffff >"$tmp/answer"
rm -rf "$LINGGEN_DATA_DIR/hook-state" && : >"$LINGGEN_DATA_DIR/hook-state"
out="$(stop s5)"; [ -z "$out" ] || fail "blocked with no marker written: $out"
rm -f "$LINGGEN_DATA_DIR/hook-state"

# Engine down: silent.
kill "$srv"; wait "$srv" 2>/dev/null; srv=""
out="$(stop s6)"; [ -z "$out" ] || fail "blocked with no engine: $out"

# Both hosts register it at Stop.
jq -e '.hooks.Stop[].hooks[].command | test("stop-tasks.sh")' "$plugin/hooks/hooks.json" >/dev/null || fail "Claude Code does not run it at Stop"
jq -e '.hooks.Stop[].hooks[].command | test("LINGGEN_CLIENT=codex .*stop-tasks.sh")' "$plugin/hooks/codex.hooks.json" >/dev/null || fail "Codex does not run it at Stop"
echo "ok stop-tasks"
