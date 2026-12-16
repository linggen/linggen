#!/usr/bin/env bash
# PostToolUse on Bash (commit-task.sh): a `git commit` whose message has a
# `Task:` line is forwarded to memory as `memory_upkeep op=task_commit` with
# the whole message and the hash, and what moved is said in one line; any
# other Bash call, or a commit with no `Task:` line, sends nothing. A fake MCP
# door (python) stands in for the engine; the repository is a scratch one.
set -u
here="$(cd "$(dirname "$0")" && pwd)"
plugin="$(cd "$here/../.." && pwd)"
command -v python3 >/dev/null 2>&1 || { echo "skip: no python3"; exit 0; }
command -v git >/dev/null 2>&1 || { echo "skip: no git"; exit 0; }
tmp="$(mktemp -d "$here/.tmp.XXXXXX")" || exit 1
trap '[ -z "${srv:-}" ] || kill "$srv" 2>/dev/null; rm -rf "$tmp"' EXIT
export HOME="$tmp/home" TMPDIR="$tmp" GIT_CONFIG_NOSYSTEM=1
mkdir -p "$HOME"
export LINGGEN_DATA_DIR="$tmp/.linggen"
unset LINGGEN_TOKEN LINGGEN_CLIENT
fail() { printf 'FAIL %s\n' "$1" >&2; exit 1; }

cat >"$tmp/door.py" <<'PY'
import http.server, json, sys
log = open(sys.argv[1], "a")
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def _send(self, obj):
        out = json.dumps(obj).encode()
        self.send_response(200); self.send_header("Content-Length", str(len(out))); self.end_headers(); self.wfile.write(out)
    def do_GET(self): self._send({"ok": True})
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        p = body["params"]
        log.write(json.dumps({"name": p["name"], "args": p["arguments"]}) + "\n"); log.flush()
        text = json.dumps({"tasks": [{"id": "abcdefghij", "action": "advanced"}, {"id": "zzzzzzzzzz", "action": "not_found"}]})
        self._send({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "text", "text": text}]}})
s = http.server.HTTPServer(("127.0.0.1", 0), H)
print(s.server_port, flush=True)
s.serve_forever()
PY
python3 "$tmp/door.py" "$tmp/calls" >"$tmp/port" & srv=$!
for _ in $(seq 1 50); do [ -s "$tmp/port" ] && break; sleep 0.1; done
port="$(cat "$tmp/port")"; [ -n "$port" ] || fail "the fake door did not start"
export LINGGEN_HOST=127.0.0.1 LINGGEN_PORT="$port"
touch "$tmp/calls"

repo="$tmp/repo"; mkdir -p "$repo"
g() { git -C "$repo" -c user.name=t -c user.email=t@example.com "$@" >/dev/null 2>&1; }
g init -q
hook() { # <command>
  jq -nc --arg c "$1" --arg d "$repo" '{tool_name:"Bash", tool_input:{command:$c}, cwd:$d, session_id:"s1", hook_event_name:"PostToolUse"}' \
    | bash "$plugin/hooks/commit-task.sh"
}

# Not a commit: nothing is sent.
out="$(hook "ls -la")"; [ -z "$out" ] && [ ! -s "$tmp/calls" ] || fail "a plain command was forwarded"

# A commit with no Task: line: nothing is sent.
echo a >"$repo/a"; g add a; g commit -q -m "plain change"
out="$(hook 'git commit -m "plain change"')"; [ -z "$out" ] && [ ! -s "$tmp/calls" ] || fail "a commit with no trailer was forwarded"

# A commit naming a task: the whole message and the hash go to memory.
echo b >"$repo/b"; g add b; g commit -q -m "hives: move them" -m "Task: abcdefghij"
sha="$(git -C "$repo" log -1 --format=%H)"
out="$(hook 'git -c user.name=x commit -m "hives: move them" -m "Task: abcdefghij"')"
call="$(tail -n 1 "$tmp/calls")"
[ "$(printf '%s' "$call" | jq -r .name)" = memory_upkeep ] || fail "not memory_upkeep: $call"
[ "$(printf '%s' "$call" | jq -r .args.op)" = task_commit ] || fail "not op=task_commit: $call"
[ "$(printf '%s' "$call" | jq -r .args.sha)" = "$sha" ] || fail "wrong sha: $call"
[ "$(printf '%s' "$call" | jq -r '.args.writer_session + "/" + .args.writer_host')" = "s1/claude-code" ] || fail "the committing session was not sent: $call"
printf '%s' "$call" | jq -e '.args.message | startswith("hives: move them\n\nTask: abcdefghij")' >/dev/null || fail "wrong message: $call"
printf '%s' "$out" | jq -e --arg s "${sha:0:7}" '.hookSpecificOutput.hookEventName == "PostToolUse"
  and .hookSpecificOutput.additionalContext == "Linggen recorded commit \($s) on task: abcdefghij advanced."' >/dev/null \
  || fail "what moved was not said: $out"

# Codex: its manifest sends Bash calls here too, and an input with no cwd
# reads the commit from the hook's own working folder (the session's).
jq -e '.hooks.PostToolUse[] | select(.matcher == "^Bash$") | .hooks[].command | test("commit-task.sh")' \
  "$plugin/hooks/codex.hooks.json" >/dev/null || fail "Codex's hooks do not forward commits"
echo c >"$repo/c"; g add c; g commit -q -m "hives: weigh them" -m "Task: abcdefghij close"
sha="$(git -C "$repo" log -1 --format=%H)"
(cd "$repo" && jq -nc '{tool_name:"Bash", tool_input:{command:"git commit -m x"}, hook_event_name:"PostToolUse"}' \
  | LINGGEN_CLIENT=codex bash "$plugin/hooks/commit-task.sh") >/dev/null
[ "$(tail -n 1 "$tmp/calls" | jq -r .args.sha)" = "$sha" ] || fail "a Codex input with no cwd did not forward its commit"

echo "ok commit-task"
