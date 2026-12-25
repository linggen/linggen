---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Mission System

A **mission** is scheduled background work: a markdown file with a cron schedule, run by an agent with no one watching. Any number can be on at once, each independent, like entries in a crontab.

A skill provides capabilities; a mission uses them on a schedule. A mission draws no page of its own: the run's session is its log, and opens from its history. It uses the engine's tools and any connected MCP server's. It never hands work to a skill — the `Skill` tool is not a mission's — but a mission a skill ships also has that skill's own tools.

Related: `skill-spec.md`, `permission-spec.md`, `agent-spec.md`, `storage-spec.md`.

## File layout

```
~/.linggen/missions/dream/
├── mission.md         # frontmatter + the runbook (body)
└── runs.jsonl         # run history
```

The folder name is the mission's id. Deleting the folder deletes the mission and its history; past sessions stay in the session store.

## Skill missions

An app's scheduled work belongs to its skill, not to the engine: `~/.linggen/skills/cfo/missions/weekly/mission.md`, in the same format. (`dream`, `memory-scan` and `memory-solve` are built in because memory ships with every install.)

- **Discovery** — every installed skill's `missions/<name>/mission.md`. The id is `cfo:weekly`, so it never collides.
- **Ownership** — the skill owns the file, and an update updates it. The person owns `enabled` and `schedule`: the file's are defaults, their choices stand under `~/.linggen/missions/<id>/` beside the run history, and an update never undoes them. If those choices cannot be read the mission stays off.
- **Toggle** — one may ship `enabled: false`; the skill's page turns it on through the missions API.
- **Tools** — its skill's `tools:` and `permission.paths`, plus its own. The SKILL.md body is not added: the mission body is the whole runbook.
- **Whose** — it runs only while the account this Mac is signed in to reaches that skill's data (`permission-spec.md` § An app's data follows the account). Otherwise every trigger, a person's too, is skipped as `other-account`. The `memory` agent's missions are the home account's in the same way.
- **Removal** — uninstalling the skill removes its missions and what was kept for them.
- A skill never generates missions from the person's state: the file is identical for every install.

## Frontmatter

```yaml
---
name: weekly
description: The week in the person's money.
schedule: "0 19 * * 0"
catchup_hours: 20
enabled: true
run-if: 'perl "$SKILL_DIR/scripts/weekly.pl" --has-holdings'
cwd: ~/.linggen/skills/cfo
kickoff:
  - "Write the weekly report, per your instructions."
kickoff-stop: [DONE]
allowed-tools: [WebSearch, mcp__memory]
permission:
  paths:
    - { path: ~/.linggen/skills/cfo, mode: edit }
---

(the runbook)
```

| Field | Meaning |
|:------|:--------|
| `name` | The name shown; the folder name when absent |
| `description` | What it does, shown in the list |
| `schedule` | 5-field cron, local time. Empty: it runs only when triggered |
| `enabled` | On or off; absent, off |
| `catchup_hours` | A slot missed within this many hours runs late (§ Catch-up). Absent or `0`: never |
| `run-if` | A check asked before a scheduled run (§ run-if) |
| `prepare` | Work the engine does before the first turn (§ prepare) |
| `agent` | The agent that runs it; default `ling` |
| `cwd` | Where it works |
| `model` | A mission that names a model runs on it only: a failed call fails the run, naming it. One that names none follows `routing.model_fallback` |
| `kickoff` | The user turns that drive the run, in order (§ Kickoff) |
| `kickoff-day` | The turns used when the trigger names a day; `$DAY` becomes `YYYY-MM-DD` |
| `kickoff-attended` | The same when a person is watching; else `kickoff-day` |
| `kickoff-stop`, `kickoff-then`, `kickoff-fresh` | How the turns end, branch and fold (§ Kickoff) |
| `allowed-tools` | The tools it may use. **Empty or absent is no limit**, not "none" |
| `permission.paths` | The folders it may use, each with its mode (§ Permission) |

Unknown keys are ignored, and gone at the next save.

### The system prompt

The mission body is the runbook: steps, tool calls, what to report. In front of it stands the agent's own spec: its identity, then the rest of its body. So an agent made for mission work keeps its doctrine there — the `memory` agent's remember, scan and solve procedures — and a mission on `ling` carries Ling's whole soul. One last line names the language to write in for the person; every skill command it runs is told the same as `LINGGEN_LANGUAGE`.

A mission has no core memory block and no auto-recall. It reaches memory only by a tool it lists.

## Execution flow

The scheduler looks every 10 seconds, and fires a mission once in the minute its schedule names. Then, in order:

1. A run of it is still going → skipped, `busy`.
2. It can catch up and the person is using the machine (words in the last 10 minutes, or a run in flight) → left for the catch-up. The person's chat wins the model. A mission with no `catchup_hours` runs anyway, or its slot would be lost.
3. The signed-in account does not reach it → skipped, `other-account`.
4. No model has a sign-in or a key, as on a fresh install → skipped, `no-model`. A run a person starts goes on, so the page says what is missing.
5. `run-if` says no → skipped, `run-if`.
6. The run is recorded `running`, with its session.
7. `prepare` → failed, or skipped when it found nothing to do.
8. The agent runs through its kickoff turns.
9. The record gets its end.

An edit to `mission.md` counts from the next run. A `schedule` or `enabled` changed on the page counts at once; edited by hand, once the engine reads the folder again (a restart, or any change on the page).

### Kickoff

The first item opens the run. Each later one goes in after the agent's final reply, so a mission can greet before it works, and a long job is driven by the engine one turn at a time. With none, the run opens on one generic line.

- **`kickoff-stop`** — words that end the run. A final reply whose last word is one of them (`DONE`) drops the turns left. In the middle of a reply it means nothing.
- **`kickoff-then`** — `{WORD: [items]}`. A final reply ending on that word replaces the turns left with its items, once per run. The dream's `CLEAR` (an empty worklist) swaps the day turns for its finish-up.
- **`kickoff-fresh: true`** — a finished turn folds to its opening item and its final reply before the next goes in; the session keeps everything. For missions whose turns each fetch their own data: one dream over five days of worklists cost 2.08M prompt tokens without it (2026-09-17).

### prepare

Work a run needs done before its first turn, which the run itself should not be able to do. The memory scan walks a day of session logs; its agent then reads untrusted transcripts, and has no shell at all.

- **What** — arguments to the engine's own binary: `prepare: [mem, scan, $DAY]` runs the running `ling` with those words. No shell parses them, so a mission file can name a `ling` verb and nothing else.
- **When** — on every run, a person's too, before any model call; 5 minutes at most.
- **Nothing to do** — exit 3. The run becomes a `prepare` skip, its reason the step's first line of output, and its session is removed.
- **Failure** — any other non-zero exit, a timeout, or `$DAY` with no day given. The run ends `failed` with no model call, and its session gets one line saying why.

### run-if

A mission with work only some people have declares a cheap check, instead of spending a model call to find nothing.

- **When** — before a scheduled run or a catch-up. A person's "Run now" never asks it: a person's action is never gated.
- **How** — a shell command in the mission's `cwd`, told what a skill tool's command is told (`SKILL_DIR`, `LINGGEN_LANGUAGE`, the skill's senses and data places), 10 seconds to answer. It is trusted like a skill tool's `cmd`.
- **Exit 0** runs. Anything else, no answer included, skips with the check's first line as the reason: a run is never spent when the check couldn't answer.

Keep checks fast and offline: read a file, never the network.

### Catch-up

Cron is missed when the machine is off, asleep or busy. Once a minute, when the person has been quiet for 10 minutes, the engine looks for each mission's latest slot inside its `catchup_hours` that no run started at or after, and runs it.

- A `busy` skip and a run cut off by a dead engine leave the slot open. Every other skip closes it, so the same no is not asked again every minute. A run from before the slot does not fill it: an afternoon's manual run is not the night's.
- At most 3 catch-ups a day for each mission: one that keeps failing must not burn the day's tokens.

## Permission

A run never asks for permission: nobody is there to answer. It has exactly its `permission.paths` (and its skill's), each `read`, `edit` or `admin`, the most specific path winning. Its `cwd` is not granted by itself. A step beyond the grants is refused, and the engine's deny floor stands as anywhere (`permission-spec.md`).

`AskUser` works only in an **attended** run, one started with `attended: true` because a person clicked and is watching. The engine adds it then; the agent's own spec must list it too.

## Tools missions can use

`allowed-tools` names the engine's tools, an MCP server (`mcp__memory`, all its tools) or one of its tools. A skill mission also has its skill's own tools without listing them; another skill's never.

## Run history

Each run has a session (titled `<name> session`) and one row in `runs.jsonl`:

```json
{ "run_id": "mission-run-1700000000-a1b2c3d4", "session_id": "sess-1700000000-def",
  "triggered_at": 1700000000, "status": "completed", "skipped": false }
```

`status` is `running`, then `completed` (its turns finished), `failed`, `cancelled`, or `interrupted` (the engine died under it; written at the next start). A skipped row has `"status": "skipped"`, `skip` — `busy`, `run-if`, `prepare`, `other-account` or `no-model` — a `reason` for the run-if and prepare ones, and no session.

### What went wrong in a run

A run that finished its turns can still have had something fail inside it. Beside an unchanged `status` the row keeps, each only when there is something to say:

- `failures` — the first 8 failed tool calls: `tool`, `kind`, the exit status, and `tail`, the last two lines of the error output, 160 characters at most. `failure_count` counts them all.
- `hit_limit` — it stopped at its step limit rather than on a final reply.
- `error` — a `failed` run's error; `cannot_run` — the reason, when it is one a caller acts on (no model, a sign-in, a usage limit and its reset).
- `usage` — its model calls and tokens. `attended` and `catchup` — how it was started.

What counts as a failure is decided in one place, `engine/run_faults.rs`: a skill's command that exited non-zero or was killed, a tool call that errored, a call the engine refused. Not counted: a search with no matches, a `Bash` command's non-zero exit (the model's own probe), a cached replay, calls inside a delegate's run, and a page `WebFetch` could not get (Hanli, 2026-12-13: 「抓取失败不算失败」).

A run with something wrong writes one `fault` line to the activity log. What Yinyue is told of a run is decided in one place (`agent-spec.md` § Herald).

A dream is `completed` only when the store shows its days are done, whatever its last reply says.

## Safety

| Guard | Value |
|:------|:------|
| Shortest interval | 1 minute |
| Scheduled runs of one mission | 100 a day |
| Runs of one mission at once | 1, across schedule, catch-up and manual |
| Steps in a run | the agent's `max_iters` |
| Files | only `permission.paths` |

## Lifecycle

- **Create** — on the missions page or as a hand-written file; a skill's arrive with the skill.
- **Built-in missions** — `dream`, `memory-scan` and `memory-solve` are written once each, and a deleted one stays deleted. On each start an installed one takes everything from the binary except the person's `enabled`, `schedule`, `catchup_hours` and `model`; one the file lacks takes the default. The first refresh keeps the old file as `mission.md.prev`, and never writes over that. The page and the API change only those four fields: to change the instructions, copy it under a new name. A new mission never takes a built-in's name. One that a new version no longer ships is set aside as `mission.md.retired`. Decided in `extensions/missions/builtin.rs`.
- **Disable** keeps the file and history. **Delete** removes the folder.

## API and page

`GET /api/missions` (each with `last_run`, its newest run that was not a skip), `POST /api/missions`, `PUT` and `DELETE /api/missions/{id}`, `GET /api/missions/{id}/runs`, and `POST /api/missions/{id}/trigger {day?, attended?}` → the session's id, or 409 while a run is going.

The missions page lists them with status, schedule and last run, marks one that failed, had failed calls or hit its limit, and edits `mission.md` as text. The main page's session list runs one now, and holds its runs' sessions.
