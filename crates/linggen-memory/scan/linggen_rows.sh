#!/usr/bin/env bash
#
# linggen_rows.sh — which rows of one of Linggen's own sessions the memory
# scan reads. Sourced by collect_sessions.sh (to count the person's turns) and
# extract_session.sh (to hand the text on), so both read the same rows.
#
# An app stays out of the scan when its SKILL.md says so
# (doc/skill-spec.md § Memory scan), and when it cannot be
# asked. A row stays out with the app it was said in — its `place` — so a
# day's session that holds a lesson and an ordinary talk is read without the
# lesson. A session made for such an app stays out whole.

# A top-level scalar of a session.yaml (`creator`, `skill`), unquoted.
yaml_field() {
  grep -m1 "^$2:" "$1" 2>/dev/null \
    | sed -E "s/^$2:[[:space:]]*//; s/[[:space:]]*#.*\$//; s/^\"(.*)\"\$/\\1/; s/^'(.*)'\$/\\1/"
}

# Whether app <name> stays out: `memory-scan: false`, or no SKILL.md to ask.
# The engine reads the same word, exactly `false`, as `Skill::practice`
# (extensions/skills/mod.rs): a look in a live talk there keeps no memory unasked.
stays_out() {
  local skill_md="${LINGGEN_HOME:-$HOME/.linggen}/skills/$1/SKILL.md"
  [ -f "$skill_md" ] || return 0
  sed -n '2,/^---[[:space:]]*$/p' "$skill_md" \
    | grep -Eq '^memory-scan:[[:space:]]*false[[:space:]]*$'
}

# The rows of <messages.jsonl> the scan reads, as NDJSON, each with its place
# written out: a row that names none was said in the session's own.
session_rows() {
  local own app out='[]'
  own="$(yaml_field "$(dirname "$1")/session.yaml" skill)"
  if [ -n "$own" ] && stays_out "$own"; then return 0; fi
  while IFS= read -r app; do
    if [ -n "$app" ] && [ "$app" != :home ] && stays_out "$app"; then
      out="$(jq -cn --argjson out "$out" --arg app "$app" '$out + [$app]')"
    fi
  done < <(jq -r '.place // empty' "$1" 2>/dev/null | sort -u)
  jq -c --arg own "${own:-:home}" --argjson out "$out" '
    .place = (.place // $own) | select(.place as $p | $out | index($p) | not)
  ' "$1" 2>/dev/null
}
