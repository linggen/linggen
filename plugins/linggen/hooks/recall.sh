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

[ "${#prompt}" -lt 8 ] && exit 0

topk="${LINGGEN_RECALL_TOPK:-3}"
limit="${LINGGEN_RECALL_LIMIT:-8}"
to="${LINGGEN_RECALL_TIMEOUT:-3}"
# No hardcoded floor: with no `min_score` memory applies its store-wide
# `recall_min_score` (one selectivity shared by all hosts). Set
# LINGGEN_RECALL_MIN_SCORE to tighten it per host — applied client-side,
# because `min_score` is deliberately absent from the MCP schema (a *model*
# guessing a threshold narrows recall to zero). The rows carry their scores,
# so filtering here costs nothing and needs no schema change.
min_score="${LINGGEN_RECALL_MIN_SCORE:-0}"

# Address + `mcp_call`, shared with autostart.sh. Located from this script's
# own path rather than a plugin-root env var — Codex's hook runner doesn't set
# one, and recall has to keep working there.
hooks_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=./mcp.sh
. "$hooks_dir/mcp.sh" 2>/dev/null || exit 0

# Scope the search to where this session stands, as its root (git root, or
# where the session started): rows under it, rows at its parents, and rows
# about the person. A skill's own dir sees only its rows; $HOME, ~/.linggen
# and temp dirs see rows about the person plus at most two strong
# non-preference matches filed under a directory. Memory applies it BEFORE
# ranking — a filter applied afterwards can only shrink a list that was
# already the wrong N — and owns the rules (linggen-memory doc/scope-index-spec.md).
# `skip_if_warming`: while memory warms its embedder this search is refused
# at once (empty output) instead of waiting — a recall never holds a prompt.
# shellcheck source=./scope.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/scope.sh" 2>/dev/null || true
scope=""
if [ -n "$cwd" ] && command -v session_root >/dev/null 2>&1; then
  scope="$(session_root "$cwd")"
fi
search_args="$(jq -nc --arg q "$prompt" --argjson l "$limit" --arg c "$scope" '
  {query:$q, limit:$l, skip_if_warming:true}
  + (if ($c | length) > 0 then {scope_root: $c} else {} end)
')"
# This call is the person's turn: the header tells Linggen they are busy in
# this tool (time and host only — the prompt is the search, never presence).
_ling_turn=(-H "x-linggen-turn: ${LINGGEN_CLIENT:-claude-code}")
out="$(mcp_call memory_search "$search_args" "$to")"
_ling_turn=()

[ -z "$out" ] && exit 0

hits="$(printf '%s' "$out" | jq -r --argjson k "$topk" --argjson min "$min_score" '
  (if type == "array" then . else [] end)
  | map(select((.hybrid_score // .score // 0) >= $min))
  | .[:$k]
  | .[]
  | "From memory (\(.type), from=\(.from // "derived"), \(.host // "unknown"), \((.created_at // "")[0:10])\(if .status == "solve" then ", not settled" else "" end), score=\((.hybrid_score // .score // 0) * 100 | floor / 100), id=\(.id)): \(.content)"
' 2>/dev/null || true)"

# Heat (memory::heat): remember which rows this turn pushed, so the Stop hook
# (heat-stop.sh) can count them as recalled, and as used when the reply cites
# one. Claude Code only: Codex has no Stop hook with a transcript, so its
# pushes would never be matched with a use and must not be counted at all.
session_id="$(printf '%s' "$input" | jq -r '.session_id // empty' 2>/dev/null || true)"
pushed_file="${TMPDIR:-/tmp}/linggen-pushed-$(id -u)-${session_id//[^A-Za-z0-9_-]/}"
if [ -n "$session_id" ] && [ "${LINGGEN_CLIENT:-}" != "codex" ]; then
  printf '%s' "$out" | jq -r --argjson k "$topk" --argjson min "$min_score" '
    (if type == "array" then . else [] end)
    | map(select((.hybrid_score // .score // 0) >= $min)) | .[:$k] | .[] | select(.id) | "\(.id)\t\((.content // "")[0:30] | gsub("[\\t\\n]"; " "))"
  ' > "$pushed_file" 2>/dev/null || true
fi

# The rows this turn pushed that are not settled (status solve), by id: the
# turn's recall ends with solve-note.txt naming them.
solve_ids="$(printf '%s' "$out" | jq -r --argjson k "$topk" --argjson min "$min_score" '
  (if type == "array" then . else [] end)
  | map(select((.hybrid_score // .score // 0) >= $min)) | .[:$k]
  | map(select(.status == "solve" and .id) | .id) | join(", ")
' 2>/dev/null || true)"

hit_count="$(printf '%s\n' "$hits" | grep -c .)"
[ -n "$hits" ] && printf '%s\n' "$hits"

# Always-on capture nudge — fires EVERY turn, including zero-hit turns
# (often the very turns that produce new memory). Tier definitions / routing
# live in the session-start MCP instructions; this is only the per-turn reminder.
# THE tier rule is memory-rule.txt, beside this script; the engine's
# CAPTURE_REMINDER (core_block.rs) include_str!s the same file and the repo
# check (`the_tier_rule_is_one_file`) holds the two reminders equal.
printf '\nMemory capture: before finishing this turn, recognize anything worth remembering. %s Anchor relative time to absolute dates ("last month" → "2026-06"). Nothing worth keeping? Skip silently.\n' "$(cat "$hooks_dir/memory-rule.txt" 2>/dev/null)"
# No source_session line: stamp-cwd.sh fills it on every add (host-filled,
# never asked of the model). Codex has no stamping seam yet, so its adds go
# unstamped until it ships PreToolUse input rewrite.

if [ "$hit_count" -ge 1 ]; then
  # THE wrong-memory footer is recall-note.txt, beside this script; the
  # engine's RECONCILE_FOOTER (core_block.rs) include_str!s the same file.
  # Fires on ANY hit: a single recalled row can be wrong too.
  printf '\n%s\n' "$(cat "$hooks_dir/recall-note.txt" 2>/dev/null)"
fi
if [ -n "$solve_ids" ]; then
  # THE not-settled line is solve-note.txt, beside this script, `<ids>` filled
  # here; the engine's SOLVE_NOTE (core_block.rs) include_str!s the same file.
  note="$(cat "$hooks_dir/solve-note.txt" 2>/dev/null)"
  [ -n "$note" ] && printf '\n%s\n' "${note//<ids>/$solve_ids}"
fi
