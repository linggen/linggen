---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Storage

Where everything Linggen keeps lives on disk. No database server: files, and the memory store's own folder. The layout follows Claude Code's `~/.claude/` + `{repo}/.claude/` convention:

- **`~/.linggen/`** — everything of this machine (`$LINGGEN_HOME` moves it).
- **`{repo}/.linggen/skills/`** — a project's own skills (`.claude/skills` and `.codex/skills` are read too). Permissions are never kept in a project.

## Global state (`~/.linggen/`)

```
~/.linggen/
├── config/
│   ├── linggen.toml                  # Config written by hand
│   └── linggen.runtime.toml          # What Settings writes; read first
├── credentials.json                  # Provider API keys
├── account.toml                      # The linggen.dev sign-in
├── codex_auth.json                   # The ChatGPT sign-in
├── instance_id                       # This machine's registration for remote access (webrtc-spec.md)
├── account-entitlement.json          # What the account has bought
├── paired-devices.json               # Paired phones and approved machines
├── people.json                       # What each person of the household may use here
├── room_config.toml                  # The room's ceiling (room-spec.md)
├── token_usage.json                  # The day's tokens by room guest and person
├── agents/{name}.md                  # Global agent specs
├── skills/{name}/                    # A skill: SKILL.md, its files, and its own data/
├── missions/
│   ├── {mission_id}/                 # mission.md and runs.jsonl
│   └── {skill}:{name}/               # A skill mission's user side: user.json (on/off, schedule) and runs.jsonl
├── workspace/                        # Where a new chat works until a folder is chosen
├── sessions/{session_id}/            # Every session, whoever made it
│   ├── session.yaml                  # Metadata
│   ├── messages.jsonl                # Messages, append-only
│   ├── permission.json               # Grants
│   ├── usage.json                    # What each model used here (models.md § What a session cost)
│   ├── refs.jsonl                    # Numbered sources, pictures and videos tools returned
│   ├── images/                       # Pictures of its messages and answers
│   └── tasks/                        # Its background tasks' logs
├── memory/                           # The memory store (memory-spec.md)
│   ├── .store.lock                   # Held by the process that has the store open
│   ├── backups/                      # A copy taken before a new engine version first opens it (14 days)
│   └── .kept-writes.json             # Writes waiting for the embedding model
├── activity/                         # {YYYY-MM-DD}.jsonl, kept 400 days; beside them this machine's own perception files
├── quests/{app}.json                 # Real-life quests; linggen.json is the setup list
├── facts/, topics/, sync/            # Phones' facts, retained device topics, skill-sync ledgers
├── welcome/, identity/, purchases/   # The first-open welcome, the person's name, purchases thanked
├── ling-events/, moments/            # What Ling and Yinyue are still to say, kept past a restart
├── accounts/                         # Whose data is whose (§ Accounts)
│   ├── home.json                     # This Mac's home account
│   ├── last.json                     # The account that signed out last: its id and name, never its key
│   └── {folder}/                     # Another account's own part: apps/{skill}/ and the stores above
├── notes/{agent}.json                # An agent's own open notes
├── met/{agent}.json                  # The latch of an agent that appears only once met
├── senses/weather.json               # The weather sense
├── push/state.json                   # Lines waiting for closed phones (phone-push-spec.md)
├── assets/sha256/                    # Skills' heavy files, by content (asset-pack-spec.md)
├── models/hf-hub/                    # The one Hugging Face cache: voice and hearing
├── runtime/                          # The managed Python: py/, envs/{tools,tts}/, the voice sidecar, a Mac's hearing helper
├── bin/bun                           # The pinned JS runtime for skill actions, fetched when absent
├── cache/                            # Safe to delete
├── prev/                             # The binary before the last update, for one inside an app bundle; elsewhere ling.prev sits beside ling
├── restart/                          # A restart's status, log and what to resume
├── logs/linggen.{YYYY-MM-DD}         # Daily logs (log-spec.md)
├── last-version.json                 # The newest version that started here
└── ling.pid, ling.log                # The daemon's id and output
```

An older install may also hold `permissions.json`, `runtimes/claude-agent-sdk/` (about 280 MB, from 2.5.1) and `models/kokoro-voices/`. Nothing reads them. The engine does not clean up retired folders; they are safe to remove by hand.

Outside this folder: a real `ling-mem` found at `~/.local/bin/ling-mem` is kept as `ling-mem.prev`, and a stand-in there runs `ling mem` (`memory-spec.md`).

### Large downloads

Python and the `tools` environment are fetched at engine start, on a Mac. A local model is fetched only when it is asked for: the voice when the person chooses it, the hearing model on first use. Pictures are Linggen Cloud's (`models.md`).

- **The person is told first.** Settings → Models shows what a lane needs (memory, free disk) beside what this Mac has, and asks. A lane this Mac cannot carry cannot be chosen. The voice needs 16 GB of memory and 6 GB of free disk; it is about 2.5 GB to download, its hearing model about 1.6 GB more.
- **One at a time.** Every download holds one slot. Those of engine start wait for a quiet moment.
- **A download never loads a model.** The voice loads only when the pet is on; until then speech falls back to the system's `say`.
- **Failure.** A chosen lane's fetch is one attempt, and Retry starts the next. Engine start's own stages retry three times with growing pauses, and stop on a full disk or a refusal until the next start. Transfers resume, and release files are checked by SHA-256. Within an attempt, a model's fetch retries transient trouble (5, 15, 45, 120 s); after the third failure the engine fetches the missing files itself. Nothing in the cache is deleted.
- **Progress** rides the retained `tasks` topic; the Models page reads a chosen lane's state from `/api/uses`.

## Data formats

### Credentials (`credentials.json`)

Keyed by model id: `{"gemini-flash": {"api_key": "AIza..."}}`. Never committed to git. See `models.md` § Credentials.

### Session permissions (`permission.json`)

```json
{ "path_modes": [ { "path": "~/workspace/linggen", "mode": "edit" } ] }
```

`path_modes` holds the grants of the session's own place (its skill, or home). `places`, absent until used, holds every other place's by its key (`session.md` § A turn's place). Two keys are no place: `:run` keeps a run's grants while a person holds its session, `:person` the person's while the run goes on (`session.md` § A run's session, once a person types there). Written only by the person's approvals and by a skill's, mission's or delegate's declared grants. See `permission-spec.md`.

### People (`people.json`)

```json
{
  "version": 3,
  "owner": { "mine_only": ["cfo"], "shared": { "dj": [{ "account": "u-owner" }] } },
  "roles": [
    { "id": "guest", "name": "Guest", "level": "chat", "apps": ["lingjing", "dj"], "models": ["qwen3.8-flash"], "daily_tokens": null, "default_mode": "ask", "maximum_mode": "ask" }
  ],
  "people": {
    "u-alex":  { "role_id": "family" },
    "device:<row id>": { "level": "chat" }
  }
}
```

Read and written only by `server::people`, atomically. What it means is in `permission-spec.md` § People.

- **Keyed by person, not device**: another account's id, or a signed-out phone's stamp. The owner has no entry. A person with no entry has the `guest` role.
- An entry with `role_id` takes everything from that role. One without, written before roles, keeps its own fields: `level` (read when absent), `apps` (absent: every app but `mine_only`), `models` (absent: none), `daily_tokens` (absent: no limit).
- `arrival` (`moved` or `kept`) says what became of a phone's settings when it signed in.
- `owner.shared` holds the apps shared with the household, each with the accounts that turned the share on (`skill-spec.md` § Device sync).
- A file that does not read gives every person chat, no app and no model, and is never written over.

### Accounts (`accounts/`)

`home.json` names this Mac's home account. It is written once, when the Mac is first signed in, and never changes: a second account never replaces it. The home account's data stays where each app and store always kept it; nothing moves. While there is no latch, a signed-out Mac is home. A latch that does not read makes no account home and is never written over.

`last.json` is written at a sign-out: `{ "account", "label" }`. A finished sign-in is compared with the account signed in, else `last.json`, else the home account. The same one, or a first one, is taken at once; another one waits for the person's yes, and until then nothing here changes. `account::arrival` decides it, for the web UI and `ling account login`.

Any other account — a signed-out Mac too, once a home is kept — has its own folder, `accounts/{folder}/`:

- `apps/{skill}/` for an app that declares `data: per-account` (`skill-spec.md` § Data per account): `data/`, `sync/` (an app that declares `sync`) and `cloud/`, its cloud save's ledger and facts. The home account's ledger stays `sync/cloud-{skill}.json`. A ledger names its account; one that names another is read as none.
- its part of the engine's own stores: `activity`, `quests`, `facts`, `topics`, `sync`, `media`, `welcome`, `identity`, `purchases`, `ling-events`, `moments`. `media` holds its Photos backup, records and originals; the home account's records sit in the Media pipeline's own `data/media/` and its originals in `~/Pictures/iPhone Backup`.

`{folder}` is the account's id when it is 1 to 64 of `[A-Za-z0-9_-]` and not `local` in any letter case; else `a-` and the first 16 lowercase hex digits of the id's SHA-256. A signed-out Mac's is `local`. A folder is made empty at first use, and nothing of the home account's is copied in. Only `account::data` resolves these paths; an app's command is told its own as `LINGGEN_APP_DATA`, `LINGGEN_QUESTS_DIR` and `LINGGEN_SYNC_DIR`. Who may reach what is in `permission-spec.md` § An app's data follows the account.

This machine's own perception files in `activity/` (`open-stretch.json`, `trend.json`, `conditions.json`, `present.json`) are no person's. `push/state.json` is one file for every account: each line names the account it is for.

### Met latch (`met/{agent}.json`)

`{ "at": "2026-10-09T08:30:00Z", "reason": "trigger" }`, one file per agent that declares `met_when` (`agent-spec.md` § Appearing only once met). `reason` is `trigger` (the declared skill state was seen set) or `history` (the agent already had chat history with this person). Written once and never removed by the engine: the agent stays met whatever the state later reads or who signs in or out.

### Agent notes (`notes/{agent}.json`)

```json
{ "next": 3, "notes": [
  { "id": "n2", "text": "the parcel arrives tomorrow", "written_at": 1790000000,
    "device": "Alex's Mac", "look_again_at": 1790002400 } ] }
```

At most 8 notes of 200 characters. `next` numbers the next id, never reused. A finished note is removed. `look_again_at` is cleared before that wake's turn runs, so a time fires once. Never synced to another device.

### Session metadata (`session.yaml`)

```yaml
id: sess-1700000000-abc12345
title: "Fix login bug"
created_at: 1700000000
creator: user
cwd: /Users/foo/workspace/myproject
project: /Users/foo/workspace/myproject
project_name: myproject
```

`creator`, `project`, `skill` and `mission_id` say what a session is, so no session lives under `missions/` or `skills/`. `cwd` is always written; it and `project` follow the agent as it changes folder, and `project` is absent outside a git repository.

`user_id` names the person a session was made for; absent, or this machine's own id, it is this machine's own use. `mac_account` is the account this machine stood as when the session was made; absent, it is the home account. Read together they say whose the session is (`permission-spec.md` § A session is its person's).

### Chat messages (`messages.jsonl`)

One JSON object per line, append-only.

```json
{ "agent_id": "ling", "from_id": "user", "to_id": "ling", "content": "...", "timestamp": 1700000000, "is_observation": false }
```

Optional fields, absent when they do not apply:

| Field | On | Meaning |
|:---|:---|:---|
| `client_id` | a person's row | the id the sending surface gave its bubble (`session.md` § Addressing an agent) |
| `run_id` | every row a run writes | the run (`session.md` § Runs) |
| `place` | a row of a turn | the turn's place, a skill's name or `:home` (`session.md` § A turn's place) |
| `side` | a live voice's row | `"voice"`; absent means the text side (`session.md` § Two sides and the shared view) |
| `images` | a person's row | files under the session's `images/`, named by content: PNG, JPEG, GIF or WebP, at most 8 a message, 8 MB each |
| `failed` | a tool's result | `true` when the call erred, was cancelled or refused |

A plan is a message too: `{"type":"plan","plan":{"summary":"…","status":"planned","plan_text":"…","items":[]}}`, with status `planned`, `approved`, `executing`, `completed`, `rejected` or `failed`.

`refs.jsonl` numbers what tools returned (`session.md` § Sources and pictures in answers), one line per source, picture or video: `{"id": "turn2image1", "kind": "picture", "url", "caption", …}`. A later line for the same id replaces the earlier; that is how a picture gains its kept `file` once an answer shows it, `from_url` past the session's 30 MB cap (`LINGGEN_PICTURE_CACHE_CAP`), or `failed`. Pictures are served by `GET /api/sessions/images?session_id=&name=`. All of it goes with the session folder.

Records of live runs are held in memory only and are gone after a restart, by design.

### Missions

`mission.md` and its fields are `mission-spec.md`'s. A trigger appends one line to `runs.jsonl` as `running`, rewritten once when it ends:

```json
{ "run_id": "…", "session_id": "…", "triggered_at": 1700000000, "status": "completed", "skipped": false,
  "usage": { "calls": 3, "prompt": 21000, "cached": 9000, "output": 700, "models": ["deepseek-flash"] } }
```

`usage` sums the mission engine's own model calls, not a delegated agent's. `cached` is part of `prompt`; `unreported` counts calls whose provider sent no usage; more than one model means a fallback answered. A skipped trigger has `"skipped": true` with its reason, and no session or usage. What went wrong is kept beside these (`mission-spec.md` § What went wrong in a run).

### Real-life quests (`quests/{app}.json`)

Any app may publish quests the user does in real life; readers (the Lingjing game) list every file:

```json
{ "app": "health", "quests": [ { "id": "health-workout", "period": "day", "due": true,
  "done_at": "2026-09-23T14:04:43.540Z", "reward": 20, "stamina": 30, "open": "/apps/…",
  "title": { "zh": "…", "en": "…" }, "device": "phone" } ] }
```

`period` is `day`, `week` or `once`; `done_at` is when the app saw it done (null: still to do); `open` is the page where it is done; `device` is `mac`, `phone` or `both`.

**`linggen.json` — setup milestones (开府).** The engine keeps this one (`src/server/milestones.rs`): one table of `once` quests for a new user — say a line to Yinyue, hear her voice, open CFO, play a song in DJ, pair the phone — and one daily greeting. An entry adds `how` (at most 20 words) and, for a chat row, `ask`, the line its button says. `device: pair` is listed only to a player with both devices. A minute tick checks the open ones against what the engine has seen. `done_at` of a `once` quest is stamped once and never changed. The reward written is a hint; the reader decides the real pay.

## Configuration

The first file found is read, whole: `$LINGGEN_CONFIG`, then `config/linggen.runtime.toml`, then `config/linggen.toml`. Without one the defaults hold.

Settings writes `linggen.runtime.toml`. A file that cannot load is set aside whole as `linggen.runtime.toml.unreadable-<unix secs>`, never overwritten, and `ling status` names it. A setting whose absence means "follow this version's default" is an `Explicit<T>`: what the person chose is always written, even when it equals today's default, and what they never chose is left out, so a later default moves for them alone.

## Safety

- Session ids and file names from outside reject `..`, `/` and `\`.
- A file that holds a person's choices is replaced whole (a temporary file, then a rename). One that does not read is kept or set aside, never lost.
