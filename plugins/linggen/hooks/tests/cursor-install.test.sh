#!/usr/bin/env bash
# scripts/cursor.sh against a scratch HOME: it stages the hook under
# ~/.cursor/linggen and merges sessionStart and afterShellExecution into
# ~/.cursor/hooks.json, keeps every other hook, backs the file up when it
# changes, and a second run changes nothing.
set -u
here="$(cd "$(dirname "$0")" && pwd)"
install="$(cd "$here/../../scripts" && pwd)/cursor.sh"
tmp="$(mktemp -d "$here/.tmp.XXXXXX")" || exit 1
trap 'rm -rf "$tmp"' EXIT
export HOME="$tmp/home"
export LINGGEN_DATA_DIR="$HOME/.linggen"
# The file names hooks/cursor.sh, so name the engine a hook test may start.
export LINGGEN_BIN=/nonexistent LINGGEN_NO_ENGINE_INSTALL=1
unset LINGGEN_HOST LINGGEN_PORT LINGGEN_TOKEN
mkdir -p "$HOME"
hooks="$HOME/.cursor/hooks.json"
plug="$HOME/.cursor/linggen"
cmd="./linggen/hooks/cursor.sh"

fail() { printf 'FAIL %s\n' "$1" >&2; exit 1; }
run() { bash "$install" "$@" >"$tmp/out" 2>&1; }
backups() { ls "$hooks".linggen-backup-* 2>/dev/null | wc -l | tr -d ' '; }
stamp() { ls -l -T "$1" 2>/dev/null || ls -l --time-style=full-iso "$1"; }

# 1. Nothing there yet: both pieces appear, and the hook is executable.
run install || fail "fresh install: $(cat "$tmp/out")"
jq -e --arg c "$cmd" '
  .version == 1
  and (.hooks.sessionStart | map(.command)) == [$c]
  and (.hooks.afterShellExecution | map(.command)) == [$c]' "$hooks" >/dev/null \
  || fail "fresh hooks: $(cat "$hooks")"
[ "$(jq -r .name "$plug/plugin.json")" = linggen ] || fail "plugin.json not staged"
[ -x "$plug/hooks/cursor.sh" ] || fail "cursor.sh not executable"
[ "$(backups)" = 0 ] || fail "a backup of a file that did not exist"

# 2. A second run changes nothing.
cp "$hooks" "$tmp/first"; before="$(stamp "$hooks")"; pbefore="$(stamp "$plug/hooks/cursor.sh")"
sleep 1
run install || fail "second install: $(cat "$tmp/out")"
cmp -s "$tmp/first" "$hooks" || fail "second run changed hooks.json"
[ "$before" = "$(stamp "$hooks")" ] || fail "second run rewrote hooks.json"
[ "$pbefore" = "$(stamp "$plug/hooks/cursor.sh")" ] || fail "second run restaged the plugin"
[ "$(backups)" = 0 ] || fail "second run took a backup"
grep -q 'already set up' "$tmp/out" || fail "second run did not say nothing changed"

# 3. The person's own hooks stay; one backup holds the original.
cat > "$hooks" <<'JSON'
{
  "version": 1,
  "hooks": {
    "beforeShellExecution": [{ "command": "./hooks/mine.sh", "failClosed": true }]
  }
}
JSON
cp "$hooks" "$tmp/original"
run install || fail "merge: $(cat "$tmp/out")"
jq -e --arg c "$cmd" '
  .hooks.beforeShellExecution == [{command: "./hooks/mine.sh", failClosed: true}]
  and (.hooks.sessionStart | map(.command)) == [$c]
  and (.hooks.afterShellExecution | map(.command)) == [$c]' "$hooks" >/dev/null \
  || fail "merge dropped a hook: $(cat "$hooks")"
[ "$(backups)" = 1 ] || fail "merge: want one backup, have $(backups)"
cmp -s "$tmp/original" "$(ls "$hooks".linggen-backup-*)" || fail "the backup is not the original"
run install || fail "merge again: $(cat "$tmp/out")"
[ "$(backups)" = 1 ] || fail "a second run added a backup"

# 4. A file that is not a JSON object is refused and left alone.
for bad in 'not json' '[1,2]'; do
  rm -f "$hooks".linggen-backup-*; rm -rf "$plug"
  printf '%s' "$bad" > "$hooks"
  run install && fail "accepted a bad file: $bad"
  [ "$(cat "$hooks")" = "$bad" ] || fail "bad file touched: $bad"
  [ "$(backups)" = 0 ] || fail "backed up a bad file"
  [ ! -e "$plug" ] || fail "staged the plugin after refusing the file"
done

# 5. A folder named linggen that is not ours is never replaced or removed.
rm -f "$hooks"
mkdir -p "$plug"; echo mine > "$plug/note.txt"
run install && fail "replaced a plugin folder that is not Linggen's"
run remove; [ -f "$plug/note.txt" ] || fail "remove deleted a folder that is not Linggen's"
rm -rf "$HOME/.cursor"

# 6. remove takes Linggen away and leaves the rest.
run install || fail "install before remove"
jq '.hooks.beforeShellExecution = [{command: "./hooks/mine.sh"}]' "$hooks" > "$tmp/c" && cat "$tmp/c" > "$hooks"
run remove || fail "remove: $(cat "$tmp/out")"
jq -e '(.hooks | keys) == ["beforeShellExecution"]' "$hooks" >/dev/null \
  || fail "remove: wrong hooks: $(cat "$hooks")"
[ ! -e "$plug" ] || fail "remove left the plugin folder"
# A file that held only our hooks goes away with them.
rm -f "$hooks"
run install || fail "install before a full remove"
run remove || fail "full remove: $(cat "$tmp/out")"
[ ! -e "$hooks" ] || fail "remove left an empty hooks.json"
[ ! -e "$plug" ] || fail "full remove left the plugin folder"
run remove; grep -q 'nothing of Linggen' "$tmp/out" || fail "a second remove did not say so"

# 7. detect: no Cursor config here. The app on this machine may still count.
rm -rf "$HOME/.cursor"
if [ -d /Applications/Cursor.app ] || [ -d "$HOME/Applications/Cursor.app" ]; then
  bash "$install" detect || fail "detect missed Cursor.app"
else
  PATH=/usr/bin:/bin bash "$install" detect && fail "detect said yes with nothing here"
  mkdir -p "$HOME/.cursor"
  bash "$install" detect || fail "detect missed ~/.cursor"
fi

echo "ok cursor-install"
