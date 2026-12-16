#!/usr/bin/env bash
# Antigravity's hook adapter (hooks/antigravity.sh), run from the plugin as the
# installer stages it: SessionStart injects core memory, PreInvocation injects
# recall once per user message (it fires before every model call), anything
# else and any failure is `{}`. The engine is a stand-in on a free port of its
# own — never the real one — and the home is a scratch one.
set -u
here="$(cd "$(dirname "$0")" && pwd)"
install="$(cd "$here/../../scripts" && pwd)/antigravity.sh"
command -v python3 >/dev/null 2>&1 || { echo "SKIP antigravity-hooks: no python3 for the stand-in engine"; exit 0; }
tmp="$(mktemp -d "$here/.tmp.XXXXXX")" || exit 1
trap 'kill "${srv:-}" 2>/dev/null; rm -rf "$tmp"' EXIT
export HOME="$tmp/home" TMPDIR="$tmp"
export LINGGEN_DATA_DIR="$HOME/.linggen"
unset LINGGEN_HOST LINGGEN_PORT LINGGEN_TOKEN CLAUDE_PLUGIN_ROOT PLUGIN_ROOT LINGGEN_CLIENT
mkdir -p "$HOME"
fail() { printf 'FAIL %s\n' "$1" >&2; exit 1; }

# The stand-in: /api/health, and /mcp answering memory_upkeep's start with a
# core block and its recall with one row. It records the x-linggen-turn header.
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
        op = req.get("params", {}).get("arguments", {}).get("op")
        with open(log, "a") as f: f.write("%s/%s turn=%s\n" % (name, op, self.headers.get("x-linggen-turn")))
        if name == "memory_upkeep" and op == "task_commit":
            with open(log, "a") as f: f.write(json.dumps(req["params"]["arguments"]) + "\n")
            text = json.dumps({"tasks": [{"id": "abcdefghij", "action": "advanced"}]})
        elif name == "memory_upkeep" and op == "recall": text = json.dumps({"rows": [{"id": "r1"}], "block": "From memory (preference, from=user, codex, 2026-11-01, score=0.90, id=r1): Alex likes short answers", "capture": "Memory capture: keep it."})
        elif name == "memory_upkeep": text = json.dumps({"block": "CORE: Alex bakes sourdough"})
        elif name == "task_get": text = json.dumps({"tasks": [{"id": "held1"}], "reminder": "Finish the held task"})
        else: text = "[]"
        self._send({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "text", "text": text}]}})
s = HTTPServer(("127.0.0.1", 0), H)
print(s.server_address[1], flush=True)
s.serve_forever()
PY
python3 -I "$tmp/engine.py" "$tmp/calls.log" >"$tmp/port" &
srv=$!
for _ in $(seq 1 50); do [ -s "$tmp/port" ] && break; sleep 0.1; done
port="$(cat "$tmp/port")"; [ -n "$port" ] || fail "the stand-in engine did not start"
export LINGGEN_PORT="$port" LINGGEN_NO_ENGINE_INSTALL=1 LINGGEN_BIN=/nonexistent

bash "$install" install >/dev/null || fail "install"
root="$HOME/.gemini/config/plugins/linggen"
# Antigravity runs a plugin's hook in the plugin folder, with PLUGIN_ROOT set.
hook() { # <JSON of the hook input>
  printf '%s' "$1" | (cd "$root" && PLUGIN_ROOT="$root" ./hooks/antigravity.sh)
}
text_of() { jq -r '.injectSteps[0].systemMessage.systemMessage // empty'; }

# SessionStart: core memory as one system message.
out="$(hook '{"hookEventName":"SessionStart","conversationId":"c1","cwd":"/work/proj"}')"
printf '%s' "$out" | text_of | grep -q 'CORE: Alex bakes sourdough' || fail "no core memory at session start: $out"
[ "$(printf '%s' "$out" | jq '.injectSteps | length')" = 1 ] || fail "want one injected step"

# PreInvocation: the recalled row, and the person's turn is told to Linggen.
msg='{"hookEventName":"PreInvocation","conversationId":"c1","cwd":"/work/proj","lastUserInput":"how should you answer me today?","invocationNum":0}'
out="$(hook "$msg")"
printf '%s' "$out" | text_of | grep -q 'From memory (preference.*Alex likes short answers' || fail "no recall: $out"
grep -q 'memory_upkeep/recall turn=antigravity' "$tmp/calls.log" || fail "the turn was not told to Linggen as antigravity"

# The same message again in that conversation (the next model call of the turn): nothing.
[ "$(hook "$msg")" = '{}' ] || fail "recalled twice for one user message"
# A new message in that conversation, and the same one in another: recalled.
out="$(hook "${msg/how should you answer me today?/what did we decide about the plan?}")"
printf '%s' "$out" | text_of | grep -q 'From memory' || fail "no recall for a new message"
out="$(hook "${msg/\"c1\"/\"c2\"}")"
printf '%s' "$out" | text_of | grep -q 'From memory' || fail "no recall in another conversation"

# Lazy and eager MCP calls both use the shared stamping decision.
out="$(hook '{"hookEventName":"PreToolUse","conversationId":"c1","cwd":"/work/proj","toolCall":{"name":"call_mcp_tool","args":{"ServerName":"memory","ToolName":"memory_update","Arguments":{"id":"t1","writer_session":"spoof"}}}}')"
printf '%s' "$out" | jq -e '.overwrite.Arguments == {id:"t1", writer_session:"c1", writer_host:"antigravity"}' >/dev/null || fail "lazy stamp: $out"
out="$(hook '{"hookEventName":"PreToolUse","conversationId":"c2","toolCall":{"name":"mcp_memory_memory_delete","args":{"id":"t2"}}}')"
printf '%s' "$out" | jq -e '.overwrite == {id:"t2", writer_session:"c2", writer_host:"antigravity"}' >/dev/null || fail "eager stamp: $out"
[ "$(hook '{"hookEventName":"PreToolUse","conversationId":"c2","toolCall":{"name":"run_command","args":{}}}')" = '{}' ] || fail "stamped a non-MCP call"
[ "$(hook '{"hookEventName":"PreToolUse","toolCall":{"name":"mcp_memory_memory_update","args":{"id":"t"}}}')" = '{}' ] || fail "stamped without a conversation"

# PostToolUse passes a real scratch commit to the shared hook and preserves the tool result.
jq -e '.linggen.PostToolUse[] | select(.matcher == "run_command") | .hooks[].command | test("antigravity.sh")' "$root/hooks.json" >/dev/null || fail "PostToolUse not registered"
repo="$tmp/repo"; mkdir -p "$repo"
git -C "$repo" init -q
git -C "$repo" -c user.name=t -c user.email=t@example.com commit --allow-empty -q -m 'test change' -m 'Task: abcdefghij' || fail "scratch commit"
sha="$(git -C "$repo" rev-parse HEAD)"
payload="$(jq -nc --arg d "$repo" '{hookEventName:"PostToolUse", conversationId:"commit1", cwd:$d, result:"command succeeded", toolCall:{name:"run_command", args:{CommandLine:"git commit -m test"}}}')"
out="$(hook "$payload")"
printf '%s' "$out" | jq -e '.overwriteResult | contains("command succeeded") and contains("abcdefghij advanced")' >/dev/null || fail "commit context: $out"
call="$(grep '"op": "task_commit"' "$tmp/calls.log" | tail -1)"
printf '%s' "$call" | jq -e --arg s "$sha" '.sha == $s and .writer_session == "commit1" and .writer_host == "antigravity" and (.message | contains("Task: abcdefghij"))' >/dev/null || fail "commit not forwarded: $call"
count="$(grep -c 'memory_upkeep/task_commit' "$tmp/calls.log")"
payload="$(jq -nc --arg d "$repo" '{hookEventName:"PostToolUse", conversationId:"commit1", cwd:$d, toolCall:{name:"run_command", args:{CommandLine:"ls -la"}}}')"
[ "$(hook "$payload")" = '{}' ] || fail "non-git command produced output"
[ "$(grep -c 'memory_upkeep/task_commit' "$tmp/calls.log")" = "$count" ] || fail "non-git command forwarded"

out="$(hook '{"hookEventName":"Stop","conversationId":"stop1","continuationActive":false}')"
printf '%s' "$out" | jq -e '.decision == "continue" and .reason == "Finish the held task"' >/dev/null || fail "stop reminder: $out"
[ "$(hook '{"hookEventName":"Stop","conversationId":"stop1","continuationActive":true}')" = '{}' ] || fail "continued twice"
[ "$(hook '{"hookEventName":"Stop","conversationId":"stop1"}')" = '{}' ] || fail "reminded twice"

# Nothing to say, other events, no input, no engine: always a JSON object.
[ "$(hook '{"hookEventName":"PreInvocation","conversationId":"c3","lastUserInput":""}')" = '{}' ] || fail "recalled for an empty message"
[ "$(hook '{"hookEventName":"Stop"}')" = '{}' ] || fail "answered an event it is not registered for"
[ "$(hook '')" = '{}' ] || fail "no input did not give {}"
kill "$srv"; wait "$srv" 2>/dev/null
out="$(LINGGEN_PORT=1 hook '{"hookEventName":"PreInvocation","conversationId":"c4","lastUserInput":"a message long enough"}')"
printf '%s' "$out" | jq -e 'type == "object"' >/dev/null || fail "engine down: not a JSON object: $out"
out="$(LINGGEN_PORT=1 hook '{"hookEventName":"SessionStart","conversationId":"c4"}')"
printf '%s' "$out" | jq -e 'type == "object"' >/dev/null || fail "engine down at start: not a JSON object: $out"

echo "ok antigravity-hooks"
