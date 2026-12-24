---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Storage

Filesystem layout for all persistent state. No database — everything is files.

## Related docs

- `agent-spec.md`: agent lifecycle, delegation.
- `mission-spec.md`: cron-based mission system.
- `agentic-loop.md`: plan persistence, context management.
- `session.md` § Session lifecycle and storage: how sessions are kept and resumed.
- `skill-spec.md`: skill discovery paths.

## Root directories

Two-tier layout, aligned with Claude Code's `~/.claude/` + `{repo}/.claude/` convention.

| Directory | Purpose |
|-----------|---------|
| `~/.linggen/` | Global home (override with `$LINGGEN_HOME`) |
| `~/.linggen/sessions/` | All sessions (flat, creator/project tracked in metadata) |
| `~/.linggen/runtimes/claude-agent-sdk/` | Left by 2.5.1: the retired Claude Agent SDK's install and the conversations of old Claude sessions, cleared and deleted ones too (about 280 MB). Nothing reads it; the engine has no clean-up for retired folders, so it stays until removed by hand |
| `~/.linggen/workspace/` | Default working folder of a new chat (`session.md` § Default workspace) |
| `~/.linggen/memory/` | Global memory |
| `~/.linggen/missions/` | Mission definitions and run history |
| `~/.linggen/skills/{name}/` | Per-skill state |
| `{repo}/.linggen/` | Project-local settings (permissions) |

Project path encoding: `/Users/foo/project` → `-Users-foo-project` (same convention as Claude Code).

## Global state (`~/.linggen/`)

```
~/.linggen/
├── config/
│   ├── linggen.runtime.toml    # Runtime config overrides (TOML). A file that cannot load is set aside, never overwritten: linggen.runtime.toml.unreadable-<unix secs> (named by `ling status`). Written only by `Config::save_runtime`. A setting whose absence means "follow this version's default" (`[model_catalog]`) is an `Explicit<T>` (`config/explicit.rs`): what the person chose is always written, even when it equals today's default, and what they never chose is left out, so a later default can move for them and only them. No config type leaves a value out for equalling `Default` (a lock test holds it)
├── logs/
│   └── linggen-{YYYY-MM-DD}.log  # Daily rolling logs (text)
├── agents/
│   └── {name}.md                     # Global agent specs (markdown + YAML frontmatter)
├── skills/
│   ├── {name}.md                     # Flat skill files
│   └── {name}/
│       ├── SKILL.md                  # Skill definition
│       └── scripts/                  # Skill assets (optional)
├── prev/
│   └── {encoded folder}/ling.prev    # The binary before the last update/restart, for one inside an .app bundle (kept out of its seal); elsewhere ling.prev sits beside ling
├── bin/
│   └── bun                           # Pinned JS runtime for skill actions (src/js_runtime.rs); the engine fetches it when absent
├── runtime/                          # Managed Python runtime (see src/runtime.rs)
│   ├── py/                           # Pinned relocatable CPython (python-build-standalone)
│   ├── envs/{name}/                  # Named venvs: tools (yt-dlp), tts (mlx-audio)
│   ├── mlx_voice.py                  # The voice sidecar's script (speech out and in), rewritten from the binary at spawn
│   ├── tts-model.stamp               # Voice model warmed into models/hf-hub (the voice lane is ready)
│   ├── stt-model.stamp               # Hearing model (Whisper) fetched into models/hf-hub on first use (not on a Mac: it hears with Apple's recognition)
│   └── bin/ling-hear-<hash>          # A Mac's hearing helper, carried inside `ling` and put here at start (stt_apple.rs)
├── cache/
│   └── plugin-latest.json            # The published plugin version, asked for at most once in 24 h (cli.md § status); safe to delete
├── models/
│   ├── hf-hub/hub/                   # The one Hugging Face cache: Qwen3-TTS, Whisper large-v3 turbo (hearing, first use)
│   └── kokoro-voices/                # no longer used (Kokoro was removed); safe to delete
├── workspace/                        # Where a new chat works until another folder is chosen for it (made on demand)
├── sessions/                         # All sessions (user, skill, mission — flat)
│   └── {session_id}/
│       ├── session.yaml              # Session metadata (includes creator, cwd, project)
│       ├── messages.jsonl            # Chat messages, append-only (JSONL)
│       ├── usage.json                # What each model used in this session, one entry per model and billing class: calls, input/output/cache tokens and the estimate added up per call at record time (the session ledger, models.md § What a session cost)
│       ├── claude.json               # Left by a 2.5.1 Claude session (its SDK id); read by nothing, removed with the session
│       ├── refs.jsonl                # Numbered sources, pictures and videos tools returned (append-only)
│       └── images/                   # Pictures a person's messages carried, pictures Read opened, and the ones answers showed (<sha256-16>.png|jpg|gif|webp)
├── memory/                           # Global memory, hosted by the engine (memory-spec.md)
│   ├── .store.lock                   # flock held by the process that has the store open; {"pid", "port"}
│   ├── backups/takeover-<stamp>/     # Copy taken before an engine version first opens the store (14 days)
│   ├── backups/takeover-<ver>.done   # …marker: that version has taken it (`.failed` holds a failure's reason)
│   ├── .kept-writes.json             # Writes that came before the embedding model was warm, applied in order once it is
│   ├── .kept-writes.refused.json     # …ones refused when applied, with the reason
│   └── ...
├── activity/                         # Perception's record of what changed here
│   ├── {YYYY-MM-DD}.jsonl            # One day of activities (JSONL, kept 400 days)
│   ├── open-stretch.json             # The stretch of use still open, with when its page came to the front (closed on the next start)
│   ├── trend.json                    # Daily free-space samples (a fortnight)
│   └── conditions.json               # What was told per problem, and the person's answer (perception::told)
├── credentials.json                  # API keys for model providers (JSON)
├── people.json                       # What each person of the household may use here: level, apps, models, daily tokens (permission-spec.md § People)
├── accounts/                         # Whose app data is whose (permission-spec.md § An app's data follows the account)
│   ├── home.json                     # This Mac's home account, latched once: {"account": "<id>"}
│   └── {folder}/                     # Another account's own folders, made empty at its first use
│       ├── apps/{skill}/             # Its own root of an app that declares `data: per-account`
│       │   ├── data/                 # …its data of the app (`LINGGEN_APP_DATA`)
│       │   ├── sync/                 # …its sync folder, for an app that declares `sync` (`LINGGEN_SYNC_DIR`)
│       │   └── cloud/                # …its cloud save's ledger and facts (`cloud-{skill}.json`, `cloud-{skill}.state.json`)
│       ├── quests/                   # Its quests, written by its apps' commands (`LINGGEN_QUESTS_DIR`) and its phones' facts
│       ├── activity/                 # Its activity log ({YYYY-MM-DD}.jsonl)
│       ├── facts/                    # Its phones' facts ledgers ({device}.json)
│       ├── topics/                   # Its retained device topics ({topic}/{op}.json)
│       ├── sync/                     # Its skill-sync ledgers ({skill}.json)
│       ├── welcome/                  # Its first-open welcome on this Mac (welcome.json: stage, asked; session.md § A first open on the Mac)
│       ├── purchases/                # The Linggen Cloud purchases Ling thanked, or found already made (thanks.json; session.md § A confirmed purchase on the Mac)
│       ├── ling-events/              # What Ling is still to say of the app and the account, and what she said once (events.json; session.md § Ling speaks first on the Mac)
│       ├── leave-alone/              # What it asked not to have brought up, and what its phones promised to ask (list.json; agent-spec.md § What is left alone)
│       ├── moments/                  # App moments kept past a restart, waiting for Yinyue to tell (moments.json), and the keys of those she told (said.json; agent-spec.md § App moments)
│       └── media/                    # Its Photos backup: records (manifest, archive ledger, delete queue, staging/) and backup/ (the originals)
├── permissions.json                  # (legacy, ignored — see permission-spec.md)
├── missions/
│   ├── {mission_id}/
│   │   ├── mission.md                # Mission definition (markdown + YAML frontmatter)
│   │   └── runs.jsonl                # Mission run history (JSONL)
│   └── {skill}:{name}/               # A skill mission's user side (its mission.md is in skills/{skill}/missions/{name}/)
│       ├── user.json                 # The user's on/off + schedule over the file's defaults (unreadable: the mission stays off; the next choice moves it aside as user.unreadable-<secs>.json)
│       └── runs.jsonl                # Mission run history (JSONL)
├── quests/
│   └── {app}.json                    # Real-life quests an app publishes; linggen.json = setup milestones
├── welcome/
│   └── welcome.json                  # The home account's first-open welcome (server/welcome.rs; session.md § A first open on the Mac)
├── purchases/
│   └── thanks.json                   # The home account's purchases thanked or found already made (account/purchase.rs; session.md § A confirmed purchase on the Mac)
├── ling-events/
│   └── events.json                   # The home account's events waiting for Ling's line, at most 30 minutes, and the keys said once (server/ling_events; session.md § Ling speaks first on the Mac)
├── leave-alone/
│   └── list.json                     # The home account's own list (agent-spec.md § What is left alone)
├── last-version.json                 # The newest version that started on this Mac, for the line on an update
├── moments/
│   └── moments.json                  # The home account's app moments kept past a restart: those whose app keeps them past 15 minutes (server/yinyue_moments/kept.rs; agent-spec.md § App moments)
├── notes/
│   └── {agent}.json                  # An agent's own open notes, with their look-again times (agent-spec.md § Notes — her own, in front of her next time)
├── met/
│   └── {agent}.json                  # The one-way "met" latch of an agent that appears only once met (agent-spec.md)
├── senses/
│   └── weather.json                  # The weather sense: the place (typed, or found by IP: auto), the off switch, the last reading (skill-spec § Senses)
├── ling.pid                          # Daemon PID
└── ling.log                          # Daemon stdout
```

All sessions live in one flat directory. The `creator`, `project`, and `skill` fields in `session.yaml` provide the metadata for filtering, grouping, and display. No session files under `missions/` or `skills/` — those directories hold definitions only.

### Large downloads

The local voice model downloads in the background when the person chooses
it; hearing is fetched on first use. Existing weights are kept. Pictures are
Linggen Cloud's (`models.md`): nothing is downloaded for them.

- **When.** Python and the `tools` venv start at boot. A chosen local lane
  starts at once, subject to the lane gate and the download slot. Settings →
  Models first shows the lane's needs (memory, free disk) beside this Mac's
  and asks; a lane the gate refuses cannot be chosen (`runtime::lane_views`,
  carried on the option by `/api/uses`).
- **One at a time.** Every download holds the runtime's download slot.
- **What.** Python + `tools`; the voice lane (`tts` venv + Qwen3-TTS, ~2.5 GB; its hearing model, Whisper, ~1.6 GB, is fetched on first use, not at boot);
  a requested lane runs where the lane gate admits it, pet on or off.
- **A model fetch is one function.** The voice and hearing models
  are fetched from the Hub by `hf_fetch::fetch` (rows of `runtime::HUB_MODELS`,
  started only by `ensure_hub_model`). The library's own fetch is tried again
  after growing pauses (5, 15, 45, 120 s) when the trouble is transient (Hub
  answered oddly, connection, 429/5xx); no disk, 401/403/404 and a user's own
  `HF_ENDPOINT` refusing stop at once. Nothing already in the cache is
  deleted. After the third failure the engine lists the model's files from the
  Hub (at revision `main`) and GETs the missing ones itself into the cache
  layout, then the library's offline lookup confirms (a workaround for the
  library's metadata step, seen failing 2026-11-22). What failed, and whether
  trying again helps, is told in one line (`hf_fetch::Note`).
- **Loading stays with use.** A download never loads a model: the voice
  sidecar loads only when the pet is on. Until a model is on disk its user
  falls back (`say`).
- **Failure.** A chosen lane's fetch (the voice) is one attempt, as
  hearing's is: it ends ok or failed, and the Models page's Retry starts the
  next; a second ask while one runs starts
  nothing. Boot's own stages stop on low disk until next boot and retry other
  failures three times with backoff. Hugging Face pulls
  resume; release assets resume from `.part` and are SHA-256 verified.
- **Progress** rides the retained `tasks`/`runtime` topic; `waiting_for_quiet`
  marks a stage queued for a quiet moment. For a chosen lane, `/api/uses`
  carries its fetch state (waiting for the slot, downloading with the model's
  bytes in the cache against the Hub listing's total — `hf_fetch::landed` —
  or failed with the fetch's words); the Models page reads it every 2 s while
  one runs.

**Asset packs.** A skill's heavy files that its install left out
(`app.assets`, `doc/asset-pack-spec.md`) are fetched into
`~/.linggen/assets/sha256/<hash>.<ext>` — by content, shared by every skill
and every version of one, written to `<hash>.<ext>.part` and renamed once the
size and SHA-256 match. Four at a time, lowest `order` first, in the
background after the skills load; failures back off to 10 minutes and retry
for as long as the engine runs. Once at start-up, objects no installed
skill's manifest lists are removed.

Ollama models are the user's own pulls, not managed here. Memory's
embedding model loads from the Hugging Face cache on its first use.

Outside `~/.linggen`: when a real `ling-mem` binary is at
`~/.local/bin/ling-mem`, the engine keeps it as `ling-mem.prev` and puts a
shell stand-in there that runs `ling mem` (memory-spec.md).

## Project-local state (`{repo}/.linggen/`)

Project-specific state lives inside the repo, not in `~/.linggen/`.

```
{repo}/.linggen/
└── (reserved for future project-specific config)
```

Note: `permissions.json` is no longer used at project level. Permissions are session-scoped — see `permission-spec.md`.


## Data formats

### Credentials (`credentials.json`)

```json
{
  "gemini-flash": { "api_key": "AIza..." },
  "groq-llama": { "api_key": "gsk_..." }
}
```

Stored at `~/.linggen/credentials.json`. Keyed by model `id` from `linggen.toml`. Never committed to git. See `models.md` → Credentials.

### Session permissions (`permission.json`)

```json
{
  "path_modes": [
    { "path": "~/workspace/linggen", "mode": "edit" }
  ]
}
```

Stored at `~/.linggen/sessions/{session_id}/permission.json`. Per-session, cleared on session end. `path_modes[]` is the grant table of the session's own place (its skill, or home); `places` (absent until used) holds every other place's table by its key, `{"zz-game": [{path, mode}]}` (`session.md` § A turn's place). Two keys are no place: `:run` keeps a run's grants while a person holds its session, `:person` the person's while the run's caller goes on with it (`session.md` § A run's session, once a person types there); `params.typed_over_run_of` in `session.yaml` names the run's agent meanwhile. Only explicit user approvals, mission frontmatter, and skill frontmatter write to it. See `permission-spec.md` for the full model.

There is no `[permissions]` block in `linggen.toml` and no project-level `permissions.json`. The engine's hardcoded deny floor is baked into the binary, not user-configurable.

### People (`people.json`)

```json
{
  "version": 3,
  "owner": { "mine_only": ["cfo"], "shared": { "dj": [{ "account": "u-owner" }] } },
  "roles": [
    { "id": "guest", "name": "Guest", "level": "chat", "apps": ["lingjing", "dj"], "models": ["qwen3.8-flash"], "daily_tokens": null, "default_mode": "ask", "maximum_mode": "ask" },
    { "id": "family", "name": "Family", "level": "chat", "apps": [], "models": ["qwen3.8-flash"], "daily_tokens": null, "default_mode": "auto", "maximum_mode": "auto" }
  ],
  "people": {
    "u-alex":  { "role_id": "family" },
    "device:<row id>": { "level": "chat" }
  }
}
```

Stored at `~/.linggen/people.json`; read and written only by `server::people`, atomically, one writer. Keyed by person as `server::person::Person` writes one: another account's id, or a signed-out phone's stamp. A key is not a device: two phones of one account are one entry. `roles` are the owner's editable roles (seeded with Guest and Family when absent; `guest` is the fallback and cannot be deleted; a role given to someone cannot be deleted). A person's row with `role_id` takes everything from that role; a row without one (written before roles) keeps its own fields, read as below; a person with no row gets the `guest` role. `level` is chat, read or edit (read when absent; admin is the owner's alone); `apps` is a list, or absent for every app but those in `owner.mine_only` — either way only apps their account reaches (`permission-spec.md` § An app's data follows the account); `models` are ids of this machine's models their turns may run on (absent or empty: none); `daily_tokens` limits what their turns use on those models (absent: no limit; the count is `token_usage.json`'s, by person, the day turning at UTC midnight); `arrival` (`moved` or `kept`, set when a phone signed in, cleared by the owner) says what became of the phone's settings. The owner has no entry. `owner.shared` holds the apps shared with the household, each with the accounts that turned its share on (absent: none; `skill-spec.md` § Device sync, *Share*); one counts only while this machine is signed in to that account. A file of version 1 or 2 whose Guest is exactly the preset of then (Lingjing alone) is read with DJ added, and its next write is version 3, so this happens once; an edited Guest is left as it is. A file that does not read gives every person chat, no app and no model, and is never written over.

The file is made on its first read from the device rows of `paired-devices.json`: a person's `level` is the lowest any of their rows held (a row with none held read). The rows' old `permission` field is then cleared and read by nothing.

### Accounts (`accounts/`)

`home.json` names this Mac's home account: written once, when it is absent and the Mac is signed in (at engine start, at sign-in, or at the first question of whose data an app's is), and never changed after; a second account never replaces it. The home account's data of every app stays where the app keeps it (its folder's `data/`, its declared `sync.dir`); nothing moves when the latch is written. While no latch is kept, a signed-out Mac is home. A latch that does not read makes no account home and is never written over.

Any other account — a signed-out Mac too, once a home is kept — has its own root of an app that declares `data: per-account` (`skill-spec.md` § Data per account): `accounts/{folder}/apps/{skill}/`, with `data/` and `sync/`. `{folder}` is the account's id when it is 1 to 64 of `[A-Za-z0-9_-]` and not `local` in any letter case, else `a-` and the first 16 lowercase hex digits of the SHA-256 of the id's UTF-8 bytes; a signed-out Mac's is `local`. Beside its app roots the account keeps `accounts/{folder}/quests/`, its apps' quests. An app's cloud save is the account's too (`skill-spec.md` § Cloud): its files are the account's `data/`, and its ledger and facts are kept in the root's `cloud/` (the home account's stay `sync/cloud-{skill}.json` and `.state.json`); each names its `account`, and one that names another account is read as none. Resolved only by `account::data`; each folder is made, empty, at the account's first use, and nothing of the home account's is copied in. A command run for an app is told its account's folders as `LINGGEN_APP_DATA`, `LINGGEN_QUESTS_DIR` and (an app that declares `sync`) `LINGGEN_SYNC_DIR` (`skill-spec.md` § Data per account); for the home account these name its existing places.

The engine's own stores that carry a person's data — `activity/`, `quests/`, the Photos backup, the skill-sync ledgers in `sync/`, `facts/`, `topics/`, `welcome/`, `purchases/`, `ling-events/`, `leave-alone/`, `moments/` — keep each account's part apart. The home account's stay where they always were (the Photos records in the Media pipeline's own `data/media/`, the originals in `~/Pictures/iPhone Backup`); any other account's are `accounts/{folder}/{activity,quests,facts,topics,sync,media,welcome,purchases,ling-events,leave-alone,moments}/`, made empty by their first writer, nothing of the home account's copied in. Resolved only by `account::data::store` (`permission-spec.md` § An app's data follows the account). Beside the home account's log this machine keeps its own perception files (`open-stretch.json`, `trend.json`, `conditions.json`, `present.json`), which are no person's. `push/state.json` stays one file for every account: each waiting line names the account it is for (`"account"`, absent for the home account's), and only that account's phones are rung.

### Met latch (`met/{agent}.json`)

```json
{ "at": "2026-10-09T08:30:00Z", "reason": "trigger" }
```

One file per agent that declares `met_when` (`agent-spec.md` § Appearing only once met). `reason` is `trigger` (the declared skill state was seen set) or `history` (the agent already had chat history with this person when the engine started). Written once, atomically; never rewritten and never removed by the engine — the agent stays met whatever the skill's state later reads or who signs in or out (signed out it is away, still met).

### Agent notes (`notes/{agent}.json`)

```json
{ "next": 3, "notes": [
  { "id": "n2", "text": "the parcel arrives tomorrow", "written_at": 1790000000,
    "device": "Alex's Mac", "look_again_at": 1790002400 } ] }
```

One file per agent that writes notes (`note_write`), rewritten whole and
atomically under one lock. `next` numbers the next id (never reused). A
finished note is removed. `look_again_at` (unix seconds) is cleared, and the
file saved, before that wake's turn runs, so a time fires once. At most 8
notes of 200 characters. Never synced to another device.

### What is left alone (`leave-alone/list.json`)

```json
{ "v": 1,
  "topics": [{ "id": "q…", "topic": "the exam", "words": ["exam", "考试"], "no": "never", "at": "2026-12-20T10:00:00.000Z" }],
  "gone": ["q…"],
  "promises": [{ "id": "p…", "about": "the dentist", "words": ["dentist"], "day": "2026-12-25", "hour": 18, "by": "ling", "asker": "<device id>" }],
  "hardOn": "2026-12-20", "askedOn": "2026-12-20" }
```

One file per account, written whole (`leave_alone/record.rs`, the one place
that opens it). `no` is `never`, `notNow` or `asked`. An id is never used
twice; one in `gone` is lifted, edited or withdrawn. A file that does not read
is an empty list, moved aside as `list.json.unreadable-<secs>` by the next
write. Its contents are never logged. The phone holds the same document
(`webrtc-spec.md` § What is left alone).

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

A session made for another person keeps them in `user_id` (`consumer_user_id` on older files); none, or this machine's own id, is this machine's own use. `mac_account` is the account this machine stood as when the session was made — `{account: <id>}`, or `local` signed out — written by the store as the session is made and never changed; it is absent for the home account, and on every session kept before it existed, which are the home account's. Whose a session is, the two read together, is decided in `server::day_session::may_enter` (`permission-spec.md` § A session is its person's).

All sessions live at `~/.linggen/sessions/{id}/` — no path reconstruction needed. `cwd` is always written (a file without one is read as its project, its skill's folder, or `~/.linggen/workspace`, and gains it on its next write). `cwd`, `project`, and `project_name` are updated dynamically as the agent changes directories. `project` and `project_name` are null when in home mode (no git repo detected).

### Chat messages (`messages.jsonl`)

One JSON object per line, append-only.

```json
{ "agent_id": "ling", "from_id": "user", "to_id": "ling", "content": "...", "timestamp": 1700000000, "is_observation": false }
```

A person's row may carry `client_id` — the id the sending surface gave its bubble (see `session.md` § Addressing an agent).

Every row a run writes (its calls, their results, its words and reply, its error line, its plan) carries `run_id` — the run that wrote it (see `session.md` § Runs). A person's row has none. Rows written before 2026-10-22 have none.

A row saved while a chat, Yinyue, light or relayed turn runs carries `place` — the turn's place, a skill's name or `:home` (`session.md` § A turn's place). A row without one is the session's own place; today every turn of a session stands there.

A row written by the voice in a live talk (what she said, heard, and her `text_side` calls and results) carries `"side": "voice"` (`session.md` § Two sides and the shared view). The text side's rows carry none, as every row before 2026-12-07 reads: absence means the text side. Read through `ChatMsg::side()` alone.

A person's row that carried pictures names them: `"images": ["3f2a…9c.png"]`, files under the session's `images/` (named by content; PNG, JPEG, GIF, WebP; at most 8 a message, 8 MB each — anything else isn't kept). The state endpoints hand each as a URL, `GET /api/sessions/images?session_id=&name=`, fetched over the data channel. Rows before 2026-10-19 kept none.

`refs.jsonl` is the session's table of numbered results (`session.md` § Sources and pictures in answers): one line per source or picture a tool returned — `{"id": "turn2image1", "kind": "picture", "url", "caption", "name"?, "price"?, "page"?}` (a source: `kind: "source"`, `url`, `title`; a video: `kind: "video"`, `url` its watch page, `title`, `thumb` its still, `embed`, `channel`?, `duration`?; a found picture also carries `page` and the page's `title`). A later line for the same id replaces the earlier, which is how a picture's (or a video's still's) cache state is written: `"file": "<sha256-16>.jpg"` once kept under `images/` (an answer showed it; scaled to ≤1000 px, named by the downloaded content, so one picture behind two addresses is one file), `"from_url": true` past the session's 30 MB cap (`LINGGEN_PICTURE_CACHE_CAP` overrides), `"failed": true` when the download failed. A screenshot, a drawn picture (`GenerateImage`) or a picture file `Read` opened (its copy as sent to the model, ≤1568 px; caption = file name) is written with its `file` at once and no `url`. A tool result's turn number is one past the highest in the file. The state endpoints hand out what an answer's numbers resolve to as `refs`; a picture's `src` is the kept copy's `GET /api/sessions/images` URL. All of it goes with the session folder.

A tool's result row (`Tool <name>: …`, an observation) carries `"failed": true` when the call did not succeed — an error, a cancel, a refusal; absent otherwise. Rows written before 2026-10-06 have none: their status is read from the text — the engine's error forms and each refusal it saved (`run_calls.rs` `LEGACY_FAILED_OPENINGS`).

### Agent run records (in-memory)

Agent run records (`AgentRunRecord`) are held in-memory only — they track live and recent runs for cancel/status operations. Lost on server restart by design (no cleanup needed). Not persisted to disk.

### Mission (`mission.md`)

Markdown file with YAML frontmatter, shaped like `SKILL.md`. Stored at `~/.linggen/missions/{id}/mission.md`, with optional `scripts/` and `assets/` subdirs alongside. See [`mission-spec.md`](mission-spec.md) for the authoritative field reference.

```markdown
---
name: ci-watcher
description: Check CI/CD status every 30 minutes and report issues.
schedule: '*/30 * * * *'
catchup_hours: 24
enabled: true
agent: ling
cwd: /path/to/project
kickoff:
  - "Check CI/CD status and report any issues."
allowed-tools: [Read, Bash, Task]
permission:
  paths:
    - { path: /path/to/project, mode: edit }
  warning: ""
---

Check CI/CD status and report issues.
```

Core frontmatter fields: `name`, `description`, `schedule` (5-field cron), `catchup_hours` (optional), `enabled`, `agent` (optional), `cwd`, `model` (optional), `kickoff` (optional), `allowed-tools`, `permission` (per-path `paths`, each `{path, mode}`, plus `warning`). See [`mission-spec.md`](mission-spec.md) for the authoritative field reference. Legacy `permission_tier`, mission `policy`, single top-level `permission.mode`, and `mode: agent|script|app` are **no longer converted** — a file still using them loads with no permission grants and must be rewritten to the per-path shape.

The markdown body is the mission prompt (step-by-step instructions for the agent). Multiple missions can be active simultaneously — each in its own directory.

### Mission sessions

Mission sessions are stored in `~/.linggen/sessions/` alongside all other sessions. The `creator: mission` and `mission_id` fields in `session.yaml` identify them as mission-created. Mission definitions and run history remain in `~/.linggen/missions/{mission_id}/`.

### Mission run history (`runs.jsonl`)

```json
{ "run_id": "mission-run-1700000000-a1b2c3d4", "session_id": "sess-1700000000-abc12345", "triggered_at": 1700000000, "status": "completed", "skipped": false }
```

A run is appended as `running` and rewritten once when it ends: its status, and `usage` — what the run spent, summed over the mission engine's model calls (compaction included; a delegated agent's calls are not):

```json
{ "run_id": "…", "session_id": "…", "triggered_at": 1700000000, "status": "completed", "skipped": false,
  "usage": { "calls": 3, "prompt": 21000, "cached": 9000, "output": 700, "models": ["deepseek-flash"] } }
```

`cached` is a part of `prompt`. `unreported` (omitted when 0) counts calls whose provider sent no usage — the sums miss those. More than one model means a fallback answered. Skipped triggers (agent busy / daily cap) are logged with `"skipped": true`, no `session_id` and no `usage`. A finished run may also keep what went wrong in it — `failures`, `failure_count`, `hit_limit`, `error` — `attended`, and `catchup` (started by the catch-up sweep); all omitted when empty (`doc/mission-spec.md` § What went wrong in a run).

### Real-life quests (`quests/{app}.json`)

Any app may publish quests the user does in real life; readers (the Lingjing game) list every file:

```json
{ "app": "health", "quests": [ { "id": "health-workout", "period": "day", "due": true,
  "done_at": "2026-09-23T14:04:43.540Z", "reward": 20, "stamina": 30, "open": "/apps/…",
  "title": { "zh": "…", "en": "…" }, "device": "phone" } ] }
```

`period` is `day`, `week` or `once`; `done_at` is when the app saw it done (null = still to do); `open` is the page where it is done; `device` is `mac`, `phone` or `both`.

**`linggen.json` — setup milestones (开府, 2026-11-02).** The daemon keeps this one (`src/server/milestones.rs`): one static table of `once` quests — say a line to Yinyue (`linggen-chat`), ask her for today's news and see her search (`linggen-ask-news`), hear her voice, open CFO (`cfo-open`), play a song in DJ (`dj-play`), open Health on the phone (`health-open`), allow notifications on the phone (`linggen-notify`), a first Shifu scan (`shifu-scan-first`), show her a picture (`linggen-image`), and pair the phone with the Mac (`linggen-pair`, device `pair`: listed only to a player with both). Each entry carries `title`, `how` (怎么做, ≤ 20 words), `device` (`mac` · `phone` · `both` = either · `pair`), `open` (the page; an app's from its SKILL.md `app.entry`), and for chat rows `ask` (the line its button says to Yinyue; empty = open a box to her). A minute tick checks the open ones and writes atomically (temp + rename). They are seen by daemon state, by general sightings (a person's message to an agent and whether it carried a picture, a tool an agent ran — both read off the event stream — an app's entry page or an audio file served), by another app's own row ever done (`apple-shifu.json` `shifu-scan`), or by a phone fact. Every milestone has an entry; `done_at` is stamped once and never changed; the words follow the table on every tick, while `done_at`, pay and unknown fields are kept. Retired ids leave the file (`RETIRED`); entries it doesn't know are kept. Reward 50 / stamina 20 each; the reader decides the real pay.

### Plan messages (in `messages.jsonl`)

Plans are persisted as JSON messages inlined in the session's `messages.jsonl` — no separate plan files.

```json
{"type":"plan","plan":{"summary":"Refactor auth module","status":"planned","plan_text":"# Refactor auth module\n\n1. Read existing auth code\n2. Implement JWT validation\n3. Add tests","items":[]}}
```

Status values: `planned`, `approved`, `executing`, `completed`, `rejected`.
The UI renders these as PlanBlock components via `tryRenderSpecialBlock`.

## Configuration

Search order for `linggen.toml`:
1. `$LINGGEN_CONFIG` env var
2. `./linggen.toml` (working directory)
3. `~/.config/linggen/`
4. `~/.local/share/linggen/`

## Implementation

| Module | Responsibility |
|--------|---------------|
| `paths.rs` | All `~/.linggen/` path constants |
| `project_store/mod.rs` | Projects, agent overrides |
| `project_store/missions.rs` | Global mission store (CRUD, cron, run history) |
| `project_store/runs.rs` | Run records (in-memory CRUD) |
| `project_store/path_encoding.rs` | Path → directory name encoding |
| `state_fs/sessions.rs` | Sessions, chat messages (CRUD) |
| `state_fs/mod.rs` | Workspace-level state files |
| `engine/plan.rs` | Plan lifecycle (finalize, emit events) |
| `config.rs` | Config loading/saving |
| `logging.rs` | Log file rotation |

## Safety

- **Path traversal**: Session IDs and state file names reject `..`, `/`, `\\`.
- **Append-only messages**: Chat history uses JSONL — concurrent appends are safe.
- **No overwrites on history**: Missions and runs create new files; never overwrite old ones.
