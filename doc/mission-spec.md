---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Mission System

Scheduled background agent work. **Missions are a first-class linggen subsystem**, parallel to skills — both are markdown-frontmatter artifacts the engine discovers, loads, and runs. A mission is the headless, scheduled variant: cron-triggered, no human in the loop.

A project or global config can have **multiple active missions** — like a crontab with multiple entries, each an independent task.

## Related docs

- `skill-spec.md`: skill format — missions mirror this shape.
- `agent-spec.md`: agent types, lifecycle, delegation.
- `permission-spec.md`: path-scoped modes and rule evaluation.
- `product-spec.md`: mission system overview, OS analogy.
- `storage-spec.md`: mission JSON format, filesystem layout.

## Mental model

Two sibling subsystems in the linggen engine, discovered and loaded the same way:

**Skill = capability provider.** User-invocable, can ask questions, may render UI, registers capability bindings (`provides:` + `implements:`).

**Mission = scheduled task.** Cron-triggered. Consumes tools and capabilities that skills register. Renders no UI of its own — the agent communicates through the session transcript (visible after the run via the mission's run history). Whether a mission can ask the user is up to its `allowed-tools`: a scheduled overnight mission like `dream` omits `AskUser` because there's nobody to answer; a manually-triggered or catch-up mission may list `AskUser` if its author wants it to.

A mission looks like a `SKILL.md` with a `schedule:` field. It uses built-in engine tools plus the tools of any connected MCP server (memory's, say), calling them directly. Missions do **not** delegate to skills — the `Skill` tool is never part of a mission's tool surface (see "Tools missions can use").

**Skills ship missions; the engine runs them.** A skill may carry its own missions (see "Skill missions"). Such a mission also gets its own skill's tools — never another skill's.

## File layout

Missions live under `~/.linggen/missions/` and mirror the skill directory shape:

```
~/.linggen/missions/dream/
├── mission.md         # frontmatter + agent prompt (body)
├── assets/            # optional — static files
└── runs.jsonl         # run history
```

The mission name is the directory name. One mission per directory. Run history is kept alongside the definition — delete the directory, the mission and its history are gone.

## Skill missions

An app's scheduled work belongs to its skill, not to the engine. `dream`, `memory-scan` and `memory-solve` are built in because memory ships with every install; an app's mission ships with the app.

```
~/.linggen/skills/cfo/missions/reports/
└── mission.md         # same format as any mission
```

- **Discovery** — the engine loads `missions/<name>/mission.md` from every installed skill. The id is the skill name plus the mission name (`cfo:reports`), so it never collides with a user mission or another skill's.
- **Ownership** — the skill owns the file: a skill update updates the mission. The user owns `enabled` and `schedule`: the file's values are defaults, the user's choices are stored under `~/.linggen/missions/` with the run history, and an update never undoes them.
- **Toggle** — a skill mission may ship `enabled: false`; the skill's page turns it on through the missions API (e.g. a "Tell me when…" switch).
- **Tools** — the run has its owning skill's `tools:` and `permission.paths`, plus its own `allowed-tools` and `permission`. The skill's `SKILL.md` body is not added — the mission body stays the whole runbook.
- **Removal** — uninstalling the skill removes its missions; past run sessions stay in the session store.
- Skills never generate missions from user state — the file is identical for every install.

## Frontmatter

```yaml
---
name: dream
description: >-
  Nightly memory dream. Remembers each pending day's episodic staging
  into long-term memory, then runs the forget sweep.

# Schedule
schedule: "0 3 * * *"
catchup_hours: 24                  # optional — a slot missed within this many hours runs late
enabled: true
run-if: perl scripts/check.pl      # optional — scheduled runs go only when this exits 0
agent: ling                        # optional — engine agent to run this mission (default: ling)
cwd: ~/.linggen                    # working directory for the agent
model: <optional override>

# Kickoff: one or more user-turn messages persisted into the session
# at the start of the run. Item 0 fires immediately; item 1+ drain
# one-per-assistant-final-reply via the engine's kickoff_queue.
kickoff:
  - "Briefly greet and say what you're about to do."
  - "Now do the actual work, per your system prompt."

# Tools (SKILL.md shape)
allowed-tools:
  - Read
  - Write
  - Edit
  - Bash
  - Glob
  - Grep
  - mcp__memory
permission:
  paths:                           # per-path grants (same shape as SKILL.md)
    - { path: ~/.linggen/memory,     mode: write }
    - { path: ~/.linggen/sessions,   mode: write }
    - { path: ~/.claude/projects,    mode: read }
  warning: "..."                   # surfaced in UI
---

(step-by-step prompt body — same style as SKILL.md)
```

### Field reference

| Field | Required | Meaning |
|:------|:---------|:--------|
| `name` | yes | Mission id (matches directory name) |
| `description` | yes | Short human-readable summary — shown in UI |
| `schedule` | no | Cron expression (5-field standard). Empty = the mission runs only when triggered (the built-in `memory-scan` and `memory-solve`) |
| `catchup_hours` | no | If set, the scheduler fires the mission when a scheduled time inside the last this-many hours has no run started at or after it. Used to recover from cron fires missed while the machine was off/asleep. Omit to leave the mission cron-only. `0` is treated as opt-out |
| `enabled` | yes | On/off. For a skill mission this is the default; the user's choice wins |
| `run-if` | no | Shell check run before a scheduled run (cron or catch-up). Exit 0 runs; anything else skips with no session or model call. See "run-if" |
| `prepare` | no | Arguments to the engine's own binary, run by the engine when any run starts, before the first turn (`[mem, scan, $DAY]`). A failure ends the run as failed. See "prepare" |
| `agent` | no | Engine agent that runs the mission (key into `agents/`). Defaults to `ling`. The mission body is still the system prompt — `agent:` just picks the routing identity, the model default, and the persona-level config |
| `cwd` | yes | Working directory for the agent |
| `model` | no | Model override. A mission that names one runs on it only: if that model's call fails the run fails, naming it, and never falls back to another model (`routing.model_fallback` applies only to missions that name none) |
| `kickoff` | no | Ordered list of user-turn messages persisted at run start. Item 0 fires immediately; later items drain one-per-assistant-final-reply via the engine's `kickoff_queue`. Empty list falls back to a single generic "Run the X mission" line. Use for staged onboarding (greet → start work) without batching everything into one model reply |
| `kickoff-day` | no | Day-scoped kickoff variant, used when a trigger passes a target `day` (the memory app's calendar). `$DAY` in each item is replaced with the `YYYY-MM-DD` date |
| `kickoff-attended` | no | Attended day-scoped variant, used when a trigger passes `day` + `attended: true` (a user clicked and is watching). The engine adds `AskUser` to the run's tool scope, so these items may include review steps that ask the user. Falls back to `kickoff-day` when absent |
| `kickoff-stop` | no | Completion sentinels. A final reply ending on one of these (final word) discards the remaining kickoff queue — an early-finished run skips its leftover nudge turns |
| `kickoff-fresh` | no | `true` = each kickoff turn starts clean: once a turn's final reply lands, its tool calls, tool results and nudges leave the model's context; the item that opened it and the reply that closed it stay |
| `kickoff-then` | no | Branches: `{SENTINEL: [items]}`. A final reply ending on a sentinel replaces the rest of the kickoff queue with its items, once per run |
| `allowed-tools` | yes | Explicit tool list. Authors omit `AskUser` / `EnterPlanMode` for unattended missions where there's no one to respond. The `Skill` tool is never available to missions — missions do not delegate to skills |
| `permission.paths` | no | Per-path grants, each with its own `mode`. Same shape as `SkillPermission` — see `permission-spec.md`. Omitting `permission` or leaving `paths` empty means the mission has no filesystem grants and will fail the first write/edit it attempts |
| `permission.warning` | no | Displayed in the UI before enabling |

### Body + agent identity together form the system prompt

A mission body is the **runbook**: step-by-step instructions, explicit tool calls, output contract. It mirrors a SKILL.md body in shape.

The agent referenced in frontmatter (`agent: ling`, default `ling`) contributes its `## Identity` block — the first paragraph of its spec body (typically `"You are X — <short self-description>"`) plus the YAML `personality` field. This block is prepended to the mission body, giving the run a consistent voice without forcing every mission author to duplicate "You are Ling" prose.

The rest of the agent's **spec body** follows the identity block, then the mission body. An agent made for mission work keeps its doctrine there — the `memory` agent's remember, scan and solve procedures — so every mission on it, and every install, gets the same text (agents are rewritten on each start; built-in missions refresh as described below). Missions on `ling` therefore carry Ling's whole soul.

So the assembled system prompt for a mission is:

```
## Identity
<agent.personality + agent spec's first-paragraph identity preface>

<the rest of the agent's spec body>

<mission body — verbatim, with $MISSION_DIR substituted>

Write everything meant for the user in <Linggen language>.
```

The last line names the **Linggen language** (`language` in config; unset = the Mac's first preferred language, then English). An interactive chat gets the other half instead: reply in the person's language, write page/report content in the Linggen language. Every skill command a mission runs carries it as `LINGGEN_LANGUAGE`.

Tools come from `allowed-tools`, permission from `permission`. Everything else the LLM needs to know is in the mission body.

## Execution flow

```
 scheduler tick (every ~10s)
   │
   ▼
 cron match? ─── no ──► skip
   │ yes
   ▼
 busy-skip check (previous run still running?) ─── yes ──► record skipped
   │ no
   ▼
 an app's mission: its app reached by the account signed in? ─── no ──► record skipped (skip: "other-account")
   │ yes
   ▼
 a scheduled run: some model has a sign-in or a key? ─── no ──► record skipped (skip: "no-model")
   │ yes
   ▼
 run-if check (scheduled only) ─── non-zero / no answer ──► record skipped + reason
   │ exit 0
   ▼
 create session + persist kickoff[0] as user turn
   │
   ▼
 run agent loop with body as system prompt; on each assistant
 final-response, drain next kickoff item from queue as the next
 user turn (until queue empty), then end
   │
   ▼
 finalize: record run + emit events + write runs.jsonl
```

### Kickoff queue

`kickoff:` is a list of user-turn messages that seed the session before any agent reply. Item 0 is persisted as the first chat message and becomes the agent's initial task. Items 1+ go into the engine's `kickoff_queue`; the agent loop drains one each time it emits a final assistant reply (a turn with no further tool calls). This staged delivery lets a mission produce a greeting *as its own* assistant message before the work-step kickoff arrives, instead of folding everything into one batched reply.

If `kickoff:` is omitted or empty, the scheduler falls back to a single generic line (`Run the "<name>" mission per your system prompt.`).

`kickoff-stop:` is an optional list of completion sentinels. When the assistant's final reply ends on one of them — the sentinel is the reply's final word (`DONE`, `SWEEP removed=4\nDONE`, one trailing `.`/`!` tolerated) — the engine discards the remaining queue: an early-finished run (e.g. the dream mission's `DONE` on an empty worklist) skips its leftover nudge turns. A sentinel mentioned mid-reply never matches.

Each drained item follows the final reply it answers, so the model sees its own last status line before the next nudge. `kickoff-fresh: true` goes further: before the next item goes in, the finished turn folds to its opening item and final reply — its lists, searches and writes leave the context (the session transcript keeps them). For missions whose turns each fetch their own data; the dream's one run over five days of worklists cost 2.08M prompt tokens (2026-09-17). When a compaction summary has replaced the turn's opening, that turn is left unfolded.

`kickoff-then:` maps a sentinel to its own items. A final reply ending on one (same matching as `kickoff-stop`) replaces whatever is left of the queue with that sentinel's items; the branch fires once per run. The dream replies `CLEAR` when its worklist is empty, which swaps the leftover day nudges for its finish-up — sweep + condense, markers, review of dated rows, what facts are for, subjects — one stage per turn, so with `kickoff-fresh` each stage's scan folds away before the next.

There is no pre-agent shell stage. Deterministic data fetches happen inside the agent loop via the mission's `allowed-tools` (typically a memory tool like `memory_search` op=list, or `Bash` when the mission declares it). For missions that previously relied on a shell pre-fetch to dodge LLM-judgment risk on empty results, the protection now lives at ling-mem's own MCP dispatch boundary — see the `past_ttl=true` strip rule.

### prepare

Work a run needs done before its first turn, which the run itself should not be able to do — the memory scan walks a day of session logs, and its agent, which then reads untrusted transcripts, has no shell at all.

- **What** — a list of arguments to the engine's own binary: `prepare: [mem, scan, $DAY]` runs the running `ling` (never one found on `PATH`) with those words. No shell parses them, so a mission file can name a `ling` verb and nothing else. `$DAY` in a word is the run's day.
- **When** — on every run, a person's trigger too (unlike `run-if`): after the run is recorded as running, before any model call. It runs in the mission's `cwd`, with the engine's environment, for at most 5 minutes.
- **Nothing to do** — exit status 3 (`missions::NOTHING_TO_DO`): the step found no work. The run is recorded `skipped` with `skip: "prepare"` and `reason` the step's first stdout line (capped near 120 characters; "nothing to prepare" when it printed none); no model call, no fault, and **no session** — one a manual trigger created beforehand is deleted, so the session list holds no empty run. Like a `run-if` skip it handles its slot, so catch-up does not run it again, and it raises no completion toast. `scheduler::end_mission_run` decides this for every path.
- **Failure** — any other non-zero exit, a timeout, or a `$DAY` with no day given: the run ends `failed`, no model call. Its record keeps the step as a failure (`tool: "prepare"`, its exit status, the last two lines of its stderr) and the session gets one line saying why.

### run-if

A mission with work only some people have — a weekly report on holdings someone may not hold — declares a cheap check instead of spending a model call to find nothing:

- **When** — right before a scheduled dispatch (cron fire or catch-up), before any session exists. A manual trigger ("Run now") never runs it: a person's action is never gated.
- **How** — a shell command in the mission's `cwd`, with the env a skill tool's command gets (`SKILL_DIR` for a skill mission, `LINGGEN_LANGUAGE`, the skill's senses), and about 10 seconds to answer. It runs outside the permission layer, trusted like a skill tool's `cmd`.
- **Exit 0** — the run goes ahead as normal.
- **Anything else** — a run is recorded `skipped` with `skip: "run-if"` and `reason`: the command's first stdout line, trimmed, capped near 120 characters ("no holdings"). A timeout or spawn failure skips too, with a reason saying the check failed: a run is never spent when the check couldn't answer.
- **Catch-up** — a run-if skip handles its slot, so catch-up doesn't ask again every minute. Busy skips still leave the slot missed. A `no-model` skip (no model had a sign-in or a key, as on a fresh install before its first sign-in; `ModelManager::any_credentialed`) handles its slot too: the run waits for the next slot instead of failing in a session the person then opens. A manual run is not held, so the page says what is missing.
- **Another account** — a mission a skill ships runs only while the account this Mac is signed in to reaches that skill's data (`account::data::reach_app`: the home account, `permission-spec.md` § An app's data follows the account). Otherwise every trigger, a person's included, is recorded `skipped` with `skip: "other-account"` before its `run-if`, its `prepare` step or any session; like a run-if skip it handles its slot.

Keep checks fast and offline: read a file, never the network. The engine never names a skill; the mission declares the check.

## Cron syntax

Standard 5-field cron: `minute hour day-of-month month day-of-week`.

```
*/30 * * * *        → every 30 minutes
0 9 * * 1-5         → weekdays at 9am
0 0 * * 0           → every Sunday at midnight
0 */2 * * *         → every 2 hours
```

No seconds field. No `@reboot` or non-standard extensions.

## Permission model

Missions run without a human in the loop. Their permission model is the same per-path mode model used by skills and user sessions:

- **`permission.paths`** is a list of `{path, mode}` grants — same shape as `SkillPermission`. Each path declares its own mode.
- No implicit grant on `cwd`. If the mission needs write access to its working directory, list `cwd` explicitly in `permission.paths`.
- If a mission needs more permission than its grants allow, it records a permission-needed failure/pause. It does not prompt the user during scheduled execution and does not silently widen access.

See `permission-spec.md` for the full model.

### Per-path mode

| Mode | Typical use |
|:-----|:------------|
| **read** | Monitoring, analysis missions |
| **edit** (alias `write`) | Build / test / maintenance missions |
| **admin** | Trusted automation (memory, backups, system tasks) |

Grants compose via longest-path-match — the most-specific `{path, mode}` entry covering a target wins.

### Hardcoded deny floor

The engine's hardcoded deny floor (`sudo`, `rm -rf /`, forkbomb, etc.) applies to missions exactly as it applies to interactive sessions. There is no `linggen.toml` permission rule layer to inherit from. See `permission-spec.md`.

## Tools missions can use

Missions and skills are independent subsystems — a mission **cannot** delegate to a skill, and the `Skill` tool is not part of any mission's tool surface. A mission lists what it needs in `allowed-tools` and the engine resolves each name against:

1. **Built-in engine tools** — `Read`, `Write`, `Edit`, `Bash`, `Glob`, `Grep`, `WebFetch`, `WebSearch`, `Task`, etc.
2. **The built-in memory server's tools** — `mcp__memory__memory_*`. ling-mem ships with the product and is connected as an MCP server at the engine's own `/mem/mcp` (see `doc/mcp-client-spec.md`); the daemon is installed alongside `ling` by the Linggen installer, and no skill is consulted. A mission may name the whole server (`mcp__memory`), which expands to the tools it advertises.

3. **Its own skill's tools** — skill missions only: the `tools:` its skill declares (e.g. CFO's `LatestAnalysis`), available without listing them. Other skills' tools never resolve.

If a listed tool name doesn't resolve to any bucket, the call fails at runtime with `unknown tool: <name>`. There is no separate `requires:` field — `allowed-tools` is the complete contract.

The `dream` mission lists `mcp__memory` — the built-in server. It runs without any installed skill being present.

## Session per run

Every run creates a new session. The session is the run log.

- **Session title**: `"Mission: <name> — <timestamp>"`.
- **All tool calls, messages, observations** recorded same as a user chat.
- **Viewable in UI**: runs appear in the session list (read-only).
- **Run entry links to session**: `MissionRunEntry.session_id` lets the UI navigate from run history to the full transcript.

## Scheduler behavior

Background task evaluates all enabled missions against their cron schedules every ~10 seconds:

1. **Tick** — wake, list enabled missions.
2. **Match** — for each, check if its cron expression matches the current minute window.
3. **Busy-skip** — if the previous run is still executing, record `skipped` and move on.
4. **run-if** — if the mission declares one, run it; a non-zero exit records a `run-if` skip and moves on.
4a. **prepare** — on every run (manual ones too), once it is recorded as running: the engine runs the mission's `prepare` step; a failure ends the run as failed, and "nothing to do" ends it as a `prepare` skip with its session removed.
5. **Agent** — create session, persist `kickoff[0]` as the first user turn, seed `kickoff[1..]` into the engine queue, run the agent loop with the body as system prompt.
6. **Record** — write `runs.jsonl` entry; emit events; finalize run record.

### Deduplication

The scheduler tracks the last fire minute per mission. A cron match only fires once per minute window — prevents double-firing on the same tick.

### Catch-up fires

Cron is missed when the machine is off or asleep. To recover, a mission can declare `catchup_hours: <n>` in its frontmatter. The scheduler's own tick sweeps all enabled missions for a missed slot — the latest scheduled time inside the last `catchup_hours` that no run started at or after (busy-skipped and `interrupted` runs don't count, a `run-if` or `prepare` skip does; a run from before the slot, like an afternoon's manual trigger, doesn't either) — and triggers them once the machine has been quiet for the background quiet window — no user turn needed. Same dispatch path as a normal cron fire; overlaps are prevented by the same busy-skip. Missions that omit `catchup_hours` (or set it to `0`) are cron-only.

The built-in `dream` mission uses `catchup_hours: 24`: a missed 3am fire re-runs soon after the machine wakes. Catch-up attempts are capped per local day (a repeatedly-failing mission must not burn the day's token budget) — runs marked `catchup` count, manual runs and cron fires do not, and one run per mission is enforced across all trigger paths — cron, catch-up, and manual triggers share a single in-flight guard; an overlapping trigger records a `skipped` run.

## Run history

Each trigger creates:

- A **session** containing the full conversation.
- An `AgentRunRecord` in `runs/` (standard format).
- A `mission_run` entry in `missions/<name>/runs.jsonl` linking run → mission → session.

```json
{
  "run_id": "mission-run-1700000000-a1b2c3d4",
  "session_id": "sess-1700000000-def",
  "triggered_at": 1700000000,
  "status": "completed",
  "skipped": false
}
```

A skipped entry adds `skip` — `busy`, `run-if` or `prepare` — and a run-if or prepare skip its `reason`:

```json
{ "run_id": "mission-run-1700000000-e5f6a7b8", "triggered_at": 1700000000,
  "status": "skipped", "skipped": true, "skip": "run-if", "reason": "no holdings" }
```

The mission-level `run_id` (format `mission-run-<ts>-<uuid8>`) keys the `runs.jsonl` entry. It's distinct from the agent's internal `AgentRunRecord.run_id`, which stays an engine-internal concern.

Skipped triggers (busy, a `run-if` that said no, or a `prepare` with nothing to do) are logged with `skipped: true` and no `session_id`; they still get a real `run_id` so downstream tooling can reference them. The daily cap logs nothing; the tick simply stops firing.

### What went wrong in a run

`status` is the run's end — `completed` (its turns finished), `failed` (the engine errored), `cancelled`, or `interrupted` (a dead daemon cut it off). A run that finished its turns can still have had something fail inside it, so the finished entry also keeps, as optional fields beside an unchanged `status`:

```json
{ "run_id": "…", "triggered_at": 1700000000, "status": "completed", "skipped": false,
  "failures": [{ "tool": "fetch", "kind": "exit", "exit": 3, "tail": "fetch: could not reach host" }],
  "failure_count": 1 }
```

- `failures` — the first 8 tool calls that ended in failure, each with `tool`, `kind` and, for `exit`, the exit status (absent: killed with none, a timeout or a signal), plus `tail`: the last two lines of its error output (stderr, or the error's own text), flattened and capped at 160 characters. Never its stdout.
- `failure_count` — every failed call, the unnamed ones included. What counts is decided in one place, `engine/run_faults.rs`: a declared tool's non-zero exit, a tool error, a refused call. Not counted: a `Bash` non-zero exit, a search with no matches, and a page `WebFetch` could not get — the web's answer, which the model reads and goes elsewhere (Hanli 2026-12-13: 「抓取失败不算失败」).
- `hit_limit` — the run stopped at its step limit (`max_iters`) rather than on a final reply.
- `error` — a `failed` run's engine error, capped the same way.
- `attended` — a person was watching (a manual run started as attended).
- `catchup` — the catch-up sweep started it for a missed slot; the daily catch-up cap counts these rows only.

What counts as a failure (`engine/run_faults.rs`): a skill-declared command tool that exited non-zero or was killed; a tool call that errored (bad arguments, a timeout, an execution error — not the error a cancel hands back); a call the engine refused (permission, tool scope, a withheld tool). What does not: a built-in tool's ordinary answer — a search with no matches, a `Bash` command's non-zero exit (the model's own probe; `grep` exits 1 on every miss) — a cached replay, and calls inside a delegated agent's run. No judgement of whether a failure matters is made.

All six are omitted when empty, and lines written before them read as before. Every reader keys on `status`, which is unchanged: catch-up, the toast, the phone's `after` lines, `memory_dream_status` (which now also reports `failure_count`, `failures` and `hit_limit`, and quotes `error` as `last_run_error`). `GET /api/missions` gives each mission its newest run that ran as `last_run`, and the missions page marks one that failed, had failed calls or hit its limit. A run with something wrong writes one `fault` line to the activity log. An unattended run hands Yinyue its facts unless it completed without hitting its limit and all its recorded failures are refusals; unkept failures are unknown and still warrant handing her the facts. The facts are handed at once when someone is at a screen, else once they are back (`doc/agent-spec.md` § Herald — what she tells of Ling's work, decided in one place).

## Safety

| Guard | Value | Rationale |
|:------|:------|:----------|
| Minimum interval | 1 minute | Cron can't express sub-minute |
| Max triggers per mission | 100 per day | Caps runaway cost |
| Max concurrent missions | No hard limit | Busy-skip throttles naturally |
| `max_iters` | Per agent config | Bounds each triggered run |
| Path-mode grants | Required | Filesystem access is limited to the `{path, mode}` entries in `permission.paths`. No implicit grant on `cwd` |
| Interactive tools | Author opt-in | `AskUser` / `EnterPlanMode` only available when listed in `allowed-tools`. Scheduled cron missions should omit them; manually-triggered missions may include them when a user is reachable |
| Hardcoded deny floor | Enforced | Engine-baked deny patterns block dangerous commands in every mode |

## Lifecycle

```
create → enabled → (triggers run on schedule, each run creates a session) → disabled → delete
```

- **Create** — user defines via Web UI, CLI, or hand-authored file. Skill missions arrive with their skill.
- **Built-in missions** — the engine seeds `dream`, `memory-scan`, and `memory-solve` once each. The install marker keeps deleted built-ins deleted. On start, an installed built-in takes its instructions (including kickoff), tools, permissions, and other engine-owned fields from the binary; the person's `enabled`, `schedule`, `catchup_hours`, and `model` settings stay as set; one the installed file lacks takes the built-in's default (a dream installed before `catchup_hours` existed gets 24). Before the first refresh, the engine saves the old file as `mission.md.prev` and never overwrites that backup; a refresh that replaces more than the person's fields logs one line naming the file and its `.prev` (and, after the first refresh, that the file it replaced this time is not kept). The mission API and the raw editor change only those four fields of a built-in and refuse anything else ("this is a built-in: its schedule, switch, catch-up and model are yours; to change its instructions, copy it under a new name"); a new mission never takes a built-in's name, even a deleted one's. One limit: the install marker cannot tell a person's own file under a built-in's name, if an earlier engine listed that name, from a built-in edited by hand — such a file is refreshed, and the person's copy is kept in `mission.md.prev`. Personal and skill missions, run history, and other files are not changed. (`extensions/missions/builtin.rs` decides all of this.)
- **Enable / disable** — toggle without deleting. Disabled missions keep config and history.
- **Delete** — removes the directory. Sessions created by past runs are preserved (they live in the global session store).
- **Edit** — update frontmatter or body. Takes effect on next tick. Entry script changes take effect on next run.

## UI

### Mission management page (Linggen Web UI)

- **List** — all missions with status, schedule, last run, next run, and the skill a mission came from.
- **Editor** — edit frontmatter fields + body. Body shown as markdown with step headings.
- **Permissions panel** — `permission.paths` (per-path mode). Warnings from `permission.warning` surfaced before enable.
- **Agent tab** — read-only view of the mission body (prompt).
- **Run history** — list of `MissionRunEntry`; clicking a row opens the session read-only.
- **Manual trigger** — "Run now" button. Same permission bubble as scheduled runs.

### In-run UI

Missions render no UI of their own; the run shows up in the mission's run history and opens as a read-only session transcript. If the mission lists `AskUser` in `allowed-tools` and a user is reachable (manual trigger, catch-up run, or any path where a chat surface is bound), the question routes to the session's chat panel like any other agent question. Skill app launchers invoked from a mission are ignored — missions don't open windows.

## API operations

| Operation | Description |
|:----------|:------------|
| List missions | All missions (with status, last run, next run) |
| Get mission | Full mission definition |
| Create mission | New mission (generates directory + `mission.md`) |
| Update mission | Edit frontmatter or body |
| Delete mission | Remove mission directory |
| Enable / disable | Toggle `enabled` flag |
| List runs | Run history for a mission (paginated) |
| Get run session | Read-only session view for a specific run |
| Trigger mission | Fire now, ignoring schedule |

## Subsystem structure

Missions and skills are sibling subsystems inside linggen. They share shape (markdown + frontmatter), discovery (filesystem scan at startup + filewatcher), and runtime (agent engine + permission model). They differ only in trigger: skills are invoked on demand, missions are fired by cron.

| Concern | Skill subsystem | Mission subsystem |
|:--------|:----------------|:------------------|
| Root dir | `~/.linggen/skills/` | `~/.linggen/missions/`, plus `missions/` inside each skill |
| Entry file | `SKILL.md` | `mission.md` |
| Trigger | User invocation or `Skill` tool call | Cron / manual trigger |
| Registers capabilities | Yes (`provides` + `implements`) | No (consumer only) |
| Interactive (`AskUser`, UI) | Yes | Opt-in via `allowed-tools`; no skill-style app launcher |
| Stored under | `skills/<name>/` | `missions/<name>/` |
| Manager module | `extensions/skills/` | `extensions/missions/` |

Both subsystems are first-class — engine boot treats them symmetrically.

## Implementation

| Module | Responsibility |
|:-------|:---------------|
| `engine/mission/record.rs` | `Mission`, `MissionRunEntry`, `MissionPermission` runtime records |
| `engine/mission/registry.rs` | `MissionRegistry` trait (spec lookup contract) |
| `engine/mission/runs.rs` | `MissionRunStore` trait (run-history persistence contract) |
| `extensions/missions/mod.rs` | `MissionLoader` — disk CRUD, frontmatter parse/serialize, run history; impls both engine traits |
| `extensions/missions/scheduler.rs` | Cron evaluation, tick loop, session creation, kickoff seeding, agent dispatch |
| `server/api/missions.rs` | HTTP endpoints for management and manual trigger |
| `engine/permission/` | Path-mode enforcement; `manifest.rs` owns the YAML grant grammar shared with skills |
| `extensions/skills/` | Capability registration — mission resolves tools through the same registry |
| `extensions/{frontmatter,script,scope}.rs` | Helpers both skills and missions use (YAML splitter, bash launcher, tool-scope) |

## Migration from old format

Mission permission no longer has a single top-level `mode` — every path declares its own. Missions also no longer get an implicit cwd grant; authors list every path they want granted, including cwd. Same shape as `SkillPermission`.

| Old field | New field |
|:----------|:----------|
| `permission.mode: admin` + `permission.paths: ["~/foo"]` | `permission.paths: [{path: ~/foo, mode: admin}]` |
| `permission_tier: readonly` (legacy flat field) | drop the field; rewrite `permission.paths` per-entry with `mode: read` |
| `permission_tier: standard` | per-entry `mode: edit` (alias `write`) |
| `permission_tier: full` | per-entry `mode: admin` |
| Implicit cwd grant (was applied at `permission.mode`) | list cwd explicitly in `permission.paths` if you need it |
| `mode: agent` | *(removed — default)* |
| `mode: script` | **dropped** — every mission now needs a body; convert the script's work into an agent-driven `Bash`/capability-tool call, or remove the mission |
| `mode: app` | **dropped — no migration path**; authors convert to an external reminder |
| `entry:` (top-level) | **dropped** — author the work as agent steps in the body; if you need to seed input, put it in `kickoff:` |
| top-level `prompt` | markdown body below frontmatter |
| `agent_id` | *(removed — mission body IS the agent's system prompt; no `agents/<name>.md` is loaded for missions)* |

Note: the parser no longer auto-converts the old shape. Mission files still using the legacy `permission_tier` or single `permission.mode` will load with **no permission grants** and likely fail the first time they try to touch the filesystem. Rewrite them to the per-path shape.
