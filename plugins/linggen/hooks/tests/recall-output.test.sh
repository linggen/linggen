#!/usr/bin/env bash
# What recall.sh asks for and prints: one recall call (memory_upkeep
# op=recall) asking for as many rows as the person set (memory counts what it
# answers with), then memory's own words as they come — the block, then the
# capture nudge. It writes nothing and has no words of its own (the words and
# the line format are memory's: ops/reminders.rs and its tests).
# A fake MCP door (python) records calls.
set -u
here="$(cd "$(dirname "$0")" && pwd)"
tmp="$(mktemp -d "$here/.tmp.XXXXXX")" || exit 1
trap '[ -z "${srv:-}" ] || { kill "$srv"; wait "$srv"; } 2>/dev/null; rm -rf "$tmp"' EXIT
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
        older = len(sys.argv) > 2
        error = False
        if p["name"] == "memory_upkeep" and p["arguments"].get("op") == "recall":
            if older:
                text, error = "unknown op recall", True
            else:
                text = json.dumps({"rows": [{"id": "AAA1"}], "block": "ROW AAA1\n\nNOTE\n\nCOUNT", "capture": "CAPTURE"})
        elif p["name"] == "memory_search" and older:
            text = json.dumps([
                {"id": "B1", "type": "fact", "from": "user", "created_at": "2026-11-01T00:00:00Z", "content": "Alex keeps bees", "vector": [0.1]},
                {"id": "B2", "type": "decision", "status": "todo", "created_at": "2026-12-02T00:00:00Z", "content": "move the vet visit"},
                {"id": "B3", "type": "fact", "content": "past the limit"}])
        else:
            text = "{}"
        log.write(json.dumps(p) + "\n"); log.flush()
        result = {"content": [{"type": "text", "text": text}]}
        if error: result["isError"] = True
        out = json.dumps({"jsonrpc": "2.0", "id": 1, "result": result}).encode()
        self.send_response(200); self.send_header("Content-Length", str(len(out))); self.end_headers(); self.wfile.write(out)
s = http.server.HTTPServer(("127.0.0.1", 0), H)
print(s.server_port, flush=True)
s.serve_forever()
PY
python3 "$tmp/door.py" "$tmp/calls" >"$tmp/port" & srv=$!
for _ in 1 2 3 4 5 6 7 8 9 10; do [ -s "$tmp/port" ] && break; sleep 0.3; done
export LINGGEN_HOST=127.0.0.1 LINGGEN_PORT="$(cat "$tmp/port")"

out="$(jq -nc '{prompt:"tell me about the bees please", cwd:"/nonexistent", session_id:"s-1"}' | bash "$here/../recall.sh")"
want='ROW AAA1

NOTE

COUNT

CAPTURE'
[ "$out" = "$want" ] || fail "printed: $out"
[ "$(wc -l <"$tmp/calls" | tr -d ' ')" = 1 ] || fail "more than one call: $(cat "$tmp/calls")"
[ "$(jq -c '[.name, .arguments.op, .arguments.limit, .arguments.skip_if_warming, (.arguments | has("min_score"))]' "$tmp/calls")" = '["memory_upkeep","recall",3,true,false]' ] || fail "asked for: $(cat "$tmp/calls")"
[ -z "$(find "$tmp" -name 'linggen-pushed*')" ] || fail "recall.sh left a file"

# As many as the person set, at the floor they set, asked for.
: >"$tmp/calls"
jq -nc '{prompt:"tell me about the bees please"}' | LINGGEN_RECALL_TOPK=1 LINGGEN_RECALL_MIN_SCORE=0.5 bash "$here/../recall.sh" >/dev/null
[ "$(jq -c '[.arguments.limit, .arguments.min_score]' "$tmp/calls")" = '[1,0.5]' ] || fail "TOPK=1 asked for: $(cat "$tmp/calls")"

# A short prompt is asked too: memory says the count line, and cuts the search.
: >"$tmp/calls"
out="$(jq -nc '{prompt:"ok"}' | bash "$here/../recall.sh")"
[ "$(jq -r .arguments.query "$tmp/calls")" = ok ] || fail "short prompt: $(cat "$tmp/calls")"
case "$out" in *COUNT*) ;; *) fail "short prompt printed: $out" ;; esac

# A Linggen older than op=recall refuses it: its search's rows, as data,
# with no words of the hook's own; asked once more, scoped as the recall was.
kill "$srv"; wait "$srv" 2>/dev/null
: >"$tmp/port"; : >"$tmp/calls"
python3 "$tmp/door.py" "$tmp/calls" older >"$tmp/port" & srv=$!
for _ in 1 2 3 4 5 6 7 8 9 10; do [ -s "$tmp/port" ] && break; sleep 0.3; done
mkdir -p "$tmp/proj/.git"
out="$(jq -nc --arg c "$tmp/proj" '{prompt:"tell me about the bees please", cwd:$c}' | LINGGEN_RECALL_TOPK=2 LINGGEN_RECALL_MIN_SCORE=0.5 LINGGEN_PORT="$(cat "$tmp/port")" bash "$here/../recall.sh")"
want='{"id":"B1","type":"fact","from":"user","created":"2026-11-01","content":"Alex keeps bees"}
{"id":"B2","type":"decision","created":"2026-12-02","status":"todo","content":"move the vet visit"}'
[ "$out" = "$want" ] || fail "older Linggen printed: $out"
[ "$(jq -sc 'map([.name, .arguments.op, .arguments.limit, (.arguments.scope_root != null), (.arguments | has("min_score"))])' "$tmp/calls")" = '[["memory_upkeep","recall",2,true,true],["memory_search",null,2,true,false]]' ] || fail "older Linggen asked: $(cat "$tmp/calls")"

# No door: silent, exit 0.
jq -nc '{prompt:"tell me about the bees please"}' | LINGGEN_PORT=1 bash "$here/../recall.sh" || fail "must exit 0 on failure"
echo "ok recall-output"
