# Release and install

How Linggen is published and how it lands on a machine are one contract: a
change to an asset changes its installers, its upgrade path and the gate
together. Part 1 is that contract — change it first. Part 2 is the release
train that produces it.

# Part 1 — Distribution: what ships, how it installs, how it upgrades

## The rule

**One engine per machine.** On a Mac the engine is the `ling` inside
`/Applications/Linggen.app/Contents/MacOS/`; Linggen on a Mac exists only as
the app. On Linux it is the real file `install.sh` puts down. Every other
`ling` is a link to it. The rule is applied in two places that point at each
other — `install.sh` (linggen.dev, and the plugin's copy) and the app's
startup (`linggen-app/shell`) — and the release gate locks it (below).

## Forms

| | Mac | Linux |
|---|---|---|
| Linggen is | `Linggen.app` | the `ling` file |
| The engine | `/Applications/Linggen.app/Contents/MacOS/ling` | `/usr/local/bin/ling`, else `~/.local/bin/ling` |
| The `ling` command | a link to the engine: `/usr/local/bin/ling` when writable, else `~/.local/bin/ling` plus one PATH line in `~/.zshrc`; never a password prompt | the file itself |
| Skills it brings by itself | every app of its own version (§ 3) | none; `ling skills add <name> --global` (`cli.md` § init) |
| Upgrades by | the app's in-app updater only; `ling update`/`ling install` refuse inside an app bundle and say so | `ling update` |
| Rollback | none for the app (the updater keeps the previous bundle in `~/Library/Caches/com.linggen.app/updates/previous/`) | `ling update --rollback` |

A real `ling` file found where the link belongs (an older CLI install) is
moved to `~/.linggen/prev/ling.cli-backup` and replaced by the link.

## Release assets

| Asset | Repo / tag | Who uses it |
|---|---|---|
| `Linggen_X.Y.Z_aarch64.dmg` | `linggen/linggen-releases`, `linggen-vX.Y.Z` | people (linggen.dev "Download for Mac") |
| `linggen-X.Y.Z-darwin-arm64.tar.gz` + `.sha256` | same | the in-app updater; `install.sh` on a Mac |
| `ling-linux-x86_64.tar.gz`, `ling-linux-aarch64.tar.gz` | `linggen/linggen`, `X.Y.Z` | `install.sh` on Linux; `ling update` on Linux |
| `ling-macos-aarch64.tar.gz` | same | **build input only**: the app build vendors it (`linggen-app/scripts/download-ling.sh`). No installer or updater uses it. |
| `linggen-plugin.tar.gz` + `.sha256` | same | `install-plugin.sh` when there is no git (a stock Mac has none) and the linggen.dev mirror |
| `manifest.json` | same | sha256 of the engine assets, read by `install.sh` |

The DMG and the app tarball hold the same signed, notarized bundle.

## Installers

| Entry | What it does |
|---|---|
| DMG, dragged to Applications | the app; on first launch it makes the `ling` link |
| `curl -fsSL https://linggen.dev/install.sh \| bash` | Mac: installs the app from the tarball (sha-checked) and makes the link — **if the app is already there it only makes the link**, it never re-downloads or quits it (`--version` asks for a specific release, for the gate). Linux: installs the engine. |
| The Claude Code / Codex plugin (`hooks/autostart.sh`) | finds `ling` on PATH; if missing, runs its own byte-identical copy of `install.sh` (`plugins/linggen/skills/linggen/scripts/install.sh`) in the background — never a fetched script; then starts `ling --web`. `/Applications` not writable → a hint only. |
| `install-plugin.sh` | installs the plugin (git, else the bundle), then the plugin's hook above |
| `install-cfo.sh`, `install-apple-shifu.sh`, `install-mac-shifu.sh`, `install-sys-doctor.sh` | forward to `install.sh` |

The site's `public/install.sh` is the source;
the plugin's copy follows it.

## The engine the app runs

The app starts its own engine when 9527 is free. When 9527 already holds a
`ling`, the app replaces it when it is older than the bundle's, or when its
binary is an install copy other than the bundle (the updater's
`updates/previous/` bundle, `~/.linggen/prev/ling.cli-backup`, another
`Linggen.app`). Any other binary — a developer's own build started with
`ling restart --binary <path>` — is left running.

## Locks

- `ling status` and `/api/health` report the running binary's path and commit.
- Release gate, after each install order (app → script → plugin;
  script → app; plugin → app): exactly one real `ling` file on the machine,
  and `command -v ling` resolves to it.
- Release gate: the plugin's `install.sh` is byte-identical to the site's.

# Part 2 — Release train

One train, in order: engine → Mac app. Memory runs inside `ling`, and the
Claude Code / Codex plugin bundle is an asset of the engine release; neither
has a release of its own. Each step names its script. The script is the truth,
this page is the order.

**The phone and the Mac ship together, as far as the case allows** (Hanli:
「每次发版本, 手机, mac要一起发, 尽量, 根据情况定」), on the same version number. The
iPhone build goes to App Review first, and the Mac is published when it is
approved. A release that touches one side only may go alone; say so when
planning it.

## Release gate — between each draft and its publish

`just release-gate --draft "engine=X.Y.Z app=linggen-vX.Y.Z"` builds a mirror of
the drafts, installs and upgrades from it on clean Mac VMs through
`LINGGEN_RELEASE_BASE` (`cli.md` § Release override), prints a table, and exits
non-zero on any FAIL. Exit 0 is the go to publish. What it checks is
`test-design.md` § 4; every flag is in `gate.sh --help`. How to run it well:

- **Engine and app in one run.** An engine-only run upgrades a baseline that
  holds the published app, so "an installed 灵境 gets the bundle's code" fails
  falsely. For the app's draft, download the unpublished engine by hand
  (`gh release download X.Y.Z -p ling-macos-aarch64.tar.gz --repo linggen/linggen`),
  put the binary at `linggen-app/vendor/ling/darwin-arm64/ling` as a fresh file,
  check out `vendor/skills` at the release commit and commit it, then
  `./scripts/release.sh linggen --draft --skip-vendor`. Every skills commit
  after that means a pointer bump, a new app draft, a new gate run and a new
  review.
- **`--local`** gates local builds. `GATE_LING_BIN=target/fast/ling
  GATE_APP=/nonexistent just release-gate --local --upgrade-only
  --skip-host-checks --skip-playbot` gates one engine binary and publishes
  nothing.
- **`GATE_SITE_PUBLIC`** names the site's `public` folder to take the
  installers from: use the worktree of the release-day site branch.
- **`--from <run dir>`** takes an earlier run's release again, for one half or
  lane after a fix of the gate. When the evidence is two runs, say so in the
  release record.
- **The baselines.** A green `--draft` run saves its upgraded VM as the next
  `linggen-prev`, so that one tests the last version only. Keep the frozen
  `linggen-prev-2.2.1` in every run too (`--prev linggen-prev-2.2.1`): it is the
  one with the old memory daemon. Freeze another with `tart clone`.
- **`--rebuild-prev`** remakes the baseline from the published releases. Use it
  when a run already saved this release as `linggen-prev`; the next run would
  upgrade from the release itself. It deletes `$GATE_PREV_VM` before the upgrade
  is known green, so point that at a scratch name to try one.
- **The screenshot review is the slow loop** (one run about 50 minutes, one
  review about 8). Before the first run `node lingjing/tools/card-fit.mjs`
  (skills) must report 0. After a deliberate card or header change, update the
  pixel baselines, look at the pictures and commit them. Do not let the play bot
  cross midnight: the day's 问签 covers the board and every control under it
  fails.
- **A run that goes silent**: `ssh` into the VM (`tart ip gate-upgrade`, key
  `~/.cache/linggen-gate/id_ed25519`) to see what it waits on.

**One-time setup, by hand.** The gate image `linggen-gate-base`: `tart clone
ghcr.io/cirruslabs/macos-tahoe-vanilla:latest linggen-gate-base`, `tart run
linggen-gate-base`, log in (admin/admin), `sudo spctl --global-enable`, then
System Settings → Privacy & Security → Allow applications from "App Store &
Known Developers"; shut down. Without it a quarantined Developer ID launch is a
GAP: the vanilla image allows App Store apps only, and macOS 15 and later cannot
switch that from a shell.

## Signing — every Mac asset

A browser download carries the quarantine flag, and Gatekeeper refuses an
ad-hoc build as "damaged". So `ling` and Linggen.app ship Developer ID signed
with the hardened runtime and notarized. The app is also stapled; a bare binary
cannot be, and Gatekeeper checks it online. Credentials:
`linggen-app/secrets/signing.env`, which the engine's `scripts/sign-mac.sh` also
reads. Without the identity a build falls back to ad-hoc, and `release.sh`
refuses to upload it (`LINGGEN_ADHOC_RELEASE=1` forces it). Local deploys stay
ad-hoc (`codesign -f -s -`).

**Yinyue's animation clips are in no repository.** As we read their licences (Mixamo,
pixiv), a product may ship them but not hand out the raw files. They are baked
into the UI on the release Mac, and are never hosted, raw or converted. A build
without them says `LINGGEN_NO_CLIPS=1`; the Linux builds do. pixiv's credit line
stays wherever the clips ship (Settings and the README).

## 0. Preflight — every repo in the train

- `git status` clean and `HEAD == origin/main`. Tags are created at the
  remote head when a draft is published, never before.
- `CHANGELOG.md` entry written and committed.
- `src/server/ling_events/whats-new.json` has an entry for the version to
  release (features only, English and Chinese): Ling's line on an update reads
  it, and a test fails once the version is stamped without one.
- The release candidate is already running on Hanli's Mac (deploy first:
  swap, restart, use it — "on main" is not "tried").
- Engine Linux dry run, no upload:
  `gh workflow run build-linux.yml --repo linggen/linggen -f ref=$(git rev-parse HEAD)`
- Weekend cuts and releases are fine; publishing always waits for Hanli's yes.

## 1. Plugin — part of the engine release

`scripts/sync-version.sh` stamps the engine's version into the plugin
(`plugins/linggen`, `linggen@linggen` from the marketplace files at this repo's
root); `release.sh` commits the stamp, packs `linggen-plugin.tar.gz` and attaches
it. `linggen.dev/install-plugin.sh` installs that bundle when there is no git, and
retires an old `linggen@linggen-memory`. Before a release that touched the
plugin: `bash scripts/plugin/plugin-check.sh` (fails when the versions differ)
and `plugins/linggen/hooks/tests/*.test.sh`.

**A plugin-only fix** may go out between engine releases, as a later patch of
the engine's `X.Y`: `scripts/plugin/build-plugin.sh X.Y.Z+1`, commit, push —
the marketplace is main. Hosts update an installed plugin only when its
version changes, so a pushed fix without a new number reaches nobody who has
it. `ling status` tells people of the new number within a day (`cli.md` § status).
The next engine release keeps the higher number. Try the hooks against the
latest *released* engine first: that is what those people run.

## 2. Engine

Repo `linggen/linggen`, tag `X.Y.Z` (no `v`). The script stamps every version
file; do not bump by hand.

1. `CHANGELOG.md` entry; commit, push.
2. `./scripts/release.sh X.Y.Z --draft` — builds the UI and `ling`, commits
   and pushes `chore: release X.Y.Z`, uploads the Mac binary and the plugin
   bundle.
3. `./scripts/release.sh X.Y.Z --linux-ci` — both Linux binaries onto the draft
   (~10 min).
4. `./scripts/release.sh X.Y.Z --manifest-only` — `manifest.json` lists all
   three. It is written from the draft's assets, so it comes last. There is no
   Intel Mac build.
5. For a deploy to Hanli's Mac, replace and sign only the bundled
   `/Applications/Linggen.app/Contents/MacOS/ling`; leave the CLI link alone.
   If macOS blocks the write into the bundle, stage the file and copy it with
   Finder. A dev build runs with `ling restart --binary <build>`.
6. After the gate passes:
   `gh release edit X.Y.Z --draft=false --latest --repo linggen/linggen`.
7. Verify from outside: `curl -fsSL https://linggen.dev/install.sh | bash`
   in a scratch dir → `ling --version`. `just release-gate --public` does the
   same on a clean VM.

## 3. Skills — packed with the engine

Linggen's own apps are files of the engine's release: one `skill-<name>.zip`
each and `skills.json`, which lists them with a sha256. `scripts/release.sh`
packs them (`scripts/pack-skills.sh`) from `SKILLS_REPO` at `SKILLS_COMMIT`
(default: HEAD of `../skills`): give the commit the Mac app of this version
bundles. An engine reads the list of its own version and no other
(`extensions/our_apps.rs`), so an app never meets an engine older than itself.
Engines up to 3.2.1 download `linggen/skills` `main`: it stays at its 3.2 state.
A skills fix after the release goes out with the next engine version.

## 4. Mac app — after the engine

Repo `linggen-app`; releases on `linggen/linggen-releases` as `linggen-vX.Y.Z`,
the engine's number.

1. `apps/linggen/app.toml` version; commit.
2. `./scripts/release.sh linggen --draft` — refreshes `vendor/ling` (latest
   engine release) and `vendor/skills` (`main`), builds signed, notarizes and
   staples, uploads the DMG, the tarball and its `.sha256` to a draft. Never
   `--tarball` for a release: it ships unsigned.
3. Verify in the bundle: `Contents/MacOS/ling --version` is the engine just
   cut; the skills are present.
4. After the gate passes:
   `gh release edit linggen-vX.Y.Z --draft=false --latest --repo linggen/linggen-releases`.

## 5. iOS

Needed when the engine changed `/api` routes, RTC frame shapes or topic
payloads the phone reads, and for any phone feature. Build 灵境's files from the
skills first (a stale folder ships every picture), then `pubspec.yaml`, archive,
App Store Connect, submit. Approval alone ships nothing — set availability.

## 6. Website, README

`install.sh` reads the latest release and `/dl` proxies GitHub, so the site needs
nothing. Update the guide only when screens changed, and a README only when
commands or features changed; no README carries a version.

## 7. Announce

Direct `apps.apple.com` link, never "search for it". HN and Reddit text is
hand-written.
