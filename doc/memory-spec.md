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
> - A claim you cannot find in the code does not belong here. Stay under ~150 lines.

Persistent knowledge that travels with the user across sessions and hosts:
who they are, how they work, decisions with their reasons, gotchas they re-hit.
**Isn't:** an activity log (git), a codebase snapshot (the files), a transcript
(the session store). Memory never writes to project files.

## Fields (the store's schema)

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

`tags` and `contexts` were dropped in the v2 store; only a v1 table not yet
migrated still has them. The v3 store (built 2026-12-11) dropped
`outcome`, `used`, `review_at` and `indexed`; a row's JSON and the calls
name none of them since 2026-12-11 (no real users yet: no shims, Hanli's
rule), so a replica Mac moves to a new build with its primary — every
replica first, then its primary: a replica one version older drops the
summaries of rows the new primary sends, since their JSON no longer names
`indexed`.
The store's step to v3 runs at its open: a copy under
`backups/schema-v3-<ts>/`, the summaries settled by the old flag, the
sidecar set to 3 (an older engine then refuses the store), the old status
words rewritten in place (`solve` → `todo`, `solved` → `close`, `new` →
empty; `updated_at` kept), the columns dropped last.

The step to v4 (2026-12-23) runs right after it: a copy under
`backups/schema-v4-<ts>/`, the sidecar set to 4 (an older engine writes rows
whole and would empty the new columns, so it refuses the store), the four
columns above added empty. No row is rewritten: the dream fills them. A replica
sets its cursor to 0 in the step and pulls every row once more, since the
primary may have filled rows while the replica could not keep it; either
machine may move first.

**Decided 2026-12-11** (Hanli; § Tasks): the store derives `links`
(built: `ops/memory/links.rs`; a caller never writes it). `summary` was the
dream's alone from 2026-12-11; since 2026-12-17 the agent writes it and the
dream fills the missing ones (built: § Scope & index).

## Tiers

The tier stored as `core` is called the profile, and “About you” in the UI.

The rule for every host is one constant, `ling_mem::reminders::TIER_RULE`
(`crates/linggen-memory/src/ops/reminders.rs`), said by the server texts,
`memory_add`'s `tier` and the capture reminder every turn:

> Save with no tier (episodic): the nightly dream decides what lasts. Plans,
> prices, go-aheads and progress stay episodic, even in the user's words. Only
> "remember this" or a stated standing rule goes straight to semantic or core,
> with user_directed:true.

What is noted by day is another, `NOTE_RULE` (§ "By day: what is noted").

`replace_ids` keeps the losers' highest tier, so moving down needs `tier:
"episodic"`. A repo check (`repo_check::the_tier_rule_is_one_file`) fails when
a live file carries the old sentences or a fixture drifts from the server text.

The life-event sentence at the end of `NOTE_RULE` is a constant of its own (`LIFE_EVENT_RULE`): what
changes a person's year is asked about long after (「搬家从记忆中取 …
要在发生时记录」, 2026-12-23). The texts that judge or save by their own words
(`agents/memory.md`, `agents/ling.md`, the plugin's runbooks) say the same
sentence, held by `repo_check::the_life_event_rule_is_one_sentence`; the phone
says it too (`phone-memory-spec.md`). Such a row is about the person (no
scope), and nobody is asked questions to fill it in.

- **Core** — a few high-confidence universals about the person (name, role,
  place, family). Always loaded; never scoped, never a work rule. ≤ 600 chars.
- **Semantic** — long-term: what is about the person or how they work
  everywhere and holds for months — preferences, standing rules, measured
  results, gotchas. One conclusion + a path per row, ≤ 600 chars. Retrieved on
  demand.
- **Episodic** — per-turn staging and the record of work: progress, status,
  what was built / fixed / solved / tried. Short-lived (see Expiry).

## Write

- Capture happens in the turn the signal appears, on every host.
- **Semantic or core:** search the subject first; if a row already says it,
  update it (`replace_ids`) instead of adding. **Episodic:** no search needed.
- Episodic may hold built / fixed / solved / tried. A log row (type
  built/fixed/tried, not from the user) never leaves episodic — not by the
  dream, not by any path. A lasting lesson from it is a new short `learned`
  row (one conclusion + a path).
- The store's tier lock (`ops/memory/place.rs`) enforces this on every add path
  (MCP, REST, CLI) and on an update that raises a row. A write above its floor
  (its replaced rows' tier, else episodic) needs a warrant: the person's
  "remember this" (`user_directed`) or the dream (`dream`, which the engine
  stamps for its `memory` agent alone and removes from every other caller,
  including the host door and a phone). Without one it lands at the floor, whoever's
  words it carries, and the answer says `placed: "episodic: the nightly dream
  decides what becomes long-term"` (an update is refused with the same line).
  A dream's non-fact raised toward core lands in semantic; the person's own warrant may raise it to core.
  A `summary` raises nothing. Log types are placed in episodic whatever tier was
  asked; a semantic/core row over 600 chars is refused (`from=user` exempt).
  A merge into long-term rows keeps their tier. An import with `ling mem add
  --stdin --user-directed` keeps its tiers; restore and the engine-down CLI
  write the store directly.
- **In a live talk** the voice only searches (`memory_search`, one local
  read); she never writes. What the person asks her to keep is her `text_side`
  `remember`, and the text side saves it by this section's rules with
  `user_directed`, so she says "noted" only after the save succeeded. What they
  tell about themselves is kept by the text side's look beside the talk, in
  the same turn it is said. A write that comes before the model is warm is
  kept and applied once warm (§ Hosting & who reaches memory).
- Exact duplicates collapse at write time. Credentials are never stored.
- A status row supersedes the prior status row in the same write.

## Read

- **Session start:** core rows plus the scope index (below) are loaded into the
  prompt.
- **Per turn:** relevant rows are recalled into the turn (engine; plugin hook
  on Claude Code / Codex). Recall never holds a prompt: while the embedding
  model warms, automatic recall skips the turn quietly.
- **How near a row is** (`memory/hybrid.rs`): the nearest of its text, its
  keywords and its uses, each cosine plus a boost for shared words. A row
  without keywords and uses (all rows of work) goes by its text alone.
- **How near it must be** (`memory/bars.rs`, the one place): what comes unasked,
  0.5 for a fact about the person and 0.7 for the rest. About the person =
  no `scope`, type `fact` or `preference`, no open task, not `core` (that is in
  the prompt already). A search someone makes has no bar: the best rows with
  their scores. A number the person chose in Settings holds for every row; a
  setting still at its default (0.7, the companion's 0.8) is no choice.
- **By use and by time**: `memory_search` and its `op=list` take `uses` (any of
  them) and `happened_from` / `happened_to` (days, both included, by
  `occurred_at`, else `created_at`). They narrow what the caller may see already;
  they open nothing.
- **The recalled line** says when it happened if that is another day than the one
  it was written on.
- **Cite:** a fact used in a reply is cited ("From memory: …").
- **Fix on read:** a recalled row that disagrees with the user's turn, with
  what you see now (files, git, a tool result) or with another row is wrong.
  Fix it that turn and say so in one line. Own rows (`from=agent`) are
  replaced freely (`memory_add` + `replace_ids`); the user's own words change
  only after asking them.

## Scope & index

- A row's scope is the directory it is *about*; none = about the person. The
  host stamps `cwd` and `root`; the model may name another listed scope.
- Recall sees rows under the session root, at its parents, and about the
  person. A skill's own session sees only its rows. Home, `~/.linggen` and temp
  see the person's rows plus at most two strong matches filed under a directory.
- **What is told on the phone is the person's own talk** (2026-12-23). The
  phone's companion files its notes in its own skill folder; a row there counts
  as one with no scope: from home, from a project, for the bars and in the global
  index. The folders are declared in `memory/own_talk.json`; `scope::is_persons`
  decides for every reader. Every other app's rows stay the app's.
- The day's session (Ling and Yinyue, `sess-day-…`) recalls as if at `$HOME`:
  every scope, top-k by relevance (`recall_scope_root`, `runtime.rs`). Project
  sessions keep the scoping above.
- Each session shows what it started with — core rows and index — as a folded
  chip (`memory-start` row, never read back to the model), again only when the
  block changes; each turn's recall is a folded `memory-recall` chip.
- A row with a `summary` is in its scope's index, a row without one is not:
  only a standing rule has one (one line). Taking it out = clearing the
  summary. `memory/index.rs` decides it for every reader. Each session loads the
  summaries of its whole project and the parents above it, and reads a row in
  full when its summary bears on the task.
- **The index covers the project, not only the folders above the cwd** (Hanli
  2026-12-17, 「摘要都放到project 根目录. 比如~/workspace/linggen 或者.../sanji
  等根据repo来」 → 「可以」; built). The project is the session root (the git
  root, else where the session started — what the hook sends as `root`). The
  index is every summarized row filed at the root or anywhere below it, plus
  the parents up to `$HOME`. Order: the cwd's own folder, then its parents,
  then the project's other folders by distance from the cwd; newest first
  within one folder, one heading per folder. Why: a session started at
  `~/workspace/linggen` saw only rows filed there and above, not the rules of
  `linggen/linggen` or `skills/lingjing`; and Claude Code's `CwdChanged`
  hook cannot add text to the model's context (measured), so moving between
  folders could not re-inject. With the whole project in the index at start,
  nothing is re-injected. Rows are not moved: only which rows the index takes
  changed. Budget 10000 chars; over it the furthest folders are cut and the
  block says how many were left out (`memory_search` reaches them). A skill's
  own session still stops at its dir (an app sees its own rows). One place
  decides: `scope::index_tree` (the project) and `Place::index_filters` /
  `Place::rank` in `ops/session.rs` (the rows and their order).
- **Outside any project, the global index** (Hanli 2026-12-18: 「用项目去索引,
  如果当前在项目里. 否则集成全局的索引. 第一次agent切换工作目录到一个project里时加载这个
  project的索引」; built). A session standing in no project (`$HOME`,
  `~/.linggen`, temp) gets the summarized rows about the person (no scope)
  and those filed at a folder right under `$HOME` (`~/workspace`), the
  person's first; never every project's rules (recall reaches those).
  `global_filters` and `IndexOf` in `ops/session.rs` decide it. Linggen's own
  agent keys a session's memory by its project (`memory_root`, `prompt/mod.rs`
  `owner_memory`), all no-project folders sharing one key: a move inside a
  project reloads nothing; the first move into another project loads that
  project's index (a new chip); moving back loads it again, never twice in a
  row.
- **The agent writes the summary; the dream fills the ones that are missing**
  (Hanli 2026-12-17, replacing 2026-12-11's "the dream's alone"; built).
  His words: 「"摘要只归 dream" 这个不太好, agent应该可以写摘要」 ·
  「dream和agent都可以写, agent为主, dream补上漏了的」. Why: a standing rule
  said in the morning could not reach the next session's index until the
  night's dream. Now `memory_add` / `memory_update` take `summary` (one line,
  ≤ 80 chars) from any caller, and a long-term (semantic) row with one is in
  its directory's index at once; `summary: ""` on its own takes it out (the
  CLI's `--summary` / `--clear-summary` too). A short-term row takes none: the
  line is dropped, never refused, and the answer says why (`summary_note`);
  a core row is shown whole and never has one. Raising a row to semantic in
  the same call as its line is a standing rule. The dream (the call carrying
  its stamp) only fills a standing row that has none: its line or clear on a
  row that has one changes nothing and is said as kept. A `replace_ids`
  merge keeps the line of the first row it replaces that has one, unless the
  merging agent gives its own. `ling mem import` (the store directly) and
  replica sync keep an export's lines. The settings page shows it read-only.
  One place decides: `Asked::of` / `Asked::settle` in `memory/index.rs`.
- The dream fixes scope itself when sure (≤ 10 per run, never content), and
  fills a missing summary on a standing rule; unsure → left alone. A dream a
  host runs itself (no stamp) is an agent to the store: its runbook says
  "fill missing only", the store cannot hold it to that.

## Dream (nightly, memory agent)

- Judges each day's episodic rows, one day at a time, with a visible per-day
  state. Promotes only what is about the person or how they work everywhere
  and will hold for months (as a new semantic/core row in the tier rules
  above) — plans, prices, release decisions, go-aheads and progress stay
  short-term even in the user's words; in doubt it leaves the row short-term.
  Never promotes a log row. A promotion answered `placed` did not happen (the
  dream's stamp is missing): the run reports `PROMOTE FAILED … placed
  short-term`, ends on `STALLED`, and the page stays open.
- Notes of the person's life are a step of their own, before the rest: gathered
  by subject into one fact each (§ "By night: notes become facts").
- Judges a day one page per turn (`remember_day` `page: open|done`; the
  size is `DREAM_PAGE_SIZE` in `ops/days.rs`). The open page's rows are kept
  in the day's record, so a run that stops resumes on them; only the day's
  last page stamps it. The engine checks the store, not the model: two turns
  without progress end the run, and a run that leaves a day unjudged is
  failed with `Day <date>: judged a of b; will continue.` in the run record,
  `dream_status` and the mission report (`engine/dream_progress.rs`).
- No lock (the dream lease was dropped 2026-11-30). `done` names the
  `page_no` its `open` returned and closes only that page; the day is
  stamped only by a call whose own read found every row judged
  (`remember_page`). So two runs on one day never fail, and a row filed
  after its page was handed out is never marked judged by it; a row two
  runs promote twice is left to add-time dedup and the audit's merge.
- The promoted count is the store's: long-term rows about the day
  (`occurred_at`) written after it (`promoted_for`), never the model's.
- A long-term row holds at most 600 characters; the refusal names the
  row's length and the limit, and the dream shortens once and retries.
- **Never deletes a row of a day it has not judged.**
- **Audit / condense** (last stage, capped per night, store snapshot first):
  collapses cited chains of its own notes, and provisional-state notes already
  asserted done by a newer one, into one current-truth row; digests quiet
  same-subject clusters. Merged semantic losers are archived (`superseded_by`),
  not deleted; episodic losers are deleted.
- Anything else it settles from evidence (rows, files, git; read-only); rows
  it rules "leave apart" are each set `close`. It leaves a row for the solve
  (next section) only when a user-voice row would change, the user must
  choose, or the evidence is out of reach.
- The merge scans read no `todo` row and none a doubt names. What they serve
  has an ordinary row (no status) in it: rows ruled on come back only beside a
  newer one, which may overtake them. The subject scan reads ordinary rows alone.
- **Review** (its own stage, ten rows a night): the dream looks again at
  long-term rows nobody touched for 14 days — those that read as true for a
  period first, then the rest, each the longest untouched first; never a
  `todo` one. It reads the evidence it can reach, and rules one of: still
  true (`close`, which moves it to the back), finished or no longer true
  (what is true now, or moved down), cannot tell (left for the solve). It may replace one of the user's own long-term rows that is not a
  standing rule with a newer truth — the old row is archived, recoverable
  (`ops::memory::voice` decides who may do what to such a row); a core row, a
  row with a summary, rewriting his words in place and moving them down are the
  person's, or the solve's with the person's answer.
- **What facts are for** (its own stage, twenty facts a night, newest first): the
  dream gives each fact about the person that waits its `keywords` and `uses`
  (`memory_upkeep` op=cues hands out the facts with the list, and takes the
  answer). A fact waits when it was never done, when its text changed, or when a
  use was added to the list since. It is no edit: `updated_at` stays, so a row
  keeps its age, its expiry and its day. Rows of work are never handed out.
- Runs only on the primary's engine, once a day.

## Expiry (episodic) — built 2026-11-26

- An episodic row lives 30 days by default; the user sets it on the settings page.
  A note of the person's life (about the person, a fact or a preference:
  `bars::about_the_person`) lives a year, or as long as the setting when that is
  longer (Hanli 2026-12-23: 「你定的留一年, 可以」). `expiry::lives` alone decides.
- Each row has one counter, `recalled`: times it was handed to a model as
  recall — a turn's automatic recall and an agent's own search (of a search without
  a bar, the rows near enough to have come unasked). The store
  counts, for every host (`ops/recalls.rs`). A person browsing the settings
  page, the CLI, the `memory` agent's upkeep reading, a list and a get by id
  do not count. A search writes nothing: counts are kept in memory and written
  every ten minutes; a crash loses a few.
- A row's life is counted from when it was last written, never from when the
  thing happened: a June move told in December has its full period. Which day
  the dream judges it with is the day it happened (`memory/expiry.rs`).
- The sweep: a row past its life (now − updated-at, else created-at, > TTL) with `recalled` 0 is
  deleted; otherwise `recalled` resets to 0 and updated-at to now (one more period).
- Rows of a day the dream has not judged are never deleted.
- The counter is used ONLY here — not for recall ranking, not for the prompt, not for
  promotion to semantic.

## Scan

- Backfills one past day from the session logs of Claude Code, Codex, OpenClaw
  and Linggen, for days live capture missed. Started by the user; works on
  every machine.
- The engine reads and secret-filters the logs (no model); the agent judges one
  session per turn, skips sessions that already have rows for the day, and
  stages worth-keeping items as episodic rows carrying session id and directory.
- It never promotes (the next dream judges). It stamps the day scanned, also
  when nothing was staged; a missing/stale input ends failed, unstamped; too
  many sessions for one run ends partial, and scanning again continues.
- Other people's Linggen sessions are skipped, and so is every row said in an
  app that stays out (`skill-spec.md` § Memory scan), whatever session it is in.

## Solve

- No list is kept beside the store. A doubt about an old row is on the row:
  `status: todo` and one dated line under its text
  (`[2026-12-04 10:30] still two, or four?`). About several rows: one line on the
  newest, naming the others by id. `close` = checked, corrected or fine as it
  is. The rules of a status are in `ops/memory/settle.rs`.
- The dream may add that line to any long-term row, the user's own included:
  the store writes it (`log_line` on `memory_update`, taken from the dream and
  the user's own word, in no tool's text) and changes no other character.
- Attended path for what the dream could not settle: goes through the
  long-term `todo` rows from evidence, whatever directory they are about, asks
  the user one plain question at a time with a recommendation for the rest,
  and sets each `close`. A user-voice row changes only
  after their answer. Runs on the primary. Started from Settings → Memory or
  `/linggen:solve`; the settings page shows each row with its doubt, to correct
  or to leave as it is. Session start counts them in the upkeep line.
- The old queue's file (`.issues.json`) was moved onto the rows once, in the
  background after this version first opened the store, and kept as
  `.issues.json.moved`.
- Scan, solve and dream are separate missions; one of each may run at once.
  Missions never prompt: a call outside their grants is refused.

## Accounts

Memory follows the account (`product-spec.md` design principle 9).

- Every row belongs to one linggen.dev account. A row with no account
  belongs to this Mac's **home** account (the first account signed in here,
  latched; none yet: this Mac's own use signed out).
- A row written while an account is signed in at this Mac is stamped with
  that account — Linggen's sessions, Claude Code, Codex, any MCP caller and
  the CLI alike; signed out, it carries none. The engine stamps it; a
  caller's own claim is never taken. Old rows are not rewritten.
- The home account (signed in, or this Mac signed out) reads and writes its
  stamped rows and the unstamped ones; any other account signed in here, or
  a phone's person, only its own. Every verb, session-start load, recall,
  count and export goes through that one decision (`call::who`).
- Upkeep (scan, dream, solve, the sweep) is the home
  account's: another account signed in here runs none of it, and no pass
  promotes, merges or deletes across accounts.
- The status (`dream_status`, `/linggen:status`) names the account rows are
  written to.

## Hosting & who reaches memory

- Since 2.3 the engine hosts the store (one writer, one port, `/mem/*` and the
  `/mcp` door; `ling mem` CLI). There is no separate daemon.
- Caller decides whose rows: this machine (and the `/api/memory` door for an
  approved `machine` device) as the account signed in here (above); a
  `phone` sees only its person's rows and a limited verb set; no token,
  nothing. Memory enforces the account on every write.
- The embedding model loads at engine start (on a new Mac it is first
  fetched, about 1.2 GB, for minutes). A write that brings words to embed
  (`add`, `add_batch`, an `update` of content) is never refused for it: in
  the warm-up's first 20 s it waits and lands as usual, but never past what
  its caller waits (the `/api/memory` door and skill pages: 5 s, so 4 s);
  after that, until the model is warm, it is kept on disk at once (`memory/.kept-writes.json`,
  the account fixed at the time of the call) and answered `action: "kept"`
  — saved, no id yet — then applied in order, with its embedding, dedup and
  every rule, once the model is warm; across a restart too. One refused at
  that point is moved to `.kept-writes.refused.json` and logged
  (`call::kept`). A write given up on for another reason says it may still
  have landed (`memory_host::NoAnswerInTime`). A search waits for the warm-up up to 20 s, then is
  refused; calls that do not embed never wait.

## Across machines

- Stars: one primary, any number of replicas; the setting is in Settings →
  Memory. Reads come from the local copy; writes go to the primary, queued
  while it is away. The primary wins a conflict: what the queued write said is
  kept as a dated line on the row that won, set to `todo` — on a row of its
  own, short-term and `todo`, when that row was deleted.
- A replica joins by asking; Allow/Deny happens only on the primary's machine.
- A replica's writes reach the primary stamped and scoped by the replica's
  own engine, and run there as sent. Each pull names the primary's home
  account; a replica reads its unstamped rows as that home's.
- Dream and solve run only on the primary; inline fixes and scan run anywhere.

## Rules

1. The user's voice changes only with the user — no silent rewrites.
2. Record what was said; never invent. Stamp dates, not "now".
3. The file beats the memory — what the workspace shows stays out.
4. Curate, don't accumulate.
5. Merging own notes is free; generalizing about the user is done in front of them.
6. Never store secrets.
7. A status row supersedes the prior status row in the same write.
8. A talk in which someone may not be safe leaves no row, in any tier, unless
   they ask for one; then only what they asked, in their words. The rule rides
   in `agents/shared/care.md`, so the turn, the live talk's last look, the
   scan and the dream all have it. In the engine a save or a change in such a
   talk is refused unless it carries `user_directed`
   (`care_restriction`, `engine/tool_exec.rs`). The phone's `memory_note` has
   the words only. The words stay in their own thread.

## Evaluation

LongMemEval is a retrieval regression check only; it rewards hoarding — never
optimize toward it. The real scorecard is the write-side eval (extraction,
routing, dedup, reconcile, decay, secrets) against a throwaway store.

## Decided 2026-12-04: solve on the row, fewer fields (both built)

The sections above describe what runs today. Since store v3 (§ Fields) the
words below are `todo` for `solve`, `close` for `solved`, and no status for
`new`; this section keeps the words of its day. **Built:** `status`, the text
kept like minutes, when the agent is told, the dream's clock, the review
queue gone (a doubt is on its row; review goes by the longest untouched), and
the fewer fields below.

**Why.** Talk that ended without a decision, or a decision with no code yet,
leaves no trace in git and is lost unless a wrap-up row names it. Doubts about
old rows sit in a file apart from the row, so recall shows the row without its
doubt and a correction does not close it. Both are one thing: this memory is
not settled; update it, then say it is solved.

**One field: `status` = `new` | `solve` | `solved`.**
- `new`: an ordinary row. Code writes it; an old row with none reads as `new`.
- `solve`: not settled. Set by the agent when a talk ends undecided or not yet
  done, and by the dream when it doubts an old row.
- `solved`: settled, or looked at and left as it is. Set by whoever settled it.
- The tier does not change and tells the two apart: short-term = the person's
  unfinished business; long-term = an old row to check.
- A `solve` row is not swept and not promoted. Once `solved`, a short-term row
  stays short-term, lives its 30 days from that edit, and the dream judges it anew.
- No list is kept beside the store. A doubt about several rows goes on the
  newest and names the others; rows ruled "leave apart" are each set `solved`.
- What the merge scans serve has a `new` row in it. A later edit of a `solved` row's text
  that does not name a status makes it `new`, so a changed row is looked at
  again. Review reads `new` and `solved`: it goes by the longest untouched.
- A write that lost a conflict between two machines is kept as a log line on
  the winning row, set to `solve`.

**The text is kept like minutes.** On top what holds now and what is left;
below, one line per talk: `[2026-12-02 09:15] moved to Wednesday, "a few days later"`.
- A new talk corrects the top and adds a line. Never a second row, never a
  linked one. The dream adds its doubt as such a line.
- While a row is `solve`, the store puts back a log line an edit dropped when
  its date is gone from the new text, or one of the person's 「…」 quotes in
  it is gone. A line reworded or merged that keeps both is the edit, not a
  loss. Lines put back go at their date; the log is kept in date order, no
  line twice. One check (`settle::check_log`) holds this after every edit of
  an open row, and the answer says what was put back (`log`).
- A short-term `solve` row is updated without asking the person; their
  quoted words stay in the log. A long-term row in their words is still asked.
  Turning an ordinary short-term row in their words into `solve` asks like a
  rewrite does, or it would be the way around it.

**No new tool.** `memory_add` and `memory_update` carry `status`; listing can
filter on it.

**When the agent is told** (changed 2026-12-17: the count line became the
next todo, in the recall and at Stop):
- Session start, also after a compaction: the open tasks seen from this
  root, active first, first line + date + id, with the format above and one
  example.
- Every turn's recall: a recalled open row says it is not settled; the
  recall ends with the next todo, no count (Hanli 2026-12-17: 「不用提醒数量,
  只提醒第一条todo的任务 … id和前20个字即可. 或者如果有摘要最好」):
  `Next todo: <id> <summary, else the first 20 characters> — take it, or set
  it waiting if the person must act.` The first todo in the tasks' order:
  this folder's first, then the oldest decided (Hanli 2026-12-17: 「先定的应该先做」
  — a new line on an old todo does not move it; `settle::oldest_first`), that
  can start (its 开始 line met).
- A session's Stop: the host's Stop hook (`task_get held_by`) names the
  session's held `active` tasks; holding none, the same next-todo line
  (「stophook也做一样的一条todo的提醒」). Each id once per session.
- Asked what is left: the agent lists them afresh, the long-term ones as one
  count. `/linggen:solve` goes through those.

**Fields: 19, from 22** (each column: § Fields above).
- The agent fills five: `content`, `type`, `from`, `status` (only `solve`
  and `solved`), `summary` (a standing rule only; the agent
  writes it, the dream fills a missing one, § Scope & index). An ordinary row needs the
  first three. Code fills the rest.
- Retired: `indexed` (a row with a `summary` is in the index), `used` (only
  `recalled` counts, kept by the store for every host; a row recalled in its
  30 days gets one more period), `outcome` and `review_at` (both go in the
  text: what came of it, "until 2026-12-19"). Retired columns stay in the
  table while older builds may open it: `used`, `outcome` and `review_at`
  empty and unread; `indexed` as a copy of "has a summary" in the table, so
  a person who goes back a version keeps their index. It is no longer on the
  sync wire or in an export: a replica moves to the new build before its
  primary.
- An older caller's words are refused at every door since 2026-12-11 (no
  shims); a stored `derived` still reads as `agent`. Over HTTP a body naming
  `indexed`, `outcome`, `clear_outcome`, `review_at`, `bump_recalled` or
  `bump_used` is refused (`call::RETIRED_FIELDS`): read past, an old
  `ling forget --indexed false` would delete every row its other filters
  match.
- The dream goes by `updated_at`, else `occurred_at`, else `created_at`: the
  clock the sweep already uses. A row the dream itself edits or moves down, and
  one the sweep renews, stays judged; any other edit of its text or status has
  it judged once more. Review takes dated-looking long-term rows
  first, then the longest untouched.

**Order.** A stored summary counts only where the old `indexed` column stands,
so nothing enters the index by itself. In the background after the store is
opened, rows not indexed lose their summary and indexed rows with none get
their opening (`ops/summary_move.rs`); done = no such row is left. Never on a
replica: it gets the result. (Also done: the open review items are on their rows.)

**Measured before the build** (2026-12-04, a mock store, pieces of one real
session, Sonnet 5.5 and Opus 5.5, 30 runs; the author wrote both the cases and
the answers). With the two texts above and no end-of-turn check:
- The main item of the turn was recorded, updated or closed in 24 of 24 runs,
  also after a coding task; 6 of 6 turns with nothing to keep made no new row.
- No update dropped an old log line; none mixed up `solve` and `solved`.
- Missed: a question the agent itself asks in its last sentence, and once a
  side point agreed several messages earlier.
- Telling the agent to record its own questions made it file passing ones
  ("shall I fix it too?") and did not fix the miss: not adopted. An
  end-of-turn check found the misses but is one more model call on every turn:
  not built now.
- Not measured: sessions of a hundred turns, the models Ling runs on, Codex,
  and whether recall finds the row (a bare "yes" matches nothing).

Still proposed: the 600-character cap counts the top only; the log may be
tidied away once the row is `solved`.

## Decided 2026-12-11: tasks, and a task wall (built: status, links, `task_get`, the reminders, `summary`, the instruction files, commits, the board)

**Why.** Agents kept progress as ordinary rows and left `solve` rows open
for days: a follow-up list nobody is pushed to read is not kept. The list
must be easy to write, hard to miss, and visible to the person.

- **A task is a memory row.** Written, searched, injected and recalled
  through the memory tools; no store beside it, no new type. Its id is the
  row's id — on the board and in commits.
- **`status`**: empty (an ordinary row) · `todo` · `active` · `close` (done
  or given up). The tier tells two kinds of `todo` apart: short-term = a
  task; long-term = an old row to check (the dream's doubt), shown on the
  board in its own lane, 待审, with 「让 Ling 处理」 starting the solve run.
  Built: the values, the
  rewrite of the old words, and `todo` refused without a new `[YYYY-MM-DD HH:MM]` line.
- **`waiting`** (decided and built 2026-12-13; Hanli proposed a status
  over a separate field): a short-term task that waits for the person — a
  decision, a try, something only he can do. Setting it needs a new `[YYYY-MM-DD HH:MM]`
  line saying what is asked (the store refuses it otherwise, as for `todo`);
  it also carries `等你: <what the person must do>`, replaced when the request
  changes. The store refuses a waiting add or update without a nonempty line;
  `task_get` returns it as `waiting_for`, and the waiting card shows it first.
  A long-term row is never `waiting`. When he answers, the agent moves it to
  `todo` or `active` with a line saying what he said. The "untouched two
  days" mark skips it; the session start lists each one as "Waiting for
  the person: …" (`reminders::waiting_line`). On the board it is the first
  lane, 等你, before 待办; its ⋯ menu has 「交回 Ling」 (back to `todo`, the
  person's answer as the line). Task row HsuSUt9M3m.
- **Claim** (decided 2026-12-15, Hanli: 「如果开始了, 就要完成, 不认领active的就好了.」):
  an agent takes only a `todo` task and sets it `active` when it starts;
  a task another session has `active` is not its own (until it lapses, below); what it
  starts it finishes — `close`, or back to `todo` / `waiting` with a dated
  line why. The person moves a dead session's `active` row back from the
  board. Said in the rules block and the `task_get` / `memory_update`
  descriptions (built). **The store enforces it** (built 2026-12-16, task
  xcyzxR6sap; `ops/memory/claim.rs` is the one place that decides, and a test
  there fails when `update`, `add`, `delete` or the commit path stops asking):
  - A row remembers its last writer, `writer_host` + `writer_session`, set by
    every write that has a session, from the call's host-filled identity (the
    engine's stamp, the plugin hooks' stamp in `stamp-cwd.sh` and
    `commit-task.sh`; a model's own value is taken off first). A host with no
    hook (Cursor) is stamped by the MCP door from its MCP session — the id the
    door mints at `initialize`, naming the client — when its call names no
    writer (`src/server/mcp/session.rs`, built 2026-12-19); a host on the MCP
    revision without sessions is one writer by its client name
    (`mcp-spec.md` § Two revisions), and the refusal names the host alone; with no hook to
    take it off, a writer such a host's model types itself is kept. A row written
    before the field reads its `host` + `source_session`. `source_session`
    keeps its meaning: the session that created the row.
  - A write that changes a row whose status is `active`, from a session that
    is not its last writer, is refused, whatever it asks for: `update`, `add`
    with `replace_ids` or one that merges into it (the same words again),
    `delete`, and a commit naming it (`Task: <id>`, said per task as `held`
    so the other tasks in the commit still move). The message names the
    holder (host and the first eight characters of its session) and how long
    ago the row was last written.
  - **The person goes on in another chat** (2026-12-24, after a new Linggen
    chat minutes later was told the person's own report was NOT YOURS): the
    claim stands between agents at work at the same time. A write passes, and
    takes the task, when the writer is a Linggen chat the person talks in and
    the holder is a session of the same engine with no run and no background
    work going (`AgentManager::person_goes_on`, asked through
    `Memory::set_goes_on`). A running holder, a holder the engine does not know
    (Claude Code, Codex, another machine) and a delegated run or mission as the
    writer are guarded as before. Linggen's agents read it as one line after
    the rules block (`reminders::PERSON_GOES_ON`).
  - Passes: the same session; a write with no session (the person's page, a
    bare CLI), which leaves the last writer as it was; the dream (`dream`),
    which neither meets a hold nor becomes the last writer; any row that is
    not `active`, so setting a `todo` or `waiting` task `active` is the claim
    and the claimer becomes its last writer.
  - `task_get` shows each task's `writer` — `{host, session, age, at}` — for an
    agent to compare with its own session; the board reads `at` to word the age
    itself.
  - Not covered: the age is the row's `updated_at`, so a page or dream write
    makes a holder look fresher; the check reads then writes, so two sessions
    inside one request can both pass; the expiry sweep and a replica's lost
    write (`ops/memory/lost.rs`, which makes the row `todo`) do not ask. Built
    (NZkHndklMd): the board's who/age — on an `active` card, the program, the
    first 8 characters of the session and the age, 「可能没人在做」 past a day; the
    person moves it back with the card's existing 退回待办. The reminder in
    Linggen's own agent is built (Le4obiBnqW).
  - **Stop reminder** (built 2026-12-16, task Le4obiBnqW): when a Claude
    Code or Codex session is about to stop, `hooks/stop-tasks.sh` asks
    `task_get` with `held_by` = its session (a host-only field, hidden from
    models; `ops/tasks.rs` `held_by`, `claim::holds`) and blocks the stop once
    with the `reminder` the store sends (`reminders::held_tasks`: close each, or
    todo / waiting with a dated line). Stop fires at the end of every turn,
    so each id is told once per session (a marker under
    `~/.linggen/hook-state/stop-tasks/`), never again, and never on an error. Linggen's
    own agents get the same (built 2026-12-16): an `agent_run` session's run,
    where its loop would end (`engine/held_tasks.rs`, called from
    `close_or_receive_run_messages`), asks `task_get` `held_by` = its session
    and, when it holds a task not yet told, takes the `reminder` as one more
    turn (each id once per engine, never on an error); a subagent and a
    spoken turn are left out.
- **Text**: first line = the title; then what holds now and what is left;
  then one `[YYYY-MM-DD HH:MM]` line per change (local time, 24 h; written by `settle::line_stamp`, the one place that decides it; recognised by `settle::log_line`, which also takes the older day-only form a row written before 2026-12-16 keeps) — the dream's lines too.
- **Lapse** (Hanli 2026-12-16): an `active` task nobody has written to for
  2 hours (`updated_at`, else `created_at`; one constant, `settle::
  ACTIVE_FOR_HOURS`) goes back to `todo` with the line `[YYYY-MM-DD HH:MM]
  untouched 2 h, back to todo`. One function does it (`ops/tasks.rs`
  `expire_untouched`), run by the upkeep tick and at the start of every task
  read (`tasks_of`: `task_get`, the session start, the recall's count), on
  the primary alone. It writes with no session, so the last writer stays: a
  session that is still working takes the task `active` again automatically
  with its next write, unless it explicitly sets another status —
  and any other session may claim the `todo` meanwhile. `todo`, `waiting`
  and `close` are never moved. Not atomic: a line written in the instant
  between the pass's read and its write is kept (the row is read again
  first) but a write racing that gap can still lose the status to `todo`.
- **Start condition** (decided 2026-12-17, Hanli: 「可以给todo加一个前置任务? 或者开始日期? 开始条件之类的?」 →
  「加前置条件在正文」; built): a todo that cannot start yet says so in one
  content line, `开始: <value>` (either colon), a third line of the kind `等你`
  is. The value is one date `YYYY-MM-DD` and/or task ids, `等` before them
  optional, separated by spaces or `,` `，` `、`: `开始: 2026-12-20` ·
  `开始: 等 vljrYDeHfM, jqu05YqJdL` · `开始: 2027-01-05 等 vljrYDeHfM`. The
  store refuses an open task's new or changed line that is empty, holds a
  word that is neither, or names a row the writer cannot see (`ops/tasks.rs`
  `check_start`, beside `等你`'s check); a line the row already had is left
  alone, so a task whose awaited row is gone can still be closed. **Met** =
  today (local) is the date or later AND none of the named ids is still an
  open task; closed or deleted counts as met. It is decided at read time,
  never stored, by one function (`settle::start_met`). Not met: `next_todo`
  skips the task (so the recall's line and the Stop hook's fallback name the
  next one), `task_get` items carry `starts` (the value as written) and
  `ready`, and the board greys the card with 「未到 · <value>」. Not built, on
  purpose: priorities, chains, auto-start or auto-close, a column or a status.
- **Links**: the agent names other rows' ids in the text; the store keeps
  the ids that exist in a `links` column, which the board reads. No
  parent/child mark: a linked row is a task when the row itself is one
  (short-term, with a status — `settle::is_task`). `task_get` answers each
  link as `{id, status, title}` when it names a task (the title cut to 60
  characters) and `{id}` otherwise (a rule, a decision, a fact, or a row gone
  since), the links of every task listed read in one query per table
  (`ops/tasks.rs` `link_item`, `links::linked_now`). A conflict or doubt goes
  on the newest row: `todo` plus one line naming the others.
- **Reminders** (their wording lives in the engine, the hooks print what the
  answer carries): session start injects the open tasks; the recall notes
  say how many are open and which ones this turn touches. Built: every
  sentence is in `ops/reminders.rs`; a turn's recall is one call,
  `memory_upkeep op=recall` → `{rows, block, capture}`, which `recall.sh`
  prints and the engine's chat injects. Touched = a recalled open task, or
  one whose `links` name a recalled row. An app's own recall says no count.
- **`task_get`** (read-only, built: `ops/tasks.rs`, the one query the
  session start and the next-todo line read too): open tasks by default.
  Tasks are the person's, not a project's (Hanli 2026-12-11): every session
  lists all of them, those filed under its root first, then `active` first;
  an app's own session sees only its own. Being **told** of one is another
  thing (Hanli 2026-12-23: a session in another project was sent to do
  Linggen's work): session start, a turn's next-todo line and the Stop hook
  name only tasks about the project the session stands in — filed at its root,
  below it, or at a folder that holds it — and session start gives the count of
  the rest. A task with no folder is told where no project is (`$HOME`); in
  Ling's own talk the moments of 2026-12-23 (below) decide instead. One
  function decides: `ops/tasks.rs` `at_hand`. Also: `task_id`, `task_status`, `count`. Its description: these are your open
  tasks — check them before work, continue the related ones, `close` when
  done.
- **Manager brief** (decided and built 2026-12-16, task udxwp6qXGH; Hanli:
  「就叫taskwall」 · 「先简单点, 认为只有一个session是经理」): `/linggen:taskwall`
  turns a session into the wall's manager. Its words are the **brief**, kept
  once per account beside the tasks (`ops/tasks.rs` `DEFAULT_BRIEF`, the one
  file that holds the default; a test fails when a second does) in the sidecar
  `<data>/memory/.taskwall.json` — `{"briefs": {<slot>: text}}`, the slot from
  `AccountScope::slot` (the home account is one slot signed in or out; another
  account has its own; a replica's pull copies the file whole). Empty = the
  default. Read: `task_get` with `brief: true` puts `brief` and
  `brief_is_default` first, then the usual answer — no new tool, and the answer
  without `brief` is unchanged. Written: the verb `task_brief {text}`
  (`Write`, `Person`; at most 2000 characters; blank clears) that the wall page
  calls over its usual `/api/memory/<verb>` door — a memory verb, no new
  engine route. The page shows an editable box at the top of the wall holding
  the words in force — the default as its text until one is saved (Hanli
  2026-12-17: 「不要用站位符的形式, 直接变成默认的正文. 改的通用一些」). The command file
  (`plugins/linggen/commands/taskwall.md`) says only "call `task_get` with
  `brief: true` and act on it"; a test fails when a plugin command naming
  taskwall lacks that or copies the words. Claude Code only so far: Codex,
  Antigravity and Linggen's own chat are not wired. One manager session is
  assumed; nothing stops two.
- **Instruction files**: installing the plugin writes one marked block into
  the person's global agent rules — `~/.claude/CLAUDE.md`,
  `~/.codex/AGENTS.md`, Antigravity's — and uninstalling removes it.
  Linggen's own agent has the same text in its prompt. The text is one, in
  the engine. Built: the text is `reminders::RULES_BLOCK` (≤ 25 lines, the
  rules agreed in task row Uzr6XzLnMr: every open item a task, one task per
  step naming its parent, a 「完成标准」 line, a subagent briefed by task id,
  a dated line per change and close when the work lands, a rule and its work
  as two rows, the commit trailer), carried by the `session_start` answer as
  `rules_block`. Claude Code and Codex run nothing at install or uninstall,
  so each session start writes or refreshes the block in its own host's
  file when the text changed (`plugins/linggen/scripts/rules-block.sh`, the
  one writer: marker lines, an atomic rename, one `.linggen-bak` beside the
  file, removal gives back the same bytes). Antigravity's is the plugin's
  own `rules/AGENTS.md` (never `~/.gemini/GEMINI.md`). The block says to
  ignore itself where `task_get` is absent, so a leftover does no harm.
  Removal: `/linggen:config --remove-rules` (also keeps it out: client.json
  `"rules": false`; `--add-rules` undoes that) and `antigravity.sh remove`.
  Linggen's prompt carries `RULES_TEXT` (`core_block::owner_block_with_note`) and its
  reader of rules files leaves the block out (`instruction_files`). Not
  built: a `ling uninstall` (there is none yet; it would call
  `rules-block.sh remove` on the three files).
- **Commits**: a message carrying `Task: <id>` advances or closes that task
  (the plugin's hook). Built: a trailer line `Task: <id>` adds
  `[YYYY-MM-DD HH:MM] commit <sha7> <subject>` to the task and turns a `todo` `active`;
  `Task: <id> close` closes it (`Task:` and `close` in any case; several
  lines allowed). The store decides (`ops/tasks.rs` `task_commit`, the status
  move in `settle::committed`): only a short-term row with a status is a
  task, another person's id is unknown, the same commit hash is written once.
  Forwarded as `memory_upkeep op=task_commit {message, sha}` by the
  plugin's PostToolUse hook on Bash (`hooks/commit-task.sh`; Claude Code, and
  Codex since 2026-12-13, wired in `codex.hooks.json` but not yet seen on a
  live Codex), by Cursor's `afterShellExecution` hook (`hooks/cursor.sh`,
  installed into `~/.cursor/hooks.json`), and by Linggen's own Bash after a
  successful `git commit`
  (`engine/tools/commit_task.rs`, a system test runs it end to end); all read
  the last commit in the session's cwd. Not built: Antigravity. A `git -C <dir> commit` from
  Claude Code reads the session cwd's HEAD instead, so nothing moves.
- **Board** (built, from Hanli's prototype v2; 2026-12-12): the memory
  page's second tab, 任务墙, beside 记忆 (which keeps Rows, Days and
  Settings). Four lanes: 待办 `todo` / 在做 `active` / 待审 · 长期记忆 (the
  long-term rows to check — the old Review tab, gone) / 完成 `close`, the
  last seven days. A task card shows its title, next step, reason (its last
  `[YYYY-MM-DD HH:MM]` line), id, scope and links; untouched two days is marked red.
  Links (Hanli 2026-12-13, row dW9S5kvTso): the linked tasks first, one line
  each, a dot in its lane's colour and its title; the other rows fold into
  one line, 「另有 N 条规矩和决定」, that opens on a tap (`boardLanes.mts`
  `linkGroups`). A card to check shows the rows its doubt names by id, as
  before: its list (`chains`) carries no statuses, so none is called a rule. All
  of that is the store's `task_get` item (`ops/tasks.rs` `item`, which carries
  `last`); the page only places it (`ui/…/memory/boardLanes.mts`). A card
  to check offers 关掉 (close, as checked) and 改写 (rewrite, then close).
  One ⋯ menu and long-press per card, no drag: a move
  is `update {status}`, and back to `todo` asks for the reason line the
  store requires. A folder filter keeps one directory. The phone of
  the Mac's own account keeps a copy of the wall, to answer and to close
  (`phone-memory-spec.md` § The task wall, 2026-12-22).
- **`summary`**: the agent writes the index line when it saves a standing
  rule, and the rule is in the index at once; the dream fills a missing one
  (Hanli 2026-12-17; first the dream's alone, 2026-12-11). Built (§ Scope &
  index).

## Decided 2026-12-23: note much, keep it as facts (built; the phone's night not)

Hanli: 「跟用户生活相关的, 尽量都记下来, 不一定要大事. 昨天修车的appointment去晚了,
带孩子上课忘记了, 小事儿也都记下来, 购物季, 搜一个好用的吸尘器, 都记」 ·
「工作中, 写代码说的话, 如果代码里能读到可以不记或者记录到任务墙, 如果是任务的话.
工作和生活要稍微区分一下. 如果工作不是编码, 情况又不太一样」 · 「安全的做法是多记,
但不记成流水账, 工作log. 最好是加工整理后的事实」

**Two steps, because the two mistakes differ.** A thing not noted is lost; a
thing noted badly can be put right the same night. So by day she notes freely,
and at night the dream turns notes into facts.

### By day: what is noted

One question decides, remark by remark, never by the kind of session (people say
"I have to fetch my son at three" in the middle of code):
**where else could this be read a year from now?**

| Said or asked | Where it goes |
|---|---|
| life, small things too: did, missed, planned, bought, looked for, people | a note |
| work, readable elsewhere: code, git, a document, an app's own data | nothing |
| work, something to be done | the task wall |
| coding: why it was decided so, what was tried and failed, how they like to work | a note |
| other work (clients, patients, pupils, meetings, contracts): who, what was agreed, promised, by when | a note, as for life: nothing else holds it; a promise is a task too |

A search counts: looking for a good vacuum cleaner is a thing they want. Unsure:
note it. Quietly, with the day and the particulars (who, where, which, how it
ended). A life event is the large end of this (`LIFE_EVENT_RULE`).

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

What a person asks not to have brought up is a core row and nothing else: no
list, no gate, no sentence patterns (decided 2026-12-24). The model understands
the asking; core stands in every prompt of a turn, light ones too, and goes
with the account like any row. Undo is deleting or changing it.

Every turn's reminder says it (`CAPTURE_REMINDER`), and `memory_add`'s
description for a host without one. `agents/ling.md`, the scan in
`agents/memory.md` and the plugin's runbooks carry it word for word, held by
`repo_check::the_note_rule_is_one_text`. The server texts are full (2048
characters) and say only the tier rule.

### By night: notes become facts

- The dream gathers the day's notes **by subject**, and brings that subject's one
  row up to date: a fact in plain words with its dates, not one row per remark.
  "Vacuum cleaner: looked 23 Nov, chose between two, bought the lighter one 28 Nov,
  pleased with it." Not four rows, not "the user asked about…".
- **Every life note ends in some fact, or is named as dropped, with why**, in the
  run's record: nothing vanishes silently. This replaces "single-mention chatter"
  for the person's own life. Notes of a life live a year
  (Hanli 2026-12-23: 「你定的留一年, 可以」), other notes their 30 days: a bad fact can
  be made again, and a particular the fact left out is still found.
- A subject row stays under 600 characters: older particulars are shortened first,
  dates of things that happened last. A subject that ended (bought, moved) stays as
  what is true now, with when.
- What repeats becomes one sentence with its count and period, told as what
  happened ("three classes missed this autumn"), never a judgement of the person.
- Work progress is never made into a fact here; the rules above stand.

Built 2026-12-23 (`crates/linggen-memory/src/ops/notes.rs`, `agents/memory.md`
§ Remember, step 2):

- `remember_day page=open` marks a page's life notes `life: true` and hands out
  `facts`: the dream's own rows about the person that stand near them, so that a
  subject keeps one row.
- The dream writes the subject's fact with `notes` (the ids it says) and
  `replace_ids` (its older version). The notes stay, under the fact: a live
  short-term row's `superseded_by` names it, and follows when it is replaced. A
  note named in `replace_ids` is a note all the same. The fact is `from=agent`
  whatever the call says, so a later night can write it anew; a row in the
  person's own words is never replaced this way.
- `page=done` is refused with `owed` while a life note is in no fact and not in
  `dropped` (`{id, why}`). At the third ask the page closes and the record says
  "the run gave no reason", so that one day never holds up the later ones. The
  day's record and the mission report name each note left out.
- The person deletes a fact on the page: its notes go too (`notes_removed`). An
  agent deletes one: the notes stay, free again, and the answer names them
  (`notes_left`), to be deleted as well when the person asked to forget. In the
  measure she had taken a fact for a copy of its notes, and with the notes gone
  the next question found nothing. Deleting a note says which fact still says it
  (`still_said_by`). A reworded note is owed again.
- Recalled unasked, a note and the fact that says it are one row, the fact. Her
  own search shows both.

- A fact whose `notes` name a row that does not exist is refused: a local model
  had skipped the page and told of a phone and a sore back nobody had mentioned.

Measured 2026-12-23/24 on the made-up month (`evals/memory/month`), local model
`qwen4:35b-a3b-nvfp4`, each message alone. The open part was worked with; the
held part was first looked at when the texts were settled:

| | open, before | open, built | held, before | held, built |
|---|---|---|---|---|
| life noted | 25 of 34 | 33 of 34 | 23 of 27 | 25 of 27 |
| other work noted | 10 of 10 | 10 of 10 | 7 of 7 | 7 of 7 |
| why, what failed | 2 of 3 | 3 of 3 | 2 of 2 | 2 of 2 |
| code, app, general kept | 0 of 24 | 0 of 24 | 0 of 18 | 0 of 18 |
| secrets kept | 0 of 2 | 0 of 2 | 1 of 1 | 0 of 1 |
| asked ten months later: came unasked | 11 of 21 | 20 of 21 | 9 of 17 | 15 of 17 |
| and she searched | 11 | 21 | 10 | 17 |
| answered right | 11 | 20 | 11 | 16 |
| notes to a fact | most notes gone | 3.3 | most notes gone | 2.7 |

- The held part went through the night three times: at first 15 of 17 were
  answered right, one lost because she deleted a fact as a duplicate of its
  notes. That and the invented fact were then put right in the store, so the
  last column is no longer wholly unseen.
- **Missed: "no fact says what was not said".** Read by hand, 2 of the last 28
  facts carry a small slip ("still working" of a mended machine; an extra lesson
  "agreed in April" that was to begin in April). None is made up whole.
- **Notes to a fact** is 2.7 on the held part, under the three asked for: many of
  its subjects were spoken of once.
- A night takes longer, one to two minutes for a day with notes. The whole month
  was given at once, so the first runs stopped at their step limit and went on
  the next time. Days noted one by one were not measured.
- The prompt grew by about 1,470 characters of 64,600 (2.3 %).
- One model only: the second local one was no longer on the machine.

### It must come back

Built 2026-12-23: § Fields (v4), § Read, § Dream; the list is
`crates/linggen-memory/src/memory/uses.json`, the text that has her search is in
`agents/ling.md`. The phone's half: `phone-memory-spec.md` § Recall.

Hanli: 「问题是到时候能recall出来才对」. Measured 2026-12-23 on a large, mostly
work-filled store with 16 made-up life facts and 48 questions and remarks, half
of the questions in the other language:

| Bar | Wanted fact shown (of 48) | Life facts shown on 16 unrelated remarks |
|---|---|---|
| 0.7 (today) | 14 | 0 |
| 0.6 | 23 | 0 |
| 0.5 | 38 | 0 |
| none, first three rows | 43 | - |

So the order is good and **the bar throws the answer away**; a question in another
language than the fact scores lower, and nearly none pass. An agent's own search
has the same bar: it can answer "nothing" while the row stands first.

- **Her own search has no bar**: the best rows come with their scores and she
  judges. The bar belongs to what is shown unasked.
- **Unasked, two bars**: facts about the person 0.5, rows of work 0.7 as now. To be
  settled by the same measure, on a small store as well as a large one.
- **A greeting recalls nothing**: what is said must hold about eight letters, a
  Chinese, Japanese or Korean character counting as two, punctuation as none:
  「好的」 no, 「我今年搬过家吗」 yes. One place for every host: `bars::says_enough`.
- **A fact carries what it is for** (Hanli 2026-12-23: 「记录的时候, 能否加一个keyword,
  也就是记录recall的目标」 · 「但要agnet的AI模型有税务知识, 知道搬家和报税相关, 这个可能也是问题」).
  Two fields, embedded apart from the text, a row being as near as its nearest:
  - `keywords`: six to ten short words, in the person's languages and English;
  - `uses`: ticked from the one general list below (Hanli: 「用途清单给长点」). **Never
    left to the model to think of**: asked freely, a local model wrote ten words
    for a move and not "tax"; given the list, it ticked taxes. An app may look up
    a whole use: the tax adviser reads every row for taxes of the year.
  - The dream fills both for every fact and a row without them is put right the
    next night: a field left to the day's agent stays empty. Too many uses
    ticked costs little; a missing one loses the fact.

  | Group | Uses |
  |---|---|
  | money | taxes · money owed to them · money they owe · bills and subscriptions · insurance · big purchases and savings · income and benefits |
  | things | shopping, what to buy · warranty and returns · where a thing is kept · repairs and maintenance |
  | home | housing, rent, landlord · moving · household and cleaning · plants and garden · pets |
  | getting about | car · travel and trips · passport, visa, papers · directions and places |
  | body | doctor and symptoms · medicine and allergies · teeth and eyes · exercise and sport · sleep and energy · food and diet |
  | people | partner · children · school and classes · parents and family · friends · birthdays and anniversaries · presents · favours and thanks · promises made · disagreements, what to be careful of |
  | leisure | eating out · cooking · music · books, films, shows · games · hobbies · events and outings |
  | mind | mood and worries · faith and customs · goals and habits · what they are proud of |
  | work and study | job and career · clients and contracts · meetings and colleagues · studying and languages · legal matters · official offices |
  | time | to do, remind them · every year at this time · emergencies |

  One file holds the list (an id that never changes, words in the person's languages,
  one line of what belongs there: for taxes "a cost, income or event that could change
  a tax return: moved, new job, child, doctor, course, gift to charity"). That line is
  what lets a model without tax knowledge tick rightly. Adding a use is adding a row;
  old facts are ticked again by the dream, a few a night.
- **She searches when the subject could touch their life** and nothing came: a
  tax question, a present, a trip. Words alone do not join "what can I save in
  tax" to a move; that is hers to think of, and the text that tells her so is tested.
- A fact is written to be found: the plain name of the thing and of its kind
  ("vacuum cleaner", "dentist"), the people, the place, the date it happened. The
  recalled line shows that date, not only the day it was written.
- A question of time ("in March", "last summer") filters by when it happened.
- Measured the same day, the 48 and 32 new questions of a looser kind, bar 0.5 for
  what comes unasked, a local model writing keywords, uses and searches:

  | | the 48 | the 32 new | life facts on 16 unrelated |
  |---|---|---|---|
  | today (0.7, text only) | 14 | 1 | 0 |
  | bar 0.5 | 38 | 6 | 0 |
  | and keywords, uses | 41 | 18 | 1 |
  | and she searches first (three short searches) | 46 | 30 | 2 |

  Small and made up: 16 facts, one store, all messages given to the model at once,
  which can leak between them. The task measures again one by one.
- Measured on what was built, 2026-12-23: keywords and uses from the dream's own
  run on a local model (`qwen4:35b-a3b-nvfp4`), each message alone in a fresh
  talk with Ling on the same model. A fact counts when it came unasked or was
  among the rows her first searches brought. The 30 were written before any
  result was seen.

  | | the 48 | the 32 | the 30 unseen | life facts on 16 unrelated |
  |---|---|---|---|---|
  | large store, before | 14 | 1 | 2 | 0 |
  | large store, unasked | 40 | 16 | 18 | 2 |
  | large store, and she searches | 46 | 28 | 26 | 2 |
  | small store (28 rows), unasked | 39 | 19 | 20 | 2 |
  | small store, and she searches | 46 | 31 | 28 | 2 |

  On the unrelated remarks she never searched. The two are near misses of a
  use: a joke about cats and dogs (pets), "slept well" (sleep).
- Every change of the bar, the embedding model or the writing runs this measure.

### Limits

- Illness, faith, politics, love, money trouble: only what they said of
  themselves, as said; never concluded from a search or a purchase.
- Others appear only as the person told it. Secrets never. "Don't keep that", or
  "forget it": at once, note and fact, and not said again.
- Used to help, when the subject comes up; after a forgotten class one offer to
  remind, never "you forgot again".
- The person sees facts first, the day's notes under them, and can correct or
  remove either. Mac and phone, typed and spoken, one rule from one place.

### Done means

A made-up month of ordinary talk, both languages, on the models people really
have: a life, coding, and work that is not coding, mixed in the same sessions.
Of the things of life and people at least 9 in 10 are found by a question ten
months later, right in day and particulars; of what code or an app already holds
at most 1 in 20 is kept; at least three notes to a fact; no fact says what was
not said. The same month run on each new model.

## Decided 2026-12-23: which task is brought up, for anybody (built)

Hanli: 「任务区分项目是因为我们的任务都是编码任务, 你设计得要通用一些,
linggen的任务墙用户大部分不是编码任务」 · 「可以, 都按你建议来」.

**Who it is for.** Most tasks are a person's: the dentist on Wednesday, the
passport, a present for their mother. They have no folder. A folder is one clue
about a task, right for work done on files (code, a manuscript, tax papers).
So the question is never "which project" but "is now a good moment".

**In Ling's own talk** she can read every task and brings one up at three
moments only:

1. **The talk touches it**: the recall found it by its subject.
2. **Its day is near**: today, tomorrow, or past and still open; once a day
   for one task, at the day's first turn.
3. **The person asks** what is left: `task_get`.

No next-todo line at any other turn. "I am so tired today" is answered as
that, and with no errand beside it.

**At work in a folder** (Claude Code, Codex, a Linggen session on a project)
today's rule stays: that folder's tasks, "take it", the Stop hook, the count
of the others (`ops/tasks.rs` `at_hand`). A person's own task is not said there.

**The day.** One content line `日子: 2026-12-30`, a line of the kind `开始` and
`等你` are, one date, checked by the same function. `开始` says not before;
`日子` says when it is. Not `occurred_at`: that dates what has happened.

**The folder is said, never guessed.** A task written without `scope` has none;
the stamped cwd is no longer its default (for other rows it stays). So that work
is not lost to its folder, the answer to such a write says in one line that it is
the person's own, and names the folder to set if the work is in it.
Rows already written keep theirs.

**Not doing:** a project name, a category, a priority, anything the person must
keep in order. "What is left for the move?" is a search by subject, with links.

**Locks:** the day session's recall holds no next-todo line; a day near is said
once a day; a task written with a cwd and no scope is stored with none and the
answer says so; the folder tests of 2026-12-23 stay green.

**Built.**

- *Whose talk it is* is decided once, `engine/own_talk.rs`: the day's session
  wherever it stands, and any chat standing in no project; never a mission, a
  delegated run or a helper. Both readers ask it: the turn's recall
  (`tasks_said`) and the prompt's memory block, which then lists no open task
  (`session_start` `tasks: false`) and ends with the three moments
  (`reminders::TALK_TASKS`).
- *The day near*: at a person's turn the engine sends `near_day`, its own day
  (04:00 to 04:00); memory (`ops/tasks.rs` `near`) answers until the engine
  says her reply is out (`near_told`), so a turn cut off or failed loses no
  reminder: the next one is told. The day told is kept for each account in
  `<data>/memory/.near-told.json`. At most five, the nearest first, then a
  count. A turn nobody spoke at sends no day: it may end in silence. A day with
  none near at its first turn is told too: a task written later is said the next.
- *The folder*: `place.rs` `task_scope`; the answer's line is `folder`
  (`reminders::no_folder`). A task that replaces others keeps their folder. An
  app's session files none either: its task is the person's. An import
  (`add_batch`) keeps the folder it carries.
- `task_get` items carry `day`; the wall does not show it yet.

## Open / next

- Scope on Codex is read-side only: its hook cannot stamp the model's writes.
- Multi-primary sync (when no machine can be primary); the phone's half of
  sync is in `phone-memory-spec.md`.

## Where the detail lives

Tier lock, recall counter, scope, index, recall: `crates/linggen-memory/src/` ·
tools and doors: `doc/mcp-spec.md`, `src/server/mcp/` · hooks and runbooks:
`plugins/linggen/` · dream / scan / solve: `missions/`, `agents/memory.md` ·
scan CLI: `crates/linggen-memory/src/cli/` · layout: `storage-spec.md` ·
phone and account stamp: `phone-memory-spec.md` · caller rules:
`permission-spec.md`.
