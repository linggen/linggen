#!/usr/bin/env bash
# Which of Linggen's own sessions the nightly memory scan reads: a session
# the person spoke in, whoever made it — never another person's day, a
# mission's or a host-made session, or the rows said in an app that stays out.
# Script-only fixture beside memory_ops.rs; no engine or real home needed.
# Run with: scripts/scratch-test.sh system
set -euo pipefail

scan_dir="$(cd "$(dirname "$0")/../../crates/linggen-memory/scan" && pwd)"
fixture="$(mktemp -d "$(dirname "$0")/.memory-scan.XXXXXX")"
trap 'rm -rf "$fixture"' EXIT
export HOME="$fixture/home" TMPDIR="$fixture/tmp" TZ=UTC
mkdir -p "$HOME" "$TMPDIR"
export LINGGEN_HOME="$HOME/.linggen" LINGGEN_SCAN_OWNER_ID='' LINGGEN_SCAN_LOCAL_ID=__local__

scan_day=2026-11-10
sessions="$HOME/.linggen/sessions"
skills="$HOME/.linggen/skills"
day="sess-day-$scan_day"
ordinary=sess-1794312000-a1e7a1e7

message() {
  jq -cn --arg from "$1" --arg text "$2" --arg place "${3:-:home}" \
    --argjson ts "${4:-1794312000}" --argjson observation "${5:-false}" --arg to "${6:-}" \
    '{from_id:$from, to_id:$to, content:$text, place:$place, timestamp:$ts, is_observation:$observation}'
}
spoken_contract='If you need to think first, do it above a blank line: only your final paragraph is spoken aloud, the rest is discarded.'
silence_clause='If nothing is worth saying, make that final paragraph exactly SILENT.'

# session <id> <creator> [<skill>]: its messages come on stdin.
session() {
  local dir="$sessions/$1"
  mkdir -p "$dir"
  printf 'creator: %s\n' "$2" > "$dir/session.yaml"
  [ -z "${3:-}" ] || printf 'skill: %s\n' "$3" >> "$dir/session.yaml"
  cat > "$dir/messages.jsonl"
  touch -t 202611101200 "$dir/messages.jsonl"
}

# app <name> [<field>]: an installed app, with a field of its front matter.
app() {
  mkdir -p "$skills/$1"
  { echo '---'; echo "name: $1"; [ -z "${2:-}" ] || echo "$2"; echo '---'; echo; echo 'An app.'; echo 'memory-scan: false'; } \
    > "$skills/$1/SKILL.md"
}

chat() {
  message user 'I prefer tea.'
  message ling 'Tea it is.'
  message user 'I take it without sugar.'
}

collected() { bash "$scan_dir/collect_sessions.sh" "$scan_day" | jq -r '.filepath' | sed "s|$sessions/||; s|/messages.jsonl||" | sort | tr '\n' ' '; }

expect() {
  local got; got="$(collected)"
  [[ "$got" == "$1" ]] || { printf 'FAIL: %s\n  expected: %s\n  got:      %s\n' "$2" "$1" "$got" >&2; exit 1; }
}

app tunes
app ledger
app school 'memory-scan: false'

# Nobody's words: none of these is read, though each holds `user` rows.
chat | session "$ordinary" user
expect "$ordinary " 'a chat the person made'

chat | session "$day-p-752d3432" agent                 # another person's day
chat | session "$day-p-752d3433" user
chat | session sess-mission mission                    # a job's own prompt
chat | session sess-from-a-host external               # a host's brief
chat | session sess-school skill school                # an app whose talk is practice
{ message user 'I have two brothers.' school; message ling 'Say it again.' school; message user 'I have two brothers.' school; } \
  | session sess-practice user                         # said at that app's page, in another session
chat | session sess-gone skill no-such-app             # an app that cannot be asked
{ message user "$(printf '[HIDDEN]%2048s' 'app kickoff')"; message ling 'An automatic greeting.'; } \
  | session sess-tunes-quiet skill tunes               # an app's page spoke; the person did not
{ message user '[HIDDEN] kickoff'; message ling 'A greeting.'; message yinyue 'An unprompted moment.'; } \
  | session "$day" agent                               # the day, before the person spoke
expect "$ordinary " 'a session the person did not speak in, or one kept out, was collected'

# The person's words, whoever made the session: all of these are read.
chat | session sess-tunes skill tunes                  # an app's own chat
chat | session sess-ledger skill ledger                # another app's own chat
{
  message user 'Do you remember my tea?' :home 1794312000 false yinyue
  message yinyue 'You take it without sugar.' :home 1794312000 false user
  message user 'And my cup?' :home 1794312000 false yinyue
  message yinyue 'The blue one.' :home 1794312000 false user
  message yinyue 'An unsolicited follow-up.' :home 1794312000 false user
} | session sess-yinyue-$scan_day agent               # the companion's thread
{
  message user '[HIDDEN] app kickoff'
  message user 'I quote [HIDDEN] literally.'
  message ling 'Understood.'
  message user 'In this app I prefer a short list.' tunes
  message ling 'Here is a short list.' tunes
  message yinyue 'Not a reply to the prompt for Ling.' tunes 1794312000 false user
  message user 'What do you think?' tunes 1794312000 false yinyue
  message yinyue 'A tool observation from the companion.' tunes 1794312000 true user
  message yinyue 'A reply from the companion.' tunes 1794312000 false user
  message user "[HIDDEN] An app moment. $spoken_contract $silence_clause" tunes 1794312000 false yinyue
  message yinyue 'An unprompted moment.' tunes 1794312000 false user
  message user "[HIDDEN] The person asked about the sky. $spoken_contract" tunes 1794312000 false yinyue
  message yinyue 'Clouds overhead.' tunes 1794312000 false user
  message user "A legacy unprompted kickoff. $spoken_contract $silence_clause" tunes 1794312000 false yinyue
  message yinyue 'An older unprompted moment.' tunes 1794312000 false user
  message compaction 'Summary of trimmed dialogue.'
  message ling 'A tool observation.' :home 1794312000 true
  message ling 'After this calendar day.' :home 1794398400
} | session "$day" agent                               # the day, once the person spoke
expect "$ordinary $day sess-ledger sess-tunes sess-yinyue-$scan_day " 'the person spoke in these four'

turns="$(bash "$scan_dir/collect_sessions.sh" "$scan_day" | jq -r --arg p "$sessions/$day/messages.jsonl" 'select(.filepath == $p) | .user_turns')"
[[ "$turns" == 3 ]] || { echo "FAIL: the day's real user turns: $turns" >&2; exit 1; }

# What is handed on for the day: the person's words and the answers to them.
bash "$scan_dir/scan.sh" "$scan_day" > /dev/null
expected='[user]: I quote [HIDDEN] literally.
[assistant]: Understood.
[user]: In this app I prefer a short list.
[assistant]: Here is a short list.
[user]: What do you think?
[assistant]: A reply from the companion.
[assistant]: Clouds overhead.'
jq -es --arg path "$sessions/$day/messages.jsonl" --arg transcript "$expected" \
  'any(.[]; .filepath == $path and .transcript == $transcript)' \
  "$HOME/.linggen/memory/.scan-output.jsonl" > /dev/null || {
  echo 'FAIL: the transcript handed on for the day' >&2
  jq -r --arg path "$sessions/$day/messages.jsonl" 'select(.filepath == $path) | .transcript' "$HOME/.linggen/memory/.scan-output.jsonl" >&2
  exit 1
}

# A day with a lesson in it, and with rows of an app that cannot be asked, is
# read without them; a line for the companion said around them keeps its answer.
cp "$sessions/$day/messages.jsonl" "$fixture/plain-day.jsonl"
{
  message user 'I prefer mornings.'
  message ling 'Mornings it is.'
  message user 'I have two brothers.' school
  message ling 'Good. Now with used to.' school
  message user 'I used to live on the moon.' school
  message user 'Where is my blue cup?' :home 1794312000 false yinyue
  message user 'I has a dog.' school
  message yinyue 'In the kitchen.' :home 1794312000 false user
  message user 'Said in an app since removed.' no-such-app
  message ling 'Its answer.' no-such-app
} > "$sessions/$day/messages.jsonl"
touch -t 202611101200 "$sessions/$day/messages.jsonl"
turns="$(bash "$scan_dir/collect_sessions.sh" "$scan_day" | jq -r --arg p "$sessions/$day/messages.jsonl" 'select(.filepath == $p) | .user_turns')"
[[ "$turns" == 2 ]] || { echo "FAIL: the mixed day's user turns: $turns" >&2; exit 1; }
expected='[user]: I prefer mornings.
[assistant]: Mornings it is.
[user]: Where is my blue cup?
[assistant]: In the kitchen.'
bash "$scan_dir/scan.sh" "$scan_day" > /dev/null
jq -es --arg path "$sessions/$day/messages.jsonl" --arg transcript "$expected" \
  'any(.[]; .filepath == $path and .transcript == $transcript)' \
  "$HOME/.linggen/memory/.scan-output.jsonl" > /dev/null || {
  echo 'FAIL: the transcript handed on for a day with a lesson in it' >&2
  jq -r --arg path "$sessions/$day/messages.jsonl" 'select(.filepath == $path) | .transcript' "$HOME/.linggen/memory/.scan-output.jsonl" >&2
  exit 1
}
# One session asked for by name is read the same way.
[[ -z "$(bash "$scan_dir/extract_session.sh" "$sessions/sess-school/messages.jsonl" Linggen "$scan_day")" ]] || {
  echo 'FAIL: the chat of an app that stays out was extracted' >&2; exit 1;
}
cp "$fixture/plain-day.jsonl" "$sessions/$day/messages.jsonl"
touch -t 202611101200 "$sessions/$day/messages.jsonl"

# The caller must distinguish a missing handoff from a signed-out Mac.
unset LINGGEN_SCAN_OWNER_ID
if bash "$scan_dir/scan.sh" "$scan_day" > "$fixture/stdout" 2> "$fixture/stderr"; then
  echo 'FAIL: scan succeeded without an owner identity handoff' >&2
  exit 1
fi
grep -q 'owner identity' "$fixture/stderr"

# Account IDs match literally, including when the scalar is quoted. A
# similar ID, another day and a device stamp are all other people.
chat | session sess-owner user
printf 'user_id: "u-owner"\n' >> "$sessions/sess-owner/session.yaml"
chat | session sess-other user
printf 'user_id: u-owner-extra\n' >> "$sessions/sess-other/session.yaml"
chat | session sess-device user
printf 'consumer_user_id: device:phone\n' >> "$sessions/sess-device/session.yaml"
chat | session sess-local user
printf 'user_id: __local__\n' >> "$sessions/sess-local/session.yaml"
export LINGGEN_SCAN_OWNER_ID=u-owner
expect "$ordinary $day sess-ledger sess-local sess-owner sess-tunes sess-yinyue-$scan_day " 'signed in: both owner forms, no other person'
summary="$(bash "$scan_dir/scan.sh" "$scan_day")"
[[ "$summary" == *'found=7 scanned=7 skipped=0 skipped_other_person=4 '* ]] || {
  echo "FAIL: the signed-in scan summary: $summary" >&2; exit 1;
}
export LINGGEN_SCAN_OWNER_ID=''
expect "$ordinary $day sess-ledger sess-local sess-tunes sess-yinyue-$scan_day " 'signed out: only local ownership'
summary="$(bash "$scan_dir/scan.sh" "$scan_day")"
[[ "$summary" == *'found=6 scanned=6 skipped=0 skipped_other_person=5 '* ]] || {
  echo "FAIL: the signed-out scan summary: $summary" >&2; exit 1;
}

expected='[user]: Do you remember my tea?
[assistant]: You take it without sugar.
[user]: And my cup?
[assistant]: The blue one.'
jq -es --arg path "$sessions/sess-yinyue-$scan_day/messages.jsonl" --arg transcript "$expected" \
  'any(.[]; .filepath == $path and .transcript == $transcript)' \
  "$HOME/.linggen/memory/.scan-output.jsonl" > /dev/null || {
  echo 'FAIL: the transcript handed on for the companion thread' >&2
  exit 1
}

echo 'PASS: a session the person spoke in is read; other people, jobs, hosts and apps that stay out are not'
