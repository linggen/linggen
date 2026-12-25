---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# WebRTC Transport

One transport for local, LAN and remote access: WebRTC data channels between the engine and its clients (the web UI, skill pages, the phone). One server, one client per connection; an engine serves many connections at once, each with its own channels.

**The web UI has no HTTP data path** — nor does a skill page (§ Skill pages). Plain HTTP carries only the page, its static files (`/assets/*`, `ui/public`, a skill's `/apps/<skill>/…` files, `/shared/*`) and the `/api/rtc/*` signaling that brings the channel up. Every other call — boot reads, chat, presence, voice — rides the data channel. A call made before the channel is connected waits for it and fails with a clear error if it does not open within 20 s; nothing falls back to HTTP. The e2e suite fails any data call over plain HTTP.

Why WebRTC: peers connect directly through NAT with no port forwarding or VPN, data is encrypted (DTLS), each session has its own channel, and local and remote run the same code. linggen.dev carries only the signaling.

Related: `session.md` (events, sessions), `skill-spec.md` (skill pages), `permission-spec.md` (what a peer may do).

## Access modes

| Mode | Web UI from | Signaling | Data |
|:-----|:------------|:----------|:-----|
| Local, LAN | the engine, port 9527 | `POST /api/rtc/whip` on the engine | direct |
| Remote | the engine, through the data channel | the relay on linggen.dev | direct, or through TURN |

**Local needs no account.** Remote access needs a linggen.dev account (GitHub, Google or Apple sign-in), which tells the relay which machines belong to whom. Signing in on any surface (`ling account login`, the app) is all it takes: the token lands in `~/.linggen/account.toml`, the machine registers under the stable id in `~/.linggen/instance_id`, sends a heartbeat every 5 minutes and collects offers. Signing out takes it offline. A machine is shown online for 10 minutes after its last heartbeat.

**The engine is the one source of its UI.** `linggen.dev/app/connect/<id>` is a small page that brings the connection up, then loads `/index.html`, `/assets/*`, `/apps/*` and `/shared/*` through the control channel. No UI build, chat or file is hosted on linggen.dev.

## Signaling

Signaling is one exchange (WHIP): the client gathers its ICE candidates, sends one complete SDP offer, and gets one complete answer. No trickle, no signaling socket.

- **Local**: `POST /api/rtc/whip` with the SDP offer, under the token from `/api/rtc/token`. It answers 201 with the SDP answer.
- **Remote**: the client posts its offer to `/api/signaling/<instance>/offer` and gets a nonce; the engine, long-polling that address (held about 20 s), takes the offer and posts the answer; the client polls `/answer` with the nonce. An offer lives 60 s.
- The relay takes an offer from the account that owns the instance, a device that machine paired (its grant), a phone scanning the open pairing code, or a room's guest while rooms are on. The engine presents its account token.

### When the offer goes

The browser's own "gathering complete" lags far behind its candidates: every candidate (host, srflx) is in within ~200 ms, yet the state can sit in "gathering" for 10 s. Waiting for it would hold every load and reconnect at the cap. So the offer goes once candidates **fall quiet** — at least one candidate in hand and none new for ~250 ms.

- **Local** (WHIP on this machine): any candidate counts; the offer goes ~250 ms after the last one.
- **Remote** (relay signaling): the quiet only counts once the first public candidate (srflx or relay) is in — a host-only offer cannot reach a peer off this LAN.
- **TURN in the ICE servers**: the quiet only counts once the relay candidate is in — it is the one candidate that dial exists for.
- "Gathering complete" sends at once; a **5 s cap** sends whatever is in hand.

The phone's transport keeps its own wait, with the same TURN rule (the phone repository's `tech-spec.md`).

### ICE, STUN and TURN

- On this machine and the LAN the engine is ICE-lite and answers on host candidates. Through the relay it runs full ICE and offers the public address STUN gave it: Cloudflare, Google, then a server in mainland China, where Google is blocked.
- **TURN** carries the traffic where no direct path exists, as on mobile networks with symmetric NAT. linggen.dev mints short-lived Cloudflare TURN credentials: 24 hours for a signed-in account or a paired phone, 5 minutes for a phone that is pairing. It is not tied to a paid plan. The web pages use STUN only; the phone asks for TURN.

## Data channels

### Control channel

`control`, made by the client. It carries:

- `http_request` → the engine's answer: status, content type, body. A byte body rides as base64, marked `body_encoding: "base64"`; a large body is gzip-chunked.
- Chat, clear, compact, plan answers and `ask_user_response`.
- `heartbeat`, `identify`, `set_view_context`, topics and facts, room chat.
- From the engine: `page_state`, notices, and events for sessions the peer has no channel for.

### Media channel

One data channel (`media`) carries bulk bytes: a phone's photo uploads (`put_*`) and its downloads (`get`), one at a time each way. The frames are written down once, at the head of `src/server/rtc/peer/media_channel.rs`.

- **A download goes on from where it broke off.** `get` may carry `from` (the bytes held) and `tag` (the file's name from `get_begin`). An answer with `from` is the rest; without it, the whole file.
- **A download can be given up** with `get_stop`; it still ends with its own `get_end` or `get_err`.
- **A download never holds up an answer.** All channels share one association that sends in the order written, so media in the pipe is bounded by time: about one second of what the link has been seen to carry (`peer/pacing.rs`), not the 1 MiB send buffer. Over a 40 KB/s relay an answer during a song waited 35 s without this and 1.1 s with it. `tests/rtc_link_bench.rs` holds it.

### Session channels

`sess-{session_id}`, one per open session, engine to client only: tokens, messages, activity, content blocks, turn ends. Events go to the right channel at the source, so switching sessions reads another channel; nothing is cleared and fetched again.

### Views

One UI bundle serves every surface. After connecting, the client names its view in `set_view_context`, and the engine scopes what it pushes:

| View | Address | What it is |
|:-----|:--------|:-----------|
| `main` | `/` | The owner's full UI |
| `embed` | `/embed` | The chat widget in a skill page or VS Code, pinned to one session |
| `consumer` | `/consumer` | A room guest's chat |
| `channel` | `/?channel=1` | A standalone skill page's hidden channel frame; it asks, and is pushed nothing |

An `embed` peer never sees another session: events of other sessions and room chat are dropped, pending questions and busy sessions are narrowed to its own, and the session and mission lists are not sent.

### Catch-up on channel open

Opening a session channel sends the peer a fresh snapshot at once (busy sessions, agent runs, queue). The event buffer is no substitute: it covers only the time before a channel first opens, is pruned after 60 s and dies with the peer.

State that matters only at its latest value therefore belongs in the snapshot, not only in the stream. `queue` is there for this reason, and it goes over the control channel when a peer has no session channel: a client that misses the drain cannot read the queue anywhere else.

A peer that falls behind loses events: the event bus holds the last 4,096 for it, its write queue 4,000. They are not sent again. Once its queue has drained to half, the peer is told so on the control channel (`run`, phase `resync`) with a fresh snapshot, and the web UI loads the open chat again, as after a reconnect. The phone does the same.

`ui_build` names the web UI build the engine serves. A page treats the first one it sees as the build it loaded; once a later one differs, it reloads as soon as no reply is being written in its session and no field holds typed text — so a page left open across an update stops running the old bundle.

### Skill pages

A skill page (`/apps/<skill>/…`) has no HTTP data path either. Its files load over HTTP; every engine call it makes — `/api/*`, a `POST` to `/apps/<skill>/capability/*` — rides a data channel. `/shared/channel.js`, which the page helpers load, routes the page's own `fetch` for those paths, so skill code is the same wherever the page runs (`skill-spec.md` § Page helpers). The channel, nearest first:

| Where the page runs | Channel |
|:--|:--|
| Remote: the connect page frames it at `/tunnel/<id>/…` | The connect page's. Its tunnel worker answers every request of the page, files too |
| Framed by a same-origin page that holds a channel (the desktop app's tabs, a skill page around its settings) | That page's, found as `window.__linggenChannel`; no second peer |
| Alone: a tab, an app window | Its own: a hidden `/?channel=1` frame opens one peer |

The UI's rules hold here too, and these:

- **Waiting.** A call made before the channel is open waits 20 s. A reading, such as the presence beat, passes `wait: false`: it is skipped while the channel is down, never queued.
- **One retry, and only when nothing was sent.** A page's own frame that did not connect in time is dropped, and the call goes once more on a fresh one. A second miss fails with `NotConnectedError`. A call that reached the engine is never sent again.
- **A call's budget** is the `X-Linggen-Budget-Ms` header on its fetch, else its JSON body's `timeout_ms` plus 15 s, else 30 s; two hours at most (`ui/src/lib/requestBudget.mts`). Past it the call fails alone and never takes the link down.
- **State.** `LinggenChannel.state()` and a `linggen-channel` window event say `connecting`, `open` or `down`, so a page shows a short status and asks again when it opens.
- **Leaving.** A `keepalive` call made at pagehide goes out before the handler returns. A frame above finishes it; a page's own frame goes with the page.

## Who a peer is

### Identify, the greeting, and the contract number

A paired phone names itself on the control channel with `identify`: its device token, the account it claims, and its contract number. The engine answers with the `user_info` greeting, also sent when the channel opens: what the peer is, the level it stands at (`permission-spec.md` § A paired device's standing follows its account), the apps this Mac's owner shares with it, and the Mac's contract numbers.

- **Greeted again.** What the greeting said can change while the phone is connected: the Mac changes account, the owner changes what the person is given, the relay vouches for the claim. The engine looks every 2 s and before each answer, and greets again with `again: true`, so a phone hears that it is another person here before any answer given to it as that person. A phone below contract 3 would misread a second greeting, so its connection is ended instead and it is greeted afresh when it returns.
- **The channel's account** (id, name, picture) is told only to the owner and to a room guest, whose own it is. Any other peer is told its own person.

**The relay's word on an account.** A paired phone dials the relay on its device grant and may send its account credential beside it, to the relay only. The relay tells the Mac which account that is, and whether it owns the instance. This is how the Mac verifies the account a phone claims.

**Verifying a phone.** A phone that only comes over the LAN is never vouched for by the relay. When the greeting says `unverified` (or `unverified_owner`, when the claim is this Mac's own account), a signed-in phone dials the relay once in the background on a second, short-lived channel, closes it, and introduces itself again on the LAN. It does so once per app run and account, and never when the route is already the relay.

**Contract number.** Each side keeps two numbers in one file (`src/server/rtc/contract.rs`; the phone's `lib/services/rtc/contract.dart`): the contract it speaks, and the oldest contract of the other side it still works with. The Mac sends both in `/api/health` and the greeting; the phone sends its own in `identify`, and none means 0. A side below the other's oldest is out of step: the phone shows one "update Linggen on your phone / Mac" notice, and the Mac lists the device as needing an update and gives it chat at most. A test on the phone fails when the two files differ. Now: contract 3, oldest 1.

**A device's request is judged as its own account** (contract 2). Any frame a phone sends after `identify` may carry `account`, the linggen.dev account id it is signed in to. One place (`server::person::judge_frame_account`) compares it, before anything of the frame runs, with the account the device stands as:

| The frame's account | Answer |
|:--|:--|
| The same | Handled |
| Another | Refused, `other-account` |
| Any, on a peer that stands as no account | Refused, `not-identified` |
| None (a phone at contract 1) | Judged by its device row alone |

The refusal comes back in the shape the frame expects: 403 for an `http_request`, `put_err` or `get_err` for media (what was received of the upload is dropped), else a `refused` message. In a chunked message `account` sits inside the message, not on its pieces; a media chunk belongs to the upload its `put_begin` began. `identify` itself is not judged this way. A media `get` runs as the device that asks, so it reaches that account's own files only.

## Connection lifecycle

### macOS's Local Network permission

macOS lets an app reach the machines on its own network only once the person allows it (System Settings › Privacy & Security › Local Network). Until then — the prompt unanswered, or refused — no phone finds this Mac: its Bonjour record is not published. Linggen.app and the engine it runs share one switch; an engine started from Terminal is always let through.

- **One place decides**, `server/local_network.rs`: `unknown`, `allowed` or `blocked`. macOS has no call for it. The sign is a multicast datagram with TTL 0, which never leaves the Mac: refused with "No route to host" it is `blocked`, sent it is `allowed`. A refused send to one machine is not a sign, since a machine that is off gives the same error after about 5 s. A refusal while the Bonjour record stands, or no network, is `unknown`. A VPN or firewall that blocks local traffic was not tried.
- Only an engine that announces itself looks: the probe raises macOS's prompt too.
- **Told** as `local_network` in `GET /api/pair/info` (Settings → Members & devices → Devices shows one line while `blocked`, with a button to System Settings) and in `GET /api/pair/me`, a paired phone's own answer.
- **After Allow** nothing is restarted: a Bonjour record held under the unanswered prompt completes by itself; one that was refused never does, so it is registered again within about 5 s of the switch changing.
- **While blocked, a peer lets the other side speak first.** macOS answers a machine that sent first, but one refused send to it also shuts out what it sends to that socket. A relay-signaled peer runs full ICE and used to send first, so a phone on the Mac's own Wi-Fi never connected over the relay. Its checks to an address on this Mac's network now wait until that address is heard from; ICE repeats them. A LAN peer is ICE-lite and only answers.

### Reconnection

- **A dead link** is a heartbeat with nothing heard back 30 s after it went out (the UI pings every 15 s), or a failed ICE state. It is judged from the ping, not from silence, so a throttled hidden tab is not dead. A slow request is never a dead link.
- **A dial fails** when its control channel has not opened 8 s after it began (25 s remotely).
- **Redial** waits 0.5 s, doubling to 5 s locally; 1 s doubling to 30 s remotely (`ui/src/lib/dialPolicy.mts`). A page that comes back into view or online dials at once.
- Each dial is a new offer. Once connected, session channels are made again and history is read again.
- The engine ends a peer as soon as its control channel closes, or after 90 s without a word from it.

The phone keeps its own rules: the phone repository's `tech-spec.md`.
