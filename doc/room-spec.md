---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Rooms

> **Off by default.** Rooms are not what the product is for right now. One
> switch turns the whole feature on: `rooms_on = true` in `room_config.toml`,
> read once at start (`src/server/rooms_switch.rs`), with a switch of its own on
> linggen.dev. Off, every way into rooms answers "rooms are off", the pages show
> nothing about them, and room records are left untouched. The code stays and
> returns with online play in 灵境.

An owner opens a **room** to share their models with other people (consumers). The owner's Linggen calls the model for them.

Why: a new user has no API key, and getting one costs money and a sign-up. An owner often has capacity to spare: a subscription with idle tokens, a local Ollama model. A room lets the new user chat at once.

Related: `webrtc-spec.md` (transport), `permission-spec.md` (what a guest may do), `session.md`.

Not goals: payments or real money, end-to-end encryption (the owner's machine must read a message to call the model), connections between consumers, guaranteed uptime.

## Membership

- **One room per owner**, on one machine. To make another, delete the first.
- **At most four consumers.** Each connects to the owner directly; they never connect to each other.
- A person may join several rooms, never their own.
- **No re-sharing.** Only the owner's own models can be shared; a model that comes from another room is never offered, which prevents loops.
- The owner can remove a member, and a consumer can leave. Deleting the room removes everyone.

| Room | How people come in | Trust |
|:-----|:-------------------|:------|
| Private | the owner's invite link; not listed | family, a team, friends |
| Public | listed on linggen.dev; anyone with an account | strangers: do not share secrets |

## Consumer modes

- **Browser.** The consumer opens the room on linggen.dev, and the owner's UI comes through the data channel as a consumer page: chat, sessions, the allowed skills, the budget, a privacy notice, a leave button. Settings, files, projects and missions are not shown.
- **Linggen.** The consumer's own Linggen uses the owner's models as a remote provider (`proxy:<model>` in its model list). The agent, its tools and its files stay on the consumer's machine; the owner sees only the inference requests.

## Owner controls

In Settings, the owner chooses the shared models, the tools (a chat, read or edit preset, or one by one), the skills, the number of consumers, the daily token budgets, and whether the room is public. Nothing is shared until a model is chosen; the tools start as web search and web fetch.

**The room is the ceiling.** A consumer cannot use a tool, skill or model the owner has not shared, and never sees a permission prompt: everything is decided on the owner's machine (`permission-spec.md`).

Turning the room off drops its consumers at once and marks it on linggen.dev.

## Token budget

The owner may set a daily budget for the room and one for each consumer. The owner's Linggen counts and enforces both, since it makes the calls. A request over the budget is refused with "Token budget exhausted for today". Counts start again at midnight UTC.

## Privacy

The owner's Linggen processes every message. Consumers are told this before they join and while they chat.

## Provider considerations

Rooms use the owner's keys, which some providers restrict. Linggen's position: a room is sharing, not reselling; a private room for family or a team is within reasonable use; local models have no such limits and suit public rooms best; a provider that objects can be left out of public rooms.

## Not built

- **Auto-dispatch**: "Start chatting" on linggen.dev finds a free public room by itself, so it feels like a cloud service.
- **Credits**: a community currency. Owners earn by tokens served, consumers spend at the same rate, new accounts get a starter allowance. Never real money, never transferable, never sold.
- Abuse reports and taking a public room off the list.
