---
name: release-test
description: The release test — before a release, one run tests every part of Linggen (the engine, the phone, the skills repo, every app) through the tests each part declares in its release-test.json, reviews the screenshots its lanes took, and reports PASS / FAIL / GAP per part with what is not covered. Use before any release or TestFlight upload, for 回归测试 / 发布前测试 / release test, after a deploy batch, and whenever asked to 测一下 <an app> — including 灵境 (测一下灵境, playtest), whose play bot is one lane of it. `just playbot --selftest` proves the play bot still catches its seeded bugs.
---

# release-test — every part's tests, one run, one report

Three layers (engine `doc/test-design.md` § 4, "Parts"):
1. **Each part owns its tests** — `release-test.json` at its root: the engine (`linggen/`), the phone
   (`linggen-mobile/`), the skills repo itself, and every `skills/<app>/` with a SKILL.md. Logic suites and journeys
   that drive real screens; a journey not built yet is declared with `"run": null` and a `gap` saying why.
2. **One runner** — `scripts/gate/parts.sh` discovers every declaration and runs it on a scratch home, one row per
   test in `results.tsv` (part · test · PASS/FAIL/GAP/INFO/REVIEW · detail). The release gate runs it as a lane.
3. **This skill** — runs it, reviews what the lanes saw, reports.

Never point anything at `~/.linggen`, ports 9527/9528, Hanli's saves or his Chrome; never `--headed` on his screen.

## Steps

1. **Run** from the engine repo (a worktree's siblings: `GATE_SKILLS_REPO=… GATE_MOBILE_REPO=…`):
   - `just release-test --quick` — every part's logic tests (minutes; SLOW=0). Before a commit batch or to 测一下.
   - `just release-test` — logic and host journeys (the play bot and its selftest, the account walk, the web UI;
     SLOW=1, the lingjing bot sweeps). `--part <name>` (repeatable or `a,b`) narrows it: `--part dj`, `--part lingjing`.
   - `just release-test --list` — what each part declares, nothing run.
   - `just release-gate --local` / `--draft "engine=… app=…"` — the full release: host suites, the play bot, this
     parts lane, the two Linux binaries in a container, then the clean-Mac VMs (first install, upgrade).
     `--from <run dir>` runs a half or a lane again on the release that run mirrored. Only Hanli says when to publish.
   A run lands in `~/.cache/linggen-gate/release-test/<stamp>/` (`release-gate`: `…/runs/<stamp>/`): `results.tsv`,
   each test's log `parts/<part>-<id>.log` and its folder `parts/<part>-<id>/`. Exit 0 only with no FAIL and no REVIEW.
2. **Read the table.** FAIL: open its log, find the failing test, say the likely cause in one line — a FAIL of an
   existing suite is reported as found. GAP: a test not built, or a tool missing (exit 77, its reason) — list them.
   INFO: a test another gate lane runs, or a journey `--quick` left out. REVIEW: a lane's screenshots wait for review.
3. **Review each lane that took screenshots** — the 灵境 play bot (below), and in a gate run the phone lane's explorer
   (`<run dir>/playbot-explorer`, the same steps 3–6 of the play bot's review). A lane's report folder has
   `findings.json` (hard findings, each with its screenshot), `shots/`, `review.json`; the shared verdict is
   `skills/lingjing/tools/playbot/verdict.mjs`. Then `just release-gate --verdict <run dir>` re-reads every review row
   of that run (a release-test run too) and re-draws the table.
4. **Report** per part: PASS / FAIL / GAP counts, each FAIL → log line → likely cause, what was seen in screenshots vs
   what the checks inferred, and **what is not covered** (every GAP row, plus: real voice, purchases, a real phone in
   the hand, the Local Network prompt).

## Adding tests

A new app brings its own `release-test.json` (the skills repo's `tests/release-test.test.mjs` fails without one);
the runner does not change. A test: `{id, kind: logic|journey, run, where: host|vm|sim|pair, timeout_s}`, plus
`gap` (why `run` is null), `lane` (a gate lane already runs it), `gate: false` (release-test only — a tool's own
selftest; the gate shows one INFO row) or `report` (a review folder). It runs in the part's
folder with `PART OUT RUN_ID ENGINE_REPO SKILLS_REPO MOBILE_REPO FLUTTER LING_BIN CHECK_JOBS=2 SLOW LINGJING_CLOUD=0`;
exit 77 = GAP, its last line the reason. This runner runs `host` tests only. A test whose `lane` names a gate lane
(the phone's `pair` → `phone`, `scripts/gate/phone.sh`) runs in the release gate; other `vm`/`sim`/`pair` tests are
GAP rows until their lanes exist. Every bug found by hand becomes a test or a seeded case the same day.

## Lane: 灵境's play bot (测一下灵境 / playtest)

The bot lives in the skills repo: `skills/lingjing/tools/playbot/` (`run.sh`, `playbot.mjs`, `art.mjs`, `lint.mjs`,
`serve.mjs`, `report.mjs`, `verdict.mjs`, `seeded-bugs.json`; the review page `review-server.mjs` + `review-ui/`;
Hanli's answers `rulings.jsonl`). It serves a skills checkout the way the engine serves it, runs the
page's Verb door as `node rules.mjs` against a scratch data folder, and drives the real page with Playwright at
430×932, 375×812 and a Mac width: N 降妖 fights, a story fight (won within three deals, two
lines each, else `story-never-won`), a 切磋 the drawer deals (`bout-not-played` when it is not), and a walk around a kept fight (储物袋,
饭桶, a road, a reload mid-fight and back). Moves are random among what the page offers as legal, seeded.

1. **Run it** on what you are testing, from the engine repo:
   - `just release-test --part lingjing` plays the skills checkout's HEAD (its `playbot` test) and runs the selftest.
   - `just playbot` — origin/main of the skills (`run.sh` of the main skills checkout); `just playbot --ref <sha>` — a commit; `just playbot --install <lingjing dir>` — an install played read-only (its data never touched).
   - `--sizes 430x932,375x812,1280x820` and `--fights N` (降妖 per size) narrow or widen it. It takes minutes.
   - `--art core` — the proof that the core art pack is enough for the first chapter: the bot's server answers 404 for every art file `art-packs.mjs` does not place in `core`, and the play stays in the first chapter. `pictures.json` in the report lists every picture asked for, its answer and its pack.
   - The report lands in `skills/lingjing/report/<run-id>/` (or `--out`). Exit 1 = hard findings.
2. **Read** `findings.json` (every hard finding names its screenshot: no-response, no-feedback, mana-waste, no-spoils, frozen-by-fight, resume-mismatch, console-error, layout, art-missing — a picture the page asked for and did not get), `refusals.json` (every refusal the rules gave, with its reason — read them as a player would: is each one fair?) and `played.json` (what was played and what could not be).
3. **Read `skills/lingjing/tools/playbot/rulings.jsonl` first** — every answer Hanli has given on 试玩台, one per
   line: `{at, run_id, shot, ask, ok, said, size, fight, tag, flags, claude}`. A question he has answered (the same
   flag kind/why, phone or Mac size, the same thing asked) is not asked again: take his ruling as the answer and say so
   in the note («Hanli 11-07: 行 — …»). The latest line on a question wins.
4. **Look at every screenshot** — `contact.png` first for the whole run, then each file under `shots/` with the Read
   tool — answer `checklist.md`'s four questions for each one (references/review.md says what a good answer looks
   like), and **sort each shot**: sure pass, sure fail, or unsure.
   - **unsure** only when the answer turns on taste or on readability on a real phone in the hand — «is this band
     wasted», «can that line be read at arm's length». Never as a hedge: a cut word, an overlap, a missing 所得 is
     sure. Unsure is not a way to pass a doubt on; a sure fail fails the review without waiting for him.
   - each unsure note carries `ask` — one plain question in Chinese, ≤ 40 字, answerable 行 / 不行 («空的两排之间这
     条空带，算浪费吗？») — and, when one place in the shot is meant, `box` `{x, y, w, h}` in the shot's pixels.
5. **Write `review.json`** in that report folder, keeping its `run_id`:
   `{"run_id": "<as written>", "verdict": "pass" | "fail", "reviewer": "<you>", "shots_total": N, "shots_answered": N,
   "notes": [{"shot": "shots/…png", "answer": "…", "certainty": "sure" | "unsure", "fail": true?, "ask"?, "box"?}]}`.
   `verdict` is your own call; `shots_answered` = `shots_total` once every shot was looked at; a shot with no note is
   a sure pass. Never write `hanli` — that is his, written by the page. A review for another run id does not count.
   The verdict is derived (`tools/playbot/verdict.mjs`, the one module the page, report.mjs and the gate share):
   **fail** — a hard finding, a sure fail, or an unsure he answered 不行; **pending** — a shot not yet answered by
   you, or an unsure not yet answered by him; **pass** — otherwise, so with no unsure note it passes without him.
   A note with no `certainty` (every review before 2026-11-07) is sure.
   - Unsure notes → tell Hanli to open **试玩台**: `bash skills/lingjing/tools/playbot/run.sh --ui` (127.0.0.1:7531;
     `--host 0.0.0.0` for the phone over the LAN). The 「待你看」 queue holds every unsure item of every run; 行 / 不行
     writes `hanli: {ok, said, at}` into that run's review.json and appends a line to rulings.jsonl (commit it with
     the next skills change, so later reviews ask him less).
   - In a release gate run, then: `just release-gate --verdict <gate run dir>` — it shows REVIEW PENDING with
     «N items wait for Hanli: <shots>» until he has answered.
6. **Report** for this lane: what was played (each fight and its outcome, at which sizes), what failed (finding → screenshot → the likely cause in one line), what could not be played and why, the refusals worth a person's eye, and the verdict.

### Selftest — the seeded bugs

`just playbot --selftest` (the `playbot-selftest` test of `lingjing`; `gate: false`, so `just release-test` runs it and
the gate does not) replays `seeded-bugs.json`: each a skills ref
(or a ref + a patch under `seeded/`) that holds one of the bugs found since 2026-11-04, and the finding the bot must
raise for it:

The list is `lingjing/tools/playbot/seeded-bugs.json` in the skills repo, and only there: each case's `ref`, `patch`,
`expect` and a `note` on the bug. `jq -r '.bugs[] | [.id, .ref, .patch // "", .note] | join(" | ")'` prints it.

A control (`absent: true`) is the same play without the bug; it must NOT raise the finding.

A seeded bug it misses (exit 3) means **the bot is broken** — fix the bot before trusting any run of it. When a new
bug slips past it, add it here: the ref before its fix, and the finding that should have caught it.

### In the release gate

`linggen/scripts/gate/gate.sh` (`just release-gate`) plays the skills Linggen.app vendors and the ones the phone pack
is built from (`GATE_PHONE_SKILLS_REF`, else the same), after building the phone's 灵境 assets from them and running
its `lingjing_*` tests (a skipped one is a GAP) — its play-bot lane, which the parts lane points to rather than runs
twice. A hard finding FAILs; the review shows REVIEW PENDING until step 5 is done for that run id and Hanli has
answered its unsure shots; `--skip-playbot` is a GAP.

## The phone ↔ Mac lane

`scripts/gate/phone.sh` (engine `doc/test-design.md` § 4 "Phone ↔ Mac"): journeys, then the explorer, the invariants after
every step of both. In the gate it runs all 42 cells; between releases `just release-gate --phone-quick …`, or alone:
`LINGGEN_NO_TELEMETRY=1 bash scripts/gate/phone.sh --quick --app <linggen-X-darwin-arm64.tar.gz>`.
Read `playbot-explorer/coverage.json` and the finding's seed, step and taps in `findings.json`; repeat one with
`--explore <cell>` and the same `PHONE_EXPLORE_SEED`. An app that is not released yet: `scripts/gate/app-with-ling.sh`.
A new control that costs money, leaves the app or ends the cell goes into the mobile repo's `tool/regress/deny.json`
with its reason; a tap that rightly changes nothing into `quiet.json`. Report the coverage numbers with the verdict.

## Not covered yet

What the phone lane itself records as GAP (a case, a screen never in front, cells not run), each app's Mac
page journeys (`mac-screens` GAP rows), lingyu's flow-e2e (no launcher for its scratch engine yet). The phone's native 灵境 screens
still need a tester with the phone in hand.
