#!/usr/bin/env bash
# What the hooks say about memory that is not settled and about upkeep:
# - SessionStart (autostart.sh) prints the daemon's one block, also after a
#   compaction (source `compact`), for Claude Code and for Codex; it asks for
#   the upkeep line once, saying whether Linggen is on this machine; an
#   engine older than that field is asked again without it.
# - UserPromptSubmit (recall.sh) says "not settled" on a recalled open (`todo`) row
#   and ends with solve-note.txt naming it; with no such row it says nothing
#   of the kind; it never counts undreamed days or review items.
# A fake MCP door (python) stands in for the engine on a free port.
set -u
here="$(cd "$(dirname "$0")" && pwd)"
plugin="$(cd "$here/../.." && pwd)"
command -v python3 >/dev/null 2>&1 || { echo "skip: no python3"; exit 0; }
tmp="$(mktemp -d "$here/.tmp.XXXXXX")" || exit 1
trap 'kill "${srv:-0}" 2>/dev/null; rm -rf "$tmp"' EXIT
export HOME="$tmp/home" TMPDIR="$tmp"
mkdir -p "$HOME/.claude/plugins" "$HOME/.codex/plugins" "$tmp/bin"
ln -s "$plugin" "$HOME/.claude/plugins/linggen"
ln -s "$plugin" "$HOME/.codex/plugins/linggen"
export LINGGEN_DATA_DIR="$tmp/.linggen" LINGGEN_NO_ENGINE_INSTALL=1 LINGGEN_BIN=/nonexistent LINGGEN_RECALL_DISABLE=0
unset CLAUDE_PLUGIN_ROOT PLUGIN_ROOT LINGGEN_CLIENT LINGGEN_TOKEN CLAUDE_PROJECT_DIR
fail() { printf 'FAIL %s\n' "$1" >&2; exit 1; }

# The door: /api/health; memory_upkeep session_start answers the block in
# start.txt (refusing a call with `upkeep` while refuse-upkeep exists, as an
# older engine's schema does); memory_search answers search.json.
cat >"$tmp/door.py" <<'PY'
import http.server, json, os, sys
tmp, log = sys.argv[1], open(sys.argv[2], "a")
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def _send(self, obj):
        out = json.dumps(obj).encode()
        self.send_response(200); self.send_header("Content-Length", str(len(out))); self.end_headers(); self.wfile.write(out)
    def do_GET(self): self._send({"ok": True})
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        p = body["params"]; a = p["arguments"]
        log.write(json.dumps({"name": p["name"], "args": a}) + "\n"); log.flush()
        if p["name"] == "memory_upkeep" and a.get("op") == "session_start":
            if "upkeep" in a and os.path.exists(tmp + "/refuse-upkeep"):
                return self._send({"jsonrpc": "2.0", "id": 1, "result": {"isError": True, "content": [{"type": "text", "text": "unknown field `upkeep`"}]}})
            text = json.dumps({"block": open(tmp + "/start.txt").read()})
        elif p["name"] == "memory_search" and "query" in a:
            text = open(tmp + "/search.json").read()
        else:
            text = "{}"
        self._send({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "text", "text": text}]}})
s = http.server.HTTPServer(("127.0.0.1", 0), H)
print(s.server_port, flush=True)
s.serve_forever()
PY
python3 "$tmp/door.py" "$tmp" "$tmp/calls" >"$tmp/port" & srv=$!
for _ in $(seq 1 50); do [ -s "$tmp/port" ] && break; sleep 0.1; done
port="$(cat "$tmp/port")"; [ -n "$port" ] || fail "the fake door did not start"
export LINGGEN_HOST=127.0.0.1 LINGGEN_PORT="$port"

# A machine other than this one: curl is told the host is 192.0.2.7, and a
# wrapper sends it to the fake door.
cat >"$tmp/bin/curl" <<SH
#!/bin/sh
for a in "\$@"; do shift; set -- "\$@" "\$(printf '%s' "\$a" | sed 's#192.0.2.7:[0-9]*#127.0.0.1:$port#')"; done
exec $(command -v curl) "\$@"
SH
chmod +x "$tmp/bin/curl"

block=$'## Profile — who the user is\n\n- Alex — founder (id=c1)\n\n## Not settled yet\n- move the vet visit (2026-12-02, id=o1)'
printf '%s' "$block" >"$tmp/start.txt"
proj="$tmp/proj"; mkdir -p "$proj"

start() { # <plugin-root> <JSON of the hook input>
  printf '%s' "$2" | env CLAUDE_PLUGIN_ROOT="$1" bash "$plugin/hooks/autostart.sh" 2>/dev/null
}
context_of() { jq -r '.hookSpecificOutput.additionalContext // empty'; }
last_call() { tail -n 1 "$tmp/calls"; }

# ── SessionStart: the block, for each source, for Claude Code and Codex ─────
for source in startup resume clear compact; do
  for host in claude codex; do
    : >"$tmp/calls"
    out="$(start "$HOME/.$host/plugins/linggen" "$(jq -nc --arg c "$proj" --arg s "$source" '{cwd:$c, source:$s, session_id:"s1"}')")"
    [ "$(printf '%s' "$out" | context_of)" = "$block" ] || fail "$host/$source: the start block was not printed: $out"
    printf '%s' "$out" | jq -e '.hookSpecificOutput.hookEventName == "SessionStart"' >/dev/null || fail "$host/$source: not a SessionStart output"
    call="$(grep '"session_start"' "$tmp/calls" | head -n 1)"
    [ "$(printf '%s' "$call" | jq -r '.args.upkeep')" = local ] || fail "$host/$source: this machine's Linggen not said to be local: $call"
    [ "$(printf '%s' "$call" | jq -r '.args.cwd')" = "$proj" ] || fail "$host/$source: the cwd was not sent: $call"
  done
done

# Every SessionStart entry of both hook files fires for any source (no matcher
# that would leave `compact` out).
for f in hooks.json codex.hooks.json; do
  jq -e '.hooks.SessionStart | all(.[]; (.matcher // "") == "")' "$plugin/hooks/$f" >/dev/null || fail "$f: SessionStart has a matcher"
done

# Linggen on another machine: no dream_run offered, so the host says remote.
: >"$tmp/calls"
out="$(PATH="$tmp/bin:$PATH" LINGGEN_HOST=192.0.2.7 start "$HOME/.claude/plugins/linggen" "$(jq -nc --arg c "$proj" '{cwd:$c, source:"compact"}')")"
[ "$(printf '%s' "$out" | context_of)" = "$block" ] || fail "remote: the start block was not printed: $out"
[ "$(grep '"session_start"' "$tmp/calls" | head -n 1 | jq -r '.args.upkeep')" = remote ] || fail "remote: not said to be remote"

# An engine older than the field refuses the first call: the block still comes,
# from a second call without `upkeep`.
touch "$tmp/refuse-upkeep"; : >"$tmp/calls"
out="$(start "$HOME/.claude/plugins/linggen" "$(jq -nc --arg c "$proj" '{cwd:$c, source:"startup"}')")"
[ "$(printf '%s' "$out" | context_of)" = "$block" ] || fail "older engine: no start block: $out"
[ "$(grep -c '"session_start"' "$tmp/calls")" = 2 ] || fail "older engine: want two calls"
[ "$(last_call | jq -r '.args | has("upkeep")')" = false ] || fail "older engine: the second call still names upkeep"
rm -f "$tmp/refuse-upkeep"

# A new engine's empty store: nothing to say, one call, no retry.
printf '' >"$tmp/start.txt"; : >"$tmp/calls"
out="$(start "$HOME/.claude/plugins/linggen" "$(jq -nc --arg c "$proj" '{cwd:$c}')")"
[ -z "$out" ] || fail "an empty block printed something: $out"
[ "$(grep -c '"session_start"' "$tmp/calls")" = 1 ] || fail "an empty block was asked for twice"

# ── Recall: a row not settled, and none ─────────────────────────────────────
recall() { # <client or ''> <session id>
  jq -nc --arg c "$proj" --arg s "$2" '{prompt:"what about the vet visit and the bees?", cwd:$c, session_id:$s}' \
    | env ${1:+LINGGEN_CLIENT=$1} bash "$plugin/hooks/recall.sh" 2>/dev/null
}
solve_note="$(cat "$plugin/hooks/solve-note.txt")"
rows_solve='[{"id":"o1","type":"decision","from":"agent","host":"claude-code","created_at":"2026-12-02T10:00:00Z","score":0.9,"content":"move the vet visit","status":"todo"},{"id":"n2","type":"fact","from":"user","host":"claude-code","created_at":"2026-11-01T10:00:00Z","score":0.8,"content":"Alex keeps bees"},{"id":"o3","type":"decision","from":"agent","host":"claude-code","created_at":"2026-12-03T10:00:00Z","score":0.7,"content":"pick the router","status":"active"}]'
rows_plain='[{"id":"n2","type":"fact","from":"user","host":"claude-code","created_at":"2026-11-01T10:00:00Z","score":0.8,"content":"Alex keeps bees"},{"id":"s4","type":"fact","from":"user","host":"claude-code","created_at":"2026-11-02T10:00:00Z","score":0.7,"content":"closed row","status":"close"}]'
for client in "" codex; do
  who="${client:-claude}"
  printf '%s' "$rows_solve" >"$tmp/search.json"; : >"$tmp/calls"
  out="$(recall "$client" "s-$who-1")"
  case "$out" in *"From memory (decision, from=agent, claude-code, 2026-12-02, not settled, score=0.9, id=o1): move the vet visit"*) ;; *) fail "$who: the open row does not say it is not settled: $out" ;; esac
  case "$out" in *"From memory (fact, from=user, claude-code, 2026-11-01, score=0.8, id=n2): Alex keeps bees"*) ;; *) fail "$who: an ordinary row changed: $out" ;; esac
  want="${solve_note//<ids>/o1, o3}"
  [ "$(printf '%s\n' "$out" | tail -n 1)" = "$want" ] || fail "$who: the recall does not end with the solve note: $out"
  [ "$(printf '%s\n' "$out" | grep -c '^Not settled:')" = 1 ] || fail "$who: the solve note was said more than once"
  case "$out" in *"memory upkeep"*|*"undreamed"*|*"awaiting review"*) fail "$who: upkeep printed on a prompt: $out" ;; esac
  grep -q '"op": *"days"' "$tmp/calls" && fail "$who: a prompt asked for the days"

  printf '%s' "$rows_plain" >"$tmp/search.json"
  out="$(recall "$client" "s-$who-2")"
  case "$out" in *"not settled"*|*"Not settled"*) fail "$who: nothing is open, yet: $out" ;; esac
  case "$out" in *"id=s4"*) ;; *) fail "$who: a closed row was not recalled as an ordinary row: $out" ;; esac
  case "$out" in *"memory upkeep"*) fail "$who: upkeep printed on a prompt: $out" ;; esac
done

# No hook of a prompt reads the days or the old rows to check any more.
grep -n "undreamed\|op\":\"days\|op\": \"days\|awaiting review" "$plugin/hooks/recall.sh" && fail "recall.sh still speaks of upkeep"

echo "ok session-start-and-recall"
