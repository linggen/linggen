#!/usr/bin/env bash
# PreToolUse hook installed by the linggen plugin. Stamps where the session
# stands onto the memory calls that take it — the facts a host knows and a
# model would only copy by hand (linggen-memory doc/scope-index-spec.md):
#
#   memory_add                     cwd (the row's default scope), root (what a
#                                  model's `scope` resolves against),
#                                  source_session, host
#   memory_search, op omitted /    scope_root = root (recall: rows under the
#     semantic                     root, at its parents, and about the person)
#   memory_search op=list          scope_root = root, unless the list names a
#                                  `day` (a day's worklist must see every row
#                                  of the day, wherever it is filed)
#   memory_update, memory_delete,  writer_session, writer_host (also on
#     memory_upkeep op=task_commit   memory_add): who wrote it, for the store's
#                                  claim on a task — a task another session has
#                                  active is not this session's to change.
#                                  Always the hook's: a model's own is removed.
#   memory_upkeep op=session_start cwd, root
#   memory_upkeep op=recall        scope_root = root (as recall.sh sends it)
#   task_get                       scope_root = root, always (as recall.sh's
#                                  count line sees them), never with task_id
#
# The catalogue decides this table: each op's HOST-FILLED fields (its schema
# says so), and the engine stamps its own agents' calls by the same reading.
# A test runs this hook against the catalogue (the door's repo_check).
# Nothing else is stamped: memory_search op=get and every other memory_upkeep
# op take none of these fields, and the
# door's schemas are strict — a field an op does not take is refused, so a
# stamp there would break the call.
#
# Memory owns the rules — which dirs can hold rows, which a root sees —
# so this hook only hands it paths. `root` is the SESSION's root (scope.sh
# session_root), not the shell cwd's: the candidates were shown against it. The model picks a row's `scope` from the
# candidates the SessionStart hook showed; memory checks it against
# `root` and falls back to `cwd`.
#
# WHY A HOOK AND NOT THE MODEL. These are facts about the session, not
# judgments about the content. The store's own history is the argument — when
# writes moved from the CLI (which had `--cwd`) to MCP (which did not), `cwd`
# fell to 7 rows out of 1142, and `source_session`, which used to be asked of
# the model every turn, sat at 44%. Anything mechanical belongs here.
#
# BOTH HOSTS. Claude Code registers it in hooks.json; Codex in codex.hooks.json
# with LINGGEN_CLIENT=codex, which only changes the `host` stamp. Verified on
# codex-cli 0.167.0 (2026-11-10): Codex fires PreToolUse for MCP tools and
# applies `updatedInput` together with permissionDecision "allow" — the
# rewritten arguments reach the tool. (The old note here, citing
# openai/codex#18491, was stale.) The tool name there is normalised, e.g.
# `mcp__linggen__memory_search`, which the suffix match below covers. Note
# "allow" does not skip Codex's own MCP approval gate: a call that needed
# approval still needs it.
#
# Bails silently on anything unexpected — a memory write must never fail
# because attribution could not be worked out.

set -u
[ "${LINGGEN_STAMP_CWD_DISABLE:-0}" = "1" ] && exit 0
command -v jq >/dev/null 2>&1 || exit 0

# shellcheck source=./scope.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/scope.sh" 2>/dev/null || exit 0

input="$(cat)"

tool="$(printf '%s' "$input" | jq -r '.tool_name // empty' 2>/dev/null || true)"
cwd="$(printf '%s' "$input"  | jq -r '.cwd // empty'       2>/dev/null || true)"
sid="$(printf '%s' "$input"  | jq -r '.session_id // empty' 2>/dev/null || true)"

# Suffix match, because the tool arrives namespaced by server
# (`mcp__plugin_linggen_linggen__memory_add`) and that prefix is the user's
# to choose. The op decides the fields; an absent op is the tool's own
# default (memory_search: semantic).
op="$(printf '%s' "$input" | jq -r '.tool_input.op // empty' 2>/dev/null || true)"
case "$tool:$op" in
  *__memory_add:|memory_add:)                 verb="add" ;;
  *__memory_update:|memory_update:)           verb="update" ;;
  *__memory_delete:|memory_delete:)           verb="delete" ;;
  *__memory_upkeep:task_commit|memory_upkeep:task_commit) verb="update" ;;
  *__memory_search:|memory_search:)           verb="search" ;;
  *__memory_search:semantic|memory_search:semantic) verb="search" ;;
  *__memory_search:list|memory_search:list)   verb="list" ;;
  *__memory_upkeep:session_start|memory_upkeep:session_start) verb="session_start" ;;
  *__memory_upkeep:recall|memory_upkeep:recall) verb="recall" ;;
  *__task_get:|task_get:)                     verb="task_get" ;;
  *) exit 0 ;;
esac

root=""
if [ -n "$cwd" ]; then root="$(session_root "$cwd")"; fi

# A field the caller set wins — the one legitimate case is a promote pass
# carrying the ORIGINAL row's session, scope (sent as `cwd`) and host forward.
has() { [ -n "$(printf '%s' "$input" | jq -r --arg f "$1" '.tool_input[$f] // empty' 2>/dev/null)" ]; }

stamp="{}"
add_field() {
  has "$1" && return 0
  [ -n "$2" ] || return 0
  stamp="$(printf '%s' "$stamp" | jq -c --arg f "$1" --arg v "$2" '. + {($f): $v}')"
}

# Who is writing (the store's claim on a task): this session and this program,
# over anything the call names. A model's own value never counts.
writer_fields() {
  [ -n "$sid" ] || return 0
  stamp="$(printf '%s' "$stamp" | jq -c --arg s "$sid" --arg h "${LINGGEN_CLIENT:-claude-code}" \
    '. + {writer_session: $s, writer_host: $h}')"
}

case "$verb" in
  update|delete)
    writer_fields
    ;;
  add)
    writer_fields
    # A write that names ANOTHER session's row is not this session's
    # authorship: the dream's promote and the scan's backfill carry the
    # original row's source_session — and its scope as `cwd`, when it had one. This
    # session's paths stamped over the gap would rescope someone else's
    # memory to wherever the dream happened to run.
    src="$(printf '%s' "$input" | jq -r '.tool_input.source_session // empty' 2>/dev/null || true)"
    if [ -z "$src" ] || [ "$src" = "$sid" ]; then
      add_field source_session "$sid"
      add_field cwd "$cwd"
      add_field root "$root"
    fi
    add_field host "${LINGGEN_CLIENT:-claude-code}"
    ;;
  search)
    # A search the model makes itself is scoped only inside a project. At
    # $HOME / ~/.linggen it is a deliberate whole-store lookup (the dream runs
    # there); the per-turn recall (recall.sh) is the one that narrows those
    # sessions to rows about the person.
    if is_project_dir "$root"; then add_field scope_root "$root"; fi
    ;;
  list)
    # A day's worklist is never narrowed to a place.
    if ! has day && is_project_dir "$root"; then add_field scope_root "$root"; fi
    ;;
  session_start)
    add_field cwd "$cwd"
    add_field root "$root"
    ;;
  recall)
    add_field scope_root "$root"
    ;;
  task_get)
    # The same root as the turn's count line (recall.sh), at $HOME too: the
    # list a model gets is the list it was told the count of (`ops::tasks`).
    if ! has task_id && [ -n "$root" ]; then add_field scope_root "$root"; fi
    ;;
esac

# An engine older than this plugin refuses a field it does not know (mcp.sh).
if [ "$stamp" != "{}" ]; then
  # shellcheck source=./mcp.sh
  stamp="$(. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/mcp.sh" 2>/dev/null; mcp_taken "${tool##*__}" "$stamp" 2>/dev/null)"
  [ -n "$stamp" ] || stamp="{}"
fi

# A write names no writer of its own: the ones a model typed are taken off.
named_writer="$(printf '%s' "$input" | jq -r '.tool_input | (has("writer_session") or has("writer_host"))' 2>/dev/null || true)"
[ "$stamp" = "{}" ] && [ "$named_writer" != "true" ] && exit 0

updated="$(printf '%s' "$input" \
  | jq -c --argjson s "$stamp" '(.tool_input | del(.writer_session, .writer_host)) + $s' 2>/dev/null || true)"
[ -n "$updated" ] || exit 0

jq -nc --argjson i "$updated" '{
  hookSpecificOutput: {
    hookEventName: "PreToolUse",
    permissionDecision: "allow",
    updatedInput: $i
  }
}'
