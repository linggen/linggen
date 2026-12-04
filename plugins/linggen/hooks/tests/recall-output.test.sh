#!/usr/bin/env bash
# What recall.sh asks for and prints: one line per row, in the shape the
# hosts and the engine share, and as many rows as it asked for (memory counts
# what it answers with). It makes one call and writes nothing. The tier rule
# (memory-rule.txt) and the wrong-memory footer (recall-note.txt) follow.
# A fake MCP door (python) records calls.
set -u
here="$(cd "$(dirname "$0")" && pwd)"
tmp="$(mktemp -d "$here/.tmp.XXXXXX")" || exit 1
trap 'kill "${srv:-0}" 2>/dev/null; rm -rf "$tmp"' EXIT
export HOME="$tmp/home" TMPDIR="$tmp"; mkdir -p "$HOME"
export LINGGEN_DATA_DIR="$tmp/.linggen" LINGGEN_RECALL_DISABLE=0
fail() { printf 'FAIL %s\n' "$1" >&2; exit 1; }
command -v python3 >/dev/null || { echo "skip: no python3"; exit 0; }

cat >"$tmp/door.py" <<'PY'
import http.server, json, sys
log = open(sys.argv[1], "a")
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        p = body["params"]
        if p["name"] == "memory_search" and "query" in p["arguments"]:
            text = json.dumps([{"id": "AAA1", "content": "bees row", "type": "fact", "from": "user", "host": "codex", "created_at": "2026-11-01T09:00:00Z", "score": 0.9},
                               {"id": "BBB2", "content": "goats row", "type": "fact", "score": 0.8}])
        else:
            text = "{}"
        log.write(json.dumps(p) + "\n"); log.flush()
        out = json.dumps({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "text", "text": text}]}}).encode()
        self.send_response(200); self.send_header("Content-Length", str(len(out))); self.end_headers(); self.wfile.write(out)
s = http.server.HTTPServer(("127.0.0.1", 0), H)
print(s.server_port, flush=True)
s.serve_forever()
PY
python3 "$tmp/door.py" "$tmp/calls" >"$tmp/port" & srv=$!
for _ in 1 2 3 4 5 6 7 8 9 10; do [ -s "$tmp/port" ] && break; sleep 0.3; done
export LINGGEN_HOST=127.0.0.1 LINGGEN_PORT="$(cat "$tmp/port")"

out="$(jq -nc '{prompt:"tell me about the bees please", cwd:"/nonexistent", session_id:"s-1"}' | bash "$here/../recall.sh")"
want='From memory (fact, from=user, codex, 2026-11-01, score=0.9, id=AAA1): bees row
From memory (fact, from=agent, unknown, , score=0.8, id=BBB2): goats row'
[ "$(printf '%s\n' "$out" | head -2)" = "$want" ] || fail "the lines changed: $out"
note="$(cat "$here/../recall-note.txt")"
case "$out" in *"$note"*) ;; *) fail "recall.sh did not print recall-note.txt" ;; esac
[ "${#note}" -le 450 ] || fail "the footer is over 450 chars"
rule="$(cat "$here/../memory-rule.txt")"
case "$out" in *"$rule"*) ;; *) fail "recall.sh did not print memory-rule.txt" ;; esac
[ "$(wc -l <"$tmp/calls" | tr -d ' ')" = 1 ] || fail "more than one call: $(cat "$tmp/calls")"
[ "$(jq -c '[.name, .arguments.limit]' "$tmp/calls")" = '["memory_search",3]' ] || fail "asked for: $(cat "$tmp/calls")"
[ -z "$(find "$tmp" -name 'linggen-pushed*')" ] || fail "recall.sh left a file"

# As many as the person set, asked for and printed.
: >"$tmp/calls"
out="$(jq -nc '{prompt:"tell me about the bees please"}' | LINGGEN_RECALL_TOPK=1 bash "$here/../recall.sh")"
[ "$(printf '%s\n' "$out" | grep -c '^From memory')" = 1 ] || fail "TOPK=1 printed: $out"
[ "$(jq -c .arguments.limit "$tmp/calls")" = 1 ] || fail "TOPK=1 asked for: $(cat "$tmp/calls")"

# No door: silent, exit 0.
jq -nc '{prompt:"tell me about the bees please"}' | LINGGEN_PORT=1 bash "$here/../recall.sh" || fail "must exit 0 on failure"
echo "ok recall-output"
