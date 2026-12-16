#!/usr/bin/env bash
# scripts/antigravity.sh against a scratch HOME: it registers Linggen's one MCP
# server in Antigravity's global mcp_config.json and stages the plugin, keeps
# every other server, backs the file up when it changes, and a second run
# changes nothing. The states checked are the ones a real Mac is in: no
# ~/.gemini at all, an EMPTY mcp_config.json, and the symlink Antigravity keeps
# onto it.
set -u
here="$(cd "$(dirname "$0")" && pwd)"
install="$(cd "$here/../../scripts" && pwd)/antigravity.sh"
tmp="$(mktemp -d "$here/.tmp.XXXXXX")" || exit 1
trap 'rm -rf "$tmp"' EXIT
export HOME="$tmp/home"
export LINGGEN_DATA_DIR="$HOME/.linggen"
unset LINGGEN_HOST LINGGEN_PORT LINGGEN_TOKEN LING_MEM_HOST LING_MEM_PORT LING_MEM_TOKEN  # and the old memory names
mkdir -p "$HOME"
cfg="$HOME/.gemini/config/mcp_config.json"
plug="$HOME/.gemini/config/plugins/linggen"

fail() { printf 'FAIL %s\n' "$1" >&2; exit 1; }
run() { bash "$install" "$@" >"$tmp/out" 2>&1; }
backups() { ls "$cfg".linggen-backup-* 2>/dev/null | wc -l | tr -d ' '; }
stamp() { ls -l -T "$1" 2>/dev/null || ls -l --time-style=full-iso "$1"; }

# 1. A Mac with no ~/.gemini: both pieces appear.
run install || fail "fresh install: $(cat "$tmp/out")"
jq -e '(.mcpServers | keys) == ["linggen"] and .mcpServers.linggen == {serverUrl: "http://127.0.0.1:9527/mcp"}' "$cfg" >/dev/null \
  || fail "fresh: not one linggen server at /mcp: $(cat "$cfg")"
[ "$(jq -r .name "$plug/plugin.json")" = linggen ] || fail "plugin.json not staged"
[ -f "$plug/rules/AGENTS.md" ] || fail "rules not staged"
cmp -s "$plug/workflows/taskwall.md" "$here/../../.antigravity-plugin/workflows/taskwall.md" || fail "taskwall workflow not staged"
for cmd in $(jq -r '.linggen | to_entries[] | .value[] | if has("hooks") then .hooks[].command else .command end' "$plug/hooks.json"); do
  [ -x "$plug/$cmd" ] || fail "hooks.json names $cmd, not staged executable"
done
[ "$(backups)" = 0 ] || fail "a backup of a file that did not exist"

# 2. A second run changes nothing: not the bytes, not the time, no backup.
cp "$cfg" "$tmp/first"; before="$(stamp "$cfg")"; pbefore="$(stamp "$plug/hooks.json")"
sleep 1
run install || fail "second install: $(cat "$tmp/out")"
cmp -s "$tmp/first" "$cfg" || fail "second run changed the file"
[ "$before" = "$(stamp "$cfg")" ] || fail "second run rewrote the file"
[ "$pbefore" = "$(stamp "$plug/hooks.json")" ] || fail "second run restaged the plugin"
[ "$(backups)" = 0 ] || fail "second run took a backup"
grep -q 'already set up' "$tmp/out" || fail "second run did not say nothing changed"

# 3. Antigravity's own state: an EMPTY mcp_config.json with a symlink onto it.
rm -rf "$HOME/.gemini"
mkdir -p "$HOME/.gemini/config" "$HOME/.gemini/antigravity"
: > "$cfg"
ln -s "$cfg" "$HOME/.gemini/antigravity/mcp_config.json"
run install || fail "empty file: $(cat "$tmp/out")"
[ -L "$HOME/.gemini/antigravity/mcp_config.json" ] || fail "the symlink was replaced"
[ -f "$cfg" ] && [ ! -L "$cfg" ] || fail "the real file is not a plain file"
jq -e '.mcpServers.linggen.serverUrl == "http://127.0.0.1:9527/mcp"' "$HOME/.gemini/antigravity/mcp_config.json" >/dev/null \
  || fail "empty file: not registered through the link"
[ "$(backups)" = 0 ] || fail "backed up an empty file"

# 4. The person's own servers stay; an old `url` entry of ours is rewritten;
#    one backup holds the original; running again adds none.
cat > "$cfg" <<'JSON'
{"mcpServers":{"notes":{"command":"notes-mcp","args":["--db","x"],"env":{"A":"1"}},
 "remote":{"serverUrl":"https://mcp.example.com/mcp","headers":{"Authorization":"Bearer t"}},
 "linggen":{"url":"http://127.0.0.1:1111/mcp","disabled":false}},
 "other":{"keep":true}}
JSON
cp "$cfg" "$tmp/original"
run install || fail "merge: $(cat "$tmp/out")"
jq -e --slurpfile o "$tmp/original" '
  .mcpServers.notes == $o[0].mcpServers.notes and .mcpServers.remote == $o[0].mcpServers.remote
  and .other == {keep:true}
  and .mcpServers.linggen == {disabled:false, serverUrl:"http://127.0.0.1:9527/mcp"}' "$cfg" >/dev/null \
  || fail "merge: others changed or linggen wrong: $(cat "$cfg")"
[ "$(backups)" = 1 ] || fail "merge: want one backup, have $(backups)"
cmp -s "$tmp/original" "$(ls "$cfg".linggen-backup-*)" || fail "the backup is not the original"
run install || fail "merge again: $(cat "$tmp/out")"
[ "$(backups)" = 1 ] || fail "a second run added a backup"

# 5. A file that is not JSON (or not an object) is refused and left alone.
for bad in 'not json' '[1,2]' '{"mcpServers":[]}'; do
  rm -f "$cfg".linggen-backup-*; rm -rf "$plug"
  printf '%s' "$bad" > "$cfg"
  run install && fail "accepted a bad file: $bad"
  [ "$(cat "$cfg")" = "$bad" ] || fail "bad file touched: $bad"
  [ "$(backups)" = 0 ] || fail "backed up a bad file"
  [ ! -e "$plug" ] || fail "staged the plugin after refusing the file"
done

# 6. Another machine's Linggen (client.json): its URL and token, and `sync`
#    follows a change; back to this machine drops the token.
rm -f "$cfg".linggen-backup-*; printf '{}' > "$cfg"
mkdir -p "$LINGGEN_DATA_DIR"
printf '{"ling":"http://192.168.1.5:9527","token":"tok1"}' > "$LINGGEN_DATA_DIR/client.json"
run install || fail "remote: $(cat "$tmp/out")"
jq -e '.mcpServers.linggen == {serverUrl:"http://192.168.1.5:9527/mcp", headers:{"x-linggen-device":"tok1"}}' "$cfg" >/dev/null \
  || fail "remote entry wrong: $(cat "$cfg")"
printf '{"ling":"http://192.168.1.9:9527","token":"tok2"}' > "$LINGGEN_DATA_DIR/client.json"
run sync || fail "sync: $(cat "$tmp/out")"
jq -e '.mcpServers.linggen.serverUrl == "http://192.168.1.9:9527/mcp" and .mcpServers.linggen.headers["x-linggen-device"] == "tok2"' "$cfg" >/dev/null \
  || fail "sync did not follow client.json"
rm "$LINGGEN_DATA_DIR/client.json"
run sync || fail "sync back: $(cat "$tmp/out")"
jq -e '.mcpServers.linggen == {serverUrl:"http://127.0.0.1:9527/mcp"}' "$cfg" >/dev/null || fail "back to local left a token: $(cat "$cfg")"

# 7. `sync` never registers Linggen on its own.
rm -rf "$HOME/.gemini"
run sync || fail "sync with nothing: $(cat "$tmp/out")"
[ ! -e "$HOME/.gemini" ] || fail "sync created $HOME/.gemini"

# 8. A folder named linggen that is not ours is never replaced or removed.
mkdir -p "$plug"; echo mine > "$plug/note.txt"
run install && fail "replaced a plugin folder that is not Linggen's"
run remove; [ -f "$plug/note.txt" ] || fail "remove deleted a folder that is not Linggen's"
rm -rf "$HOME/.gemini"

# 9. The task rules block a session start wrote into the staged rules file is
#    the plugin's own: a second install keeps it and restages nothing.
run install || fail "install before the rules block"
B='<!-- BEGIN linggen task rules: the Linggen plugin keeps this block; an edit here is replaced -->'
E='<!-- END linggen task rules -->'
printf '%s\nthe rules\n%s\n' "$B" "$E" | bash "$(dirname "$install")/rules-block.sh" ensure "$plug/rules/AGENTS.md" \
  || fail "the staged rules-block.sh did not write"
cp "$plug/rules/AGENTS.md" "$tmp/rules"; pbefore="$(stamp "$plug/hooks.json")"
[ -x "$plug/scripts/rules-block.sh" ] || fail "rules-block.sh not staged"
sleep 1
run install || fail "install with the rules block: $(cat "$tmp/out")"
cmp -s "$tmp/rules" "$plug/rules/AGENTS.md" || fail "a reinstall dropped the rules block"
[ "$pbefore" = "$(stamp "$plug/hooks.json")" ] || fail "the rules block made a reinstall restage"
[ ! -e "$HOME/.gemini/GEMINI.md" ] || fail "the person's GEMINI.md was written"

# 10. remove takes Linggen away and leaves the rest.
run install || fail "install before remove"
jq '.mcpServers.notes = {command: "notes-mcp"}' "$cfg" > "$tmp/c" && cat "$tmp/c" > "$cfg"
run remove || fail "remove: $(cat "$tmp/out")"
jq -e '(.mcpServers | keys) == ["notes"]' "$cfg" >/dev/null || fail "remove: wrong servers: $(cat "$cfg")"
[ ! -e "$plug" ] || fail "remove left the plugin folder"
run remove; grep -q 'nothing of Linggen' "$tmp/out" || fail "a second remove did not say so"

# 11. detect: no Antigravity config here, no Antigravity.
rm -rf "$HOME/.gemini"
PATH=/usr/bin:/bin bash "$install" detect && [ ! -d /Applications/Antigravity.app ] && fail "detect said yes with nothing here"
mkdir -p "$HOME/.gemini/config"
bash "$install" detect || fail "detect missed ~/.gemini/config"

echo "ok antigravity-install"
