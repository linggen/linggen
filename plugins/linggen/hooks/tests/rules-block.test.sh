#!/usr/bin/env bash
# The task rules block in the person's global rules files (scripts/rules-block.sh,
# the one writer; text from Linggen's session_start answer):
# - ensure twice gives one block; ensure after a text change replaces it in
#   place; remove gives back the file's bytes, whatever its end; a symlinked file
#   is written through its link; the file and its backup keep its mode; a
#   block with no end is left alone.
# - SessionStart (autostart.sh) writes it into the host's own file — Claude
#   Code's CLAUDE.md, Codex's AGENTS.md — only when the answer carries it, and not
#   once /linggen:config --remove-rules kept it out; --add-rules lets it back.
# A fake MCP door (python) stands in for the engine on a free port.
set -u
here="$(cd "$(dirname "$0")" && pwd)"
plugin="$(cd "$here/../.." && pwd)"
rb="$plugin/scripts/rules-block.sh"
tmp="$(mktemp -d "$here/.tmp.XXXXXX")" || exit 1
trap '[ -z "${srv:-}" ] || kill "$srv" 2>/dev/null; rm -rf "$tmp"' EXIT
export HOME="$tmp/home" TMPDIR="$tmp"
mkdir -p "$HOME/.claude/plugins" "$HOME/.codex/plugins"
ln -s "$plugin" "$HOME/.claude/plugins/linggen"
ln -s "$plugin" "$HOME/.codex/plugins/linggen"
export LINGGEN_DATA_DIR="$tmp/.linggen" LINGGEN_NO_ENGINE_INSTALL=1 LINGGEN_BIN=/nonexistent
unset CLAUDE_PLUGIN_ROOT PLUGIN_ROOT LINGGEN_CLIENT LINGGEN_TOKEN CLAUDE_PROJECT_DIR CLAUDE_CONFIG_DIR CODEX_HOME
fail() { printf 'FAIL %s\n' "$1" >&2; exit 1; }

B='<!-- BEGIN linggen task rules: the Linggen plugin keeps this block; an edit here is replaced -->'
E='<!-- END linggen task rules -->'
one=$'## Tasks\nthe rules, first words'
two=$'## Tasks\nthe rules, second words\nand one more line'
block() { printf '%s\n%s\n%s' "$B" "$1" "$E"; }
ensure() { block "$1" | bash "$rb" ensure "$2"; }
count() { grep -c "^$B\$" "$1" 2>/dev/null || true; }

# ── The script ──────────────────────────────────────────────────────────────
d="$tmp/files"; mkdir -p "$d"
i=0
for before in "" "abc" $'abc\n' $'# Mine\n\nkeep this\n' $'tabs\tand  spaces\n\n\n'; do
  i=$((i + 1)); f="$d/f$i"
  printf '%s' "$before" >"$f"; cp "$f" "$d/orig$i"
  ensure "$one" "$f"; [ $? = 0 ] || fail "$i: first ensure did not write"
  ensure "$one" "$f"; [ $? = 10 ] || fail "$i: a second ensure of the same text wrote"
  [ "$(count "$f")" = 1 ] || fail "$i: want one block, have $(count "$f")"
  ensure "$two" "$f"; [ $? = 0 ] || fail "$i: a changed text was not written"
  [ "$(count "$f")" = 1 ] || fail "$i: a changed text made a second block"
  grep -q 'second words' "$f" && ! grep -q 'first words' "$f" || fail "$i: the text was not replaced"
  bash "$rb" remove "$f"; [ $? = 0 ] || fail "$i: remove did nothing"
  cmp -s "$f" "$d/orig$i" || fail "$i: remove did not give back the bytes: $(od -c "$f" | head -3)"
  bash "$rb" remove "$f"; [ $? = 10 ] || fail "$i: a second remove changed something"
done

# In place: the person's text after the block stays after it.
printf 'top\n' >"$d/mid"; ensure "$one" "$d/mid"; printf 'below\n' >>"$d/mid"
ensure "$two" "$d/mid"
[ "$(tail -n 1 "$d/mid")" = below ] && [ "$(head -n 1 "$d/mid")" = top ] || fail "replace moved the person's lines"

# A file that is not there is made; a symlink stays a link to the changed file.
ensure "$one" "$d/new/AGENTS.md"; [ "$(count "$d/new/AGENTS.md")" = 1 ] || fail "a missing file was not made"
printf 'linked\n' >"$d/target"; ln -s target "$d/link"
ensure "$one" "$d/link"
[ -L "$d/link" ] || fail "the symlink was replaced"
[ "$(count "$d/target")" = 1 ] || fail "the link's file did not get the block"

# A private file stays private: the changed file and its backup keep its mode,
# and an old backup made world-readable is put back to it.
mode() { stat -c %a "$1" 2>/dev/null || stat -f %Lp "$1"; }
printf 'private\n' >"$d/priv"; chmod 600 "$d/priv"
ensure "$one" "$d/priv"
[ "$(mode "$d/priv")" = 600 ] || fail "the file's mode became $(mode "$d/priv")"
[ "$(mode "$d/priv.linggen-bak")" = 600 ] || fail "the backup's mode is $(mode "$d/priv.linggen-bak"), not the file's 600"
chmod 644 "$d/priv.linggen-bak"
ensure "$two" "$d/priv"
[ "$(mode "$d/priv.linggen-bak")" = 600 ] || fail "an old 644 backup stayed $(mode "$d/priv.linggen-bak")"
printf 'shared\n' >"$d/open644"; chmod 644 "$d/open644"
ensure "$one" "$d/open644"
[ "$(mode "$d/open644.linggen-bak")" = 644 ] || fail "a 644 file's backup is $(mode "$d/open644.linggen-bak")"

# A block with no end, or two blocks: left alone.
printf 'x\n%s\nno end here\n' "$B" >"$d/open"; cp "$d/open" "$d/open.orig"
ensure "$one" "$d/open" 2>/dev/null; [ $? = 1 ] || fail "ensure over an open block did not refuse"
bash "$rb" remove "$d/open" 2>/dev/null; [ $? = 1 ] || fail "remove of an open block did not refuse"
cmp -s "$d/open" "$d/open.orig" || fail "an open block's file was changed"
printf 'not a block\n' | bash "$rb" ensure "$d/f1" 2>/dev/null && fail "took text that is not a block"

# ── The session-start hook ──────────────────────────────────────────────────
command -v python3 >/dev/null 2>&1 || { echo "ok rules-block (hook part skipped: no python3)"; exit 0; }
cat >"$tmp/door.py" <<'PY'
import http.server, json, os, sys
tmp = sys.argv[1]
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def _send(self, obj):
        out = json.dumps(obj).encode()
        self.send_response(200); self.send_header("Content-Length", str(len(out))); self.end_headers(); self.wfile.write(out)
    def do_GET(self): self._send({"ok": True})
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        a = body["params"]["arguments"]
        answer = {"block": "## Profile\n- Alex"}
        if a.get("op") == "session_start" and os.path.exists(tmp + "/rules.txt"):
            answer["rules_block"] = open(tmp + "/rules.txt").read()
        self._send({"jsonrpc": "2.0", "id": 1, "result": {"content": [{"type": "text", "text": json.dumps(answer)}]}})
s = http.server.HTTPServer(("127.0.0.1", 0), H)
print(s.server_port, flush=True)
s.serve_forever()
PY
python3 "$tmp/door.py" "$tmp" >"$tmp/port" & srv=$!
for _ in $(seq 1 50); do [ -s "$tmp/port" ] && break; sleep 0.1; done
port="$(cat "$tmp/port")"; [ -n "$port" ] || fail "the fake door did not start"
export LINGGEN_HOST=127.0.0.1 LINGGEN_PORT="$port"

start() { # <host dir name>; the hook's answer in $tmp/said
  printf '{"cwd":"%s"}' "$tmp" | env CLAUDE_PLUGIN_ROOT="$HOME/.$1/plugins/linggen" bash "$plugin/hooks/autostart.sh" >"$tmp/said" 2>/dev/null
}
cc="$HOME/.claude/CLAUDE.md"; codex="$HOME/.codex/AGENTS.md"
printf '# My rules\n\nalways tabs\n' >"$cc"; cp "$cc" "$tmp/cc.orig"

# No rules in the answer (an older engine): nothing is written.
start claude; cmp -s "$cc" "$tmp/cc.orig" || fail "no rules_block, yet CLAUDE.md changed"
start codex; [ ! -e "$codex" ] || fail "no rules_block, yet AGENTS.md was made"

# The answer carries them: each host writes its own file, once.
block "$one" >"$tmp/rules.txt"
start claude; [ "$(count "$cc")" = 1 ] || fail "Claude Code's CLAUDE.md did not get the block"
[ ! -e "$codex" ] || fail "Claude Code's session wrote Codex's file"
start codex; [ "$(count "$codex")" = 1 ] || fail "Codex's AGENTS.md did not get the block"
# The session that wrote the file read the old one: it is told the rules too.
grep -q 'BEGIN linggen task rules' "$tmp/said" || fail "the start that wrote the block did not put it in its context"
cp "$cc" "$tmp/cc.once"; start claude; cmp -s "$cc" "$tmp/cc.once" || fail "a second start rewrote the same block"
grep -q 'BEGIN linggen task rules' "$tmp/said" && fail "a start with the block already in place repeated it in its context"
block "$two" >"$tmp/rules.txt"
start claude; grep -q 'second words' "$cc" && [ "$(count "$cc")" = 1 ] || fail "a new text did not replace the block"

# --remove-rules takes it out of both, gives back the person's bytes, and keeps it out.
bash "$plugin/scripts/config.sh" --remove-rules >"$tmp/out" 2>&1 || fail "--remove-rules: $(cat "$tmp/out")"
cmp -s "$cc" "$tmp/cc.orig" || fail "--remove-rules did not give back CLAUDE.md"
[ "$(count "$codex")" = 0 ] || fail "--remove-rules left Codex's block"
jq -e '.rules == false' "$LINGGEN_DATA_DIR/client.json" >/dev/null || fail "--remove-rules did not keep it out"
start claude; cmp -s "$cc" "$tmp/cc.orig" || fail "a start after --remove-rules wrote the block again"
bash "$plugin/scripts/config.sh" --add-rules >"$tmp/out" 2>&1 || fail "--add-rules: $(cat "$tmp/out")"
jq -e 'has("rules") | not' "$LINGGEN_DATA_DIR/client.json" >/dev/null || fail "--add-rules left the flag"
start claude; [ "$(count "$cc")" = 1 ] || fail "after --add-rules the block did not come back"

echo "ok rules-block"
