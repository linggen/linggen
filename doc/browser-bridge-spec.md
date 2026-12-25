---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Browser Bridge

The link between the engine and Linggen's Chrome extension (`browser-extension/` in this repo). Through it a skill reads a site with the person's own signed-in session, with no paid API, and an agent operates a visible tab (`browser-control-spec.md`). Cookies never leave the browser; only parsed results cross.

## Model

The extension is a host shell plus **modules**: `x` for X, `control` for browser control. A new site is a new module, not a new store listing, and host permissions cover only the modules' own sites.

Reads are **on demand**; nothing is harvested in the background. For a read, the extension opens a background `x.com` tab at the right address, lets the **page** make and sign its own API call, takes a copy of the answer, and closes the tab. It forges nothing, so X changing how it signs cannot break the bridge.

```
skill script ──HTTP──> engine ──WS req──> extension ──background x.com tab──> X
                         ^                    │
                         └───── WS res ───────┘
```

## Surfaces

| Endpoint | Caller | Purpose |
|:---------|:-------|:--------|
| `/api/bridge/socket` (WebSocket) | the extension | requests and answers |
| `POST /api/bridge/call` | skill scripts and pages | one call, answered when the extension has answered |
| `GET /api/bridge/status` | skill scripts and pages | `{connected, ext_version, modules: [{id, version, ready}]}` |

A call is `{module, op, params, timeout_ms?}` (default 20 s, at most 180 s) and returns `{ok: true, data}` or `{ok: false, code, message}`.

| Code | Meaning |
|:-----|:--------|
| `no_bridge` | No extension is connected; answered at once |
| `x_logged_out` | The browser is signed out of X |
| `module_unavailable`, `bad_request` | No such module, or an op or argument it does not take |
| `not_permitted`, `element_gone` | Browser control: the person declined, or the target left the page |
| `timeout`, `upstream_error` | No answer in time, or the page failed |

The person can fix `no_bridge` and `x_logged_out`, so a skill says those plainly. An empty list is a real answer.

## Transport

The extension dials, because an extension's worker cannot listen, and dials again when the link drops. One connection is live; a new one replaces the old, whose waiting calls are answered `no_bridge`.

**Keepalive.** Chrome stops an idle extension worker after 30 seconds, and only WebSocket *messages* count as activity. The extension therefore sends a `ping` every 20 seconds, which the engine ignores. Without it the bridge is connected for only part of each minute. With the engine down, a 30-second alarm wakes the worker to dial again.

Frames are JSON, told apart by `t`:

```
ext → engine   { "t": "hello", "ext_version": "1.0.0", "modules": [{ "id": "x", "version": "1" }] }
engine → ext   { "t": "ready", "bridge_version": "1" }
engine → ext   { "t": "req", "id": "req-1", "module": "x", "op": "search", "params": { "query": "…", "max": 15 } }
ext → engine   { "t": "res", "id": "req-1", "ok": true, "data": [ … ] }
ext → engine   { "t": "progress", "id": "req-1", "stage": "approval", "text": "Waiting for your OK in the browser — allow example.com?" }
ext → engine   { "t": "ping" }
```

`progress` is for a call waiting on something its caller cannot see: the person's OK, or another browser action ahead of it. A browser tool shows the latest line under its running row.

## X module

| op | Reads |
|:---|:------|
| `search` | posts matching a query |
| `targets` | recent posts of a list of accounts, in batches |
| `own` | the person's own posts, and what they have replied to |
| `mentions` | posts that mention the person |
| `following`, `whotofollow` | accounts they follow; X's suggestions |
| `post` | nothing: the one write (§ Posting) |

`user_lookup` and `followers` are named but not built, and answer `module_unavailable`.

**Match on shape, not on op names.** X renames its internal operations freely. A reader that waits for one by name then times out and returns an empty list, which looks the same as "there was nothing". It happened twice in August 2026, so a reader whose op name is unstable collects results by their shape.

**Allow about 45 s for an ordinary read.** It is mostly waiting: 3–10 s of pacing in the bridge, 4–9 s more in the module, up to 20 s for the page, 1–4 s before the tab closes. `targets` needs far more. A shorter timeout fails on the pacing alone.

## Posting

`post` is the bridge's one write, and turns the read design around:

- **Visible.** The tab is in front, in a group named "Linggen", so the person can interrupt it.
- **Not prompted**, because a person has just pressed Post on a draft in front of them. A prompt exists to ask before an *agent* acts.
- **Typed and clicked** as real input, since X's composer drops text set from a script.
- **Read back before sending.** If the composer does not hold what was typed, it stops: a post cannot be recalled.
- **Confirmed by X.** It is reported as sent only when X's own answer gives the new post's id. On a failure the tab stays open, so the person sees the real state.

**No agent may call it.** `post` is no tool, in a session or at the MCP door; a person's press on a skill's page reaches it, and a call that comes from no page is answered `not_permitted`. That keeps "the agent never posts" true. Giving it to a model is a separate decision, and the prompt for posting must then come back.

## Security

- The socket is on this machine only, and only a browser extension may connect.
- Cookies, tokens and CSRF values stay in the browser.

Out of scope: direct messages, follows, background polling, and any extension page beyond its popup and the permission window.
