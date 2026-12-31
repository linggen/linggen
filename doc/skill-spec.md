---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Skills

A **skill** is the unit of extension in Linggen: a folder with a `SKILL.md`. Put one under `~/.linggen/skills/` and the assistant gains a capability — a house style, a system check-up, a game, a finance app. No SDK, no hosted plugin server, no engine change.

Two kinds:

| Kind | What it does | Example |
| :--- | :----------- | :------ |
| **Instructions** | The body gives the agent rules and context for a topic. | a review checklist |
| **App** | Has its own page (`app:`). The agent and the page work on the same data. | `apple-shifu`, `lingjing` |

A shared tool server is neither: it is an MCP server (`mcp-client-spec.md`), as memory is. The engine defines no tool names on anyone's behalf.

Related: `session.md` § A turn's place (where a skill's context applies), `agent-spec.md` § Tools, `permission-spec.md`, `mission-spec.md`.

## The kernel boundary

**A skill is external. No skill-specific Rust lives in the engine.** No module, route, config key, or branch may be named after one app. The moment the engine knows what a "track" or a "photo" is, first-party skills are privileged and the platform claim is false.

When a skill needs something it can't do from HTML, JS or scripts, add a **general primitive**: one it *declares* in frontmatter (like `sync`), or one it *calls* through a route that takes the skill name as a parameter. Test before writing engine code: *would a second, unrelated skill use this?* If no, it's the skill's job.

## Format

```
my-skill/
├── SKILL.md           # Required: YAML frontmatter + markdown body
├── references/        # Detailed docs, read on demand
├── scripts/           # Code the model or the page can run
├── missions/          # Scheduled work the engine runs (mission-spec.md)
└── assets/            # Templates, schemas
```

The folder name should match `name`. Context is precious, so a skill is read in three steps: `name` + `description` for every skill, the body when the skill is taken up, other files only when needed. Keep the body under 500 lines.

The same folder works in Linggen, Claude Code and Codex through the open [Agent Skills](https://agentskills.io) standard; other tools ignore the Linggen fields.

## Frontmatter

Unknown keys are ignored. A wrong value in a known key refuses the skill, unless its section says it is dropped or logged.

Agent Skills standard:

| Field | Purpose |
| :---- | :------ |
| `name` | Lowercase, hyphens, ≤64 chars. Becomes `/name`. |
| `description` | What it does and when to use it. The model decides by it. |
| `allowed-tools` | The shared tools this skill works with; empty or absent, no limit. In an app's chat Ling has her own too; everyone else is held to these (`session.md` § The app's tools and hers). May name an MCP server (`mcp__memory`, all its tools) or one tool (`mcp__memory__memory_search`). |

Claude Code's, also read:

| Field | Purpose |
| :---- | :------ |
| `argument-hint` | Autocomplete hint, e.g. `[issue-number]` |
| `disable-model-invocation` | `true`: only the person starts it. No model is shown it or offered its tools. |
| `user-invocable` | `false`: the person cannot start it by `/name` or a trigger |
| `model` | A model id: the standing model of a turn at this skill, when it can run now. Another choice made in the session wins. |

`context` and `agent` are read and do nothing: a skill is not run in a forked subagent.

Linggen's:

| Field | Purpose |
| :---- | :------ |
| `app` | A page or program of its own (§ App skills) |
| `tools` | Its own tools (§ Custom tools) |
| `permission` | The folders it may use (§ Permissions) |
| `cwd` | Where its sessions and tools run; default its own folder |
| `members` | The agents at its sessions' table, the lead first; absent, the lead alone (§ Place) |
| `place` | Where its sessions stand for another member, and whether that member is there yet (§ Place) |
| `allow-skills` | Other skills the agent may take up while held to this one; absent, only this one; `["*"]`, any |
| `trigger` | A prefix that starts it, e.g. `"!!"` |
| `suggestions` | Starter prompts shown as buttons above its chat (`session.md` § Suggestions) |
| `install` | A script run at install (§ Install) |
| `keep` | Its files that are the person's, kept on update (§ What an update keeps) |
| `renamed-from` | Slugs it used to have (§ Renaming a skill) |
| `data` | `per-account`: each account keeps its own data; absent, the home account's alone (§ Data per account) |
| `sync` | A folder served to paired devices (§ Device sync) |
| `cloud` | A save and/or a token meter on linggen.dev (§ Cloud) |
| `product` | The Linggen Cloud product its turns bill to (§ Product) |
| `memory-context` | Any non-empty value: its sessions file memory under the skill's own folder, and each turn recalls only what stands there. `memory-recall-min-score` and `memory-recall-count` (default 3 rows) tune that recall. |
| `memory-scan` | `false`: what is said there is practice or play, not fact (§ Memory scan) |
| `closing-ask` | `true`: its tools hand each turn its closing question (§ Closing question) |
| `queue` | `steer` (default) or `after-turn` (§ Queue) |
| `live` | `instant`, `modes`: how it stands in a live talk (§ A live talk) |
| `outside-agents` | `closed`: outside agents need the owner's switch for it; default `open` (`mcp-spec.md` § The app tool) |
| `session-params` | Values a session of it may be bound to, e.g. a save (§ Session parameters) |
| `senses` | Real-world facts the engine reads for it (§ Senses) |
| `quests` | Which phone facts stamp which of its quests (§ Quests) |
| `notices` | Lines Yinyue may tell a closed phone (§ Notices) |
| `offers` | What Yinyue offers for a problem or a moment (§ Offers) |
| `world-line` | The file and fields that make its one line in the world block (§ World line) |
| `activity-verbs` | The verbs it may write to the activity log under its own name; `POST /api/activity` refuses others. Not the engine's own (`perception-spec.md` §3). |

## What an update keeps

An update replaces the skill's folder, except the person's own files: `data/`, `state/`, `sessions/`, `config.json`, `.installed`, the paths of `cloud.save` and `cloud.skip`, the paths of `keep`, and any file named `*.local.*`. Caches (`__pycache__`, `node_modules`) are replaced.

```yaml
keep: [references/brief.md, notes]   # a skill's own file the person edits
```

`keep` lists files or folders relative to the skill folder, as one inline list on one line: the installers outside the engine read it line by line. A path outside the folder is ignored. A release that starts declaring a path keeps the person's copy at that very update.

Four installers run this rule — the engine's (`marketplace.rs` `state_paths`), the skills repo's `install-skill.mjs` and `pulse/install.sh`, and the Mac app's bundled-skill sync. One case file, kept identical in the three repos and run by each, holds them together (`extensions/user_state_cases.json`).

## Renaming a skill

A renamed skill says where it came from, or everyone would start from empty:

```yaml
name: apple-shifu
renamed-from: [mac-shifu, sys-doctor]   # a single string also works
```

Before any skill loads, the engine moves an installed old slug's `data/` to the new folder, rewrites `skills/<old>/` inside its text files (they record absolute paths), and removes the old folder. If both sides have a `data/`, the old one stays untouched: that merge is the person's call.

## Custom tools

A skill declares its own tools in `tools:`. Which field is filled says what a call does:

| Kind | Field | What a call does |
| :--- | :---- | :--------------- |
| **Shell** | `cmd` | The engine runs the command; its output goes back to the model. |
| **Press** | `press` | The app's open page does what its button does, and its word is the result (§ A button of the page). |
| **Data** | neither | Nothing runs. The args reach the app's page as a `content_block` event. |

An `endpoint:` (HTTP) tool is read but not dispatched: a call to one fails.

```yaml
tools:
  - name: ScanDisk
    description: "Run a fresh disk scan."
    cmd: "$SKILL_DIR/scripts/scan-disk.sh {{target}}"
    tier: read                # read | edit | destructive | admin (default)
    timeout_ms: 30000         # default 30000
    max_output_bytes: 65536   # default 64 KB for each of stdout and stderr
    args:
      target:
        type: string          # string | number | boolean | object | array | argv
        required: true
        default: "~"
        description: "Path to scan"
    returns: "Sectioned text output."
```

Every app also gets a built-in `PageUpdate` data tool: the agent calls it when what the person sees should change. The app defines its payload in its SKILL.md.

**How a command is filled.** `$SKILL_DIR`, `{{arg}}` and `{{session.<name>}}` (§ Session parameters) are filled in one pass, each value one quoted word. An absent arg is its `default`, else `''`, so later positions never shift. An `argv` arg is a list, each item its own word. A placeholder nothing declares stays literal and is logged.

**What a command is told**, in its environment:

- `LINGGEN_LANGUAGE` — the language to write in for the person (`en`, `zh-Hans`, …). A page asks `GET /api/user/language`.
- `LINGGEN_SESSION_ID`, and on a model's call `LINGGEN_USER_TURNS`: how many messages the person has sent there, this one included. A script counts turns by it, never by the model's report.
- `LINGGEN_WORK`, on an agent's call of a tool that declares `ends_later` (§ Work that ends later).
- where the account's data is (§ Data per account), its save's facts (§ Cloud), and the declared senses (§ Senses).

**Output budget.** Past `max_output_bytes` the head and the tail survive, with a line saying how much was dropped. It is a backstop: a tool that would return a page dump should return a summary.

**When an edit takes effect.** The engine reads a skill again each time it is taken up. A new folder shows after a reload: an install, `POST /api/skills/reload` (the reload button) or a restart. Nothing watches the skill folders.

### Permission tier

`tier` says what the tool does to the person's things. `read` runs without asking where the skill may read; `edit` needs edit there; `admin`, and no tier at all, needs admin. `destructive` (delete, overwrite) needs what `edit` needs, and a model that calls it always asks the person first, whatever was granted (`permission-spec.md` § App actions); the app's own page runs it as an `edit`. Data tools have nothing to gate.

### Page door

A page runs the skill's shell tools through `POST /api/skills/{skill}/tools/{tool}` (body: the args) → `{exit_code, stdout, stderr}`. It is the same command and timeout as the model's call, in the skill's `cwd`, one call per skill at a time.

- The tier must be within the skill's own `permission.paths` grant on that folder (403), and for a caller off this machine within the level it stands at (`403 {"error":"beyond_level","level":…,"needs":…}`; `permission-spec.md` § A paired device's standing follows its account).
- `?session=<id>` runs it as that session would, with its bound values and its `LINGGEN_SESSION_ID`. A session of another skill is refused (400); the day's session is one of every app that joins the day, bound to nothing.
- A tool that may write pushes the cloud save afterwards.
- `page_only: true` keeps a tool off every model's list. With an `argv` arg it is a page's generic verb door:

```yaml
  - name: Verb
    page_only: true
    cmd: "bash $SKILL_DIR/scripts/run.sh {{verb}} {{flags}}"
    args:
      verb: { type: string, required: true }
      flags: { type: argv }
```

### A button of the page: `press`

An app declares a button Ling may press (Hanli, 2026-12-24: 「理想状态是, 语音能操作整个linggenapp」):

```yaml
  - name: Begin
    description: Begin the lesson on the page. It has begun only when the answer says so.
    press: begin          # the name the page answers to
    tier: edit            # read or edit only
    timeout_ms: 25000     # how long the page may take; 60 s at most
```

```js
import { standForPresses } from '/shared/page-press.js';
standForPresses('my-app', { begin: async args => ({ done: true, said: 'The lesson is open.' }) });
```

- **The page's word is the answer.** The page does the work and says `{done, said}`: `done` for what it sees done now, else why not and where the button is. With no page or no word, Ling is told that, never a success.
- A page that is not open is opened, once, and waited for (12 s); in the desktop app its tab comes to the front.
- **Who:** Ling, in a turn that answers the person's own words at this Mac, on this Mac's page in the same account's data. Never Yinyue, an outside agent, a mission, a phone or a remote page. So it takes no `page_only`, `pet`, `remote` or `reach: anywhere`.
- What deletes, spends or sends is no press: it is a command with its own class.
- **Sound without a click** (measured 2026-12-24): the desktop app plays sound in a page nobody touched. Chrome does only once the person has clicked or typed in the page, or in the Linggen window that holds it, since it loaded. A page that needs sound tries first, and says when their click is needed.

With `live.instant` a voice presses it herself; a page slower than the call door answers `working`, and its word is told when it comes.

### Reach: offered anywhere

`reach:` says who is offered an action outside the app's own session. `Offer::to` (`engine/skill/reach.rs`) is the one place that decides it.

| `reach` | Offered to |
| :------ | :--------- |
| absent | Ling, from any of the owner's talks; Yinyue on a turn the person asked her |
| `here` | nobody outside the app's own session: a game's moves, a lesson's record |
| `anywhere` | also Yinyue on her own turns, an agent outside Linggen (`mcp-spec.md` § The app tool), and a person held to the apps they were given |

An unknown word is `here`, and is logged. `page_only` with `anywhere` refuses the skill.

A model finds these in a short index (`## Apps you can reach`: each app's name, its description cut to one line, the names of its actions) and asks `AppTool{app}` for the arguments. The action runs where the app runs — its own folder, under its own `permission` block — and its tier decides, judged in one place (`permission-spec.md` § App actions). On a turn of her own Yinyue only reads.

Whatever `reach` says, `AppTool` does not reach: an app the person was not given, an app with `disable-model-invocation`, or one that keeps the caller away or withholds the action (§ Place). A mission and an `agent_run` delegate have no `AppTool`, and a turn held by a ceiling (another device's, a person's) reaches no app through it. See [the tool catalogue](agent-spec.md#the-tool-catalogue).

### Pet tools

`pet: true` offers a read to Yinyue wherever she is, through `AppTool`, even one that is `page_only` or `reach: here`. It is only ever a read: a higher tier is refused. In the app's own session no other member is offered it; elsewhere Ling is, by its `reach`.

### Remote tools

`remote: true` offers a tool to another device's agent: the Mac lists it on the retained `mac/tools` topic as `<app>_<verb>` (`ListLibrary` → `dj_list_library`), and the caller runs it through the page door. Only a shell tool that is not `page_only` and is within the skill's grant is listed; any tier — the caller gates writes.

### What others read

At a shared table another member reads a tool's call as labelled text, with the head of its result. A tool whose JSON result opens with words for its caller names the facts others read instead: `others_read: [scene.place, scene.people.name]`, dotted paths, through a list each item's. Output with none of them falls back to the head.

### A tool that plays sound

`sound: <field>` names the field of its JSON result that is `true` once the call has made this Mac play sound. It is the tool's word after the fact, never a promise. A page listening through the microphone is told, and waits until the sound is over, so that the voice does not hear it.

### Work that ends later

A tool whose command only starts work, and leaves a worker of its own going on, declares `ends_later: <field>`: the field of its JSON result that is `true`, or a number above 0, when this call left work going on.

```yaml
  - name: Fetch
    cmd: "bash $SKILL_DIR/scripts/fetch.sh {{songs}}"   # prints {"on_the_way": 2}
    ends_later: on_the_way
```

- Called by an agent in a session, the command is given `LINGGEN_WORK`, a handle for this call. When all the work of this call has ended, the worker reports once to `POST /api/tasks/end` on this Mac: `{"work": <handle>, "done": ["…"], "failed": ["…: why"]}`. The agent is then told in a turn of its own (`background-tasks-spec.md` § App work).
- With no `LINGGEN_WORK` (the page door, a phone, an agent outside Linggen) there is no one to tell, and nothing to report.
- A worker shared by several calls keeps each call's handle with that call's own work, in a file no page reads, and reports each apart. A `404` is final: the chat was cleared, or the engine restarted.
- Work asked of the phone ends on the phone: the skill's worker waits for its answer on the kept topic, by the request's own `requested_at`, and reports that (`apple-shifu/scripts/phone-wait.py`).
- The engine adds to the tool's description that the end will be told, for the agents that will be. The skill does not word it.
- It needs a `cmd`, and refuses the skill together with `page_only`.
- In the skills repo a test fails when an agent's tool reaches a script that starts a detached process and declares nothing (`tests/ends-later.test.mjs`).

### A tool that brings a card

`card: figures` says the tool's JSON answer holds a `card` object, drawn in the chat beside the agent's words: the page shows the facts, the model tells.

```json
{"card": {"title": "Dec 2026, up to Dec 11", "view": "2026-12", "groups": [
  {"name": null, "figures": [{"label": "Spent", "amount": "$982", "short": false}],
   "bars": [{"label": "dining", "amount": "$500", "share": 0.51}], "note": "$40 more than usual by day 11"}]}}
```

- Data only, words and amounts already in the person's language. At most 6 groups, each 1–3 `figures` and up to 6 `bars`. A long name is cut; a long amount or note refuses the card, for half a figure is a wrong one. A wrong shape or an unknown kind is no card, never an error.
- The engine takes `card` out of every answer, so no model is sent it; she is told in one line that it stands. The page door hands a page the answer as written.
- It stands only in a turn that answers a person's own words: the same card once in a turn, two at most. A tap opens the app at `view`.

### A live talk: `live.instant`

```yaml
live:
  instant: [write_board, start_lesson, lesson_over, next_unit]
  modes: [realtime]
```

In a live talk (`session.md` § A live talk) the voice holds `text_side`, `hang_up`, one `memory_search`, and only the tools the app names here: answered at once, with no words around them, and named in the voice's prompt. Any other tool of the app is her text side's work.

An instant tool is one step, with no search and no thinking, and answers within the call door's ~1.5 s (`session.md` § Two sides and the shared view).

Away from the app the voice has those of its instant tools the app offers there (§ Reach, `withhold`, `absent_until`, the person's app limits); `reach: here` keeps one in the app. She calls it by its own name, or as `<app>__<tool>` where another holder has that name. A name a voice service would refuse (other than letters, digits, `_`, `-`, 64 at most) is left out.

`live.modes` names the modes a talk may open in there (`session.md` § A talk's two modes): `realtime`, `cascade`, or both; absent, both. Another is refused `mode_not_here`.

## Device sync

A skill's page exists only while it is open, so a skill cannot answer a paired phone on its own. It **declares** the folder it wants served:

```yaml
sync:
  dir: ~/Music/DJ           # what to serve
  topic: dj                 # publish <topic>/library-changed when it changes
  items: [mp3, m4a, flac]   # extensions that count as a primary item
  subdirs:
    karaoke: .karaoke       # named subdirs it may serve from
  companions:               # sidecar files found from an item's stem
    - { name: lrc,           exts: [lrc] }
    - { name: karaoke_audio, subdir: karaoke, suffix: " (Karaoke)", exts: [mp3] }
  on-list: bash $SKILL_DIR/scripts/chase.sh   # optional
  share:                    # optional — see Share
    lists: { file: library.json, key: playlists, items: files }
```

The engine serves it by skill name and never learns what the files mean:

| Route | Purpose |
| :---- | :------ |
| `GET /api/skill-sync/{skill}/items` | Every primary file with its size and companions |
| `GET /api/skill-sync/{skill}/file?name=…[&dir=…]` | One file; `dir` must be a declared subdir |
| `GET /api/skill-sync/{skill}/devices` | Paired devices joined with what each holds |
| `POST /api/skill-sync/{skill}/have` | A device reports its full inventory, replacing its row |

- What is served, the ledger and the device list are the asker's account's (§ Data per account). The ledger counts only primary items.
- Serving is read-only and by plain name only: anything path-like is rejected. A device writing *into* the Mac is not covered; that needs the skill's own server half.
- A download that broke off goes on: a file answer carries an `ETag`; `Range: bytes=N-` with that tag in `If-Range` gets `206` with the rest. Changed since, or no tag: the whole file. On the media channel the same is `from` and `tag` (`webrtc-spec.md` § Media channel).
- `on-list` runs in the background each time a device lists the items, so a folder is brought up to date with no page open. It never delays the listing. One run per skill at a time, as an edit-tier tool, ended after 30 minutes; it is outside the per-skill lock, so it keeps its own if it writes.

**Share.** An app that declares `share` offers the owner a switch to open this folder to the household (`product-spec.md` principle 9's one exception). It is off until the owner turns it on at this Mac; the app's own settings page shows it.

| Route | Purpose |
| :---- | :------ |
| `GET /api/skill-share/{skill}` | `{on, at_this_mac}`: the switch, and whether the asker may move it |
| `PUT /api/skill-share/{skill}` | `{"on": bool}`, only at this Mac |
| `GET /api/skill-share/{skill}/items` | `{items, lists}`: the owner's items, and the app's lists of them |
| `GET /api/skill-share/{skill}/file?name=…[&dir=…]` | One item or companion, nothing else in the folder |

The last two answer another account whose group has the app, while the share is on (`permission-spec.md` § What the owner shares of an app); else `403` `not_your_app` or `not_shared`. `lists` names a JSON file of the app's data holding under `key` an array of `{name, <items>: [file names]}`; only names, and items really in the folder, are given. Reading a share runs no `on-list`, writes no ledger and tells the owner's app nothing.

## Cloud

A skill that wants the account behind it — a game played on the Mac and the phone — declares what linggen.dev keeps for it. The engine does all the talking; a skill never calls out.

```yaml
cloud:
  save: [data/state.json, data/worlds]   # or one path
  skip: [art]             # names left on the device, at any depth
  further: { file: data/state.json, by: [ { count: done_scenes }, { time: updated } ] }
  ignore: [updated]       # keys that are not progress
  meter: my-game          # a rolling token window, sized by linggen.dev
```

- **It needs an account.** Signed out, a turn there and a page's tool call are refused `AUTH_REQUIRED:`. Only an installed skill named `[a-z0-9-]` keeps a cloud; a project copy keeps none.
- **`save`** — files and folders inside the skill folder, kept as one bundle of at most 64 KB (the site's limit). Pulled at a turn's edges and when the page syncs; after a model call it is only pushed. One side moved: it is taken whole. Both moved: the copy further on by `further` wins (without one, the account's), a tie goes to the account's. The loser is never destroyed: each file it had is kept as `<file>.conflict-<unix secs>`, the newest 5 of each.
- **Whose save.** The home account's save is the app's existing files; another account's, of an app with `data: per-account`, is under its own root (§ Data per account). This Mac syncs a save only for the account it is signed in to; a phone of another account syncs its own. Decided once, in `cloud_save::target`.
- **Subscribers only.** linggen.dev keeps a save for a subscribed account, a trial included. Otherwise the engine plays on locally, quietly, and does not ask again for 15 minutes; a lapsed copy is kept and comes back on resubscribing. The facts `{cloud: on|off|lapsed|unknown, kept_at, synced_at, rose_local_at}` go to the page and, as `LINGGEN_CLOUD_SAVE`, to the skill's commands. `lapsed`: not subscribed now, a copy kept — it never means the person once subscribed. `rose_local_at`: the first milestone reached while local only. The page or the agent says them.
- **`meter`** — asked before every model call and fed its tokens after, whatever model answered: the prompt not served from cache, plus the output. A pace counts what the person did, not the cached world. A spent window refuses the call with `BUDGET_EMPTY: refill_at=<unix secs>`. linggen.dev unreachable: the call goes ahead, for a meter is a pace, not a lock.
- **The page** reads `GET /api/skill-cloud/{skill}` and calls `POST /api/skill-cloud/{skill}/sync` on open and after a change of its own. Asked for an account this Mac is not signed in to, the first says `signed_in: false` and nothing more, the second 401. When a pull replaces the save, the page hears `linggen-skill-event` `save_changed` and reads again.

**`further`** — which copy is further on: one JSON file of the save, compared entry by entry, the first difference deciding.

| Entry | Wins |
| :---- | :--- |
| `{count: k}` | the longer list |
| `{rank: k, order: {file, list, key}}` | the later place in a list of the skill's, when both are in it |
| `{number: k, within: [keys]}` | the larger, only where the `within` keys are equal; not a number is -1 |
| `{time: k}` | the later instant, when both read |

`rise: true` marks an entry whose move up is a milestone. `newest: n` on one `number` entry is the largest value the installed skill plays: a side past it was written by a newer build and wins first, so an older build never writes over it. A side without the file never wins. Order first what reads the same at every version: a save only migrated first must never beat one further on in play. A phone that plays the same save decides by the same declaration, and one shared case file holds both readers to it. A shape the engine cannot read only warns.

**`ignore`** — top-level keys of `further.file` stamped by reading or by the clock, never by play. They do not count when the engine asks whether the save moved or whether two copies agree, so a stamp alone pushes nothing and makes no conflict copy. It needs a readable `further`. Never list what a play earns, nor what `further` decides by, but for its last `time`.

**Save lock.** Every writer of the save, the skill's own scripts included, holds `<first save path>.lock`: created exclusively, holding the writer's pid, retried every 25 ms for up to 5 s, retaken when older than 10 s. `*.lock`, `*.tmp` and `*.conflict-*` are never part of a save.

**A paired device** that plays the same game reads and writes its own account's save over the WebRTC channel: `GET /api/skill-save/{skill}` → `{fingerprint, body, rest_s}`, and `PUT` `{base, body, over_changes}` → `{done: saved | stale | in_play}`. Only a peer whose account is verified is answered. A write lands only on its base fingerprint (`stale` otherwise, with the save as it is now). `over_changes` — the device won a conflict — keeps conflict copies and waits until the save's progress has stood still 10 minutes (`in_play`). The device keeps the ledger and decides (linggen-mobile `doc/lingjing-phone.md` § Step 3).

## Product

`product: cfo` names the Linggen Cloud product its turns bill to, sent as `X-Linggen-App`. Absent, they bill the account's shared `linggen` bucket. linggen.dev refuses a product it does not know (400 `unknown_app`), so declare one only when the site sells it.

## Closing question

With `closing-ask: true` a turn never ends without the choice the skill's rules know comes next — a game's scene, a riddle.

- Each tool may return JSON with a top-level `ask`: `{header, question, options: [{label, …}]}`, 2–6 options. The latest is the turn's closing question; any AskUser clears it.
- The model is told to ask it. When it ends on words alone, the engine asks it as a real AskUser call, and the loop goes on with the answer. Only labels reach the widget.
- Asked at most once. Unanswered, the run ends there.

## Queue

What a message sent mid-turn does to the running turn:

- **`steer`** (default) — the turn stops at its next step and the message is taken up.
- **`after-turn`** — the turn plays out: its tools, its words, its question. The message runs when it ends, unless the person presses Steer on it (`session.md` § Message queue).

A message never cancels an open question. The rule is the skill's of the place both stand in; a message from another app's page waits for the running turn to end.

## Memory scan

`memory-scan: false` says that what is said in the app's turns is practice or play: a sentence said to use a tense is not a fact about the person. The nightly scan leaves out every row said there, in whatever session it stands. An app that is not installed stays out too. `stays_out` in `crates/linggen-memory/scan/linggen_rows.sh` decides it; the engine reads the same word (exactly `false`).

During a live talk there, her text side's look (`session.md` § Two sides) writes memory only while her voice's own `remember` ask is open; any other write is refused, whatever the model claims (`practice_place_refuses`, `engine/tools/memory_mcp.rs`). A typed turn, or the turn after class, keeps facts as anywhere.

## Data per account

All data follows the account (`product-spec.md` design principle 9). With `data: per-account` the Mac's home account keeps the app's existing places, and any other account that may use the app has a root of its own (`storage-spec.md` § Accounts). The engine decides whose root a request reaches (`account::data::app_root`); the app never decides it again.

- **Undeclared, home alone.** The app is reached at this Mac while the home account is signed in, or from a device whose verified account is the home account. Everyone else is refused at each door (`not_your_app`, `permission-spec.md` § An app's data follows the account) and is not shown it.
- **Installed skills only**; a project copy's `data:` is ignored. A declaring skill is refused at load when its name is not `[a-z0-9-]` or a `cloud.save` path lies outside `data/`.
- **Every command the engine runs for the app is told where the data is:**

  | Variable | Home account | Another account |
  |---|---|---|
  | `LINGGEN_APP_DATA` | the app folder's `data/` | `accounts/{folder}/apps/{skill}/data/` |
  | `LINGGEN_QUESTS_DIR` | `quests/` | `accounts/{folder}/quests/` |
  | `LINGGEN_SYNC_DIR` (with `sync`) | its `sync.dir` | `accounts/{folder}/apps/{skill}/sync/` |

  An account's folders are made empty at first use. The working folder and the shipped files are the same for every account. An app that reads none of these works for the home account alone.
- **The page's data files follow the asker**: `GET /apps/{skill}/data/…` serves the asking account's own. Shipped files are shared; what an update keeps as the person's (`config.json`, `state/`, a `keep` path) is served to the home account alone. A picture drawn in the app is kept under the drawing account's `data/pictures/` (`models.md`).
- **`absent_until` flags and the `world-line` file** are read as the account of the session, turn or reader has them. An account that does not reach the app keeps the agent away and shows no line.

## Quests

A paired phone tells the Mac that a kind of thing happened, and when (`phone-facts-design.md`). A skill takes the kinds it cares about:

```yaml
quests:
  stamp: bash scripts/quest.sh stamp {id} {at}   # the one writer of quests/<app>.json
  facts:
    photos-clean: shifu-clear                     # phone fact kind → quest id
```

The engine runs `stamp` as an edit-tier tool, 10 s at most, filling `{id}` (`[a-z0-9-]`) and `{at}` (`YYYY-MM-DDTHH:MM:SSZ`) after checking both. The writer must never move `done_at` back, and exits 0 once the file holds the stamp or a later one. Any other exit is tried again when the phone next connects.

## Notices

Lines Yinyue may tell a closed phone, pushed by the Mac: `notices:`, a list of `{line, tier, prompt, after?, facts?}`, `tier` one of `warning`, `hand`, `record`. When the skill's `after` mission ends well the engine runs `facts`; what it prints (`{key, facts, route?, until?}`) is queued, and at the line's time, if the phone has not told it, she writes it from the skill's `prompt`. Code may also raise one with `POST /api/push/notice`. Wire, timing and dedupe: [phone-push-spec.md](phone-push-spec.md).

## Offers

What Yinyue offers when the resident raises a problem: `offers:`, problem key → up to three of `{tool: <one of its tools>, args?}` or `{open: <a view of its page>}`. The person taps it, and it runs as a page button would. A bad entry is logged and left out; installed skills only. See [perception-spec.md](perception-spec.md) §5.

An app moment (`POST /api/yinyue/event`) that names a key with `offers` lets her line carry that key's `open` entries as buttons, never its `tool` entries. Declare one only to open a certain view: news told outside the app already offers the app's page.

## Place

An agent's soul is the same everywhere (`persona-design.md`). For the lead, the SKILL.md body is the place. `place:` is for the other members at the table, keyed by agent id:

```yaml
members: [ling, yinyue]
place:
  yinyue:
    text: At the player's side, on the road with them.
    withhold: [Look, Resolve, Move]
    absent_until: {file: data/state.json, path: companion.joined}
```

- **`text`** (or a plain string) stands under `## Where you are` after her soul, in place of the engine's member block (`agents/places/member.md`). A member with no entry gets that block; an entry for the lead is ignored.
- **`withhold`** — the skill's own tools that agent never calls, at the table or through `AppTool`. Any other name refuses the skill at load.
- **`absent_until`** — the agent isn't there until the value at `path` in the skill's JSON `file` is set: present and not `null`, `false`, `0`, `""`, `[]` or `{}`. Unreadable, or outside the skill folder, counts as unset. A session bound to params may read `session_file: "data/saves/{{session.save}}/state.json"` instead. While absent:
  - a message to it runs no turn: `/api/chat` answers `{"status": "absent", …}` and the page hears `linggen-skill-event` `agent_absent {agent, text}` and says its own line;
  - an app moment for it is refused (`409 absent`), never queued. Not `news` that names no session: it is told outside the app, so the machine decides, as with no gate.
- With no gate declared, the machine decides: an agent that appears only once met (`met_when`, `agent-spec.md`) is not at the table before it is met.
- An entry with an unknown key or a wrong type is logged and keeps that agent away: a gate written wrong never lets its agent in early.

## Session parameters

A session can be bound, when it is made, to values the skill declares — a game's save, a ledger's account. The engine never knows what a value means.

```yaml
session-params:
  save:
    pattern: "[a-z0-9][a-z0-9_-]{0,31}"   # the whole value must match
    description: A scratch save under data/saves/<name>/.
```

- **Declare.** A name is `[a-z][a-z0-9_]{0,31}`. Without `pattern` a value is a plain word (`[A-Za-z0-9][A-Za-z0-9_.-]{0,63}`). Never empty, over 128 bytes, opening with `-`, or holding a control character. A bad name or pattern is logged and dropped.
- **Bind.** `POST /api/sessions` with `skill` and `params: {save: "test"}`, or `mount(el, {params})` in the chat bridge: its New chat carries the same values and its list shows only sessions bound exactly so. A refused value: 400. Set once — a different save is a different session.
- **Read in a command.** `{{session.<name>}}` is the session's value as one quoted word, `''` without one, so `--save={{session.save}}` with no value means the main save. The value is checked again before every run. Another skill's tools called there see none.
- **Read in a gate.** `absent_until.session_file` (§ Place).

## Senses

A skill never goes online itself. What it may know of the person's real world, the engine reads for it: `senses: [weather, user_words]`. An unknown sense is logged and ignored.

**`weather`** — the current weather where the person is, from Open-Meteo, read at most every 30 minutes; a failed read is tried again after 5.

- The place finds itself: with no city typed, the engine asks linggen.dev `/api/geo` (by IP; nothing stored), again every 6 hours. A typed city wins. Off means nothing is fetched at all.
- Every tool command gets `LINGGEN_WEATHER`: `{kind, code, temp_c, is_day, city, at}`, `kind` one of `clear · cloudy · fog · rain · snow · storm`, plus when known `wind_kmh`, `gust_kmh`, `wind_dir`, `latitude`, `country_code`. Absent while off or not read yet. It never waits: a stale reading is handed over while a new one is fetched.
- `GET /api/senses/weather` → `{city, auto, off, reading}`. `PUT` with `{city: "Harbin", lang?}` types the city, `{city: null}` goes back to automatic, `{off: true|false}` switches it.
- `/shared/sky.js` paints the weather. The main UI draws it over itself (off in Settings → General → Weather); a page may opt in with `mountSky`.

**`user_words`** — the person's own last messages in the session, as typed, so a script that keeps a quote can check it was really said. A command the model calls gets `LINGGEN_USER_WORDS`: a JSON array, newest last, at most 8, each cut at 500 characters. A page's own call gets none.

## World line

An installed skill may give its app one line in the world block of every session a person is in (`perception-spec.md` §2):

```yaml
world-line:
  file: data/world.json
  fields: [notes, pinned_title]
```

- The skill's code keeps the `.json` file current, 16 KB at most; the engine only reads it. `fields` are 1–6 top-level keys, in order; anything but a string, number or boolean is left out.
- The line: `notes-demo: notes 12 · pinned title Garden plan · 5m ago`. 48 characters a value, 160 a line, at most 8 app lines (the most recently changed stay). A file older than 7 days gives none.
- The engine never interprets a value: a comparison the agent should see is the skill's to write (`hrv: "27 ms · usual 35"`). Nothing private belongs in it: every agent in the reader's sessions reads it.
- A bad declaration is logged once and ignored.

## App skills

`app:` makes a skill an app:

```yaml
app:
  launcher: web            # web: a page of the skill; bash: run a script; url: an external address
  entry: scripts/index.html
  title: CFO
```

| Field | Purpose |
| :---- | :------ |
| `title` | The name the launcher shows; else the skill's `name`. The engine keeps no table of app names. |
| `titles` | `title` in other languages, by the page's language tag: `{ zh-Hans: 财务 }`. A language not named shows `title`. |
| `width`, `height` | A suggested panel size in pixels |
| `list` | `false` keeps an unfinished `web` app out of the tab bar; it still runs when the person opens it. Default true. |
| `settings` | A `web` app's settings page inside the skill, shown under Settings → Apps, even with `list: false` |
| `allow` | Device features its page may ask for: `camera`, `microphone`. Anything else is denied by the frame and by `Permissions-Policy`. A new feature needs the Mac shell's usage text and entitlement first. |
| `assets` | Its manifest of heavy files fetched after install (`asset-pack-spec.md`) |

An app may be a page alone, with no model, or **interactive**: its sessions are bound to the skill, and page and agent talk through the same channel as the main UI.

**Open is said by the window.** Only a window knows a page came up: `RunApp` tells Ling the page is open once the window answers `POST /api/apps/launched`. With no answer in 4 seconds she is told it did not come up, and says so.

### Page helpers (`/shared/*`)

One copy per engine, never a copy of a skill's own:

| Helper | What it is |
| :--- | :--- |
| `channel.js` | The page's data path. Every engine call (`/api/*`, a `POST` to `/apps/<skill>/capability/*`) rides a WebRTC data channel; plain HTTP carries only the page's files. Loading it routes the page's `fetch`, so skill code calls `fetch('/api/…')` unchanged. |
| `api.js` | Sessions, models, skill cloud, sign-in: `createSession`, `listSkillSessions`, `pickResumable`, … |
| `chat-bridge.js` | Mounts the chat panel: `mount(el, {params})`. `chat.send(text, {heard: true})` marks a line the page heard spoken. `chat.addMessage(role, text, {images, from})` shows a local turn the engine never sees; one posted through `/api/chat` is drawn by the engine, so don't add it too. `onSkillEvent('asking', {waiting, permission})`: a question waits, so a page that hides its chat shows it (`permission-spec.md` § Asking for permission). |
| `app-mode.js` | App-shell chrome (§ App-mode) |
| `hold-to-talk.js` | Press, record, hear, send: `createHoldToTalk(deps)`. The page owns the microphone (`allow: [microphone]`). `deps.knock: false` keeps a hold from starting the speech model's download: the page asks `talk.status()` and calls `talk.start()` only from the person's yes. |
| `speak-aloud.js` | Reads a line aloud in the engine's voice: `createSpeakAloud(…)` with `say`, `stop`, `prime` (inside a click, so sound may run) and `status`. |
| `live-talk.js` | A live talk on a page (`session.md` § A live talk); `talk-music.js` and `talk-wait.js` are its parts |
| `page-press.js` | The buttons Ling may press (§ A button of the page) |
| `sky.js` | The weather painter (§ Senses) |

`api.js` and `chat-bridge.js` load `channel.js` themselves; a page that loads neither puts `<script src="/shared/channel.js"></script>` in `<head>`. A call made before the channel is open waits for it (20 s, then `NotConnectedError`); nothing falls back to HTTP. A request body is text or JSON, never a `Blob` or `FormData`. Which channel a page uses: `webrtc-spec.md` § Skill pages.

**Addressing someone else in the app's chat.** A message that opens `@name` (an agent's id or alias — `@银月 …`) goes to that member of the table; with no mention, to the session's default responder. An app moment can carry `session` and `converse` so her turn runs at this table (`agent-spec.md` § App moments).

### App-mode (`?app_mode=1`)

Open as an app tab, a page gets `?app_mode=1`, and the shell drives it by `postMessage`, never by reaching into its DOM. The same files run without it. `/shared/app-mode.js` handles the two settings messages:

- `linggen:show-settings`, `linggen:hide-settings` — show or hide `settings.html` over the page.
- `{ type: "linggen:view", view }` — land on one of the page's views; the page listens for it itself. A page not up yet is loaded at `?view=<view>`; one already up is told and never reloaded. In a browser the chat bridge posts it to the page's own window, so a page accepts it from the window around it or itself, same origin only. An unknown view is ignored.

The page may tell the host one thing: `window.parent.postMessage({ type: "linggen:companion", companion: "hidden" | "shown" }, location.origin)` — whether the companion's body may show while this page is the active tab. Default `shown`; say it on every change. Her voice is untouched.

### Persisted UI prefs (`<skill>:ui`)

An app remembers where the person left off — tab, selection, toggles — in one versioned localStorage blob, key `<skill>:ui`, e.g. `{ "v": 1, "collection": {…} }`. All skills share one origin, so the prefix is the namespace. Check restored values against live data: a saved playlist may be deleted. Prefs only: data lives in `data/`, and the page must render from an empty blob. Example: `dj/scripts/dj.js`.

## Install

`install: scripts/install.sh` runs on every install and update, with `$SKILL_DIR` set, so it must be idempotent. The paths that run it: `ling init`, the Install button, `ling skills add`, and a first startup with no skills. On Linux neither `ling init` nor a first startup brings any skill (`cli.md` § init). An install from the marketplace whose script fails is undone.

Missions ship in `missions/` and run in place (`mission-spec.md` § Skill missions).

## Permissions

```yaml
permission:
  paths:
    - { path: ~/.linggen/skills/pulse, mode: edit }   # read | edit (or write) | admin
    - { path: /tmp,                    mode: read }
```

**The declaration is the approval.** Taking up the skill (its own session, `/name` or a trigger) adds each path at its mode to the session's grants, with no question. Anything beyond them is asked when it is tried. The working folder is never silently widened. The block is the reach of the skill's own tools and of those `allowed-tools` names; at an app's place Ling's other tools have only the app's folder of it (`permission-spec.md` § At an app's place). A skill the model takes up mid-chat with the `Skill` tool brings its tools and no grants.

A folder the person chooses after install, in the app's settings, is granted by the page: `PATCH /api/sessions/permission {session_id, path, mode}`. It lasts for the session; a skill that wants it longer keeps it in its own data and sends it again on load.

## Activation modes

| Mode | Trigger | Scope |
| :--- | :------ | :---- |
| **Transient** | `/name`, a custom trigger, or the model by its description | That invocation |
| **Session-bound** | A session made with `skill:` | Each turn whose place is the skill (`session.md` § A turn's place) |

In the owner's talk at an ordinary app the skill's tools stand beside Ling's own. Every other turn there — the companion, a mission, a subagent, a person or device with limits, a model without native tools — holds only what `allowed-tools` names, and the skill's own tools (`session.md` § The app's tools and hers).

**Triggers** are read from the person's input only, in order: Linggen's own commands and `/name`, then custom `trigger` prefixes, the longest first.

## Discovery

| Priority | Path | Scope |
| :------- | :--- | :---- |
| 1 | `.linggen/skills/`, then `.codex/skills/`, `.claude/skills/` in the project | Project |
| 2 | `~/.linggen/skills/` | Installed |
| 3 | `~/.claude/skills/`, `~/.codex/skills/` | Other tools' |

What speaks for the account or for every session — `cloud`, `data`, `world-line`, `offers` — is honoured only from an installed skill.
