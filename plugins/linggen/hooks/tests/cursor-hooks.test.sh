#!/usr/bin/env bash
# Cursor's hook adapter (hooks/cursor.sh), run from the plugin as the installer
# stages it. sessionStart injects core memory and the task rules.
# afterShellExecution forwards a commit whose message has Task:. The engine is
# a stand-in on a free port — never the real one — and the home is a scratch one.
# LINGGEN_BIN=/nonexistent LINGGEN_NO_ENGINE_INSTALL=1 so this never starts
# the installed engine (the stand-in is the only one that answers).
set -u
here="$(cd "$(dirname "$0")" && pwd)"
install="$(cd "$here/../../scripts" && pwd)/cursor.sh"
command -v python3 >/dev/null 2>&1 || { echo "SKIP cursor-hooks: no python3 for the stand-in engine"; exit 0; }
tmp="$(mktemp -d "$here/.tmp.XXXXXX")" || exit 1
trap 'kill "${srv:-}" 2>/dev/null; rm -rf "$tmp"' EXIT
export HOME="$tmp/home" TMPDIR="$tmp"
export LINGGEN_DATA_DIR="$HOME/.linggen"
export LINGGEN_BIN=/nonexistent LINGGEN_NO_ENGINE_INSTALL=1
unset LINGGEN_HOST LINGGEN_PORT LINGGEN_TOKEN CLAUDE_PLUGIN_ROOT PLUGIN_ROOT LINGGEN_CLIENT
mkdir -p "$HOME"
fail() { printf 'FAIL %s\n' "$1" >&2; exit 1; }

cat > "$tmp/engine.py" <<'PY'
import json, sys
from http.server import BaseHTTPRequestHandler, HTTPServer
log = sys.argv[1]
class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def _send(self, obj):
        b = json.dumps(obj).encode()
        self.send_response(200); self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def do_GET(self): self._send({"ok": True})
    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        name = req.get("params", {}).get("name")
        args = req.get("params", {}).get("arguments", {})
        op = args.get("op")
        with open(log, "a") as f: f.write("%s/%s\n" % (name, op))
        if name == "memory_upkeep" and op == "task_commit":
            with open(log, "a") as f: f.write(json.dumps(args) + "\n")
            text = json.dumps({"tasks": [{"id": "abcdefghij", "action": "closed"}]})
        elif name == "memory_upkeep" and op == "session_start":
            text = json.dumps({"block": "CORE: Alex bakes sourdough", "rules_block": "TASK RULES: name the task"})
        else:
            text = "[]"
        self._send({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "text", "text": text}]}})
s = HTTPServer(("127.0.0.1", 0), H)
print(s.server_address[1], flush=True)
s.serve_forever()
PY
python3 -I "$tmp/engine.py" "$tmp/calls.log" >"$tmp/port" &
srv=$!
for _ in $(seq 1 50); do [ -s "$tmp/port" ] && break; sleep 0.1; done
port="$(cat "$tmp/port")"; [ -n "$port" ] || fail "the stand-in engine did not start"
export LINGGEN_PORT="$port"

bash "$install" install >/dev/null || fail "install"
root="$HOME/.cursor/linggen"
# Cursor runs a user hook with cwd ~/.cursor. The staged adapter finds its
# own root from its path.
hook() {
  printf '%s' "$1" | (cd "$HOME/.cursor" && ./linggen/hooks/cursor.sh)
}

out="$(hook '{"hook_event_name":"sessionStart","session_id":"s1","composer_mode":"agent","workspace_roots":["/work/proj"]}')"
printf '%s' "$out" | jq -e '.additional_context | contains("CORE: Alex bakes sourdough") and contains("TASK RULES: name the task")' >/dev/null \
  || fail "session start: $out"
grep -q 'memory_upkeep/session_start' "$tmp/calls.log" || fail "session start did not call the engine"

repo="$tmp/repo"; mkdir -p "$repo"
git -C "$repo" init -q
git -C "$repo" -c user.name=t -c user.email=t@example.com commit --allow-empty -q -m 'test change' -m 'Task: abcdefghij close' || fail "scratch commit"
sha="$(git -C "$repo" rev-parse HEAD)"
payload="$(jq -nc --arg d "$repo" '{hook_event_name:"afterShellExecution", conversation_id:"commit1", cwd:$d, command:"git commit -m test", output:"ok"}')"
out="$(hook "$payload")"
[ "$out" = '{}' ] || fail "afterShellExecution should not inject context: $out"
call="$(grep '"op": "task_commit"' "$tmp/calls.log" | tail -1)"
printf '%s' "$call" | jq -e --arg s "$sha" '.sha == $s and (has("writer_session") | not) and (has("writer_host") | not) and (.message | contains("Task: abcdefghij close"))' >/dev/null \
  || fail "commit not forwarded: $call"
count="$(grep -c 'memory_upkeep/task_commit' "$tmp/calls.log")"
[ "$(hook '{"hook_event_name":"afterShellExecution","command":"ls -la","cwd":"/tmp"}')" = '{}' ] || fail "non-git command produced output"
[ "$(grep -c 'memory_upkeep/task_commit' "$tmp/calls.log")" = "$count" ] || fail "non-git command forwarded"

[ "$(hook '')" = '{}' ] || fail "no input did not give {}"
[ "$(hook '{"hook_event_name":"stop"}')" = '{}' ] || fail "answered an event it is not registered for"
kill "$srv"; wait "$srv" 2>/dev/null
out="$(LINGGEN_PORT=1 hook '{"hook_event_name":"sessionStart","session_id":"s2"}')"
printf '%s' "$out" | jq -e 'type == "object"' >/dev/null || fail "engine down: not a JSON object: $out"

echo "ok cursor-hooks"
