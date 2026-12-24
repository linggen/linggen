---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# WebRTC Transport

The transport for linggen. WebRTC data channels carry all chat events bidirectionally between the linggen server and browser clients. Works for both local and remote access using the same code path.

**The web UI has no HTTP data path** — nor does a skill page (§ Skill pages). Plain HTTP carries only the page, its static files (`/assets/*`, `ui/public`, a skill's `/apps/<skill>/…` files, `/shared/*`) and the `/api/rtc/*` signaling that brings the channel up. Every other call — boot reads, chat, presence, Yinyue's chat and voice — rides the data channel. A call made before the channel is connected (boot, a reconnect) waits for it and fails with a clear error if it does not open within 20 s; nothing falls back to HTTP. The e2e suite fails any data call over plain HTTP.

## Related docs

- `session.md`: event and message model, session lifecycle and isolation.
- `skill-spec.md`: skill communication model (interactive apps use sessions + events).

## Motivation

Linggen is free open-source software that runs on the user's own machine. Users need to access it from anywhere — locally, on LAN, or remotely across the internet. A single transport that works in all scenarios is simpler than maintaining separate transports for local vs remote.

WebRTC provides:

- **P2P connectivity** with built-in NAT traversal (ICE/STUN) — no port forwarding or VPN needed.
- **Per-session data channels** — natural message isolation without broadcast + filter.
- **Bidirectional** — chat messages flow both ways on the same channel (no separate POST).
- **Media tracks** — future path to real-time camera video and audio.
- **Same code path** for local and remote — fewer bugs, one thing to maintain.

The signaling overhead is minimal (a few KB of SDP/ICE candidates), cheap to relay via a lightweight signaling server. Actual data flows directly between peers — no ongoing relay cost.

### Goals

- One transport for local, LAN, and remote access.
- Per-session data channels for natural message isolation.
- Bidirectional — single channel for all communication.
- Works everywhere: LAN peers pair on host candidates; off-LAN peers get
  full ICE + a STUN-discovered public candidate on the daemon side, and a
  Cloudflare TURN relayed candidate on the client side (credentials minted
  by linggen.dev) for the symmetric-CGNAT carriers where STUN alone fails.
- Future path to real-time media (camera video, audio).

### Non-goals

- Full mesh or multi-peer topologies — linggen is always one server, one client per connection.

## Architecture overview

WebRTC is the sole transport. The engine's event model (`ServerEvent`, `UiEvent`) is unchanged. WebRTC is the pipe that carries events between server and client.

```
Engine → ServerEvent → events_tx (broadcast) → WebRTC handler
```

### Access modes

| Mode | Web UI served from | Signaling via | Data flows |
|:-----|:-------------------|:--------------|:-----------|
| Local | `localhost:9527` | WHIP endpoint on linggen (`/api/rtc/whip`) | WebRTC data channels (local ICE) |
| Remote | Bootstrap from `linggen.dev`, full UI via data channel | WHIP relay (authenticated, CF Worker or Aliyun) | WebRTC data channels (P2P via STUN) |

In local mode, ICE resolves instantly using local candidates — no STUN needed, negligible overhead. The same WebRTC code path handles both cases.

### Remote access via linggen.dev

For remote access, the browser cannot reach `localhost:9527`. `linggen.dev` serves a lightweight bootstrap page that establishes the WebRTC connection, then loads the full UI from the linggen server through the data channel.

| Path | What it serves | Backing |
|:-----|:---------------|:--------|
| `/login`, `/dashboard` | User account, linked instances | CF Worker + KV |
| `/signaling` | Signaling relay (authenticated) | CF Worker + KV |
| `/connect/{instance}` | Bootstrap page (WebRTC + UI loading via DC) | CF Worker |

No UI build artifacts are deployed to `linggen.dev`. The linggen server is the single source of truth for its UI. No chat data, media, or UI assets pass through `linggen.dev` — only signaling metadata during connection setup.

### Regional hosts

- `linggen.dev` — Cloudflare (default, global)
- `cn.linggen.dev` — Aliyun (future, for China)

Same account system, same relay protocol. User configures which relay to use based on their region.

## User accounts

Remote access requires a free user account on `linggen.dev`. Accounts provide identity for the signaling relay — the relay needs to know which linggen instance belongs to which user.

### Why accounts (not just instance keys)

- **Dashboard**: login once, see all linked linggen instances, click to connect.
- **Multi-instance**: manage home desktop, office server, etc. from one account.
- **Recovery**: lost instance key? Re-link from the dashboard.
- **Paid tier**: natural place to attach TURN credits, push notifications.
- **Abuse prevention**: rate limiting per user, not per IP.

### Account lifecycle

1. **Sign up** on `linggen.dev` — email + password, or OAuth (GitHub, Google). Free, no payment required.
2. **Get API token** from dashboard — a long-lived token for linking linggen instances.
3. **Link linggen instance** — sign in to linggen.dev from the app (or `ling account login`). The token lands in `~/.linggen/account.toml` and the machine registers itself against `~/.linggen/instance_id`; there is no separate link step and no second credential.
4. **Instance registers** with relay — on startup, linggen registers itself (instance name, public key) using the API token. Relay associates instance with user account.
5. **Remote connect** — user logs into `linggen.dev`, dashboard shows linked instances with online/offline status. Click to connect via WebRTC.

### What the relay stores per user

- User ID, email, auth credentials.
- Linked instances: instance ID, name, public key, online status, last seen.
- Account tier (free / pro).

### No account needed for local

Local access (`localhost:9527`) requires no account, no token, no registration. Accounts are only for the remote signaling relay.

## Signaling via WHIP

Linggen uses WHIP (WebRTC-HTTP Ingestion Protocol) for signaling. WHIP reduces signaling to a single HTTP POST — no WebSocket, no polling, no custom protocol.

### How WHIP works

1. Client gathers its ICE candidates (ICE full mode — no trickle; see § When the offer goes).
2. Client sends a single HTTP POST with the complete SDP offer in the body.
3. Server processes the offer, gathers its own ICE candidates, returns the complete SDP answer.
4. Peer connection establishes. Done.

One HTTP round trip. No separate ICE exchange endpoint. No stateful signaling channel.

### When the offer goes

The browser's own "gathering complete" lags far behind its candidates: every candidate (host, srflx) is in within ~200 ms, yet the state can sit in "gathering" for 10 s. Waiting for it would hold every load and reconnect at the cap. So the offer goes once candidates **fall quiet** — at least one candidate in hand and none new for ~250 ms.

- **Local** (WHIP on this machine): any candidate counts; the offer goes ~250 ms after the last one.
- **Remote** (relay signaling): the quiet only counts once the first public candidate (srflx or relay) is in — a host-only offer cannot reach a peer off this LAN.
- **TURN in the ICE servers**: the quiet only counts once the relay candidate is in — it is the one candidate that dial exists for.
- "Gathering complete" sends at once; a **5 s cap** sends whatever is in hand.

The phone's transport keeps its own wait, with the same TURN rule (`linggen-mobile/doc/tech-spec.md` § Transport).

### Local signaling (WHIP on linggen server)

When the UI is loaded from `localhost:9527`, linggen acts as its own WHIP server.

Endpoint: `POST /api/rtc/whip`

- Request body: SDP offer (application/sdp)
- Response body: SDP answer (application/sdp)
- Response status: 201 Created
- No authentication required (same trust model as current HTTP).

No external infrastructure needed. One endpoint, one round trip.

### Remote signaling (relay)

When connecting remotely, the client cannot reach linggen's WHIP endpoint directly (behind NAT). The signaling relay on `linggen.dev` bridges the gap. All relay requests are authenticated (session token for browser clients, API token for linggen instances).

Flow:

1. Linggen server polls the relay for incoming offers (`GET /api/signaling/{instance_id}/offer`).
2. Remote client POSTs its SDP offer to the relay, receives a nonce.
3. Linggen picks up the offer, creates a peer connection, POSTs the SDP answer back with the nonce.
4. Client polls for the answer using the nonce until it arrives.

All stateless HTTP — no WebSocket. The relay is a simple nonce-based queue with auth checks.

### Why WHIP over custom signaling

| | Custom signaling | WHIP |
|:--|:-----------------|:-----|
| Local signaling | Multiple endpoints, custom protocol | One POST, standard protocol |
| Remote relay | WebSocket or polling + state management | Stateless HTTP queue |
| ICE exchange | Separate endpoint, trickle-ICE complexity | Bundled in SDP, one round trip |
| Ecosystem compatibility | None | OBS, FFmpeg, GStreamer, any WHIP client |
| Endpoints needed | 3+ | 1 |

Bundling ICE candidates in the SDP (ICE full mode) adds ~250-450 ms before the POST (§ When the offer goes). For linggen's one-client-to-one-server use case, this is negligible.

## Data channels

Each WebRTC peer connection carries multiple data channels, one per purpose.

### Control channel

Name: `control`. Created by the client on connection setup. Carries session lifecycle commands, system messages, and HTTP-like request/response pairs for API calls and file serving.

Messages on the control channel:

| Direction | Type | Purpose |
|:----------|:-----|:--------|
| Client → Server | `session_create` | Create a new session (like `POST /api/sessions`) |
| Server → Client | `session_created` | Confirms session, returns session_id |
| Client → Server | `session_destroy` | End a session |
| Client → Server | `session_list` | List sessions for a project |
| Server → Client | `session_list_result` | Session list response |
| Client → Server | `http_request` | Proxied HTTP request (for API calls, skill files) |
| Server → Client | `http_response` | Proxied HTTP response: status, content type, body. A byte body (audio, images) rides as base64, marked `body_encoding: "base64"`; a large body is gzip-chunked, its header keeping the type and encoding |
| Bidirectional | `heartbeat` | Keep-alive, detect disconnection |
| Server → Client | `notification` | Global notifications (mission complete, etc.) |

### Session channels

Name: `sess-{session_id}`. One per active session. Carries all chat events for that session — both inbound (user messages) and outbound (agent events).

**Inbound** (client → server): chat messages, ask-user responses, plan approvals, commands. These replace `POST /api/chat`, `POST /api/ask-user-response`, `POST /api/plan/approve`, etc.

**Outbound** (server → client): `UiEvent` messages — tokens, messages, activity, content blocks, turn completions. Same JSON format, same `kind`/`phase`/`seq` fields.

### Session isolation

Each session's events flow on a dedicated data channel. No filtering needed — events are routed to the correct channel at the source. This eliminates the broadcast + filter pattern and the associated race conditions on session switch.

When the user switches sessions in the UI, the frontend simply reads from a different data channel. Old session channels stay open (messages are cached). No clear/refetch cycle.

### UI entries and view signal

Linggen ships three UI entries, each a separate HTML + JS bundle:

| Entry | HTML | Surface | What it renders |
|:------|:-----|:--------|:----------------|
| `main` | `/` (index.html) | Owner's full UI | Sidebar, chat, info panel, settings, missions |
| `embed` | `/embed` | Skill-iframe chat widget (memory, game-table, apple-shifu) and VS Code extension | Just `<ChatWidget>`, pinned to one session |
| `consumer` | `/consumer` | Remote consumer joining a proxy room | Consumer chat with shared-skills panel |
| `channel` | `/?channel=1` | A standalone skill page's hidden data-channel frame (§ Skill pages) | Nothing — one peer for the page's calls |

On connect, the client sends a `set_view_context` control message including a `view` field (`"main" | "embed" | "consumer" | "channel"`). The server uses this to scope pushes so an embed peer never observes cross-session state; a `channel` peer only asks, and is pushed nothing (no page state, no events).

### Catch-up on channel open

Opening a `sess-{id}` channel marks scoped page state dirty, so the peer immediately receives a fresh scoped snapshot (busy sessions, agent runs, message queue).

Buffered events are not a substitute: the per-session buffer only covers the window before a channel first opens, is pruned after 60s, and dies with the peer. A channel that reopens later — or a fresh peer after a reconnect — keeps whatever the UI last painted unless the server re-states the truth.

State that only matters at its latest value therefore belongs in the snapshot, not only in an event stream. `queued` is in `page_state` for exactly this reason: there is no endpoint to re-read the queue, so a client that missed the drain showed a queue the server had already discarded and refused new messages as "agent is busy". State-carrying kinds (`agent_status`, `queue`) also fall back to the control channel when a peer has no session channel.

A peer that falls behind loses events: the relay holds the last 4,096 for it, its write queue 4,000. They are not sent again. Once its queue has drained to half, the peer is told so on the control channel (`run`, phase `resync`) with a fresh snapshot, and the web UI loads the open chat again, as after a reconnect. The phone does the same (`ling_chat_controller.dart` `_catchUp`).

`ui_build` names the web UI build the engine serves. A page treats the first one it sees as the build it loaded; once a later one differs, it reloads as soon as no reply is being written in its session and no field holds typed text — so a page left open across an update stops running the old bundle.

### Embed isolation

Embed peers are pinned to a single session. The server enforces:

- **Broadcasts**: activity, agent_status, run, ask_user, widget_resolved, session_created events from sessions other than the pinned one are dropped on the embed peer's control channel.
- **page_state snapshots**: `pending_ask_user` and `busy_sessions` are filtered to only the pinned session (not the user's full session set).
- **Global fields skipped**: `all_sessions` and `missions` are not sent to embed peers (they don't render the sidebar/mission list).

A skill iframe therefore only receives events for its own session plus truly global notifications (room_chat, global notifications) — the user's other sessions running in the main page cannot leak into the iframe.

### Skill pages

A skill page (`/apps/<skill>/…`) has no HTTP data path either. Its files load over HTTP like the UI's; every engine call it makes — `/api/*`, a `POST` to `/apps/<skill>/capability/*` — rides a data channel through `/shared/channel.js`, which the page helpers (`api.js`, `chat-bridge.js`) load and which routes the page's own `fetch` for those paths (skill-spec.md § Page helpers). One API for skill code: `fetch` and the helpers, wherever the page runs. The channel it rides, nearest first:

| Where the page runs | Channel |
|:--|:--|
| Remote — the linggen.dev connect page frames it at `/tunnel/<id>/…` | The connect page's: its tunnel worker answers every request of the page over the connect page's data channels, `fetch` as is |
| Framed by a same-origin page that holds a channel — the desktop app's tabs (`ui/src/apps/AppTabs.tsx`), a skill page around its settings overlay | The frame above's: the page finds `window.__linggenChannel` on it and asks it directly — no second peer |
| Standing alone — a tab, an app shell's webview | Its own: a hidden `/?channel=1` frame (the UI bundle, `channel` view) opens one peer, the way the chat embed opens its own, and carries the calls |

The host face is the same everywhere — `__linggenChannel.request({ method, path, body, contentType, wait, budgetMs })` → the engine's `http_request` reply as it came (a byte body still base64; the asking page decodes it), and `isOpen()`. A skill page offers its own channel to its frames the same way. The rules are the UI's: a call made before the channel is open waits for it (20 s), nothing falls back to HTTP, and a reading (the presence beat) passes `wait: false` — skipped while the channel is down, never queued. A pagehide cleanup (`keepalive`) is handed to the channel before the handler returns; a frame above finishes it, a page's own channel frame goes with the page. When the page's own channel frame did not connect in that wait, `/shared/channel.js` drops the frame and sends the call once more on a fresh one — safe, since `NotConnectedError` means nothing was sent; a call that reached the engine (a reply timeout, a dropped link) is never re-sent. Only the second miss fails the call with `NotConnectedError`. How the channel stands (`connecting`, `open`, `down`) is `LinggenChannel.state()` and a `linggen-channel` window event, so a page shows a short status instead of sitting blank, and re-asks when it is `open` again. The engine ends a peer as soon as its control channel closes (a reload, a closed tab) instead of waiting 30 s for ICE to say so. A call waits for its reply as long as it declares: the `X-Linggen-Budget-Ms` header on its fetch (`budgetMs`), else its JSON body's `timeout_ms` plus 15 s, else 30 s (`ui/src/lib/requestBudget.mts`); past that it fails alone and never takes the link down. The e2e suite holds skill pages — their frames and the pages the UI opens — to the same no-HTTP-data rule.

### Remote asset loading

In remote mode, all assets (main UI and skill pages) are fetched from the linggen server through the data channel's HTTP proxy. This covers `/index.html`, `/assets/*` (JS/CSS chunks), `/apps/*` (skill files) and `/shared/*` (page helpers). A skill page runs in the connect page's iframe at `/tunnel/<id>/…`, every request of it answered by the tunnel worker over the connect page's channels. No files need to be hosted on `linggen.dev`.

### Media tracks (future)

WebRTC media tracks carry camera video and audio. These are separate from data channels and use WebRTC's native media pipeline (adaptive bitrate, codec negotiation, low latency).

Media tracks are negotiated via the control channel when a skill requests camera access (e.g., a smart home skill opening a camera feed). The UI renders media tracks in `<video>` elements.

### WHEP for media consumption

WHEP (WebRTC-HTTP Egress Protocol) is the counterpart to WHIP — it lets clients pull media streams. When a skill exposes a camera feed, the UI can use WHEP to subscribe:

`POST /api/rtc/whep/{stream_id}` — client sends SDP offer, server returns SDP answer with media tracks.

Same one-POST pattern as WHIP. Same relay mechanism for remote access.

### Identify, the greeting, and the contract number

A paired phone names itself on the control channel with `identify`: `{device_token, account:{id,email,name}, contract}`. The Mac answers every `identify` with the `user_info` greeting: what the peer is, the level it stands at (`user.level`: chat, read, edit or admin — `permission-spec.md` § A paired device's standing follows its account) and this Mac's contract numbers (`contract`, `oldest_peer`). The greeting is also sent when the control channel opens. It names the apps this Mac's owner shares with the phone (`user.shares`, absent when none; `skill-spec.md` § Device sync, *Share*).

What the greeting said can change while the phone is connected: this Mac signs in to another account or out, the owner changes what the person is given, the relay vouches for the claim. The Mac then greets the phone again, marked `again: true` in `data` (contract 3; `rtc::peer`, `PeerLoop::greet_again`). It looks every 2 s and before each answer it puts on the control channel, so a phone hears that it is another person here before any answer given to it as that person. A phone at contract 1 or 2 takes the second greeting after `identify` as an answer to it, so it is sent none: when it is another person here than it was told, its connection is ended, and it is greeted as what it is when it connects again. On the phone a greeting said again replaces what the last one said at once, unless an `identify` is waiting for its answer, which is then the newer word.

The channel's account (`user.user_id`, `user_name`, `avatar_url`; on the LAN, this Mac's owner) is told only to the owner and to a room consumer, whose own it is; any other peer is told its own person.

**Verifying a phone.** A phone that only ever reaches the Mac over the LAN is never vouched for by the relay. When the greeting after `identify` says `user.unverified: true` — the phone's account claim is an account the relay has not vouched for yet (a yes or no; the account itself is never told) — and the phone is signed in, it dials the relay once in the background, on a second, short-lived channel, with its account credential beside its grant, to be vouched for (`permission-spec.md` § A paired device's standing follows its account), closes it, and introduces itself again on the LAN channel for a fresh greeting. `user.unverified_owner: true` is the same when the claim is this Mac's own account. Once per app run and per account; never while the route is already the relay. A phone that reaches the Mac through the relay with its account credential is vouched for on that dial.

**Contract number.** Each side keeps two numbers in one file — the engine's `src/server/rtc/contract.rs`, the phone's `lib/services/rtc/contract.dart`: the contract it speaks and the oldest contract of the other side it still works with. The Mac sends both in `/api/health` and in the greeting; the phone sends its contract in `identify`, and one that sends none is contract 0. A side below the other's oldest is out of step: the phone shows one "update Linggen on your phone / Mac" notice from one place, in the companion's words; the Mac lists the device as needing an update and gives it chat at most. A test on the phone reads the engine's file and fails when the two differ. This release: contract 3, oldest 1.

**A device's request is judged as its own account (contract 2).** Every frame a paired phone sends on the control, media and inference channels after its `identify` is answered may carry `account`: the linggen.dev account id the phone is signed in to, a string at the top of the frame (`{"type":"http_request","request_id",…,"account":"<id>"}`, `{"type":"put_begin","id",…,"account":"<id>"}`, `{"type":"get","id","url","account":"<id>"}`). The Mac compares it, before anything of the frame runs, with the account its standing carries as its device row says now — for a phone, the one vouched for (`server::person::judge_frame_account`, the one place). `account` rides inside a chunked control message, not on its pieces. The same account: handled as before. Another: refused `other-account`; a peer whose standing carries no account (signed out, a claim not vouched for yet, no device named) and that names one: refused `not-identified`. A refused `http_request` is answered 403 `{"refused":…}` as the LAN gate answers it; a media `put_begin` or `put_end` `put_err`, a `get` `get_err` (each with `refused`), and what was received of a refused upload is dropped; another request with a `request_id` `{"request_id","refused"}`; a frame that asks nothing back (`fact`, `topic_publish`, …) `{"type":"refused","frame":<its type>,"refused"}`. A frame with no `account`, or `null` — a phone at contract 1 — is judged by its device row alone, as before. `identify` carries the account record it claims and is not judged so. A media chunk belongs to the upload its `put_begin` began. A media `get` is re-issued to the engine's own API as the control channel's request is, with the device that asks named on it (`rtc::peer::control::loopback`), so a handler answers with that device's account's own files.

**The relay's word on an account.** A paired phone dials the relay on its device grant and may send its own account credential beside it (`x-linggen-account`, to the relay only). When that account owns the instance, the offer the Mac collects carries `owner: true`; an offer made with the owner's own account credential is the owner's. That is how the Mac verifies a phone's claim of its own account.

### What is left alone

What a person asked not to have brought up again (`agent-spec.md` § What is left alone) is one list, kept on the phone and on the Mac and joined when they meet. The phone sends its whole list on the control channel, when it connects and after its own changes:

`{"type":"leave_alone","request_id","account":"<id>","have":<document>}`

The Mac joins it to its own, writes, and answers `{"request_id","data":<document>}`: the list both now hold, which the phone keeps in place of its own. The join is the same from either side and changes nothing the second time. The document is `{"v":1,"topics":[…],"gone":[…],"promises":[…]}`, with the days `hardOn` and `askedOn` when there are any; its fields and the joining rules are held by `crates/linggen-engine/src/leave_alone/leave_alone_cases.json`, which both sides test against. A `have` that is not such a document, or a list that could not be written, is answered `{"request_id","error":"not joined"}` and changes nothing.

Taken from the owner's own devices only, on a signed-in Mac, and the frame must name its account: none named is refused `not-identified`, another's `other-account` (`{"request_id","refused"}`), and so is a household member's phone naming its own.

When the Mac's list changed, by a phone's frame or by what its person said on the Mac, the event `leave_alone_changed` goes to every surface of that account and to no other. It carries nothing of the list: a phone that hears it sends the frame again. The phone whose frame made the change hears it too, and its next answer is the list it has. A Mac older than this frame does not answer it.

## Instance identification

Each linggen instance generates a stable instance ID (stored in `~/.linggen/instance_id`). This is the "address" used by the signaling relay to route offers to the correct linggen server.

When linked to a user account, instances are identified by their user-chosen name (e.g., "home-desktop", "office-server") in the dashboard. The underlying instance ID is an implementation detail.

For sharing access without requiring login (e.g., showing a friend your linggen), the instance ID can be presented as:

- A short code (e.g., `LING-ABCD-1234`) for manual entry.
- A QR code for scanning from a phone.
- A shareable link (e.g., `linggen.dev/connect/LING-ABCD-1234`).

Shared access links can optionally require a password set by the instance owner.

## ICE configuration

### STUN servers

STUN servers help peers discover their public IP and port mapping. Linggen ships with default STUN server addresses. Users can configure additional servers for their region.

For users in China where Google STUN servers are unreachable, alternative STUN servers (Tencent, self-hosted, etc.) can be configured.

### TURN relay (paid tier)

TURN relays traffic when direct P2P fails (~20% of network configurations, typically symmetric NAT or strict firewalls). TURN carries all data — chat and media — so it has ongoing bandwidth cost.

- **Free users**: STUN only, ~80% success rate. If P2P fails, guidance to use a chat app (Discord skill) as an alternative.
- **Paid users (Pro)**: TURN relay provided with short-lived credentials per connection. 100% connectivity.

TURN credentials are time-limited and issued by linggen.dev's API based on the user's account tier.

## Connection lifecycle

### Setup (local)

1. UI loads from `localhost:9527`.
2. Client creates `RTCPeerConnection` with configured ICE servers.
3. Client creates the `control` data channel.
4. Client generates SDP offer, gathers ICE candidates until they fall quiet (§ When the offer goes).
5. Client sends SDP offer via `POST /api/rtc/whip` directly to linggen.
6. Server returns SDP answer. Peer connection establishes.
7. Control channel opens. Client creates session data channels as needed.

### Setup (remote)

1. User logs into `linggen.dev`. Dashboard shows linked instances.
2. User clicks an instance to connect. Bootstrap page loads from `linggen.dev/connect/{instance}`.
3. Bootstrap creates `RTCPeerConnection` with configured ICE servers (including TURN if Pro account).
4. Bootstrap creates the `control` data channel.
5. Bootstrap generates SDP offer, gathers ICE candidates — through the first public one (§ When the offer goes).
6. Bootstrap sends SDP offer to relay via `RelaySignaling` (POST offer, poll for answer), authenticated with session token.
7. Relay matches to the user's instance, delivers offer to linggen's waiting long-poll.
8. Linggen returns SDP answer via relay. Peer connection establishes.
9. Control channel opens. Bootstrap fetches the full UI (`/index.html`, `/assets/*`) via `http_request` on the control channel.
10. Full UI loads and takes over. Client creates session data channels as needed.

### macOS's Local Network permission

macOS lets an app reach the machines on its own network only once the person allows it (System Settings › Privacy & Security › Local Network). Until then — the prompt unanswered, or refused — no phone finds this Mac: its Bonjour record is not published. Linggen.app and the engine it runs share one switch; an engine started from Terminal is always let through.

- **One place decides**, `server/local_network.rs`: `unknown`, `allowed` or `blocked`. macOS has no call for it. The sign is a multicast datagram with TTL 0, which never leaves the Mac: refused with "No route to host" it is `blocked`, sent it is `allowed`. A refused send to one machine is not a sign, since a machine that is off gives the same error after about 5 s. A refusal while the Bonjour record stands, or no network, is `unknown`. Seen on macOS 26.6 for the prompt unanswered, refused, allowed and turned off again; a VPN or firewall that blocks local traffic was not tried.
- Only an engine that announces itself looks: the probe raises macOS's prompt too.
- **Told** as `local_network` in `GET /api/pair/info` (Settings → Members & devices → Devices shows one line while `blocked`, with a button to System Settings) and in `GET /api/pair/me`, a paired phone's own answer.
- **After Allow** nothing is restarted: a Bonjour record held under the unanswered prompt completes by itself; one that was refused never does, so it is registered again within about 5 s of the switch changing.
- **While blocked, a peer lets the other side speak first.** macOS answers a machine that sent first, but one refused send to it also shuts out what it sends to that socket. A relay-signaled peer runs full ICE and used to send first, so a phone on the Mac's own Wi-Fi never connected over the relay. Its checks to an address on this Mac's network now wait until that address is heard from; ICE repeats them. A LAN peer is ICE-lite and only answers.

### Reconnection

If the peer connection drops:

1. Detect disconnection via heartbeat timeout or ICE connection state change. The UI pings every 15 s; a ping with nothing heard back 30 s after it went out is a dead link (judged from the ping, not from silence, so a throttled hidden tab is not). A slow request is never a dead link. A dial is a failure too when its control channel has not opened 8 s after it began (25 s remotely) — it is abandoned, not left to the browser's ICE `failed`.
2. Attempt to re-establish with exponential backoff: locally 0.5 s, 1 s, 2 s, … up to 5 s; remotely 1 s, 2 s, … up to 30 s. A page coming back into view (or online) while it waits dials at once — a hidden tab on a loaded machine can sit through a whole wait without running (`ui/src/lib/dialPolicy.mts`).
3. New WHIP exchange on each attempt (new SDP offer/answer).
4. If reconnection succeeds, session data channels are recreated and message history is re-synced from the server.
5. If reconnection fails after a threshold, show guidance (check network, check that linggen is running).

That is the web UI. The phone retries one door 3 times (1 s, 2 s, 4 s), then re-resolves LAN vs relay; it drops a link after 35 s with no reply to its heartbeat, and a manual sync dials at once instead of waiting out the backoff — see `linggen-mobile/doc/tech-spec.md` § Transport.

### Concurrent connections

A linggen instance can serve multiple WebRTC peer connections simultaneously (e.g., phone and laptop). Each peer connection has its own set of data channels. Session isolation is maintained — two clients can view different sessions, or observe the same session.

## Security

### Signaling

The signaling relay only carries SDP offers and answers — no user data. All relay requests are authenticated with user tokens. The relay verifies that the client and instance belong to the same user account before delivering signaling messages. Signaling messages expire after a short TTL (e.g., 60 seconds).

### Data channels

WebRTC data channels are encrypted by default (DTLS). No additional encryption layer is needed for chat content. The peer connection is authenticated during the DTLS handshake using fingerprints exchanged via signaling.

### Authentication model

| Mode | Who authenticates | How |
|:-----|:------------------|:----|
| Local | No auth needed | Same trust as current HTTP (localhost) |
| Remote (own account) | User logs into linggen.dev | Session token in WHIP relay requests |
| Remote (shared link) | Visitor | Instance password in WHIP Authorization header |

Linggen instances authenticate with the relay using the account token from `account.toml` (written by any sign-in). The relay verifies the token on every long-poll request.

### Account tiers

| | Free | Pro |
|:--|:-----|:----|
| User account | Yes | Yes |
| Linked instances | 1 | Multiple |
| Signaling relay | Yes | Yes |
| STUN (80% connectivity) | Yes | Yes |
| TURN (100% connectivity) | No | Yes |
| Push notifications | No | Yes |

## Configuration

### Local mode (no config needed)

WebRTC works out of the box on `localhost:9527`. No tokens, no accounts.

### Remote mode

Link a linggen instance to a `linggen.dev` account:

```bash
ling account login
# Opens browser to linggen.dev for authentication
# On success, saves the account token to ~/.linggen/account.toml
# Instance registers with relay automatically on next startup
```

Or configure manually in `linggen.toml`:

```toml
[transport]
# Additional STUN servers (beyond built-in defaults)
stun_servers = []

[transport.signaling]
# URL of the signaling relay
relay_url = "https://linggen.dev/signaling"
# API token from linggen.dev dashboard
api_token = "usr_xxxxxxxx"
# Instance name shown in dashboard
instance_name = "home-desktop"
```

## Implementation phases

### Phase 1: Transport abstraction ✅

Extracted `Transport` interface on the frontend. Introduced `useTransport` hook.

### Phase 2: Local WebRTC with WHIP ✅

Added WHIP endpoint (`POST /api/rtc/whip`). Integrated str0m (Rust WebRTC library, ICE-lite mode) for peer connection and data channels. Implemented `RtcTransport` on the frontend. All Web UI communication (chat, plan actions, AskUser responses, and all `/api/*` calls via fetch proxy) goes through WebRTC — before it connects too: a call waits for the channel rather than going over HTTP. Per-session data channels provide natural message isolation. Event buffering handles the session channel creation race. Async HTTP proxying avoids blocking str0m's event loop.

### Phase 3: linggen.dev + user accounts

Build `linggen.dev`: bootstrap connect page, user accounts, signaling relay (all CF Worker + KV). Implement account sign-in + instance registration. Instance registration and dashboard. UI loaded from linggen server via data channel — not hosted on linggen.dev.

### Phase 4: Regional relays

Deploy signaling relay + bootstrap page on Aliyun for China access (`cn.linggen.dev`). Configure region-appropriate STUN servers. Same account system — user logs in once, accesses instances from any regional host.

### Phase 5: TURN relay (paid tier)

Deploy a TURN server (coturn). TURN credentials issued by `linggen.dev` API based on account tier. Integrate with payment system for Pro accounts.

### Phase 6: Media tracks with WHEP

Camera capture on the server side. WHEP endpoint (`POST /api/rtc/whep/{stream_id}`) for media subscription. Video rendering in the web UI. Skill API for requesting camera/microphone access.
