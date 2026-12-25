---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Permission System

Permissions control what an agent may do and where. They belong to a session, not to a device, an account token or a folder shared across sessions. A person's own acts — a command they type, a tap in an app's page — are not gated here; who may reach this Mac at all is § Remote trust.

## Owner and room users

The owner is the owner whether they use their Linggen at the Mac, from their phone or through a remote browser. The account this Mac is signed in to says who that is (§ An app's data follows the account).

Someone who uses a room from their own Linggen has their own machine's permissions: a shared model gives no control of the owner's Mac. A guest in the owner's browser page is held to the room's configuration and is never asked to approve anything (`room-spec.md`).

## Remote trust: devices and memory

Anything that reaches this machine over the network shows a paired device's token. A paired device is one of two kinds:

- **Machine** — the owner's other computer, approved with Allow at this machine. It is the owner, for memory too.
- **Phone** — paired with the on-screen code. It is its own person, unless its account is verified as the owner's.

Every request, over the tunnel or plain HTTP, passes one function that sends it as the person behind the device, whatever `user_id` it names. It refuses with 403 a route above the caller's level, an app they may not use, and a session that is not theirs. A request this Mac makes of itself on loopback is judged by the same rules for the app, the store and the session it names; a chat that names someone else's session lands in the person's own day instead.

**The MCP front door** (`/mcp`) is for computers. This machine sees every tool. An approved machine sees the six memory tools only: agents, browser control and apps belong to this machine. A phone is refused (403). See `memory-spec.md` § Who reaches memory.

A phone names its device as its channel opens, and its first requests can overtake that message. A request from a peer with no name yet waits up to 1.5 s, counted from the peer's first request.

### A paired device's standing follows its account

A device stands at a level on the ladder sessions use — chat < read < edit < admin — and at most that level reaches this machine through it:

- **The owner's device stands at admin.** An approved machine is the owner's. A phone is the owner's when the relay has vouched that its account is this Mac's own account; a phone's claim alone never verifies. A changed claim, a sign-out, or the relay naming another account clears it. A reconnect without the relay (the LAN, no internet) keeps it. The exchange is in `webrtc-spec.md` § Identify.
- **Any other device stands at its person's level** (§ People): chat, read or edit. Admin is the owner's alone. Its person is the account the relay vouched for, else the device itself. The level is the person's, so two phones of one account stand at one.
- **A peer that has named no device** is the owner only when the tunnel knows it as the owner (this machine's page, the owner's relay login). Anyone else reaches only the way in — health, pairing and the page's files — and is otherwise refused (`403 {"error":"unnamed"}`).
- **A phone out of step** with this machine's contract number (`webrtc-spec.md` § Contract number) stands at chat at most.
- **A device's request is judged as its own account.** A frame may name the account its phone is signed in to; one that is not the account the device stands as is refused before anything of it runs.

Each route declares the level it needs beside the routes (`server/routes/classes.rs`): chat, read, edit, admin, or **own** — a device's own records, reached at any level. An undeclared route is admin, and a test fails until it has its class. A route above the caller's level answers `403 {"error":"beyond_level","level":"read","needs":"edit"}`: a fact; the companion words it.

| Level | What a device may reach |
|:---|:---|
| **chat** | its own chat and day, hearing and her voice, its own memory rows, push registration, presence, and the page and save of an app its person was given |
| **read** | also facts and topics, a sync folder's list, an app's declared read tools, and what this Mac offers (models, skills, status) |
| **edit** | also clearing a chat, answering plans and questions, downloads, media backup, syncing edits, saves, launching an app |
| **admin** | also this Mac's settings, files, shell, every session's work, accounts, rooms, devices and memory's own routes |

Below admin a peer is streamed, sent events for and shown only its own person's sessions. Presence is the owner's: another person's surface says nothing of whether the owner is here.

**A session is its person's.** Whose it is comes from its meta: the person it was made for, and the account this Mac stood as when it was made. One function answers whether a person may enter it, and every request, stream and list asks it. The owner enters only the sessions of the account this Mac stands as now: after a switch of account the other's are neither listed nor opened, and switching back finds them as they were. The owner does not enter a session made for another person, and no other person enters anything but their own day and the sessions made for them.

**The Mac's host is its account's.** This machine's host — its files, shell, processes and network, its browser, its background tasks, its own readings (disk, connected devices, the page in front) and the owner's memory — belongs to the account this machine is signed in to. A turn of any other person never holds a host tool and is never given a host reading, at any level and whoever started it. One function decides it (`engine::session_policy::host_is_theirs`), and the toolset, the world block and the memory a turn carries all ask it. Such a person keeps their own chat and day, the tools of their apps, the cloud's search, and the world's lines about their own things. Asked about this Mac, Ling says in one sentence that she cannot see it for them and that only the same account signed in on both opens it, never a level or a setting. The level never means this machine's files.

**A turn nobody typed runs as its session's person**: a task's end, a delivered agent message, a restart's continue turn, a plan run. It has that person's apps, models, level and limit, or their refusal, exactly as their typed turn would.

**A turn runs at its device's level.** An action above it is refused and never asked for, whatever the session's grants. Such a turn asks no one, carries none of the owner's memory, and runs no MCP tool ungated. Linggen's own folder is closed to it, but for reading the session's own folder.

**A turn is offered what its level can run.** A tool the level would always refuse is not in hand, not in the directory, not in an app's list of actions and not in the prompt. The offer asks the gate itself, and a test runs every tool through the gate for each kind of person at each level: what is offered runs, what is left out is refused.

### People

Another person of the household — a paired phone whose account is not the owner's, or a signed-out phone — is held to what the owner chose for them, kept in one file (`people.json`, `storage-spec.md`): a **level** (chat, read or edit), the **apps** they may use (all, or a list), the **models** of this machine their turns may run on, and a **daily limit** of tokens on those models.

These come from the person's **role**: a named, editable set of those four plus an approval default and maximum (Ask or Auto). Authorization reads a role's fields, never its name. Two presets are seeded once and stay editable:

| Role | Level | Apps | Models | Approval |
|:---|:---|:---|:---|:---|
| **Guest** (id `guest`) | chat | Lingjing, DJ | Linggen Cloud's | Ask |
| **Family** | chat | none | Linggen Cloud's | Auto |

A person nobody set anything for is a Guest, so the Guest role cannot be deleted; nor can a role someone has. A role that is gone, or a file that does not read, gives chat with no app and no model. A row written before roles keeps its own settings. The owner has no row and no limit, and may keep an app as theirs alone.

- **One ceiling for every turn that is not the owner's**, built in one place (`chat::policy::turn_policy`): a room guest's from the room's config, any other person's from their settings.
- **A turn does not start** for a person with no model given (`{"status":"no_model"}`), or past their day's tokens (`{"status":"over_limit"}`): facts, the companion words them. A turn on a model they were not given runs on the first they were. The day turns at UTC midnight; a turn that crosses the limit finishes, and the next does not start.
- **One question asks whether a person may use an app** (`People::may_use_app`): their account must reach the app (§ An app's data follows the account), then the owner's choice above. Every way in asks it — page files, tools, sync, saves, a chat, a launch, the MCP door, a turn — and so does every list a person is shown. Refused: `{"error":"not_your_app","app":…}`.
- **Set only at this machine**, in Settings → People. The routes refuse a request that names a device.
- **When a person changes.** A signed-out phone that signs in takes its settings to the account when the account has none; else the account's stand. A phone paired again keeps its person's settings. A phone is its device until the relay vouches for its account.

**This machine's models and keys are the owner's.** The owner's phone is given every model allowed for it, with provider keys. Any other device is given only the models it reaches with its own credentials (Linggen Cloud, a ChatGPT sign-in), and no key. A device that stops being the owner's loses the keys at its next sync. The inference channel (running on this machine's models) serves the owner and a linggen room consumer only.

### Approval mode

The owner's own chat at this machine chooses Ask, Auto or Full Access per turn. These three are all the chat bar shows, as in Claude Code (Hanli 2026-12-19: 「和cc对齐」): no level ladder, no whole-computer switch, no Coding switch. A turn that names no mode runs in the default the owner set in Settings → Session: Ask or Auto, Auto when unset, never Full Access. The page never keeps a choice past a reload.

- **Ask** asks beyond the current grants.
- **Auto** lets a reviewer model decide in the person's place (Hanli 2026-12-18). It sees the person's ask and the whole action, has no tools, and answers ALLOW (run once, never written as a grant) or DENY (refused; the agent is told not to retry). Never reviewed, always asked: a rule's ask (the person's Claude Code rules, a write into Linggen's config or a credential place), a protected read, an ask a caller answers. The deny floor and a turn's ceiling come first.
- **Full Access** treats the turn as Whole computer at admin (§ Whole computer at admin).

The reviewers are tried in order: `agent.reviewer_model` when set; the small model of the chat's own provider; Linggen Cloud's model when signed in, never for a chat on a model on this Mac, whose words do not leave it; the chat's own model in a separate call. A model that is not in the person's list or not signed in is passed over. One that errs, takes more than 15 s or answers anything else falls through to the next. When none has answered in 30 s, the person is asked.

Ask and Auto never lower a grant the person made: Full Access tapped on a permission card holds for the rest of the session in every mode.

A paired device's turn is Ask or Auto only, at most its role's maximum and the device's own limit (set only at this Mac). Both are read again after the turn is queued: a device revoked or signed in to another account in between does not run. Missions, apps, delegates, `Task` children and turns under a ceiling take no mode; their sessions show one read-only line instead: who the session works for and what its grants allow.

The session's panel lists what the person allowed (「已允许的文件夹」, path and level) with a remove beside each, like Claude Code's `/permissions`. A grant an app declared is listed without a remove, as its app writes it again.

### What the owner shares of an app

The owner may open an app's sync folder to the household: off until switched on, at this Mac only. Another account that may use the app then reads that folder, and nothing else, while this Mac is signed in to the account that shared it (`People::shared_reach`, asked at each request). Refused: `not_your_app` or `{"error":"not_shared","app":…}`. A room's guest, a signed-out phone and an unnamed peer are shown nothing.

### An app's data follows the account

Every app's data belongs to one linggen.dev account (`product-spec.md` design principle 9). This machine keeps one **home** account: the first it was signed in to, set once and never changed (`storage-spec.md` § Accounts). While there is none, this machine signed out is home. The owner's use carries the account this machine is signed in to now; another person's carries their own; a signed-out phone, an unverified claim and an unnamed peer carry none. Which data a use reaches is decided in one place (`account::data::app_root`):

- **The home account** reaches every app, its data where the app keeps it.
- **Any other account** — this machine signed in to another account included — reaches only an app that declares `data: per-account` (`skill-spec.md` § Data per account), in a root of its own. Every other app is refused at each of its doors, a skill that keeps no data included.
- **No account** reaches no app.

**What runs inside the engine asks too**: a turn's way into an app, a shell command at its place, its missions (which run as this machine's own use) and its cloud save. Not reached, a tool or door answers `not_your_app`, a chat turn keeps nothing, a mission is held, and a background sync logs one line and asks nothing of linggen.dev.

**The engine's own stores follow the account too**: the activity log, quests, the Photos backup, a sync's ledger, a phone's facts and retained topics. Each account has its own place of each (`account::data::store`, `storage-spec.md` § Accounts). A person with no account is refused (`403 {"refused":"not-identified"}`), and their facts and topics are dropped. Push lines sit in one file; each names its account, and only that account's phones ring.

Tests hold all of this: a place that reaches app data or a store without the resolver fails until it is listed with its reason (`account::data::tests`, `routes::classes::tests`).

## Session grants

A grant pairs a level with a scope: a directory and its children, or **all directories** (`*`). The most specific directory grant wins; `*` is the fallback. Without a matching grant, the level is `chat`.

| Level | Agent capability |
|:---|:---|
| **chat** | Conversation and chat-tier tools; anything else asks. |
| **read** | Read-class tools and commands. |
| **edit** | Read, plus file editing and other edit-class actions. |
| **admin** | Edit, plus higher-risk commands. |

All-directories admin is broad access, not macOS administrator or root.

**Hardcoded deny floor.** Some commands are never run for an agent, whatever was granted: `sudo`, `mkfs`, `dd` onto a disk, a recursive forced `rm` of the root or the home folder, a recursive `chmod` or `chown` of them, a fork bomb. The program judged is the one really run (§ How a command is read). It is a tripwire for the plain forms of a catastrophe, not a sandbox: what a script or a build tool does once it runs is not read.

A new session starts with the configured default level, normally `read`, on its starting folder. Grants survive reopening the session; other sessions do not inherit them. A skill or a mission may declare its own, at most edit on `*`.

**Grants are kept per place.** Each turn stands in a place — an app, or home (`session.md` § A turn's place) — and each place has its own grants in the session's permission file. A grant given in one app is not honoured in another app's turn of the same session. A chat's subagents, at every depth, use the grants of their parent's place live: a grant made on a subagent's prompt applies at once to the whole chat, and a subagent never raises one without the person. A delegated run with no session to share works on a copy of its parent's grants.

A mission's or delegated run's grants are the run's alone: a person who types in its session has their own ([a run's session](session.md#a-runs-session-once-a-person-types-there)).

### At an app's place

Where Ling has her own tools beside the app's (`session.md` § The app's tools and hers), the app's `permission:` block does not stretch them:

- The app's own tools, and the tools its `allowed-tools` names, have the whole block.
- Any other tool of hers has only the app's folders from it: to edit, at most, with one that names its path (`Read`, `Write`, `Edit`, `Glob`, `Grep`, `Bash`); to read with one that acts elsewhere. Beyond that it asks.
- A subagent held to the app's set has the app's block with it; where the app names no set, it is judged as her own tools are.
- What the person allows on a question there counts for all of them, and is asked once.

## Outward commands

A command whose effect is off this machine cannot be seen by the path check nor undone from here. It is asked whatever the grants, except under full access. The one who answers for the session is asked (the person; a delegated run's caller; refused at once when nobody can answer). The only choices are Allow and Deny, for that one command. The kinds, kept in one table (`permission/outward.rs`):

- **Publishing:** `cargo publish`; `npm`, `pnpm`, `yarn`, `bun publish`; `gh release create|edit|upload|delete`; `gh pr merge`; `flutter` or `dart pub publish`; `docker`, `podman`, `gem push`; `twine upload`; `pod trunk push`.
- **Remote operation:** `ssh`, `scp`, `sftp`; `rsync` with a remote operand; the cloud and deploy command lines (`aws`, `gcloud`, `az`, `kubectl`, `helm`, `terraform`, `pulumi`, `wrangler`, `vercel`, `netlify`, `fly`, `flyctl`, `heroku`, `firebase`) on every use, as their read-only uses are too many to tell apart.
- **More than a plain push:** `git push` that names `main` or `master` as a destination, forces, deletes, or pushes `--mirror` or `--all`. A plain `git push`, a push of another branch and `--tags` are not asked.

A command that only names such a program (`echo ssh`, `git commit -m "publish"`) is not asked. Like the floor, it is a tripwire for the plain forms, not a sandbox.

## App actions

What a skill's declared tool does to the person's things is its **class**, its `tier:` word: `read`, `edit` (or `write`), `destructive`, `admin`. No word, or an unknown one, is `admin`. One function, `skill::judge::judge`, answers "may this caller run this action": run it, ask the person first, or refuse with the reason.

- **A model's call in a session**, its `AppTool` included, is judged on the session's grants at the level the class needs. `AppTool` offers only what the app declares `reach: anywhere` (`skill-spec.md` § Reach).
- **The page's door** (a page's own call, a tap on an offer, a device's call): the class must be within what the skill's own `permission.paths` grants its folder, then within the caller's level.
- **The companion**, on a turn the person asked her at the owner's own table, is judged as Ling is, with her `pet: true` reads added and nothing the app withholds from her. On a turn of her own she only reads.
- **An agent outside Linggen**, at the MCP door's `app` tool, for the owner at this Mac alone (`mcp-spec.md` § The app tool): the actions the app offers anywhere, `read` or `edit`, under the app's own grant. An app that declares `outside-agents: closed` stays closed until the owner opens it in Settings → Tools & MCP.

`destructive` needs what `edit` needs. When a **model** asks for one, the person is always asked, whatever was granted: Allow or Deny, no grant. Where nobody can be asked it is refused; a delegated run asks its caller; an outside agent never runs one. When the **person** does it — the app's own page, a tap on an offer — it runs as an `edit` action: their act is their yes.

**Opening an app's own page asks nobody.** `RunApp` of a `web` app, in the owner's own talk with Ling, only changes the screen, as a click on its tab does. A `bash` app runs a script and a `url` app leaves Linggen, so those are judged as before; so is any launch from a mission, a delegate, a device under a ceiling, or Yinyue.

## Coding sessions

A coding session (`session.md` § Coding follows the folder: a chat, hand-off or delegated run whose folder is a project) runs any program in its own folder without asking. What the command tables would ask admin for is judged at edit there: an unknown program, `rm`, `chmod`, `kill`, `python3 x.py`, `bash build.sh`, any `git` or `cargo` subcommand. Three kinds stay with the tables:

- a program that acts beyond the folder: another user's rights, the network (`curl`, `wget`, `nc`), the system's packages, containers, services and other apps (`brew`, `docker`, `launchctl`, `osascript`), one list in `classify.rs`;
- shell text and indirect runners (`sh -c`, `eval`, `source`, `xargs`, `git -c`); inline code of another interpreter (`python3 -c`, `node -e`) is judged like a script file;
- words decided at run time.

The deny floor and § Outward commands come first. Edit is still needed where the command runs, and every path it names is still judged at the level of the segment that names it: `ls X` in `ls X; flutter test` is a read of X (Hanli, 2026-12-15). An app's session, the daily session, a companion's and a mission are never coding sessions.

The honest limit: such a session already runs whatever code its folder holds as the owner. This does not confine what that code touches.

### Claude Code's rules

A coding session honours what the person wrote in Claude Code's settings under `permissions` — `~/.claude/settings.json`, and the project's `.claude/settings.json` and `.claude/settings.local.json` — read at the start of each run.

- **`deny`** refuses a call it matches before anything else is judged, whatever the grants. The refusal names the rule and its file.
- **`ask`** asks before a call it matches even where the grants would let it through: Allow or Deny for that one action, never a grant.
- **`allow` is never read**, nor anything else in those files: a file that ships inside a project must never widen what a session may do, and the person's allows were given to another program.

A change to any of these files is asked every time, in every kind of session and at every level, so a run cannot take a rule away.

Rules are read as Claude Code reads them. A `Bash` rule is judged against the whole command and each command in it. `Read(path)` covers Read, Glob and Grep; `Edit(path)` and `Write(path)` cover Edit and Write; a path rule also judges the files a Bash command names. A rule whose form Linggen cannot map exactly is listed in one line when a coding run starts: such a deny refuses every call of its tool, such an ask is not used. A Bash rule is a tripwire for the forms written, not a sandbox. Linggen's own instruction-file import does not consult these rules.

## Protected places

### Reads without a grant

A coding turn the owner typed at this Mac, or a run a program at this Mac delegated, may read any path that is not protected, without a grant: Read, Glob, Grep, and a Bash command only when all of it is proven read-only and all its targets are known. A later turn nobody typed in that session, and its `Task` children, keep this. Other turns do not have it. A denial in the current run still applies.

Protected places are credential stores, `.env` files, browser profiles, mail, messages, photos, other agents' transcripts, other users' homes and Linggen's private state. A read there needs a grant naming the place or a path inside it, or the person's answer; without a responder it is refused. Two exceptions: a session's own folder, and a folder the person made editable (not one as broad as the home folder or the root). File searches leave out protected entries they may not read. A recursive shell search that reads contents asks when the gate cannot tell that the tree is unprotected; a command that only lists names does not.

Linggen's account, provider credentials, tokens, and device and push keys are stricter still. Below full access only a turn the owner typed at this Mac may read one, by a grant naming that file or the person's answer. Any other turn is refused, whatever its grants.

### Writes into protected places

Some places are judged on write whatever the grants. One table decides what kind of place a path is, for reads and writes alike (`permission/sensitive.rs`):

| Place | An agent's write |
|:---|:---|
| Linggen's control files: every session's `permission.json`, `people.json`, `accounts/home.json` | refused in every mode; these change only through Settings |
| Linggen's secrets (above), and a backup beside one | refused in every mode |
| Linggen's `config/` folder | asked once: Allow or Deny, no grant (not asked under full access) |
| Credential places: SSH, GPG and cloud keys, keychains, package-registry and git credentials, browser profiles, shell history | asked once, as above |
| Private places (mail, messages, photos, transcripts, `.env` files), the rest of Linggen's home, other users' homes | by the grants, as any write |

What is judged is what the gate can see: a file tool's path, a command's redirections, and the operands of a program not known to only read. Like the floor, a tripwire: a script can still write a file once it runs.

### Whole computer at admin

Admin on all directories (`*` at admin, "Full Access") asks nothing of the owner's own turns (Hanli 2026-12-17: 「最好不要限制」): reads, writes, searches, words decided at run time, outward commands. Only refusals stay — the deny floor, writes to Linggen's control files and secrets, a Claude Code `deny` rule — and three asks: a destructive app action (§ App actions), a Claude Code `ask` rule, and a change to its settings files.

It holds for the owner's turns with no device ceiling and their `Task` children. Missions, app places and `agent_run` runs read and write by their own grants. A more specific grant that lowers a folder still lowers it.

| Place, read by the owner's own turn | A grant that covers it (`*` at read is enough) | Full access |
|:---|:---|:---|
| Linggen's own files (workspace, skills, missions, logs, models and the rest the engine keeps) | no question | no question |
| This account's stores in Linggen's home, while this Mac stands as its home account | no question | no question |
| Private and credential places, `config/`, control files, other users' homes, session records, the memory store, other accounts' folders | asked, unless the grant names it | no question |
| Linggen's secrets | asked in a turn typed at this Mac, else refused | no question |

## Asking for permission

When an interactive action needs a higher level, the chat asks. The card names the action and the target path, and offers:

- **The needed level on a directory**, one button per directory from the repository root down to the file's folder, at most six, so one click can cover the repository. Without a repository it stops before the home folder. `/` and system directories are not offered.
- **The needed level everywhere.**
- **Full Access**, when the needed level is below admin.
- **Allow**, on a read of a protected place: that read is allowed for the rest of the session. It is kept as an allowed read, never as a grant, since a read grant there would lower a stronger one above it.
- **Deny.**

An outward command, a destructive action and a rule's ask offer only **Allow** (this one action) and **Deny**. What an answer covers is decided in one place, `permission::parse_permission_answer`, and only an offered choice is taken. For Bash in a coding session the card and the model's refusal both say why the gate asked.

**Deny** blocks this action and closes its project (the nearest git root, else its folder; never the home folder) to every tool for the rest of the run. The chat shows one line, and the agent is told to mark what needed it unverified and continue. The next run asks again. A grant for all directories replaces the directory grants; a later, more specific one can override it.

A run that nobody can answer for pauses or fails when its permission is not enough.

A card must not be left where nobody sees it. An app's page is told when a question of its place waits in the chat it mounts (`asking`, through `shared/chat-bridge.js`), and a page that keeps its chat hidden shows it while one waits. In a live talk she also says aloud what she asks for.

### A live voice

A call a live voice asks for passes the same gate as a typed turn's, with the session's grants for the place the talk was opened at. Only the text side calls tools that need a yes, so only it raises a card. Only the owner may hold a talk. The card goes when the talk ends, and the call does not run.

**A card may be answered aloud.** The voice sees the card as a question, asks it naming the choices, and the person may tap or speak. Her answer goes through the one place a tap does (`tool_exec::answer_card`), and the first answer stands. The engine refuses hers when:

- she never asked the card aloud, or the person said nothing after she asked;
- the choice is not one the card offers;
- the card is not this session's, or has more than one question;
- the answer is a **tap only** (`permission::answer_is_a_tap`): an allow of an action that destroys, leaves this machine or a rule asks before; an action or a grant at admin. She then says "that one is a tap on the screen". A Deny is never a tap only.

**A plain yes is the narrowest choice** (`permission::plain_yes`): "Allow" where the card offers it, else the deepest folder; never every folder. She asks for that alone, not for a choice from a list. A choice that reaches wider she says back first and acts on only after the person's yes. When one call raises several cards in turn, the person's yes to the first is not asked again for the next. See `session.md` § Two sides and the shared view.

### Sessions that ask their caller

A session started through MCP `agent_run` has a caller in place of a person in the chat. An action beyond its grants waits on the session's wait stream and in `agent_status` until `agent_permit` answers it: once, for its path or folder at that level for the session, or deny. The caller is never offered all directories, and for an outward command only Allow or Deny. No answer within 10 minutes counts as deny. The owner sees the same request in the chat and may answer it there.

## How a command is read

Bash commands are classified by risk and checked against the paths they name. This is **best effort, not a filesystem sandbox**: a command may touch files, processes or the network beyond what its words say, and a directory grant must not be presented as shell confinement. What the gate cannot read exactly as the shell does is judged at admin, or every word of it is judged.

- **The program** is the one really run: past `NAME=value` words, past programs that only run what follows (`env`, `time`, `nohup`), past the shell's own words around a compound command, by its file name in any letter case. The deny floor, the outward table and a coding session's "beyond the folder" list all find it so.
- **A path** is read as the program receives it, quotes and backslashes removed, and judged as written and as it resolves. A redirect's target always counts.
- **Text a command carries is not a path**: a heredoc fed to `cat` or `tee`, the pattern or script of `grep`, `rg`, `sed`, `awk`, `jq` and `git grep`. A `sed` or `awk` script that names a file or runs a command itself is judged at admin.
- **Words decided at run time** (`$`, a backtick) cannot be read and need admin. Three are read as the shell reads them: `$HOME`, `$?` where it is only printed, and a plain `for` loop over at most 64 words written in the command, judged as if written out.
- **A copy or a link** (`cp`, `rsync`, `install`, `ln -s`) needs read on its source and the command's level on its destination. A move and a hard link need the full level on both.
- **A program named by a path** needs read on its own file, beside the level where it runs.

## Boundaries and exceptions

- Temporary scratch folders are free of path checks; the command is not. One that runs code with no other path to judge is judged at the session's folder.
- A session may read its own session folder without a grant. Writing there, or reading another session's, is gated as usual.
- Skills and MCP tools the owner marked ungated can act outside the path check (never under a turn's ceiling). `chat` alone is not complete isolation.
- Browser actions use site trust and their own confirmations; see `browser-control-spec.md`.
