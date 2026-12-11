#!/usr/bin/env bash
# UserPromptSubmit hook installed by the linggen plugin. Surfaces relevant
# memories for each turn. Bails silently on any failure — never blocks
# the user.
#
# Talks to Linggen's memory over **MCP** (the one door, `/mcp`), not the CLI. A hook
# can't *be* a model's tool call, but it can *make* one: `tools/call` is a
# JSON-RPC POST, and curl can post JSON. What that buys is the whole point —
# this hook needs a URL and (off-machine) a token, and **no binary at all**.
# `ling mem` can only ever reach *this* machine's store, so a machine with only
# the plugin on CLI recall would need its own Linggen and its own store: memory
# forked in two.
#
# Cost, accepted: Linggen must be up. The CLI could fall back to opening the
# store directly; a URL cannot. The SessionStart hook starts it, and a quiet
# turn is the correct failure — recall is an enhancement, never a gate.

set -u
[ "${LINGGEN_RECALL_DISABLE:-0}" = "1" ] && exit 0

command -v jq   >/dev/null 2>&1 || exit 0
command -v curl >/dev/null 2>&1 || exit 0

input="$(cat)"
prompt="$(printf '%s' "$input" | jq -r '.prompt // empty' 2>/dev/null || true)"
cwd="$(printf '%s' "$input"   | jq -r '.cwd    // empty' 2>/dev/null || true)"

# Asked for = printed: memory counts every row it answers with as recalled
# (its `ops::recalls`), and ranks before it cuts. A prompt too short to search
# ("ok") recalls no rows; memory decides that too.
topk="${LINGGEN_RECALL_TOPK:-3}"
to="${LINGGEN_RECALL_TIMEOUT:-3}"
# No hardcoded floor: with no `min_score` memory applies its store-wide
# `recall_min_score` (one selectivity shared by all hosts). Set
# LINGGEN_RECALL_MIN_SCORE to tighten it per host; `min_score` is
# deliberately absent from the advertised schema (a *model* guessing a
# threshold narrows recall to zero), and this hook is a program.
min_score="${LINGGEN_RECALL_MIN_SCORE:-}"

# Address + `mcp_call`, shared with autostart.sh. Located from this script's
# own path rather than a plugin-root env var — Codex's hook runner doesn't set
# one, and recall has to keep working there.
hooks_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=./mcp.sh
. "$hooks_dir/mcp.sh" 2>/dev/null || exit 0

# Scope the recall to where this session stands, as its root (git root, or
# where the session started): memory applies it BEFORE ranking and owns the
# rules (linggen-memory doc/scope-index-spec.md); the open tasks counted are
# the ones seen from the same root.
# `skip_if_warming`: while memory warms its embedder no rows are recalled
# (the count line is still said) — a recall never holds a prompt.
# shellcheck source=./scope.sh
. "$hooks_dir/scope.sh" 2>/dev/null || true
scope=""
if [ -n "$cwd" ] && command -v session_root >/dev/null 2>&1; then
  scope="$(session_root "$cwd")"
fi
recall_args="$(jq -nc --arg q "$prompt" --argjson l "$topk" --arg c "$scope" --arg m "$min_score" '
  {op:"recall", query:$q, limit:$l, skip_if_warming:true}
  + (if ($c | length) > 0 then {scope_root: $c} else {} end)
  + (if ($m | length) > 0 then {min_score: ($m | tonumber)} else {} end)
')" || exit 0
# This call is the person's turn: the header tells Linggen they are busy in
# this tool (time and host only — the prompt is the search, never presence).
_ling_turn=(-H "x-linggen-turn: ${LINGGEN_CLIENT:-claude-code}")
reply="$(mcp_rpc memory_upkeep "$recall_args" "$to")"
[ -z "$reply" ] && exit 0
refused="$(printf '%s' "$reply" | jq -r 'if .error or .result.isError == true then "yes" else empty end' 2>/dev/null || true)"
if [ -n "$refused" ]; then
  # A Linggen older than op=recall (this plugin pointed at another machine's,
  # /linggen:config): its own search's rows, as it gives them. No words are
  # added here — they are memory's, and that Linggen has none to give.
  search_args="$(printf '%s' "$recall_args" | jq -c 'del(.op, .min_score)')" || exit 0
  rows="$(mcp_call memory_search "$search_args" "$to")"
  _ling_turn=()
  printf '%s' "$rows" | jq -c --argjson k "$topk" '
    (if type == "array" then . else [] end) | .[:$k][]
    | {id, type, from, created: ((.created_at // "")[0:10]), status, content}
    | with_entries(select(.value != null and .value != ""))' 2>/dev/null || true
  exit 0
fi
_ling_turn=()
out="$(printf '%s' "$reply" | jq -r '.result.content[0].text // empty' 2>/dev/null || true)"
[ -z "$out" ] && exit 0

# Every word is memory's (`ops::reminders`): the recalled rows, the note on
# a wrong row, the open-task count line, then the capture nudge said every
# turn. This hook only prints them.
block="$(printf '%s' "$out" | jq -r '.block // empty' 2>/dev/null || true)"
capture="$(printf '%s' "$out" | jq -r '.capture // empty' 2>/dev/null || true)"
[ -n "$block" ] && printf '%s\n' "$block"
[ -n "$capture" ] && printf '\n%s\n' "$capture"
# No source_session line: stamp-cwd.sh fills it on every add (host-filled,
# never asked of the model).
exit 0
