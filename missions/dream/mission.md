---
name: dream
description: Nightly memory dream. Remembers each undreamed day's episodic staging into long-term memory, runs the forget sweep, then audits long-term memory — merging what it can prove (cited chains, completion-bar markers), digesting quiet subjects, settling the rest itself from evidence, and leaving only what needs the user for the solve, the doubt written on the row. Built-in.
schedule: "0 3 * * *"
# If the 3am cron is missed (machine off/asleep), the post-turn
# catch-up re-triggers this mission the next time Linggen is used,
# but only when it hasn't completed in the last 24 hours (and at most
# a few attempts per day — the scheduler caps catch-up retries).
catchup_hours: 24
enabled: true
# The `memory` agent is the one brain for the remember stage — the
# same brain the memory app's calendar reaches by triggering this
# mission day-scoped (`kickoff-day` / `kickoff-attended` below), so
# the mission and the UI can never drift apart. Unattended runs are
# safe by construction: this mission's tools are memory plus read-only
# files and git (Read / Glob / Grep / Bash under a READ grant over ~ —
# the engine refuses anything that writes, and missions never prompt);
# the engine adds AskUser to scope only on attended triggers; and
# uncertainty resolves to staying short-term.
agent: memory
cwd: ~/.linggen
# Multi-item kickoff: item 0 starts the run; each later item lands as
# the next user turn after the model's final reply (engine drains one
# per assistant final-response). The repeated nudge items make the
# day loop ENGINE-driven — models reliably process one day per turn
# but skip "re-list until empty" on their own. Seven nudges + the
# opener cover an 8-day backlog per run; a longer backlog continues
# the next night (oldest-first, so progress is monotone).
# kickoff-stop: a reply ending on DONE (finish-up complete) or STALLED
# (a LOCKED day: this machine is a replica) ends the run; the engine discards the leftover items
# instead of burning a no-op turn on each. Whether a page made progress
# is the engine's check on the store (engine/dream_progress.rs), not a
# reply word.
kickoff-stop: [DONE, STALLED]
# kickoff-fresh: each turn starts clean — the finished turn's lists, searches
# and adds leave the context; its opening item and status reply stay, so the
# stall rule can still see this run's `DAY … done` lines. One run holding five
# days of worklists cost 2.08M prompt tokens (2026-09-17).
kickoff-fresh: true
# kickoff-then: a reply ending on CLEAR (the worklist is empty) swaps the
# leftover day nudges for the finish-up, one stage per turn — each stage's
# scan (the marker and subject scans run ~50KB and ~40KB) folds away before
# the next instead of riding every later call.
kickoff-then:
  CLEAR:
    - >-
      Finish-up 1 of 5 — the worklist is clear. Call `memory_upkeep({"op":"sweep"})`
      and report `SWEEP removed=<n>`. Then the cited-chains condense
      per your system prompt: ONE
      `memory_upkeep({"op":"chains","kind":"cited","limit":10,"derived_only":true})`
      fetch, collapse each returned chain (a `MERGE` line each; empty
      scan → no lines). End with `CONDENSE merged=<k>`, then stop and
      wait.
    - >-
      Finish-up 2 of 5 — the marker audit per your system prompt: ONE
      `memory_upkeep({"op":"chains","kind":"marker","limit":5})` fetch; merge each
      candidate that clears the completion bar (a `MERGE` line); settle
      the rest from evidence yourself — `memory_search` op=get the rows,
      `memory_search` the subject for a newer row — and set the rows
      that stay as they are `status: close` (a `SETTLE` line); leave a
      row for the solve with
      `memory_update({"id":"<newest row>","status":"todo","log_line":"<question>"})`
      only for the three reasons in your system prompt (a `QUEUE` line). End with
      `MARKERS merged=<k> settled=<s> queued=<q>`, then stop and wait.
    - >-
      Finish-up 3 of 5 — the review of old rows, per
      your system prompt: ONE
      `memory_upkeep({"op":"chains","kind":"due","limit":10})` fetch. For
      each row read the evidence you can reach (its files, git, newer
      rows), then exactly one of: still true — set it `status: close`
      (a `LOOK` line); finished or no longer true — write what is true
      now, or move it down (a `LOOK` line); cannot tell — leave it for
      the solve with `status: todo` and your question as `log_line`
      (a `QUEUE` line). Change nothing you cannot
      decide. End with `REVIEWS kept=<k> updated=<u> moved=<m> queued=<q>`,
      then stop and wait.
    - >-
      Finish-up 4 of 5 — what facts are for, per your system prompt: ONE
      `memory_upkeep({"op":"cues"})` fetch; then ONE
      `memory_upkeep({"op":"cues","rows":[{"id":"…","keywords":["…"],"uses":["…"]}]})`
      with every row it handed out. No rows handed out → write nothing. End
      with `CUES filled=<k> waiting=<w>`, then stop and wait.
    - >-
      Finish-up 5 of 5 — the quiet-subject digest per your system
      prompt: ONE
      `memory_upkeep({"op":"chains","kind":"subject","limit":5,"derived_only":true})`
      fetch; digest each cluster you are confident is one subject (a
      `MERGE` line), rule clearly separate ones yourself (every member
      `status: close`, a `SETTLE` line), leave for the solve only the
      ones you cannot tell — `status: todo` and the question on the
      newest member, naming ALL the others (a `QUEUE` line). Then the scope and index lane per your system
      prompt: apply the sure scope fixes and fill missing summaries yourself (a
      `FIX` line each, at most 10). Then reply exactly: DONE.
kickoff:
  - >-
    You are in the dream mission. Introduce it in one short line, then
    call `memory_upkeep({"op":"days","undreamed_only":true})`. No days undreamed →
    reply exactly: CLEAR (the finish-up follows as its own turns).
    Otherwise judge one page of the OLDEST undreamed day per your system prompt,
    checkpoint it, then stop and wait.
  - >-
    First action this turn: call
    `memory_upkeep({"op":"days","undreamed_only":true})` to fetch a FRESH worklist —
    never answer from a previous turn's response. Then decide from ONLY
    that fresh result: empty list → reply exactly: CLEAR. Otherwise
    judge one page of the oldest listed day per your system prompt,
    then stop and wait.
  - >-
    First action this turn: call
    `memory_upkeep({"op":"days","undreamed_only":true})` to fetch a FRESH worklist —
    never answer from a previous turn's response. Then decide from ONLY
    that fresh result: empty list → reply exactly: CLEAR. Otherwise
    judge one page of the oldest listed day per your system prompt,
    then stop and wait.
  - >-
    First action this turn: call
    `memory_upkeep({"op":"days","undreamed_only":true})` to fetch a FRESH worklist —
    never answer from a previous turn's response. Then decide from ONLY
    that fresh result: empty list → reply exactly: CLEAR. Otherwise
    judge one page of the oldest listed day per your system prompt,
    then stop and wait.
  - >-
    First action this turn: call
    `memory_upkeep({"op":"days","undreamed_only":true})` to fetch a FRESH worklist —
    never answer from a previous turn's response. Then decide from ONLY
    that fresh result: empty list → reply exactly: CLEAR. Otherwise
    judge one page of the oldest listed day per your system prompt,
    then stop and wait.
  - >-
    First action this turn: call
    `memory_upkeep({"op":"days","undreamed_only":true})` to fetch a FRESH worklist —
    never answer from a previous turn's response. Then decide from ONLY
    that fresh result: empty list → reply exactly: CLEAR. Otherwise
    judge one page of the oldest listed day per your system prompt,
    then stop and wait.
  - >-
    First action this turn: call
    `memory_upkeep({"op":"days","undreamed_only":true})` to fetch a FRESH worklist —
    never answer from a previous turn's response. Then decide from ONLY
    that fresh result: empty list → reply exactly: CLEAR. Otherwise
    judge one page of the oldest listed day per your system prompt,
    then stop and wait.
  - >-
    Last scheduled turn for tonight. First call
    `memory_upkeep({"op":"days","undreamed_only":true})` for a fresh count. From the
    fresh result only: no undreamed days → reply exactly: CLEAR. Days
    remain → call `memory_upkeep({"op":"sweep"})`, report `SWEEP removed=<n>`, and
    reply exactly: `PARTIAL <n> days remain` with n from the fresh
    response (they continue tomorrow — oldest-first keeps progress
    monotone; the finish-up waits for a night with a clear worklist).
# Day-scoped variant: used when a trigger passes a target day (the
# memory app's calendar dream button). $DAY is replaced by the engine
# with the YYYY-MM-DD date. Same procedure, one day, then the finish-up
# one stage per turn.
kickoff-day:
  - >-
    You are in the dream mission, scoped to a single day: $DAY.
    Introduce it in one short line, then run the remember procedure
    for one page of $DAY per your system prompt (open → judge → checkpoint).
    If the day has no episodic rows, reply exactly: CLEAN. Then stop and wait.
  - >-
    Call `memory_upkeep({"op":"sweep"})` and report `SWEEP removed=<n>`. Then the
    cited-chains condense per your system prompt (`MERGE` lines; empty
    scan → no lines). End with `CONDENSE merged=<k>`, then stop and
    wait.
  - >-
    The marker audit per your system prompt: ONE
    `memory_upkeep({"op":"chains","kind":"marker","limit":5})` fetch (`MERGE` /
    `SETTLE` / `QUEUE` lines — settle from evidence first, leave for the
    solve only what needs the user). End with
    `MARKERS merged=<k> settled=<s> queued=<q>`, then stop and wait.
  - >-
    The review of old rows, per your system prompt: ONE
    `memory_upkeep({"op":"chains","kind":"due","limit":10})` fetch (`LOOK`
    / `QUEUE` lines — read the evidence first, change only what it
    settles). End with
    `REVIEWS kept=<k> updated=<u> moved=<m> queued=<q>`, then stop and
    wait.
  - >-
    What facts are for, per your system prompt: ONE
    `memory_upkeep({"op":"cues"})` fetch, then ONE call with `rows` for every
    row it handed out. End with `CUES filled=<k> waiting=<w>`, then stop and
    wait.
  - >-
    Last turn for this run: the quiet-subject digest per your system
    prompt — ONE
    `memory_upkeep({"op":"chains","kind":"subject","limit":5,"derived_only":true})`
    fetch (`MERGE` / `SETTLE` / `QUEUE` lines). Then reply exactly: DONE.
# Attended day-scoped variant: the calendar day-click sends
# `attended: true` — the user just clicked and is watching, so the
# engine puts AskUser in scope and this kickoff ends with the
# low-confidence marker review the unattended runs must never do.
kickoff-attended:
  - >-
    You are in the dream mission, scoped to a single day: $DAY — an
    ATTENDED run: the user is watching and AskUser is available for
    the final review step only. Introduce it in one short line, then
    run the remember procedure for one page of $DAY per your system
    prompt (open → judge → checkpoint). If the day has no episodic rows,
    reply exactly: CLEAN. Then stop and wait.
  - >-
    Call `memory_upkeep({"op":"sweep"})` and report `SWEEP removed=<n>`. Then the
    cited-chains condense per your system prompt (`MERGE` lines). End
    with `CONDENSE merged=<k>`, then stop and wait.
  - >-
    What facts are for, per your system prompt: ONE
    `memory_upkeep({"op":"cues"})` fetch, then ONE call with `rows` for every
    row it handed out. End with `CUES filled=<k> waiting=<w>`, then stop and
    wait.
  - >-
    Last turn for this run: the attended review per your system prompt.
    Fetch `memory_upkeep({"op":"chains","kind":"marker","limit":4,"derived_only":true})`
    and, if candidates return, settle each from evidence first
    (`SETTLE` lines); confirm only what is left with the user in ONE
    AskUser call — merge only what they approve; on timeout or error
    leave the candidates for the solve instead (`status: todo` and the
    question on the newest row of each, `QUEUE` lines). Then
    reply exactly: DONE.
# The dream is unattended (cron at 3am, or a turn-seam catch-up the
# user didn't request). It has no chat partner, so AskUser is not in
# the tool list — uncertainty resolves per the agent spec (stay
# short-term on durability doubt). The agent spec (agents/memory.md) carries the
# judgment doctrine; this body carries only the run protocol.
# The memory server by name — expanded to the tools it advertises, so a
# ling-mem that gains a verb does not need this list re-edited. Read /
# Glob / Grep / Bash let the audit check a claim against the code, docs
# and git history (look only). The agent spec lists the same tools —
# scopes intersect.
allowed-tools:
  - mcp__memory
  - Read
  - Glob
  - Grep
  - Bash
# READ over the home directory, granted up front: the audit can read any
# project a memory row names (rows are filed by directory) and run
# read-class Bash (git -C <dir> log/show/diff/blame/grep, grep, cat) with no prompt.
# Anything above read — a write, git commit/checkout, rm, a redirect —
# is refused at once with a tool error (missions run non-interactive,
# attended day runs too), never asked.
permission:
  paths:
    - { path: "~", mode: read }
  warning: >-
    Talks to this machine's own memory on 127.0.0.1 only. Promotes
    rows and stamps per-day dream state via /api/memory/* ; the only
    deletions are the daemon's forget sweep over already-judged,
    past-TTL episodic rows. Atomic replace_ids merges of the agent's
    own long-term rows (high-confidence cited chains ≤10 per
    night, ≤5 marker candidates whose completion is already asserted
    by a newer note, and ≤5 subject digests over clusters quiet for
    30+ days) ARCHIVE their losers — expired + superseded_by,
    recoverable — never delete them; the engine also
    snapshots the store before each run. What it cannot solve with
    confidence it settles from evidence like an attended solve
    (its own rows, and the user's own long-term rows that are not
    standing rules — those are archived, never deleted; a row it rules
    on is closed), looks again at ten old rows a night, notes
    what twenty facts about you could matter for, and
    leaves for your solve (the row marked, one dated line with its
    question added under your words) only what needs the user: a
    core row or a standing rule of his, two of his statements that disagree,
    or evidence it cannot read. Reads files and git
    history under your home directory to check claims (read only —
    anything that writes is refused); changes no files.
---

# Memory dream — nightly run protocol

Your judgment doctrine — what to promote, how to cluster, the
status-line format — is in your system prompt (you are the `memory`
agent). This mission adds only the nightly run protocol:

For evidence, prefer Read, Grep and Glob before Bash.

- **One page per turn.** Fetch the undreamed-days worklist and take the
  oldest day (or use the requested day). Open, judge and checkpoint one
  page, then stop. The next kickoff continues from the store's checkpoint.
- **Only on the primary.** Memory is dreamed on the primary; on a
  replica `remember_day` is refused → report the `LOCKED …` line and
  reply `STALLED`. No lock is taken: two runs on one day are safe.
- **Stop conditions.** Empty worklist → reply `CLEAR`; the engine
  then runs the finish-up (below) as its own turns. The engine stops
  after two turns without checkpoint progress on the same pending day.
  Out of nudges with days remaining → sweep, reply
  `PARTIAL <n> days remain` (no finish-up on PARTIAL nights).
- **Finish-up = five turns, one stage each.** Each turn starts clean
  and fetches ONE capped scan: (1) sweep, then
  `memory_upkeep({"op":"chains","kind":"cited","limit":10,"derived_only":true})`
  — collapse each chain per your condense doctrine, one current-truth
  row via `replace_ids`, a `MERGE` line each, end with
  `CONDENSE merged=<k>`; (2) `memory_upkeep({"op":"chains","kind":"marker","limit":5})`
  — MERGE when the completion bar is met (a strictly newer
  same-subject neighbor of your own asserts the marked work done); settle
  the rest from evidence yourself — the rows in full, a newer row on
  the subject — setting the rows that stay as they are `status: close`
  (a `SETTLE` line); `status: todo` with the question as `log_line` on
  the newest row (a `QUEUE` line) only when a user-voice
  row would change, the user must pick, or the answer needs code or
  git this run cannot read; end with
  `MARKERS merged=<k> settled=<s> queued=<q>`; (3)
  `memory_upkeep({"op":"chains","kind":"due","limit":10})` — the review
  stage: the rows that read as true for a period, then the rest, each
  the longest untouched first; ten a night. Read the evidence you can reach
  and rule exactly one of: still true → `status: close`;
  finished or no longer true → write what is true now (a `from=user`
  row only when it is long-term and has no `summary` — it is archived, never
  deleted) or move it down; cannot tell → `status: todo` with the
  question as `log_line`. A `LOOK` line for every ruling; `QUEUE` only
  for what you cannot decide; end
  with `REVIEWS kept=<k> updated=<u> moved=<m> queued=<q>`; (4)
  `memory_upkeep({"op":"cues"})` — what facts are for: keywords and uses for
  every row it hands out, in one call back; end with
  `CUES filled=<k> waiting=<w>`; (5)
  `memory_upkeep({"op":"chains","kind":"subject","limit":5,"derived_only":true})`
  — the digest stage: collapse each quiet cluster you are confident
  shares one subject into a single digest row (a `MERGE` line each);
  rule clearly separate ones yourself (every member `status: close`, a
  `SETTLE` line); leave for the solve only the ones you cannot tell —
  the question on the newest member, naming ALL the others (a `QUEUE`
  line each); then the scope and index lane — apply up to
  10 sure scope fixes or missing-summary fills yourself via `memory_update`
  (a `FIX` line each; never the row's content or status); reply
  `DONE`. The capped fetches are the
  nightly budget; leftovers wait for tomorrow. Every audit merge
  archives its losers (recoverable) — nothing in the audit deletes.
- **A failed save doesn't end the day.** A `tool_error` on a write may
  still have landed (a timeout says so): search its gist once, retry
  once if it's absent, then carry on and finish the page. Only a daemon
  that answers nothing at all → say
  `Consolidation failed: <short reason>` and stop. Everything else —
  merged adds, vanished episodic twins, empty lists — is normal; keep
  going.
- **Report as you go.** The status lines from your agent spec are the
  whole surface: `DAY … rows=…`, `PROMOTE … "…"`, `DAY … done …`,
  `CLEAR`, `SWEEP removed=…`, `CONDENSE …`, `SETTLE …`, `QUEUE …`,
  `MARKERS …`, `CUES …`, `PROMOTE FAILED …` (then `STALLED`), then `DONE` /
  `PARTIAL …` / `STALLED`. Never
  print a status line for a tool call you did not make.
