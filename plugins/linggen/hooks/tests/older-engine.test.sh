#!/usr/bin/env bash
# A plugin newer than the engine it talks to: the engine's schemas are strict,
# so a stamp it does not know would refuse the whole call. The stand-in engine
# takes what 3.1.0 took (no writer_session, no writer_host), then what it takes
# now; the hooks send each only what it lists.
set -u
here="$(cd "$(dirname "$0")" && pwd)"
hooks="$here/.."
command -v python3 >/dev/null 2>&1 || { echo "SKIP older-engine: no python3 for the stand-in engine"; exit 0; }
command -v git >/dev/null 2>&1 || { echo "SKIP older-engine: no git"; exit 0; }
tmp="$(mktemp -d "$here/.tmp.XXXXXX")" || exit 1
trap 'kill "${srv:-}" 2>/dev/null; rm -rf "$tmp"' EXIT
export HOME="$tmp/home" TMPDIR="$tmp" LINGGEN_DATA_DIR="$tmp/home/.linggen" GIT_CONFIG_NOSYSTEM=1
unset LINGGEN_TOKEN LINGGEN_CLIENT CLAUDE_PROJECT_DIR LINGGEN_STAMP_CWD_DISABLE LING_MEM_HOST
mkdir -p "$HOME" "$tmp/proj"
fail() { printf 'FAIL %s\n' "$1" >&2; exit 1; }

cat > "$tmp/engine.py" <<'PY'
import json, sys
from http.server import BaseHTTPRequestHandler, HTTPServer
log, extra = sys.argv[1], sys.argv[2].split(",") if sys.argv[2] else []
TAKES = {
    "memory_add": ["content", "cwd", "root", "host", "source_session", "scope"],
    "memory_update": ["id", "content", "status"],
    "memory_delete": ["id"],
    "memory_search": ["op", "query", "scope_root"],
    "memory_upkeep": ["op", "message", "sha", "cwd", "root"],
}
class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if req["method"] == "tools/list":
            result = {"tools": [{"name": n, "inputSchema": {"properties": {k: {} for k in f + (extra if n != "memory_search" else [])}}} for n, f in TAKES.items()]}
        else:
            with open(log, "a") as f: f.write(json.dumps(req["params"]["arguments"]) + "\n")
            result = {"content": [{"type": "text", "text": json.dumps({"tasks": [{"id": "abcdefghij", "action": "advanced"}]})}]}
        b = json.dumps({"jsonrpc": "2.0", "id": 1, "result": result}).encode()
        self.send_response(200); self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)
s = HTTPServer(("127.0.0.1", 0), H)
print(s.server_address[1], flush=True)
s.serve_forever()
PY
engine() { # <fields beside 3.1.0's>
  kill "${srv:-}" 2>/dev/null; : >"$tmp/port"; : >"$tmp/calls"
  python3 -I "$tmp/engine.py" "$tmp/calls" "$1" >"$tmp/port" & srv=$!
  for _ in $(seq 1 50); do [ -s "$tmp/port" ] && break; sleep 0.1; done
  LINGGEN_PORT="$(cat "$tmp/port")"; [ -n "$LINGGEN_PORT" ] || fail "the stand-in engine did not start"
  export LINGGEN_HOST=127.0.0.1 LINGGEN_PORT
}
sent() { # <tool> <tool_input>: what goes to the engine
  local out
  out="$(jq -nc --arg t "mcp__plugin_linggen_linggen__$1" --argjson i "$2" --arg c "$tmp/proj" \
    '{tool_name:$t, tool_input:$i, cwd:$c, session_id:"s1"}' | bash "$hooks/stamp-cwd.sh")" || fail "$1: exit"
  [ -n "$out" ] && printf '%s' "$out" | jq -c '.hookSpecificOutput.updatedInput' || printf '%s' "$2"
}
is() { printf '%s' "$2" | jq -e "$3" >/dev/null || fail "$1: got $2"; }
g() { git -C "$tmp/proj" -c user.name=t -c user.email=t@example.com "$@" >/dev/null 2>&1; }
g init -q; g commit -q --allow-empty -m "work

Task: abcdefghij"
commit() { jq -nc --arg d "$tmp/proj" '{tool_name:"Bash", tool_input:{command:"git commit"}, cwd:$d, session_id:"s1"}' | bash "$hooks/commit-task.sh" >/dev/null; tail -n 1 "$tmp/calls"; }

engine ""
is "an update on an older engine" "$(sent memory_update '{"id":"a","status":"close"}')" '. == {id:"a", status:"close"}'
is "a delete on an older engine" "$(sent memory_delete '{"id":"a"}')" '. == {id:"a"}'
is "an add keeps the stamps it knows" "$(sent memory_add '{"content":"x"}')" \
  '.content == "x" and .source_session == "s1" and .host == "claude-code" and has("cwd") and (has("writer_session") or has("writer_host") | not)'
is "a writer the model typed is still taken off" "$(sent memory_update '{"id":"a","writer_session":"x"}')" '. == {id:"a"}'
is "a commit on an older engine" "$(commit)" '.op == "task_commit" and (has("writer_session") or has("writer_host") | not)'

engine "writer_session,writer_host"
is "an update on this engine" "$(sent memory_update '{"id":"a"}')" '. == {id:"a", writer_session:"s1", writer_host:"claude-code"}'
is "a commit on this engine" "$(commit)" '.writer_session == "s1" and .writer_host == "claude-code"'

printf 'ok: an engine is sent only the stamps it takes\n'
