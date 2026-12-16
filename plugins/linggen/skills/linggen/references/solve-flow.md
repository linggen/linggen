# Solve runbook — `/linggen solve`

Read this when solving the old rows to check (`/linggen solve`, or a user
asking to clear them); the skill's Solve section points here.

A dream settles doubts itself from evidence and leaves only
what needs the user — so the old rows to check are the rare leftover: a
user-voice row that would change, rows the user must pick between, a row
whose evidence the dream could not read (refused, or a project not on that
machine — the dream looks at code, docs and git history read-only), or a
change made on another machine that lost to a later one. Each is a
long-term row with `status: todo`; its last `[YYYY-MM-DD HH:MM] …` lines say the
doubt and name the other rows it is about. Scope and index fixes are not
left here — the dream applies them itself. Memory only bookkeeps; **you
are the solver**, with this session's model, tools, and user.

0. **Primary only.** `memory_upkeep` op=role first: on a replica, say
   `Memory is dreamed on the primary (<upstream>)` and stop — old
   rows are checked on the primary.
1. **Back up, then list.** `ling mem export` first (on the machine that runs Linggen; it works with Linggen running) (one snapshot per
   solve session), then `memory_upkeep {"op":"chains","kind":"solve","limit":100}`
   (CLI: `ling mem chains --kind solve --limit 100 --format json`) — every
   row to check, whatever directory it is about, each in full. Empty →
   say so, done.
   **Work them all in this run.** Every row ends `close`, or left
   `todo` with its reason. Go row by row without
   pausing: don't stop early to report partial progress or ask
   "continue?" — only the final report summarizes. If the context gets
   heavy, finish the current row, report the counts and how many
   remain, and say the next `/linggen solve` continues from there.
   **Main chat only:** solve never uses Task or subagents. This run
   gathers every row's evidence itself (`memory_search` op=get, Read,
   git via Bash) and is the only writer (`memory_add`,
   `memory_update`).
2. **Per row, gather evidence at solve time — solve it yourself
   first.** Fetch the other rows the doubt names (`memory_search {op:"get", id}`, CLI
   `ling mem get <row_id>`), then read
   whatever settles the question: git history
   (`git log --oneline --since=<row date>` in the named repo), the
   code, docs, files. The row was written before the world moved;
   your evidence decides what's true now. If this session lacks a
   tool to check something, or **the evidence is where you can't read**
   — a permission prompt was declined, or the path is outside your
   grants: don't ask for that permission again and don't try it with
   another tool. Ask the user that row's own question now, as in 3.,
   apply the answer, then go to the next row —
   one question, one answer, one change;
   never a question gathering several rows at the end.
   An answer that asks back ("when was that? can you check?") does not settle
   the row: an answer that asks back gets a plain chat line from what you can read,
   then that row's question again. Asking the user is otherwise the last resort, not a step.
3. **Apply the confidence rule.** Evidence settles it AND every
   affected row is your own note (`from=agent`) → solve directly, no
   ask: correct the row where it stands,
   `memory_update {"id":"<id>","content":"<what is true now>","status":"close"}`
   (CLI: `ling mem edit <id> --content "…" --status close`; memory keeps
   its `[YYYY-MM-DD HH:MM] …` lines under your text, do not repeat them), or, when
   several rows become one, one `memory_add` with `replace_ids` and
   `"status":"close"` (CLI: `add --replace <id> --status close`)
   writing current truth — without the status the new row would be
   `todo` like the one it replaces. Ask the user ONLY when evidence cannot
   settle it after a real attempt, or a user-voice row (`from=user`)
   is affected. When you do ask: **ONE row per question**, phrased
   as a simple fact question in plain words — one-line gist per fact,
   then "same thing, or different?" / "which is true now?", with your
   recommendation (AskUserQuestion on Claude Code; plain numbered
   options elsewhere). No row ids, commit hashes, or cluster jargon
   in the question. User-voice fixes carry `user_directed:true` after
   their answer.
4. **One subject, or several?** Rule on coherence yourself from the full
   member contents: one genuine subject → digest per the condense
   drafting rules (`add --replace <id>` per member, status `close`);
   distinct workstreams → leave them apart: each of them
   `"status":"close"` — that IS the ruling; the detector never serves
   that cluster again. Ask only when you genuinely can't tell.
5. **Settle as you go.** A row that is right as it stands:
   `memory_update {"id":"<id>","status":"close"}` (CLI: `ling mem edit
   <id> --status close`) — no ask, no word changes. Never leave a row you
   corrected at `todo`, and set the others its doubt names `close` too
   when they stay.
6. **Report once, at the end** — one line per row: `SOLVED <id> <what
   changed>` / `KEPT <id> <why>` / `SKIPPED <id> needs <dir>` — then
   the counts (solved / kept / left open). Every question was asked at
   its own row.
