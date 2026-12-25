---
type: design
reader: Coding agent and Hanli
guide: |
  How Linggen is tested before and after a release — layers, tools, data.
  Brief; the scripts are the truth once built, this page is the shape.
---

# Test design

Goal: every release ships only after one automated run says it works — the
code is right, a new user's first install starts and runs, and an existing
user upgrades cleanly.

Test and gate runs opt out of telemetry and are never counted as users. A run
that forgets is caught by the engine itself (`telemetry/own_machine.rs`: cargo's
target folder, a home under a cache or temporary folder, CI, macOS in a VM); the
phone sends only from a build the App Store installed.

## Layers

| When | What | Where | Data |
|---|---|---|---|
| Every change | Unit tests | host, CI | made up in the test |
| Every change | System tests | host, CI | fixtures home + fake model |
| Before the draft | Web UI and plugin evals | host | fixtures; throwaway workspace |
| Draft → publish | Release gate: every part's tests, first install, upgrade, phone | clean macOS VMs, a container, a simulator | fixtures home |
| After deploy | Smoke on real data | Hanli's Mac, 9527 | real, read-only |

`release.sh --draft` uploads the assets, the gate tests those assets, and only a
green gate is published (`release-install.md`). Nothing reaches users before.

## 1. Unit tests

Each stack's own framework: `cargo test` (engine, memory), `node --test` (UI,
shared page helpers, skills). `./scripts/check.sh` runs them with the system
tests, and CI runs the same. `scripts/scratch-test.sh` runs the Rust ones on a
scratch home: the engine's tests read and write their home folder, and the real
one holds the owner's memory and sessions.

**Memory's contract suite** (`crates/linggen-memory/tests/contract/`) pins what
the store answers, through the real hosted router on a scratch store: every
verb, the refusals word for word where a model reads them, per-person rows,
upkeep, `/mcp`, replicas. A test embedder turns words into vectors by hashing, so
no model and no network are needed; `shipping.rs` checks that it never reaches a
normal build. A behaviour that looks wrong is pinned as it is today and changed
only on purpose. The engine's own door for the phone is tested beside its code
(`src/server/api/memory/door_tests.rs`).

## 2. System tests — hermetic, on fixtures

`tests/system` (`./scripts/check.sh system`). Each test starts its own world and
throws it away:

- **Engine**: the built `ling --web` as its own process on a random port, with
  its home and temporary folders in the test's root, a cleared environment, and
  outbound HTTP sent to a closed proxy. A guard panics before anything starts if
  a world would reach `~/.linggen` or 9527/9528, and after a passing test no log
  line or model request may name them. The whole process group is stopped, also
  when the test dies. Roots live in `/var/tmp/linggen-system-tests`: never `/tmp`
  or `$TMPDIR` (always-writable scratch to the engine, so a write would never
  ask), never inside a git repository. A failed test keeps its root; roots older
  than 3 days are swept.
- **Memory** is the store that engine hosts. Without the embedding model,
  `session_start`, `list` and MCP work, and an add or a search fails fast. The few
  tests that need rows clone the model from the machine's Hugging Face cache
  (copy-on-write; the real cache is never written). Without the model each names
  itself and is listed as SKIPPED, as in CI; `LINGGEN_SYSTEM_REQUIRE_EMBED=1`
  makes that a failure.
- **Fake model: llmposter**, a dev-dependency inside the test process (AGPL; it
  never reaches the shipped binary). Each test has its own server and reads what
  each member was actually sent; members are told apart by their system prompt.
- **Loopback stand-ins** for linggen.dev (`LINGGEN_SITE_URL`) and Google's
  live-voice tokens. The second is read only by a build with the `test-support`
  feature: a shipped `ling` has no such code.
- **The event stream**: `LINGGEN_EVENT_LOG` writes every UI event as a JSON line,
  so a test reads what a surface would see beside the rows on disk.
- **Snapshots** (insta) of each member's system prompt, thread and history. A
  change shows as a diff to review.
- **Web UI: Playwright** (`tests/e2e`, `./scripts/check.sh e2e`, not in `all`), on
  the same worlds, with the real WebRTC transport. Every test fails if a data call
  went over plain HTTP; only the page, static files and signaling may. A count
  waits for a definite turn end, never a sleep; selectors are `data-testid` or
  roles. A bug found but not fixed stays a `test.fail` with a dated note.

**Fixtures** live in `tests/fixtures/`, rendered per test: a config on the fake
model, small test skills (never a real app: it changes and has its own owner),
prewritten sessions, invented memory rows about a person called Alex. Real data
never enters this layer.

## 3. Plugin evals — `claude plugin eval`

`./scripts/plugin/plugin-eval.sh` runs Claude Code's own harness on the linggen
plugin in a throwaway workspace. It calls a real model on the signed-in account,
so it runs before a release, not on every change.

- **The door is mocked** (`plugins/linggen/evals-isolated/mocks/linggen/`), since
  a run cannot point `.mcp.json` off 9527. The hooks go to a scratch engine with
  invented rows. A unit lock (`src/server/mcp/repo_check.rs`) keeps the mocked
  tool list and server text equal to the door's own.
- **The task-wall cases** carry the engine's `RULES_BLOCK` in their system prompt,
  because an eval run loads no CLAUDE.md.
- **No Bash in runs**: the eval sandbox refuses it, so the commit case grades the
  message the agent prints. The system tests hold the hook that acts on it.
- `scripts/plugin/plugin-check.sh` holds the parity of installed copies and the
  hooks' behaviour in a real repository.

## 4. Release gate — clean Mac, Tart

`just release-gate` (`scripts/gate/`) runs on Hanli's Mac. Tart clones a macOS
image copy-on-write in about a second and is driven over SSH; Apple's licence
allows two macOS VMs per Mac, one fresh and one old-user. GitHub's macOS runners
are not clean and cannot run Tart. How to run it, its flags and its one-time
setup: `release-install.md` § Release gate.

**What a play is asked** (2026-12-25: a player met in ten minutes what every test had passed). A check is asked of
every screen and game the bot walks, never written for one old fault; what only eyes can tell is a line of
`checklist.md`, never a green. In `skills/lingjing/tools/playbot`; the phone's half is `tool/regress` of the mobile repo.

| Kind | Asked | Where |
|---|---|---|
| A. A press leaves a mark | after a press something is drawn, written or lit that was not there with nobody touching it; two moves are two pictures; a count goes down with each hit; a seal changes the beasts; a walk is not hidden behind an open panel | `arcade.mjs` (every game of the 游戏厅, another level at each size), `sense.mjs` `mark`, `trips.mjs` |
| B. Words against the state | the bar against the last Look, what falls against the weather, a pay against what came, no Chinese on an English page | `watch.mjs` (every screenshot), `sense.mjs` `sky` `pays`, `trips.mjs` |
| C. Nothing jumps | the table's ranks and his row stand where they stood at the opening, whatever lies on them; one rank, one card width; a table card in proportion to the hand; the play's box | `watch.mjs` (every move of every fight), `arcade.mjs` |
| D. Round trips | a reload, a lock, no network, another account and back: his things are there, the other's nowhere | `trips.mjs`; the phone's explorer |
| E. The senses | each seal is read from the hand model's own output with a tremble laid on (drawings, not filmed hands) | `sense.mjs` `hands` |
| F. The numbers | a middling player's share of wins a night, no blow of half a life, no chain of holds, a rest below a sitting; a loss says why | `sense.mjs`, `arcade.mjs` |
| G. Picture against name | one sheet a table, the name under the picture | `names.mjs`, read by eye |

`sense.mjs` plays the rules in a process of its own and the arcade and the trips have pages of their own, beside the
bot's plays, so they add little to its wall time. What is right to answer nothing is a row of `quiet.json` with its
reason. Each kind has its seeded faults and a control in `seeded-bugs.json`: most are the commit before the fix.

Rules for every lane:

- PASS, FAIL, GAP (could not be shown here), or REVIEW (a person's or Claude's
  reading of screenshots is due). Green means no FAIL and no REVIEW; a skipped
  lane is a GAP row, so it shows.
- A red host suite, play bot or part stops the gate before any VM boots.
- Every VM script ends with an exit line; one that dies early FAILs.
- The VM reaches the mirror and the fake model through SSH reverse tunnels, so
  nothing on the host listens beyond loopback.

**Host suites.** `check.sh all` and `check.sh e2e` on the engine commit being
released, on a scratch home. For `--draft` that commit must be the one the draft
is cut from: a different sha FAILs, a moved branch WARNs.

**灵境's play bot** (`just playbot`, in the skills repository) plays the released
skills — Linggen.app's vendored commit and the phone pack's — headless, on
scratch saves: hard checks on every tap, a layout lint, pixel baselines at phone
and Mac sizes, and a review pack answered per screenshot. `just playbot
--selftest` must catch every seeded bug.

**Parts.** Every part declares its release tests in `release-test.json` at its
root: the engine, the phone, the skills repository, and every `skills/<app>/`
(a test there fails when an app has none). A journey not built yet is `"run":
null` with a `gap`. `scripts/gate/parts.sh` is the one place that discovers and
runs them, each on a scratch home with its time limit; exit 77 is a GAP. A test
another lane runs is a pointer row, not a second run. Alone: `just release-test
[--part <name>] [--quick] [--list]`. The `release-test` skill runs it, reviews the
screenshots and reports per part.

**Linux** (`scripts/gate/linux.sh`). Each binary in a clean container (x86_64
emulated): `install.sh` into an empty home, the engine up, health, the page,
memory, `ling stop`, a wrong sha256 refused. No Docker is a GAP. Not covered:
another distribution, a model turn, an update.

**Phone ↔ Mac** (`scripts/gate/phone.sh`; alone: `--app
<linggen-X-darwin-arm64.tar.gz>`). Three things on this Mac, torn down at the end:
a local linggensite with test accounts made for the run (never the live site,
never a real account), for sign-in, signaling and the relay's vouch, with no
TURN; a fresh VM with the release Linggen.app, linggen.dev blocked; a new
simulator with a debug build of the phone, silent, with no cloud save. The phone
is driven by its own repository's tools. Pairing by code must end with the link
up and the phone at admin within 30 s, the Mac listing it as the account's own,
and no error on either side.
- **Journeys** (`phone-cases.sh`): the scripted cases, each leaving the state the next starts from. `--cases A1,B2`
  runs some; `--hold` keeps the setup up and `--attach <run>` runs cases against it.
- **Invariants** — what must hold after every step, a journey's or the explorer's; decided only in the mobile repo's
  `tool/regress/invariants.py`: another account's mark is nowhere (on screen, in the app's kept widgets, in the chat,
  in the log); no exception, overflow or red screen; no program's error text where a person reads; no ERROR or panic
  added to the Mac's log; no notice nobody asked for; no spinner past 20 s (the app waits 15 s for the link), no "connecting" past 30 s. Each account's
  mark is put where the lane can: its thread, its songs, and for the owner a session, a memory row and a task.
- **Explorer** (`phone-explore.sh` sets a cell up; `tool/regress/explore.py` walks it). A cell is account × level × link
  × phone size: A at admin, B and C at chat, read and edit; the link up, back from the background, or the Mac asleep;
  6.9″ and 6.1″ — 42 cells. In each it opens every route the app declares, then goes breadth-first from them, tapping
  what a hit test says can be tapped, in a seeded order, what no earlier cell tapped first. A finding names its seed,
  step and taps. What it never taps (money, links out, the cell's own account and pairing) is `deny.json`, with
  reasons; a tap that changes nothing is a WARN unless `quiet.json` says why it may. After the cells, every page and
  settings section of the Mac's web UI is opened as its owner, looking for the others' marks (`ui-check.mjs --walk`).
- **Coverage** (`playbot-explorer/coverage.json`, and a row): routes opened of declared, screen classes seen of those in
  the source, controls tapped of found, cells run of 42. What was not reached is a GAP row by name.
- **Review**: `playbot-explorer/` has the play bot's report shape, so 试玩台 lists it and `--verdict` reads it;
  until it is reviewed the lane is REVIEW PENDING and the gate not green.
- **How much**: all 42 cells before a release (about 3.5 hours); `--quick` (the gate's
  `--phone-quick`) is the journeys and one cell (about 25 minutes); `--explore <cells>` some; `--cases` alone, none. `PHONE_EXPLORE_STEPS`, `_DEPTH` and `_SEED` tune a cell.
- **Selftest** (the phone's `pair-selftest`; `tool/regress/selftest.py`): the clean build passes the rows the seeded bugs
  break, then each seeded bug is caught — one of them in the engine, one that only an invariant sees.
Limits: a simulator is not a phone; the sim's address is the VM's gateway, which macOS's Local Network privacy lets
through, so a Mac app that may not reach its local network still links here — the Mac app's Local Network standing is
a row of its own, read from mDNSResponder; the Mac's screen is not captured (no screen recording over SSH); the
phone's notification prompt stays on screen in the shots.

**First install** (fresh VM, no `~/.linggen`):
1. **The public paths**: the app dragged to Applications, `install.sh`, and the
   Claude Code and Codex plugins, in the orders app → script → plugin, script →
   app, and plugin → app. After each step exactly one real `ling` is on the
   machine, and `command -v ling` resolves to it. A clean Mac's git is a stub, so
   `install-plugin.sh` must see no git, take the release's bundle and raise no
   developer-tools dialog.
2. **What the app fetches by itself**: bun when no JavaScript runtime is here (a
   灵境 look must then answer), and 灵境's files that the package leaves out, all
   held within 10 minutes with none failing.
3. **A browser-style download** of the app and `ling`, with the quarantine flag
   set: curl and `install.sh` leave none, so they alone hide Gatekeeper. An asset
   that is not Developer ID signed FAILs a draft.
4. **It works**: health, the UI in a real browser, memory through the engine
   (`/mem`, `/mcp` with the catalogue's tools, `ling mem`), one chat turn on the
   fake model, no ling-mem process or binary, nothing on 9528.
5. **It asks nothing**: a macOS privacy prompt on the first-run path FAILs (`log
   stream` of tccd).

**Upgrade** (an old-user VM: an earlier release and the fixtures home with
sessions, config, saves, a memory store and the plugin):
1. `install.sh --version` brings the real install to the release. Standalone `ling
   update` and `--rollback` are tested on a copy, so a bundled binary is never
   swapped. The app's own updater asks in a native dialog and is not driven.
2. **Memory, on two kinds of baseline**, told apart by what the VM runs, never by
   a version typed in. Rows are written before the upgrade at every tier; each
   must be found by id and tier after it, a new write must land, exactly one
   backup is made, and the store lock names the engine.
   - An old `ling-mem` daemon on 9528 (up to 2.2.x): the engine takes over. The
     daemon is gone, `~/.local/bin/ling-mem` is the stand-in, `ling-mem.prev` the
     old binary.
   - An engine that hosts memory (2.3.0 on): the same store opens in place.
3. **Rollback.** Within one store schema, the older program finds every row, the
   release's included, and rolling forward takes no second backup. Across a schema
   step the older program refuses the store, by design (`memory-spec.md`): it says
   so and names the store, every store file keeps its bytes, and rolling forward
   finds every row. Whether the schema stepped is read from the store, never from
   a list of versions.
4. **A bad release**: a wrong sha256 is refused and the old binary still runs.
   `ling update --rollback` returns to the version before and back.
5. Old sessions, the old config and a chat turn on it work. `install-plugin.sh`
   retires `linggen@linggen-memory` and leaves `linggen@linggen` on the new hooks in
   both hosts. Built-in missions follow the binary.

**Not covered by the gate**: the pairing dialog on screen, the Local Network
prompt, one real Linggen Cloud turn, a first launch with no network, a walk of
every page of the Mac app in the VM.

### The one MCP door

What must hold before a release that touched `/mcp` or the plugin, on a scratch
store and a scratch home.

1. **The list.** `tools/list` on this machine is exactly the catalogue's tools, in
   its order (`src/server/mcp/catalog.rs`), built from that one table. An approved
   computer's list is the memory tools; a phone and an unpaired caller are refused,
   and so is a direct call outside the caller's view.
2. **The server text** is at most 2,048 characters in each view.
3. **Strict schemas.** A missing argument, a bad value and a field of another op
   are each refused with the form that works.
4. **The agent flow** on a fake run: a permission request before the watcher
   connects, a watch that closes early, a continuation, an unanswered request that
   becomes a deny, an outward request that takes `allow_once` or `deny` only, the
   deny floor, and a worktree that is never removed while it holds unpushed work.
5. **Usage limits**: a model that is not ready says why; a run that stops on a
   limit carries its reset time.
6. **The browser**: read, act, read again; a declined site is reported.
7. **The old plugin.** `/mcp/memory`, a retired tool name and an old shape run
   nothing and answer with the update message (retired). A repo check keeps
   retired names out of live files.
8. **Two hosts, two installs.** Claude Code and Codex, each on a clean install and
   with the old plugin still present: session start, a search, a save, a delegated
   run with a permission request, a browser read. A host that shows only a generic
   disconnect is a GAP, not a pass.
9. **The app tool** (`tests/system/app_door.rs`): read and edit actions run;
   destructive, admin and unclassed ones do not; a closed app is absent until the
   owner opens it; an approved computer never sees the tool.

## 5. Smoke on real data

`./scripts/check.sh live` against Hanli's own 9527 after every deploy: real
config, models and stores, read-only; its scratch sessions withhold the memory
tools and are deleted after. It catches what fixtures cannot: real models, real
skills, a real network. `--no-model` leaves out the cases that call a model;
`--url` and `--home` run it against a scratch engine. One case guards Ling's
answer length: a real question gets a full answer, and "hi" a short one.

## Real-model checks

Agents are not deterministic, so real models never gate a change. A small set
runs before a release and reports (the plugin evals, the smoke run); a person
reads a regression there. How she answers a person who may not be safe is scored
by hand with `tests/care/` (`agent-spec.md`).

## Not covered by automation

Real macOS grants (Photos, Full Disk Access, Automation), native dialogs, Metal
speech and embedding speed, a real phone in the hand on a real network, live
sites.
