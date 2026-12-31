---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# CLI Reference

`ling` is the Linggen engine and its command line in one binary.

```
ling                              # Start the engine in the background, open the browser
ling stop                         # Stop it
ling status [--plugins]           # What runs and what is wrong (`ling doctor` is the same)

ling init                         # Set up ~/.linggen (on a Mac, the default skills too)
ling install | ling update        # Bring the latest ling, restart a running engine on it
ling update --rollback            # Swap back to the one before
ling restart --binary PATH [--wait 120]   # Restart the running engine on a build

ling account login|logout|status  # The linggen.dev account
ling auth login|logout|status     # The ChatGPT subscription
ling skills add|remove|list|search
ling mem <verb>                   # Memory's data verbs (ling mem --help lists them)
ling claude [claude args…]        # Claude Code on Linggen's models
ling open-lan on|off|show         # Let anyone on this network in as the owner
```

Flags of the engine:

| Flag | Meaning |
|:-----|:--------|
| `--root <PATH>` | Workspace root; default, the folder above that holds `.git` |
| `--port <PORT>` | This flag, then `LINGGEN_PORT`, then `[server].port`, then 9527 |
| `--host <ADDR>` | Address to bind; default from the config, else `127.0.0.1` |
| `--skills-dir <PATH>` | Another skills folder than `~/.linggen/skills/` (bundled apps) |
| `--dev` | The page's files from the Vite dev server |

Config files and their order: `storage-spec.md`.

## Bare `ling`

Starts the engine as a background process and opens `http://localhost:<port>`; the terminal returns. If something already listens on the port, it says so and only opens the browser. On Linux without a display no browser opens. The process id is in `~/.linggen/ling.pid`, its output in `~/.linggen/ling.log`.

`ling stop` ends the process that file names, and only if it is a Linggen engine: once ours is gone, the number may belong to anything.

`GET /api/health` answers when the engine is ready, and names the running binary and its commit.

## status

Prints the version and whether a newer one is out, config, workspace, the engine and its port, the running binary and commit, logs, each model and whether it can be reached, skills, agents, and memory: who serves it, its backup, its store. A problem is a `[FAIL]` or `[WARN]` line. While the open-network switch is on, one `[WARN]` says so and how to turn it off.

`Plugins:` lists each coding host (Claude Code, Codex, Antigravity, Cursor) that has the Linggen plugin, with its version; one behind is a `[WARN]` naming `ling update`. `ling status --plugins` prints that part alone. A host that lately called a retired door or tool is named with the update for it (`mcp-spec.md` § The old plugin).

**The published plugin version** is what the plugin installer would bring: `plugins/linggen/VERSION` on this repo's main branch, or the latest release's version on a machine without git or with `LINGGEN_RELEASE_BASE` set. It is asked for at most once in 24 hours, and again when the engine's version changes; the request says nothing about the machine. With no answer in 4 s, the plugin is compared with the engine's own version. A plugin at or ahead of the published one is never replaced.

## init

Makes `~/.linggen`'s folders, the built-in agents and missions, a config if there is none, and the default skills, then runs each skill's install script. It takes no options. The default skills depend on the system, and an engine's first start with no skill follows the same rule:

- **Mac:** every one of Linggen's own apps, of this engine's version (`release-install.md` § 3). The download is large, and it says so first.
- **Linux:** none. The engine there is a server, and the skills are apps for a person's own computer (Hanli, 2026-12-21). `ling skills add <name> --global` installs one.

## install and update

Both fetch the latest release (GitHub, else linggen.dev's mirror) and check its sha256. On a Mac both refuse inside an app bundle: Linggen.app updates itself.

- The new binary goes in by rename, never by a copy over a live file; the one before stays beside it as `ling.prev`.
- It stays only if it answers `--version` within 60 s, as macOS scans a new file at its first run. Otherwise the old one goes back.
- An engine running from this `ling` is started again with its own arguments. No `/api/health` in 60 s puts `ling.prev` back. An engine from another path, such as Linggen.app's, is left alone and named.
- `--rollback` swaps the two; run it again to return. If the engine it brings back is too old to host memory, the old `ling-mem` program is put back with it.
- Then, except on a rollback, each host whose plugin is behind the published one gets the plugin installer. A host with no plugin is not touched. A failure is one line, and the engine's update stands.

## restart

An agent restarts the engine it runs in on a build it just made. The engine waits up to `--wait` seconds for other sessions' turns, then restarts on the build at its own path; the installed binary does not change. If the build gives no health in 60 s, the original starts again. The calling session, and each one the restart interrupted, goes on in a turn of its own (`background-tasks-spec.md` § Engine restart). How it went: `~/.linggen/restart/status.json`.

## Release override

`LINGGEN_RELEASE_BASE=<url>` replaces GitHub and the mirror for installers and updaters. The release gate uses it to install and upgrade from a draft before it is published ([Release and install, Part 1](release-install.md#part-1--distribution-what-ships-how-it-installs-how-it-upgrades)). The base holds one release per repo, as `gh release download` writes it:

```
<url>/<owner>/<repo>/<asset>              manifest.json, *.tar.gz, *.sha256
<url>/<owner>/<repo>/release.json         {"tag_name", "assets": [{"name"}]}
                                          (linggen, linggen-releases)
```

There a sha256 is required, and a failed fetch is an error, never a fallback to GitHub.

## skills

| Command | Does |
|:--------|:-----|
| `ling skills add <name>` | Installs one: Linggen's own app of this engine's version, else the one skills.sh finds. `--repo <URL>` names a GitHub repository instead, `--ref <REF>` its branch (default `main`), `--source <registry>` (such as `clawhub`), `--force` to replace one that is there |
| `ling skills remove <name>` | Removes it |
| `ling skills list` | Names the installed ones, global and this project's |
| `ling skills search <query>` | Searches the marketplaces |

`add` and `remove` act on this project's `.linggen/skills/`; `--global` means `~/.linggen/skills/`. A running engine reloads its skills afterwards.

## account and auth

`ling account login` signs in to linggen.dev in the browser. It is the one account credential, for billing, cloud models, remote access and rooms, kept in `~/.linggen/account.toml`. Signing in also registers this machine, so a signed-in engine is an online one, and signing out takes it offline. `status` shows subscriptions and trial use. The page does the same and is the usual way; the command is for terminals. When the account is not the one this Mac used before, both ask first ("This Mac was using X. Switch to Y?"); only a yes changes it, and with no one at the terminal the answer is no.

`ling auth` is the sign-in to a ChatGPT subscription, whose models Linggen can then use.

## open-lan

`on` lets anyone on this machine's network in as the owner, with no pairing; `off`, the default, goes back to pairing. It is for a box with no screen and no account that a team shares: its Settings page is behind the same gate, so a command on the machine moves the switch. A running engine applies it at once. What it lets in, and what stays shut: `network-spec.md` § Open network.

## claude

Starts Claude Code pointed at the engine's Anthropic gateway, so it runs on the Anthropic API-key models set in Linggen instead of its own login. Only that process changes. The gateway serves `anthropic` models with an API key, never a Claude sign-in, and `/model` lists them.

## mem

```
ling mem <verb> [args…]
ling mem scan [WINDOW]       # YYYY-MM-DD, or today|24h (default)|week|month|<n>d|<n>w|<n>m|<n>y
ling mem scan --sessions YYYY-MM-DD  # That day's sessions, one JSON line each
ling mem scan --extract FILE --source SOURCE [--day YYYY-MM-DD] [--max-chars N]  # One session's filtered text
```

The verbs go to the engine when it is up, else to the store directly under its lock (`memory-spec.md` § Memory is hosted by the engine).

`scan` reads this machine's session logs (Claude Code, Codex, OpenClaw, and the Linggen sessions a person started), drops noise and secret-looking lines, and writes `~/.linggen/memory/.scan-output.jsonl`: a header line, then one line per session. It uses no model and no network, and touches no store, so it works with the engine stopped. It runs for this Mac's home account only. Judging what it found is the `memory-scan` mission's work (`memory-spec.md` § Scan and solve).

## Environment

| Variable | Meaning |
|:---------|:--------|
| `LINGGEN_HOME` | Another folder than `~/.linggen`: how a scratch engine keeps to itself |
| `LINGGEN_CONFIG` | The config file to load first |
| `LINGGEN_PORT` | As `--port` |
| `LINGGEN_RELEASE_BASE` | § Release override |
| `LINGGEN_LIVE_DEV` | Development: live voice may be paid by an own key, and Gemini Live can be used. Unset for people, whose live voice is Linggen Cloud's alone |
| `LINGGEN_LIVE_GOOGLE_KEY`, `LINGGEN_LIVE_ALIBABA_KEY` | The live-voice keys for a scratch engine, which holds no credentials; used before a stored key |
