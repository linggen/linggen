---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Linggen memory

> **How to keep this spec**
> - It records WHAT each memory function does and the rules it obeys — no history, no code, no function signatures.
> - Detail lives where it executes; point there (last section), do not copy it.
> - A change in behaviour updates the matching line here in the same commit.
> - A claim you cannot find in the code does not belong here.

Persistent knowledge that travels with the person across sessions and hosts:
who they are, their life, how they work, decisions with their reasons, gotchas
they re-hit, and their open tasks. **Isn't:** an activity log (git), a codebase
snapshot (the files), a transcript (the session store). Memory never writes to
project files.

## Fields

One row per column of the memory table, as `build_schema` in
`crates/linggen-memory/src/memory/schema.rs` builds it; a test there
(`the_spec_lists_every_column`) fails when this table and the code differ.
Show this table whenever memory's fields are discussed.

| Column | Type | Empty? | Written by | What it holds |
|---|---|---|---|---|
| `id` | text | no | store | 10 base62 characters; the row's one name, also in links and commits |
| `content` | text | no | agent | the memory; an open row keeps what holds now on top, then one `[YYYY-MM-DD HH:MM]` line per change |
| `vector` | 1024 floats | yes | store | embedding of `content`; empty for a moment after a write |
| `type` | text | no | agent | `fact` · `preference` · `decision` · `tried` · `fixed` · `learned` · `built` |
| `from` | text | no | agent | `user` (the person said or decided it) · `agent` (everything else; old `derived` reads as this) |
| `tier` | text | no | store | `core` · `semantic` · `episodic`; the agent leaves it out (see Tiers) |
| `status` | text | yes | agent | empty = an ordinary row · `todo` · `active` · `waiting` (a short-term task waits for the person) · `close` (done or given up); a long-term `todo` is an old row to check, a long-term `close` checked. Setting `todo` or `waiting` needs a new `[YYYY-MM-DD HH:MM]` line saying why |
| `scope` | text | yes | store (the agent may name another) | the directory the row is about; empty = about the person, seen everywhere |
| `summary` | text | yes | agent (the dream fills a missing one) | one line ≤ 80 chars; a long-term row with one is in its directory's index |
| `created_at` | time (µs, UTC) | no | store | when the row was written |
| `updated_at` | time | yes | store | last edit; the expiry and dream clock |
| `occurred_at` | time | yes | store | when the thing happened, if not when written |
| `expired_at` | time | yes | store | when a merge or digest retired the row; empty = live |
| `superseded_by` | text | yes | store | the row that replaced it; on a live short-term note, the fact that says it (`ops/notes.rs`) |
| `source_session` | text | yes | store | the session it came from |
| `host` | text | yes | store | `linggen` · `claude-code` · `codex` · … |
| `writer_host` | text | yes | store | the program of the session that wrote the row last; empty = read as `host` (see `writer_session`) |
| `writer_session` | text | yes | store | the session that wrote the row last, set by a write that has a session (never by the page, a bare CLI or the dream), from the call's host-filled identity, never a model's words; empty = read as `source_session`. Who holds an `active` task (§ Tasks, Claim) |
| `account_id` | text | yes | store | whose memory; empty = the store owner's |
| `account_name` | text | yes | store | that account's display name |
| `recalled` | count | yes | store | times handed to a model; empty = 0 |
| `links` | list of ids | yes | store | the ids of live rows of the same person that the text names (at most 20, first named first), derived on every write of the text; NULL until derived — the store's open derives those once |
| `keywords` | list of text | yes | dream | six to ten short words the text does not say and a later question may use, in the person's languages and English; only on facts about the person |
| `uses` | list of ids | yes | dream | what the fact can be for, from the one list (`memory/uses.json`); only on facts about the person |
| `keywords_vector` | 1024 floats | yes | store | embedding of `keywords`, apart from the text's |
| `cued_at` | time | yes | store | when the dream filled the two from the words the row has now; empty = it waits for the dream (new, or its text changed) |

**Opening an older store.** The store is at version 4. Its open steps an older
one up, each step after a copy under `backups/schema-v3-<ts>/` or
`backups/schema-v4-<ts>/`. An older engine then refuses the store, because it
writes rows whole and would empty the columns it does not know. For the step to
v3, move every replica Mac to the new build first and its primary last; the
step to v4 has no order (a replica pulls every row once more). There are no
shims for retired words: every door refuses a call that names a retired field
(`call::RETIRED_FIELDS`), since one read past could match and delete far too much.

## Tiers

The tier stored as `core` is called the profile, and "About you" in the UI.

- **Core** — a few high-confidence universals about the person (name, role,
  place, family), and what they asked not to have brought up. Always loaded;
  never scoped, never a work rule. ≤ 600 characters.
- **Semantic** — long-term: what is about the person or how they work everywhere
  and holds for months: preferences, standing rules, measured results, gotchas.
  One conclusion + a path per row, ≤ 600 characters. Retrieved on demand.
- **Episodic** — short-term: notes, tasks and the record of work (built, fixed,
  tried, status). It expires (§ Expiry).

The rule for every host is one constant, `TIER_RULE`
(`crates/linggen-memory/src/ops/reminders.rs`), said by the server texts,
`memory_add`'s `tier` and the reminder of every turn:

> Save with no tier (episodic): the nightly dream decides what lasts. Plans,
> prices, go-aheads and progress stay episodic, even in the user's words. Only
> "remember this" or a stated standing rule goes straight to semantic or core,
> with user_directed:true.

A repo check (`the_tier_rule_is_one_file`) fails when a live file words it
another way.

## Write

- Capture happens in the turn the signal appears, on every host. What is noted:
  § "By day: what is noted".
- **Semantic or core:** search the subject first; if a row already says it,
  replace it (`replace_ids`) instead of adding. **Episodic:** no search needed.
- **Where a row goes** (`ops/memory/place.rs`) is decided once, for every add path
  and for an update that raises a row. A write above its floor (its replaced
  rows' tier, else episodic) needs a warrant: the person's "remember this"
  (`user_directed`), or the dream's stamp, which the engine gives its `memory`
  agent alone and removes from every other caller. Without one it lands at the
  floor, whoever's words it carries, and the answer says so (`placed`).
- A work log row (built, fixed, tried; not in the person's words) never leaves
  episodic, by any path. A lasting lesson from it is a new short `learned` row. A
  row the dream raises toward core that is no fact lands in semantic.
- A long-term row over 600 characters is refused; the person's own words are
  exempt. `replace_ids` keeps the losers' highest tier, so moving down needs
  `tier: "episodic"`.
- An import with `ling mem add --stdin --user-directed` keeps its tiers; restore
  and the CLI with the engine down write the store directly.
- **In a live talk** the voice only searches. What the person asks her to keep is
  saved by the text side, by this section's rules, and she says "noted" only
  after the save succeeded. What they tell about themselves the text side's look
  keeps, in the same turn.
- Exact duplicates collapse at write time. Credentials are never stored.

## Read

- **Session start:** core rows, the index (§ Scope & index) and the open tasks.
- **Per turn:** relevant rows are recalled into the turn, by the engine or the
  plugin's hook. Recall never holds a prompt long: 3 seconds at most in
  Linggen, and none while the embedding model warms, which it says.
- **How near a row is** (`memory/hybrid.rs`): the nearest of its text, its
  keywords and its uses, each cosine plus a small boost for shared words. A row
  of work has only its text.
- **How near it must be** (`memory/bars.rs`): what comes unasked, 0.5 for a fact
  about the person and 0.7 for the rest. About the person = no `scope`, type
  `fact` or `preference`, no open task, not `core`. A search someone makes has no
  bar: the best rows with their scores. A number the person chose in Settings
  holds for every row; a setting still at its default is no choice.
- **By use and by time:** a search and a list take `uses` (any of them) and
  `happened_from` / `happened_to` (days, both included). They narrow what the
  caller may see already; they open nothing.
- **Cite:** a fact used in a reply is cited ("From memory: …").
- **Fix on read:** a recalled row that disagrees with the person's turn, with what
  you see now (files, git, a tool result) or with another row is wrong. Fix it
  that turn and say so in one line. Your own rows are replaced freely; the
  person's words change only after asking them.

## Scope & index

- A row's scope is the directory it is *about*; none = about the person. The host
  stamps `cwd` and `root`; the model may name another listed scope. A task with
  no scope named has none (§ which task is brought up).
- **Recall weighs by distance, it does not filter** (`memory/scope.rs`): a row
  filed where the session stands or just below comes first, then its parents,
  then folders further off; a row about the person counts as near anywhere. Only
  a *list* is held to what the root sees.
- **An app's rows stay the app's.** No recall outside the app brings them. An app's
  own session recalls only its folder, facts and preferences alone, three at a
  time by default. The person's own agent standing at an app (Ling, Yinyue) reads
  there what she reads at home, beside the app's rows.
- **What is told on the phone is the person's own talk.** The phone's companion
  files its notes in its own skill folder; a row there counts as one with no scope
  for every reader (`memory/own_talk.json`, `scope::is_persons`).
- The day's session (Ling and Yinyue) recalls as if at `$HOME`.
- Each session shows what it started with as a folded chip, again only when it
  changes; each turn's recall is a folded chip too. Neither is read back to the model.

**The index** is the one-line summaries of long-term rows, loaded at session
start; the agent reads a row in full when its summary bears on the task.

- A row with a `summary` is in its directory's index, one without is not: only a
  standing rule has one. Taking it out = `summary: ""`.
- **The agent writes the summary, the dream fills the missing ones** (Hanli
  2026-12-17: 「dream和agent都可以写, agent为主, dream补上漏了的」): a rule said in
  the morning must reach the next session, not wait for the night. A short-term
  row's summary is dropped and the answer says why; a core row never has one. The
  dream never changes one that stands (a dream a host runs itself carries no
  stamp: only its runbook says so). A merge keeps the line of the first row it
  replaces that has one. One place decides: `memory/index.rs`.
- **It covers the project** (Hanli 2026-12-17: 「摘要都放到project 根目录」): every
  summarized row at the session root or below it, plus the parents up to `$HOME`.
  The cwd's own folder first, then its parents, then the rest by distance.
  A session that starts above its repos would miss their rules otherwise, and no
  hook can add them later. At most 10,000 characters: the furthest folders are cut and the
  block says how many rows were left out. An app's session stops at its folder.
- **Outside any project, the global index** (Hanli 2026-12-18: 「用项目去索引,
  如果当前在项目里. 否则集成全局的索引」): rows about the person and those
  filed at a folder right under `$HOME`; never every project's rules. Linggen's own
  agent loads a project's index the first time it moves into that project
  (`ops/session.rs`, `prompt/mod.rs`).
- The dream corrects a scope when sure and fills missing summaries, at most ten a run.

## Dream

Nightly at 03:00, by the `memory` agent, on the primary's engine; a missed night
is caught up within a day. Runbook: `agents/memory.md`, `missions/`.

- It judges each day's episodic rows, a page a turn, with a visible state per day.
  It promotes only what is about the person or how they work everywhere and will
  hold for months. Plans, prices, go-aheads and progress stay short-term even in
  the person's words; in doubt a row stays short-term.
- The person's life notes come first (§ "By night: notes become facts").
- **The engine checks the store, not the model.** A page left open is resumed; two
  turns without progress end the run; a run that leaves a day unjudged is
  failed with how far it came. A promotion the store did not make is reported as
  failed. The count of promoted rows is the store's.
- Two runs on one day never fail each other: a page is closed only by the run it
  was handed to, and a day is stamped only when every row was read and judged.
- **It never deletes a row of a day it has not judged.**
- **Audit** (after a snapshot): it folds cited chains of its own notes, and notes
  overtaken by a newer one, into one current row; it digests a subject quiet for
  30 days (3 to 12 rows). Merged long-term rows are archived (`superseded_by`),
  episodic ones deleted. Rows ruled "leave apart" are set `close`. The merge scans
  read no `todo` row and none a doubt names.
- **Review**, ten a night: long-term rows nobody touched for 14 days, those that
  read as true for a period first, then the longest untouched. Each is still true
  (`close`), no longer true (replaced or moved down), or left for the solve. It may replace the person's own long-term row with a newer
  truth, the old one archived; a core row, a standing rule, rewriting their words
  in place and moving them down are the person's (`ops/memory/voice.rs`).
- **What facts are for**, twenty a night, newest first: it gives each fact about the person
  its `keywords` and `uses`. A fact waits when it was never done, when its text
  changed, or when a use was added to the list. This is no edit: the row keeps its age.
- **The dream's clock** is `updated_at`, else `occurred_at`, else `created_at`. An
  edit of a row's text or status has it judged once more; the dream's own edits do not.

## Expiry

- An episodic row lives 30 days; the person sets it on the settings page (1 to 365).
  A note of their life lives a year, or as long as the setting when longer (Hanli
  2026-12-23: 「你定的留一年, 可以」). `expiry::lives` alone decides. Life counts from
  the last write, not from when the thing happened.
- `recalled` counts the times a row was handed to a model: a turn's recall and an
  agent's own search. The settings page, the CLI, upkeep, a list and a
  get by id do not count. Counts are written every ten minutes; a crash loses a few.
- The sweep: a row past its life and never recalled is deleted; a recalled one
  starts one more period at 0. A row of an unjudged day and an open task are never swept.
- The counter is used only here: not for ranking, the prompt or promotion.

## Scan and solve

**Scan** backfills one past day from the session logs of Claude Code, Codex,
OpenClaw and Linggen. The person starts it; it runs on every machine.

- The engine reads and secret-filters the logs (no model); the agent judges one
  session per turn, skips one that already has rows for the day, and stages what
  is worth keeping as episodic rows. It never promotes. A missing input ends
  failed; too many sessions end partial, and scanning again goes on.
- Other people's Linggen sessions are skipped, and every row said in an app that
  stays out (`skill-spec.md` § Memory scan).

**Solve** settles old doubts, attended, on the primary. Started from Settings →
Memory or `/linggen:solve`.

- There is no list beside the store: a doubt is on its row, `status: todo` and one
  dated line. About several rows: one line on the newest, naming the others.
  `close` = checked. The dream may add such a line to any long-term row, the
  person's own included, and changes no other character.
- It goes through the long-term `todo` rows from evidence, asks one plain question
  at a time with a recommendation, and sets each `close`. A row in the
  person's words changes only after their answer.

Scan, dream and solve are missions; one of each may run at once. Missions never
prompt: a call outside their grants is refused.

## Accounts

Memory follows the account (`product-spec.md` design principle 9).

- A row with no account belongs to this Mac's **home** account (the first signed in
  here, latched; none yet: this Mac signed out).
- Every row written while an account is signed in is stamped with it, whichever
  host wrote it. The engine stamps; a caller's own claim is never taken.
- The home account reads its stamped rows and the unstamped ones; any other account
  here, or a phone's person, only its own. Every verb goes through that one
  decision (`call::who`).
- Upkeep (scan, dream, solve, the sweep) is the home account's, and no pass crosses
  accounts. So another account's short-term rows on this Mac are not judged; a dream
  per account is not built.

## Hosting & who reaches memory

**Memory is hosted by the engine:** one writer, one port (`/mem/*`, the `/mcp`
door, the `ling mem` CLI). There is no separate daemon.

- The caller decides whose rows: this machine, and an approved `machine` device, as
  the account signed in here; a `phone` only its person's rows and a limited verb
  set; no token, nothing.
- **A write is never refused because the model is not ready** (loading, or a first
  fetch of about 1.2 GB). It waits up to 20 s, or 4 s for a caller that gives up after 5;
  then it is kept on disk with its account and answered `action: "kept"`, and
  applied in order under every rule once the model is warm, across a restart
  too. One refused at that point is moved to `.kept-writes.refused.json` and
  logged. Calls that embed nothing never wait.
- **A search before the model is ready is no failure, and never "nothing found".** It
  waits as a write does, 20 s from the model's start, so several in a turn hold it
  once; then a model is told memory is getting ready and to answer without it
  (`call::getting_ready`), and a turn's recall says so in one line. A program
  gets `WARMING_UP` (503), with why the last try failed. A load that failed is tried
  again, after 15 s and then up to every 5 minutes, with no restart. Not searched by words alone
  meanwhile: rows found so would be ranked by another rule, a miss would read as
  "nothing known", and a new Mac has no rows yet.

## Across machines

- A star: one primary, any number of replicas, set in Settings → Memory. Reads come
  from the local copy (pulled every 30 s); writes go to the primary, queued while
  it is away.
- The primary wins a conflict. What the queued write said is kept as a dated line on
  the row that won, set to `todo`, or on a row of its own when that one was deleted.
- A replica joins by asking; Allow or Deny happens only on the primary's machine.
- A replica's writes arrive stamped and scoped by its own engine. Each pull names
  the primary's home account, and unstamped rows read as that home's.
- Dream and solve run only on the primary; inline fixes and scan run anywhere.

## Rules

1. The person's voice changes only with the person — no silent rewrites.
2. Record what was said; never invent. Stamp dates, not "now".
3. The file beats the memory — what the workspace shows stays out.
4. Curate, don't accumulate.
5. Merging own notes is free; generalizing about the person is done in front of them.
6. Never store secrets.
7. A status row supersedes the prior status row in the same write.
8. A talk in which someone may not be safe leaves no row, in any tier, unless they
   ask for one; then only what they asked, in their words. The rule rides in
   `agents/shared/care.md`, so the turn, the live talk's last look, the scan and
   the dream all have it. In a chat the engine also refuses a save or change
   without `user_directed` (`care_restriction`); a mission and the phone's
   `memory_note` go by the words alone. The words stay in their own thread.

## Evaluation

LongMemEval is a retrieval regression check only; it rewards hoarding, so never
optimize toward it. The scorecard is the write side (extraction, routing, dedup,
decay, secrets) on a throwaway store, and the made-up month (`evals/memory/month`).

## Decided 2026-12-11: tasks, and a task wall

**Why.** A talk that ends undecided, or work with no code yet, leaves no trace in
git. Agents kept such things as ordinary rows and left them for days: a list
nobody is pushed to read is not kept. It must be easy to write, hard to miss, and
visible to the person.

**A task is a memory row**: short-term, with a status. No store beside it, no new
type; its id is the row's id, on the board and in commits.

**Status.** `todo` · `active` · `waiting` · `close` (done or given up). A long-term
`todo` is not a task but an old row to check. `waiting` = the person must decide, try or do something; it carries one line `等你:
<what they must do>`, replaced when the request changes. Setting `todo` or
`waiting` needs a new dated line saying why; the store refuses it otherwise. An
open task is never swept or promoted; closed, it lives its 30 days from then.

**The text is kept like minutes** (`ops/memory/settle.rs`). First line the title;
then what holds now and what is left; then one line per change, local time:
`[2026-12-02 09:15] moved to Wednesday, "a few days later"`.
- A new talk corrects the top and adds a line. Never a second row.
- Only a step to say: `memory_update` with `log_line` (and `status`) alone. The store
  dates the line and keeps every other word; the row's text is not sent again. When
  what the top says no longer holds, `content` in the same call carries the new top;
  the older lines need not be sent. Either way the answer to
  an agent is the row without its text (`catalog/memory.rs` `finish`).
- While a row is open the store puts back a dated line an edit dropped, when its
  date or one of the person's 「…」 quotes is gone, and says so. The log stays
  in date order.
- An open short-term task is updated without asking; the person's quoted words
  stay in the log. A long-term row in their words is still asked about.
- The 600-character cap leaves out the log. Tidying the log once a row is closed:
  proposed, not built.

**Claim** (Hanli 2026-12-15: 「如果开始了, 就要完成, 不认领active的就好了.」). An agent
takes only a `todo`, sets it `active`, and finishes it: `close`, or back to `todo` or
`waiting` with a line why. The store enforces it (`ops/memory/claim.rs`):
- The holder is the row's last writer, from the host's own stamp, never a model's
  word (a host with no hook, like Cursor, is known by its MCP session). Any other
  session's change to an `active` task is refused, commits included; the
  message names the holder and the age.
- These pass: the same session, a write with no session (the page, a bare CLI), the dream.
- **The person goes on in another chat**: a Linggen chat they talk in takes the
  task when its holder is a session of the same engine with nothing running. A
  running holder, or one this engine does not know, stays guarded.
- Limits: a page or dream write makes a holder look fresher; two sessions in one
  instant can both pass; the sweep and a replica's lost write do not ask.

**Lapse** (Hanli 2026-12-16): an `active` task nobody wrote to for 2 hours goes back
to `todo` with a line saying so. Its last writer stays, so a session still at work
takes it `active` again with its next write; any other may claim it meanwhile.

**Start condition** (Hanli 2026-12-17: 「加前置条件在正文」). One line `开始: <value>`, a
date and/or task ids: `开始: 2027-01-05 等 vljrYDeHfM`. Met when the day has come and
none of those tasks is open; decided at read time. Until then no reminder names
the task and the board greys it. An unreadable value is refused. Not built, on purpose:
priorities, chains, auto-start.

**Links.** Name another row's id in the text; the store derives `links`. No parent or
child mark. A conflict goes on the newest row, `todo`, naming the others.

**`task_get`** lists open tasks (20 by default), `active` first, those under the
session's root before the rest. Tasks are the person's, not a project's: every
session can list all of them; an app's session sees only its own. What a session is
*told* is less: § which task is brought up.

**Reminders** (every sentence is in `ops/reminders.rs`; a hook prints what the answer carries).
- Session start, also after a compaction: the open tasks at hand, ≤ 2,000
  characters, and the count of the others. A task untouched for two days is marked,
  a `waiting` one never.
- A turn's recall: an open row says it is not settled, and in a project one line
  names the next todo that can start, no count (Hanli 2026-12-17: 「不用提醒数量,
  只提醒第一条todo的任务」), this folder's first, then the oldest decided
  (「先定的应该先做」).
- **Stop reminder**: when a session ends its turn holding `active` tasks, it is told
  once per task to close them or set them back. In Claude Code, Codex and
  Antigravity, one holding none hears the next todo. In Linggen only an `agent_run`
  session is told, and only of what it holds.
- An end-of-turn check by a model found what the reminders miss (a question the agent
  itself asks last) but costs a call every turn: not built.

**Commits.** A trailer `Task: <id>` adds a dated line to the task and turns a `todo`
`active`; `Task: <id> close` closes it. The store decides (`task_commit`); the same
commit counts once. Sent by the hooks of Claude Code, Codex, Cursor and Antigravity and by Linggen's
own Bash. They read the last commit of the session's cwd, so
`git -C <dir> commit` from elsewhere moves nothing.

**Instruction files.** The task rules are one text, `RULES_BLOCK`, kept as one marked
block in the person's global agent rules (`~/.claude/CLAUDE.md`,
`~/.codex/AGENTS.md`), refreshed at session start; Antigravity's is the
plugin's own rules file, and Linggen's prompt carries the text. Removed by
`/linggen:config --remove-rules` or `antigravity.sh remove`. A `ling uninstall` that
does it is not built.

**Manager brief** (Hanli 2026-12-16: 「就叫taskwall」 · 「先简单点, 认为只有一个session是经理」).
`/linggen:taskwall` makes a session the wall's manager. Its words are the brief, one
per account, at most 2,000 characters, edited at the top of the wall; blank = the
default, in the language Linggen writes in for the person (Chinese, else English).
Read with `task_get` `brief: true`: by the command in Claude Code and Antigravity, by
the linggen skill in Codex and Linggen's own chat. Nothing stops two managers.

**Board.** The memory page has two views, Memory (Rows, Days, Settings) and Task wall.
- Five lanes: Waiting for you, To do, In progress, To check · long-term, Done (the
  last seven days). Search by words or id; a folder filter.
- A card shows the title, next step or what it waits for, last line, scope, links (tasks
  first, other rows folded) and, when `active`, who holds it and for how long: over
  a day is marked as maybe nobody's.
- One ⋯ menu and long-press, no drag. Back to do asks for the reason line. A card to
  check offers close, rewrite, and letting Ling handle it (a solve run).
- The phone of the Mac's own account keeps a copy (`phone-memory-spec.md` § The task wall).

## Decided 2026-12-23: note much, keep it as facts

Hanli: 「跟用户生活相关的, 尽量都记下来, 不一定要大事」 · 「工作中, 写代码说的话,
如果代码里能读到可以不记或者记录到任务墙」 · 「安全的做法是多记, 但不记成流水账,
工作log. 最好是加工整理后的事实」

**Two steps, because the two mistakes differ.** A thing not noted is lost; a thing
noted badly can be put right the same night. So by day she notes freely, and at
night the dream turns notes into facts. The night step on a phone with no Mac is not built.

### By day: what is noted

One question decides, remark by remark, never by the kind of session:
**where else could this be read a year from now?** In code, git, a document or an
app: no note. Something to be done: the task wall. Life, the reasons
behind code, how they like to work, and work that is not code (clients, patients,
pupils; a promise is a task too): a note.

The words are one constant, `NOTE_RULE` (`crates/linggen-memory/src/ops/reminders.rs`):

> Ask of each remark, half a sentence inside a work request too: where else
> could this be read in a year? Nowhere → note it, small things and unsure
> ones too: what they did, missed, plan, buy, like or not, the people around
> them, what was agreed with a client or pupil; a thing or trip they have you
> look up is one they want: note it too. With day, names, amounts (type=fact,
> from=user, global:true, no status: a task is a row of its own). In code,
> git, a document or an app → no note. Why it was decided, what failed and how
> they like to work stand in no code: note them. Asked not to bring a thing up
> → note it with tier=core: "Do not bring up X unless they do". A life event
> (a move, job, birth, marriage, illness) lasts too: its own row, with date,
> places and reason.

Every turn's reminder says it. `agents/ling.md`, `agents/memory.md` and the plugin's
runbooks carry it word for word, held by `repo_check::the_note_rule_is_one_text`;
its last sentence is a constant of its own, held the same way. The phone says it too.

What a person asks not to have brought up is a core row and nothing else: no list,
no gate, no sentence patterns (decided 2026-12-24). Core stands in every prompt;
undo is deleting the row.

### By night: notes become facts

- The dream gathers notes **by subject** and brings that subject's one row up to
  date: "Vacuum cleaner: looked 23 Nov, chose between two, bought the lighter one
  28 Nov, pleased with it." Not four rows, not "the user asked about…".
- **Every life note ends in some fact, or is named as dropped, with why.** A page
  with one owed is refused; at the third ask it closes and the record says no
  reason was given, so one day never holds up the later ones.
- The notes stay under the fact (`superseded_by` on a live row) for their year: a bad
  fact can be made again, and a particular it left out is still found. Recalled
  unasked, the two are one row, the fact; her own search shows both.
- The fact is the agent's, so a later night can write it anew. A row in the person's
  own words is never replaced this way. A fact naming a note that does not exist
  is refused: a local model once invented one.
- Under 600 characters: older particulars are shortened first, dates last. A
  subject that ended stays as what is true now, with when.
- What repeats is one sentence with its count ("three classes missed this autumn"),
  never a judgement. Work progress is never made into a fact here.
- The person deletes a fact on the page: its notes go too. An agent deletes one:
  the notes stay and the answer names them, to delete as well when the person asked to forget.

### It must come back

Hanli: 「问题是到时候能recall出来才对」. The rows were ranked well and the bar threw them away:
at 0.7 only 14 of 48 questions about life brought the wanted fact. So:

- **Her own search has no bar**; the bar belongs to what is shown unasked, and a fact
  about the person has a lower one (§ Read).
- **A greeting recalls nothing**: a message must hold about eight letters, a Chinese,
  Japanese or Korean character counting as two (`bars::says_enough`).
- **A fact carries what it is for** (Hanli: 「能否加一个keyword, 也就是记录recall的目标」),
  embedded apart from its text. `keywords`: six to ten short words in the person's
  languages and English. `uses`: ticked from one general list (Hanli:
  「用途清单给长点」), never left to the model to think of: asked freely it wrote
  ten words for a move and not "tax"; given the list, it ticked taxes. The list is
  `memory/uses.json`: an id that never changes, its words, and what belongs there.
  Adding a use is adding a row; the dream ticks old facts again.
- **She searches when the subject could touch their life** and nothing came: a tax
  question, a present, a trip.
- A fact is written to be found: the plain name of the thing and its kind, the people,
  the place, the date. The recalled line shows when it happened, if not the day it was written.
- On the phone: `phone-memory-spec.md` § Recall.

### Limits

- Illness, faith, politics, love, money trouble: only what they said of
  themselves, as said; never concluded from a search or a purchase.
- Others appear only as the person told it. Secrets never. "Don't keep that", or
  "forget it": at once, note and fact, and not said again.
- Used to help, when the subject comes up; after a forgotten class one offer to
  remind, never "you forgot again".
- The person can correct or remove a fact and a note; on the phone also by telling her
  (`phone-memory-spec.md` § Settings → Memory).

### Done means

On the made-up month, both languages, on the models people really have: at least 9 in 10 of the
things of life found by a question ten months later, right in day and particulars;
at most 1 in 20 kept of what code or an app already holds; at least three notes to a
fact; no fact says what was not said. Run it on each new model, and on every change
of the bar, the embedding model or the writing.

Measured (2026-12-24, one local model, `qwen4:35b-a3b-nvfp4`; open part and held part):
life noted 33 of 34 and 25 of 27; code or app content kept 0 of 42; answered right 20 of 21
and 16 of 17. Recall alone, with her searches: 46 of 48 questions, and 26 of 30 it had
never seen on a large store. **Missed:** 2 of 28 facts carry a small slip; the held part has
2.7 notes to a fact.

## Decided 2026-12-23: which task is brought up, for anybody

Hanli: 「任务区分项目是因为我们的任务都是编码任务, 你设计得要通用一些,
linggen的任务墙用户大部分不是编码任务」.

Most tasks are a person's: the dentist on Wednesday, a present for their mother.
They have no folder. So the question is never "which project" but "is now a good moment".

- **In Ling's own talk** (the day's session, and any chat in no project;
  `engine/own_talk.rs`) she can read every task and brings one up at three moments
  only: the talk touches it; its day is near; the person asks. "I am so tired
  today" is answered as that, with no errand beside it.
- **Its day is near**: today, tomorrow, or past and still open. Once a day, at the
  day's first turn a person speaks in, at most five and a count. A reminder counts as told
  only once her reply is out.
- **At work in a folder** (Claude Code, Codex, a Linggen session on a project) a session
  is told of tasks filed at its root, below it, or at a folder that holds it, and gets
  the count of the others (`ops/tasks.rs` `at_hand`).
- **The day** is one line `日子: 2026-12-30`. `开始` says not before; `日子` says when it
  is. `task_get` carries it as `day`; the wall does not show it yet.
- **The folder is said, never guessed.** A task written without `scope` has none, and the
  answer says so in one line, naming the folder to set if the work is in it. A task that
  replaces others keeps their folder.
- Not doing: a project name, a category, a priority, anything the person must keep in order.

## Open / next

- Multi-primary sync, for when no machine can be primary.

## Where the detail lives

Tier lock, recall, scope, index, tasks: `crates/linggen-memory/src/` · tools and
doors: `doc/mcp-spec.md`, `src/server/mcp/` · hooks and runbooks: `plugins/linggen/` ·
dream, scan, solve: `missions/`, `agents/memory.md` · layout: `storage-spec.md` ·
the phone: `phone-memory-spec.md` · caller rules: `permission-spec.md`.
