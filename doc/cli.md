---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# CLI Reference

The `ling` binary — Linggen AI coding agent.

## Related docs

- `doc/agent-spec.md`: tool contract, safety rules.
- `doc/agentic-loop.md`: runtime design, loop behaviour.
- `doc/product-spec.md`: product goals, interaction modes, UX.

## Quick reference

```
ling                              # Start background daemon + open browser (default)
ling --port 8080                  # Custom port
ling --root /path/to/project      # Custom workspace

ling stop                         # Stop background daemon
ling status                       # Show agent status (--plugins: the plugin in each host only)
ling doctor                       # Full health diagnostics

ling auth login                   # Sign in with ChatGPT subscription
ling auth logout                  # Clear ChatGPT tokens
ling auth status                  # Check auth status

ling install                      # Install/update ling
ling update                       # Update ling, restart a running engine (keeps ling.prev)
ling update --rollback            # Swap back to ling.prev
ling restart --binary PATH        # Restart the running engine on a build; interrupted sessions continue
ling init                         # Set up ~/.linggen (on a Mac, the default skills too)
ling skills add/remove/list/search
ling mem <verb>                   # Memory's data verbs (search, add, list, days, …)
ling mem scan 2026-11-14          # One day's session logs → the scan candidates file
ling open-lan on|off|show         # Let anyone on this network in as the owner (a shared box)
```

## Subcommands overview

| Command | Purpose | Needs full runtime? |
|:--------|:--------|:--------------------|
| *(none)* | Background daemon + open browser | No |
| `stop` | Stop background daemon | No |
| `status` | Show agent server status | No |
| `doctor` | Diagnose installation health | No |
| `init` | Bulk-install skills from `linggen/skills` | No |
| `install` | Install/update the ling binary | No |
| `update` | Update the ling binary; `--rollback` swaps back | No |
| `login` | Set up remote access via linggen.dev | No |
| `auth login` | Sign in with ChatGPT subscription | No |
| `auth logout` | Clear ChatGPT OAuth tokens | No |
| `auth status` | Show ChatGPT auth status | No |
| `account login` | Billing sign-in to linggen.dev (`~/.linggen/account.toml`) | No |
| `account logout` | Remove account.toml | No |
| `account status` | Show subscription + trial status | No |
| `skills` | Manage skills (add/remove/list/search) | No |
| `claude` | Run Claude Code on Linggen's models | No (needs the daemon) |
| `mem` | Memory's data verbs; `scan` walks session logs | No |
| `open-lan` | The open-network switch: `on`, `off`, `show` | No (asks the daemon when it runs) |

"Needs full runtime" means the command initialises tracing, `AgentManager`, database, and skill loading. Lightweight commands only load `Config`.

---

## Default (bare `ling`)

Start a background daemon and open the Web UI in the browser.

```
ling [OPTIONS]
```

| Flag | Description |
|:-----|:-----------|
| `--root <PATH>` | Workspace root (default: detect `.git`) |
| `--port <PORT>` | Server port (default: `server.port` from config) |
| `--dev` | Dev mode: proxy static assets to Vite dev server |

When no flags are given, `ling` spawns a detached background daemon and opens the browser. The terminal returns immediately.

- Writes PID to `~/.linggen/ling.pid`.
- Daemon stdout/stderr goes to `~/.linggen/ling.log`.
- Polls TCP connect (up to 3 s) and reports readiness.
- Opens `http://localhost:<PORT>` in the default browser.

## stop

Stop the background daemon.

```
ling stop
```

Reads PID from `~/.linggen/ling.pid`, sends `SIGTERM`; if still running after 500 ms, sends `SIGKILL`. Removes the PID file.

## status

Show agent server status.

```
ling status
```

Prints: version, config path, agent server port + running state, workspace root, model count, agent count, and memory: the engine that serves it (from the store lock), the store backup and the store. A `Plugins:` part lists each host that has the Linggen plugin with its version and whether it is the newest published (one behind is a `[WARN]` naming `ling update`); a machine with no plugin has no such part. `ling status --plugins` prints that part alone (`/linggen:status` reads it).

The published plugin version is what the plugin installer would bring: `plugins/linggen/VERSION` on this repo's main branch (the hosts' marketplace), or, on a machine without git or with `LINGGEN_RELEASE_BASE` set, the latest release's manifest version. It is asked for at most once in 24 hours, and again when the engine's version changes (`cli/published_plugin.rs`, kept in `~/.linggen/cache/plugin-latest.json`); the request carries nothing about the machine. With no answer within 4 s nothing is said: the plugin is compared with the engine's own version. A plugin at or ahead of the published one (a development checkout) is never replaced.

While the open-network switch is on, `ling status` and `ling doctor` print one `[WARN]` line: anyone on this network can use this Linggen, and `ling open-lan off` turns it off.

## doctor

Print a diagnostic checklist of the installation.

```
ling doctor
```

Checks (each prints `[OK]`, `[FAIL]`, or `[INFO]` with ANSI colours):

1. Binary version
2. Config file path
3. Workspace root detection
4. Agent server port reachability (TCP probe, 1 s timeout)
5. Model connectivity (Ollama `/api/tags`, OpenAI `/models`)
7. Skills directories (global + project)
8. Agent definition files count
9. Log directory exists and is writable

---

## init

Set up `~/.linggen`: folders, agents, built-in missions, a default config, and the default skills.

```
ling init [OPTIONS]
```

| Flag | Description |
|:-----|:-----------|
| `--global` | Install to `~/.linggen/skills/` (default: project `.linggen/skills/`) |

The default skills depend on the OS (`cli/init.rs` `default_skills`, the one place that says so; an engine's first start with no skill goes by it too):

- **Mac:** every skill of the `linggen/skills` GitHub repository. Says it is downloading before it starts (the archive is large), downloads the repository as a ZIP and extracts each folder that holds a `SKILL.md`.
- **Linux:** none (Hanli, 2026-12-21: the engine there is a server, the skills are apps for a person's own computer). Nothing is downloaded. `ling skills add <name> --global` installs one, with `--force` updates it; folders already there are left as they are.

Then runs the install script of each installed skill that declares one; the retired `ling-mem` folder (left by installs older than 2.3) is neither run nor warned about, and stays on disk; a folder without `SKILL.md` is not a skill.

## install

Install or update a standalone `ling` binary. On Mac, this refuses inside an app bundle: Linggen.app updates itself.

```
ling install
```

Fetches `manifest.json` from the latest GitHub release (linggen.dev `/dl`
when GitHub is unreachable), downloads the platform tarball, checks its
sha256 against the manifest, and installs it the same way as `update`.

## update

Update a standalone `ling` binary to latest. On Mac, this refuses inside an app bundle, including with `--rollback`.

```
ling update
ling update --rollback
```

- Skips when already up to date.
- Keeps the replaced binary as `ling.prev` beside `ling`. The new one goes in
  by rename (a fresh inode, never a copy over a live file).
- Keeps the new binary only if `ling --version` answers within 60 s (a new
  file's first run waits on the macOS scan); else puts `ling.prev` back and
  fails. A sha256 mismatch fails before anything
  is touched.
- `--rollback` swaps `ling` and `ling.prev` (run it again to return), and
  refuses when `ling.prev` is missing or doesn't start. If the engine now in
  place does not host memory (`ling mem --help` fails) and
  `~/.local/bin/ling-mem` is the stand-in, `ling-mem.prev` is renamed over it
  before that engine starts; the same when a restart rolls back.
- After either swap, an engine running from this `ling` (a `ling --web`
  process at this path) is stopped and started again with its own arguments
  and working directory — no browser — so the swapped-in version serves. If
  it gives no `/api/health` within 60 s, `ling.prev` is swapped back and the
  engine started on that. An engine from another path (Linggen.app's own
  `ling`) is left alone and named in the output.
- Then the plugin step (not on `--rollback`), whether or not the binary changed:
  every coding host (Claude Code, Codex, Antigravity) whose Linggen plugin is
  older than the published one (§ status; not known: than the engine now
  installed) — or has only the retired
  `linggen@linggen-memory` — gets the installer, once for all of them:
  `curl -fsSL https://linggen.dev/install-plugin.sh | bash -s -- --hosts <list>`
  (the address is fixed; `LINGGEN_RELEASE_BASE` is passed on in the
  environment). A host with no plugin is not touched or mentioned. One line
  per host, then one line to restart the hosts. A failure is one line with
  that command; the binary update stands. Which hosts have the plugin, and at
  which version, is `host_plugins.rs` (each host's own record).

## restart

Restart the running engine on a build, from inside one of its sessions
(`background-tasks-spec.md` § Engine restart).

```
ling restart --binary target/fast/ling [--wait 120]
```

- The engine first waits up to `--wait` seconds for other sessions' turns to
  finish, then records sessions with a running turn or background work
  (missions left out) and starts a detached helper.
- The helper runs the build at its own path with the engine’s existing arguments;
  it does not modify the installed binary or CLI link. It refuses a build that
  does not answer `--version` and falls back to the original executable if the
  build gives no `/api/health` within 60 s. How it went is in
  `~/.linggen/restart/status.json`, its log in `restart/helper.log`.
- The calling session is the one in `LINGGEN_SESSION_ID`, which Linggen sets
  in its agents' shells. It, and every session the restart interrupted,
  continues in a turn of its own once the engine is back.

## Release override

`LINGGEN_RELEASE_BASE=<url>` replaces GitHub and the linggen.dev mirror for
installers and updaters (see [Release and install, Part 1](release-install.md#part-1--distribution-what-ships-how-it-installs-how-it-upgrades)). It is how the release gate
installs and upgrades from a draft before it is published.

The base serves one release per repo, as `gh release download` writes it:

```
<url>/<owner>/<repo>/<asset>              manifest.json, *.tar.gz, *.sha256
<url>/<owner>/<repo>/release.json         {"tag_name", "assets": [{"name"}]}
                                          (linggen, linggen-releases)
```

The sha256 check stays and becomes mandatory (a manifest without one is
refused); a failed fetch is an error, never a fallback to GitHub.

---

## skills

Manage skills (install, remove, list, search).

```
ling skills <SUBCOMMAND>
```

### skills add

```
ling skills add <NAME> [OPTIONS]
```

| Flag | Description |
|:-----|:-----------|
| `--repo <URL>` | GitHub repository (default: `linggen/skills`) |
| `--ref <REF>` | Git ref / branch / tag (default: `main`) |
| `--global` | Install to `~/.linggen/skills/` |
| `--force` | Overwrite existing installation |

### skills remove

```
ling skills remove <NAME> [OPTIONS]
```

| Flag | Description |
|:-----|:-----------|
| `--global` | Remove from global scope |

### skills list

```
ling skills list
```

Scans `~/.linggen/skills/`, `.linggen/skills/`, `~/.claude/skills/`, `~/.codex/skills/` and prints installed skill names with their source.

### skills search

```
ling skills search <QUERY>
```

Searches the Linggen marketplace (and skills.sh fallback) and prints results.

---

## account

```
ling account login    # browser sign-in → ~/.linggen/account.toml (0600)
ling account logout   # remove account.toml
ling account status   # signed-in source, subscriptions, trial usage
```

Sign in to linggen.dev. This is the ONE account credential — it covers
billing, cloud models, remote access, and rooms — and it lives only in
`~/.linggen/account.toml`. Signing in also registers this machine (an
idempotent upsert on `~/.linggen/instance_id`), so a signed-in daemon is an
online daemon; signing out takes it offline.

The web UI does exactly the same thing through `/api/account*`, and is the
normal way in — this command exists for terminals. See
`linggensite/doc/entitlement-spec.md`.

## open-lan

```
ling open-lan on     # anyone on this machine's network comes in as the owner, no pairing
ling open-lan off    # back to pairing (the default)
ling open-lan show   # say which
```

For a box with no screen and no account that a team shares: its Settings page
is behind the same gate, so the switch is moved by a command run on the
machine. Stored as `[server].open_lan` in the config, off unless set. A
running daemon is asked over loopback (`PUT /api/open-lan`) and is the one
writer of its config: the change is in force at once, **no restart**. With no
daemon running the config file is written and the switch is read at start.
Settings → People shows the same switch, movable at this machine and by
someone the switch let in. What it lets in, and what stays shut:
`network-spec.md` § Open network.

## claude

```bash
ling claude [claude args…]   # e.g. ling claude --continue, ling claude -p "…"
```

Starts Claude Code with its environment pointed at the engine's Anthropic
gateway (`/anthropic/v1/messages`, `/count_tokens`, `/models`), so it runs on
the Anthropic API-key models configured in Linggen instead of its own login.
Only that process changes; a plain `claude` keeps its own subscription. The
gateway serves `anthropic` models with an API key — never `claude_oauth` —
and forwards the request unchanged except the model id. `/model` lists the
served models (gateway model discovery). Non-Anthropic models are not served
yet.

## mem

```bash
ling mem <verb> [args…]      # ling mem --help lists the verbs
ling mem scan [WINDOW]       # WINDOW: YYYY-MM-DD, or today|24h (default)|week|month|<n>d|<n>w|<n>m|<n>y
ling mem scan --sessions YYYY-MM-DD  # List session metadata as NDJSON; no candidates file
ling mem scan --extract FILE --source SOURCE [--day YYYY-MM-DD] [--max-chars N]  # Filtered text; no candidates file
```

Memory's data verbs run against the engine when it is up, else on the store
directly under its lock (`memory-spec.md` § Memory is hosted by the engine).

`scan` touches no store: it walks this machine's session logs for the day (or
the window back from today) — Claude Code `~/.claude/projects`, Codex
`~/.codex/sessions` and `~/.codex/archived_sessions`, OpenClaw
`~/.openclaw/agents`, Linggen `~/.linggen/sessions` (sessions a person
started) — flattens each, drops noise and secret-looking lines, and writes
`~/.linggen/memory/.scan-output.jsonl` (overwritten each run): a header line
(`_meta`, the window, the day range walked, sessions found / scanned /
skipped, transcript bytes, duration), then one line per session that has
something in it (`filepath`, `source`, `date`, `user_turns`, `bytes`,
`transcript_bytes`, `transcript`). It prints one summary line
(`scan: window=… found=… scanned=… skipped=… transcript_bytes=… ms=… out=…`).
No model, no network; it works with the engine up or stopped. Exit 1 on a bad
window (the usage line) or a missing `bash`, `jq` or `perl` (one line naming
it). The scripts are embedded in `ling` and run from a private temporary
folder. Judging the candidates into memory is the `memory-scan` mission's
work (`memory-spec.md` § Scan and solve).

---

## Global flags

These flags can be used with any command:

| Flag | Description |
|:-----|:-----------|
| `--root <PATH>` | Workspace root (default: walk up to find `.git`) |
| `--port <PORT>` | Server port (default: from config) |

---

## Environment

| Variable | Description |
|:-----|:-----------|
| `LINGGEN_CONFIG` | Config file to load first (see `doc/storage-spec.md`) |
| `LINGGEN_PORT` | Server port, as `--port` |
| `LINGGEN_LIVE_DEV` | Development switch: live voice may then be paid by an own key (`LINGGEN_LIVE_*_KEY` or a stored key) and Gemini Live is reachable. Unset for people: live voice is Linggen Cloud's alone |
| `LINGGEN_LIVE_GOOGLE_KEY` | For scratch engines, which hold no credentials: the Google key `POST /api/live/token` uses. Read by that route alone (`live::find_key`), before the key stored for the `gemini` provider |
| `LINGGEN_LIVE_ALIBABA_KEY` | The same for Qwen's live voice (`alibaba`): the key `POST /api/live/token` uses for it. Read by that route alone (`live::find_key`), before the key stored for a model at host `ap-southeast-1.maas.qwencloudapi.com` |

Memory has no address of its own: the engine serves it on its port (`/mem`, and the memory tools on the one MCP door, `/mcp`). `LING_MEM_URL` and `[agent].ling_mem_url` are gone; an old config's key is ignored.

---

## State files

| File | Purpose |
|:-----|:--------|
| `~/.linggen/ling.pid` | Agent daemon PID (created by bare `ling`, removed by `stop`) |
| `~/.linggen/ling.log` | Agent daemon stdout/stderr log |

## Configuration

All commands load config from `linggen.toml` (see `doc/storage-spec.md` for search order). Lightweight commands only need the config file; they do not initialise the full agent runtime.

### Model context_window override

For cloud/remote models where the provider API does not report context size:

```toml
[[models]]
id = "ollama1"
provider = "ollama"
url = "http://127.0.0.1:11434"
model = "qwen3.5:cloud"
context_window = 131072
```

## Health endpoint

The server exposes `GET /api/health` returning `{"ok": true}`. Used by daemon mode for readiness polling.
