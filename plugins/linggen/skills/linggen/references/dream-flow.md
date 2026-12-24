# Dream flow — remember + forget (canonical runbook)

Two user-facing functions: **scan** (stage a day's session logs — its
runbook is `scan-flow.md`) and **dream** (= remember + forget). This file
is the canonical dream procedure every trigger runs:

- **Linggen** — the built-in `dream` mission under the `memory` agent
  runs every dream: the nightly cron, the memory app's Run-dream
  button, and the calendar day buttons (day-scoped trigger). The
  skill session runs only **scan** (`/linggen scan <date>`) and
  explicit chat requests.
- **Claude Code / Codex** — no mission runtime; the host
  agent runs the same steps via the memory MCP tools (or the `ling mem`
  CLI).

Day-granular: the unit of work is one **local calendar day** of
episodic staging. Pending days drain **oldest first**.

## Interface

Every host — Linggen's own memory agent included — reaches the same five
memory tools: `memory_search` (`op:"list"` for a day's worklist,
`op:"get"` for one row, a bare `query` to search), `memory_add`,
`memory_update`, `memory_delete`, and `memory_upkeep`, whose `op` is the
step: `days`, `remember_day`, `sweep`, `chains`, `role`,
`dream_status`. Each call below is
written as `<tool> {arguments}`.
The CLI is 1:1: `ling mem days [--undreamed]`,
`ling mem list --tier episodic --day <date>`, `ling mem add`,
`ling mem remember-day <date>`, `ling mem harvest-day <date>`,
`ling mem sweep` — only when Linggen runs on this machine (elsewhere the
MCP tools are the only path). Always pipe CLI list/search output through
`jq -c 'del(.vector)'`.

State lives in memory (`.days.json` sidecar + the two tables) —
the old `.dream-state.json` / `.dream-history.jsonl` files are retired;
never write them.

## Ground rules

- **Unattended-safe.** Never call AskUser in a dream pass. When in
  doubt about durability, **leave it short-term** — a short-term row is
  still recalled and the next dream can promote it; a wrong long-term row
  misleads for months.
- **Remembering never deletes.** Episodic is short-term memory; judged
  rows stay until the sweep ages them out. One exception: a credential
  / API key / password found in staging is deleted on sight.
- **Only a tool_error is a failure.** `"action":"merged"` on add, a
  promoted row vanishing from episodic (memory's cross-tier dedup
  removed the twin during the add), `removed:false`, an empty list —
  all normal. Never retry those, never re-verify.
- **A failed write doesn't end the day.** An error on `add` may still
  have saved the row — a timeout says so. Search its gist once: there →
  carry on; absent → retry the add once, then carry on either way. (A
  "too long" refusal is not retried as it was: shorten it first, as in
  Promote below.)
  Finish the page and mark it done.
- **Status lines, not prose:** `DAY <date> rows=<n>` → `PROMOTE <id>
  "<gist>"` per promotion (`MERGE <new-id> replaces=<k> "<gist>"` per
  merge of your own notes) → `DAY <date> done judged=<n> promoted=<k>` →
  `SWEEP removed=<n>` → `SETTLE <row-id> [<kind>] merged|kept "<why>"`
  per item the audit settled itself → `QUEUE <row-id> [<kind>]
  "<question>"` per row left for the user → `FIX <id> <field>=<new>
  (was <old>) "<why>"` per scope fix or filled summary → one final totals
  sentence (settled and left-to-solve counts included). These lines are the
  run's record of every change it made on its own. Never print a
  status line for a call you didn't make.

## Before any dream — where it runs

Memory is dreamed on the **primary** machine, by its Linggen engine when it
has one.

- `memory_upkeep {"op":"role"}` first. `role: replica` → reply exactly
  `Memory is dreamed on the primary (<upstream>)` and stop.
- On the primary, if the Linggen engine answers
  `memory_upkeep {"op":"dream_run"}`, it has offloaded the dream (pass
  `day` when a date was given): say the engine is dreaming, and stop. Run the pass below yourself only when no engine
  answers on this machine.

## `dream` (no argument) — remember all undreamed days

0. **Snapshot + in-flight check.** `ling mem export` once (on the machine that runs Linggen; it works with Linggen running) (a store
   backup before any judged writes — the engine does the same before
   its mission runs). If `memory_upkeep {"op":"dream_status"}` answers
   and reports `in_flight: true`, the Linggen engine is
   already dreaming — stop and say so; never run two dreams at once.
1. Fetch the worklist: `memory_upkeep {"op":"days","undreamed_only":true}` (CLI:
   `ling mem days --undreamed`). Empty → run **Forget** below, then
   **Audit** below, reply that memory is up to date, done.
2. Take the **oldest** undreamed day → run **Remember one day** below.
3. Repeat from 1. If a day you already stamped in this pass comes
   back, **stop and report** ("stalled") instead of looping. A day
   dreamed on an earlier night that late rows re-opened is not a
   stall — remember it.
4. When no days remain: run **Forget**, then **Audit**, then report
   totals.

## `dream <YYYY-MM-DD>` — remember one day

- Day has episodic rows → **Remember one day** below, then one sweep.
- Day has **no rows at all** → nothing to dream; suggest a scan if the
  user worked that day.
- Today / future dates are not dreamable — say so and stop.

## Remember one day

1. **Open one page.** `memory_upkeep {"op":"remember_day","date":"<date>","page":"open"}`
   hands out at most one page of the day's unjudged `rows` and its
   `page_no` (already judged rows are left out; an unfinished page
   comes back as it was). No lock is taken, however long the page
   takes. `done:true` → the day is already judged: stop. Refused (this
   machine is not the primary) → report the reason verbatim and skip
   the day.
2. **Judge exactly these rows** (steps 3–5), nothing beyond the page.
3. **Notes of the person's life become facts.** Rows with `"life":true`, by
   subject (the car, a trip, a client), never one row per remark: ONE
   `memory_add` per subject, `type=fact`, `from=agent`, `tier=semantic`,
   `global:true`, `occurred_at` the day of its latest note, `notes` the ids of
   the notes it says, `replace_ids` the page's `facts` row about the same
   subject (said anew with what is new). Plain name of the thing first, each
   event with its date, names and amounts, then what is true now; only what the
   notes say, no judgement; what repeats as one sentence with its count; at most
   600 characters, oldest particulars shortened first. A life event or a
   preference in their words is promoted as it is, its id in `notes`. A note
   with nothing to know later goes into `dropped` with why (step 6).
4. **Cluster the rest.** Group near-duplicate rows on the same subject (per-turn
   capture restates facts across turns). Judge clusters, not
   restatements — one promotion per cluster, best-phrased
   representative; the rest simply age out later.
5. **Judge each cluster** — promote, merge, or skip:
   - **Promote** what is about the person or how they work everywhere
     and will hold for months (biography, a life event, cross-project preference,
     standing rule, re-hit gotcha, run learning): `memory_add` with the row's
     content **verbatim**, its `type`/`from`, `tier=semantic`
     (always explicit — an omitted tier lands episodic), `occurred_at`
     carried forward (else `created_at`; it is how the store counts the
     row as that day's promotion), `source_session` if present,
     the row's stored `scope` as the request's `cwd` if present, and its
     `summary` if present. `scope` is the directory the memory is
     ABOUT — carrying it is what keeps the promoted row findable from
     there; a row with no `scope` gets none, never this session's own
     directory. A `summary` is a standing rule's: it keeps the row in its
     directory's index; write none for a row without one. Never pass
     `id`; whether the row joins the index is the
     scope and index lane's call (below); `tier=core` only for a narrow
     universal about the person (core carries no scope). Search-first: a quick
     `memory_search {"query":…}` on the gist — but a hit with `tier=episodic`
     never counts as "already in semantic". **The promote bar — state
     + lessons, never events.** Test: strip the date and the commit
     hash — still useful in three months? Per-event rows ("committed
     X", "pushed Y") fail: skip, or fold into the state row they
     evidence. A plan, price, release decision, go-ahead or progress
     report stays short-term even in the user's words; in doubt, leave
     it short-term. **Life events are the exception.** A life event (a
     move, job, birth, marriage, illness) lasts too: its own row,
     with date, places and reason. So promote it, told once or not, in
     its own words with all of them, also when a row already says the state it led to.
     Only Linggen's own dream may promote: a promotion
     answered `placed` (it landed short-term) did not happen — stop
     there, mark nothing done, and tell the user the engine's dream
     has to run it. Refused as too long (a long-term row holds at most 600
     characters; the refusal names both numbers) → shorten it to one
     conclusion + a path and add it once more; refused again → skip it.
   - **Merge (own notes only).** If the pre-promote search surfaced
     older `semantic` rows on the same subject that are agent notes
     (`from=agent` — built/fixed/tried/learned) and the new row
     completes or obsoletes them ("impl not started" → "shipped"),
     write ONE current-truth row with `replace_ids` listing those
     semantic losers (atomic on every path; CLI:
     `ling mem add ... --replace <id> --replace <id>`). Never list a user-voice row
     (`from=user`) or an episodic id.
   - **Skip** noise (activity logs, file-derivable facts,
     passing remarks about work) and already-in-semantic facts: do
     nothing — the row ages out on its own.
   - **Never** generalize into "user always X" rules, and never merge
     or resolve rows in the **user's voice** (`from=user`) — promote
     the contradicting row alongside the old one; recall-time
     reconciliation (user present) picks winners. Your own
     notes are the exception (Merge above).
6. **Page done.** `memory_upkeep {"op":"remember_day","date":"<date>","page":"done","page_no":<page_no from step 1>,"dropped":[{"id":"…","why":"…"}]}`
   once every row of the page is judged, even with zero promotions.
   `done:true` → the day is stamped (`DAY <date> done judged=<n>
   promoted=<k>`, both copied from this reply — the store counts
   promotions); otherwise say `DAY <date> page done, <remaining> left`
   and go back to step 1 for the next page. `closed:false` → another
   run already closed that page: go back to step 1. `owed` → those life
   notes are in no fact and not dropped: settle each, send done again.

## Forget (the sweep)

`memory_upkeep {"op":"sweep"}` (CLI: `ling mem sweep`). Mechanical, zero-LLM,
self-guarding: evicts only rows that are past the episodic TTL **and**
on a remembered day **and** created before that day's stamp. Un-judged
rows are untouchable — an undreamed day keeps its rows forever until
someone remembers it. Safe to call anytime; `--dry-run` previews.

## Audit (after the sweep, clean-worklist runs only)

**Settle it yourself; leave only what needs the user.** Every item the
audit would leave for solve, it first tries to settle the way solve does —
evidence first, then the fix. Main run only: no Task or subagents,
this run is the only writer.

A doubt stands on its row; there is no list beside the memory.
`status: todo` on a long-term row = an old row to check, with what you
saw as one line: `memory_update {"id":"<id>","status":"todo","log_line":"<one plain line, ≤ 300 characters>"}`
(`log_line` is taken though the tool's fields do not list it: the store
writes `[<today>] …` under the row's text and changes nothing else in
it). A question about several rows is one line on the **newest**, naming
the others by id. Only Linggen's own dream may add a line to a row in the
user's words: refused here → leave the row as it is (`todo` needs that
line) and put the question in your report. `status: close` = looked at, stands as it is;
set it on **each** row you rule "leave apart". A short-term row's status
is the user's: leave it.

Three capped passes:

1. **Condense cited chains** — `memory_upkeep {"op":"chains","kind":"cited","limit":10,"derived_only":true}`
   (CLI: `ling mem chains --kind cited --derived-only --limit 10`).
   Pre-confirmed id-citation chains of your own notes: collapse each
   into ONE current-truth row via `replace_ids`. See
   `references/condense-flow.md` for drafting rules.
2. **Markers** — `memory_upkeep {"op":"chains","kind":"marker","limit":5}` (no
   `derived_only`: user-voice candidates still need judging). The
   memory excludes rows that are `todo`, rows a doubt names and rows all
   `close` (`ruled_skipped` reports how many); a `close` row comes only
   beside a newer one. Per candidate, in order:
   - **MERGE on the completion bar** — row AND neighbor are agent
     notes (`from=agent`, `tier=semantic`); the neighbor is strictly
     newer, the same subject (the same work, not merely the same
     project), and asserts the marked work done (SHIPPED / FIXED /
     DONE / VERIFIED / committed-and-pushed). Collapse per
     `references/condense-flow.md`, `replace_ids` = the marker row +
     every qualifying neighbor. Any clause in doubt → the next lane.
   - Skip rows younger than ~14 days (write-time supersede gets
     first chance).
   - **Settle from evidence.** `memory_search {"op":"get","id":…}` each row in full,
     `memory_search` the subject for a row that completes, overtakes
     or contradicts it (any tier — recent episodic counts). When the
     claim names a project (the row's `scope` is its directory;
     "proposal pending" → that repo's docs), check it there —
     **look only**: Read files, `grep -rn` / `rg` / `cat` by absolute
     path, and git history with `git -C <dir>` `log` / `show` /
     `diff` / `blame` / `grep`. Never change a file or repo state (no
     writes, redirects, commit / checkout / fetch / pull). On Linggen
     the dream mission holds READ over the home directory, so the
     engine refuses any write — and never `cd` there: it moves the
     run's directory, which later writes are filed by. A refused call
     or a project not on this machine = out of reach.
     Settled, and every row that would change is `from=agent`:
     - a change is due → ONE `memory_add` + `replace_ids` writing
       current truth;
     - nothing to change (still true, keep separate) → set each of the
       rows `"status":"close"`, change no word.
       No newer row is not evidence a status still holds: "still
       true" on a status claim needs a file, doc or row showing it
       pending now — otherwise it is out of reach: leave it for solve (a
       kept ruling takes the rows out of every later scan).

     One `SETTLE` line either way, with what you did and why: your
     status lines are the record.
   - **Leave it for solve only when** a `from=user` row would change (needs the
     user's consent), rows disagree and the user must pick, or the
     evidence is out of reach on this host
     (permission declined, outside your grants, project not on this
     machine, no tool to check). `memory_update {"id":"<the newest row>","status":"todo","log_line":"..."}`.
     The line is ONE plain-word question with your recommendation — it
     may become the user's question as is. The same line sent again the
     same day is written once.

   Never pass `user_directed:true` in a dream.

3. **Digest the quiet** —
   `memory_upkeep {"op":"chains","kind":"subject","limit":5,"derived_only":true}`
   (CLI: `ling mem chains --kind subject --derived-only --limit 5`).
   Memory serves only QUIET clusters (newest member >30 days),
   only your own notes, never rows a doubt or a ruling covers.
   Read the members in full, then per cluster exactly one of:
   - **DIGEST** — the members (or a coherent 3+ subset) share ONE
     subject: one digest row per the condense drafting rules — `memory_add`
     with `"tier":"semantic"` + `replace_ids` = the coherent subset
     only; outliers untouched. Members are archived, not deleted.
   - **SETTLE kept** — clearly different stories: `"status":"close"` on
     EVERY member, the why in your `SETTLE` line. That is the ruling;
     the cluster never re-forms.
   - **QUEUE** — only when you genuinely cannot tell from the full
     members: `"status":"todo"` on the newest member, `log_line` = one
     plain question + your guess + ALL the other members' ids.

4. **What facts are for** — `memory_upkeep {"op":"cues"}` hands out up to 20
   facts about the person that wait, and the list of `uses`. For each: the id
   of every use of the list it could matter for some day, also indirectly (too
   many costs little, a missing one loses the fact), and six to ten short
   `keywords` a later question may use that the fact does not say, in the
   person's languages and English. ONE call back:
   `memory_upkeep {"op":"cues","rows":[{"id":"<id>","keywords":[…],"uses":[…]}, …]}`.
   Not on a replica: the primary's dream does it.

What stays open is the rare leftover for the attended `/linggen:solve`.

## Scope and index lane

Fixes you apply yourself, never leave for solve. The agent that saved a
standing rule writes its `summary` (2026-12-17); you only fill the ones
that are missing, and never rewrite or clear a line a row already has (the
engine's memory agent's calls carry the dream's stamp, and memory keeps
the line and says so in `summary_note`; a pass a host runs itself has no
stamp, so hold to it yourself). A row's scope and summary say where it is
filed and how its directory's index shows it, not what it says. A long-term
row with a `summary` is in the index, every other row is not: change them
on any row, `from=user` included, via `memory_update` (CLI: `ling mem
edit`) — never its `content`. While judging, fix:

- **scope** — filed under the wrong directory →
  `memory_update {"id":"<id>","scope":"<absolute dir>"}` (CLI: `--scope <dir>`); about
  the person but filed under a project → `{"id":"<id>","global":true}`
  (CLI: `--clear-scope`);
- **index in** — a long-term `from=user` standing rule ("always…",
  "never…", "from now on…", "以后都…") with no `summary` →
  `{"id":"<id>","summary":"<one line, ≤ 80 chars>"}`. A row that has one is
  left alone, whatever it says.

Only when sure; unsure → leave it (no status is set). At most 10 per
run, one line each: `FIX <id> <field>=<new value> (was <old>) "<why, ≤60 chars>"`.

## Reporting (Linggen dashboard)

No PageUpdate is needed: the memory page watches the tool stream and
repaints tier counts + the calendar from memory's `days` rollup
after your memory writes land. End with the status lines and a
one-line totals sentence — e.g. *"Remembered 2 days: 5 promoted, 31
judged; sweep evicted 12; audit settled 4, left 1 to solve."* Your status lines keep each settled
ruling with its why.
