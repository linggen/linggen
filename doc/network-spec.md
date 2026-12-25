---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
status: describes what ships today; the open section is not built
---

# Linggen network — who talks to whom

One engine (`ling`) on the user's machine, on one port, and everything else is
a client of it. It hosts memory in the same process (`memory-spec.md`
§ Hosting & who reaches memory); there is no second daemon. Every arrow below
runs in the shipped code. What does not run yet is under § Open.

```mermaid
flowchart LR
  subgraph mac["The user's Mac"]
    ling["ling · engine + memory<br/>port 9527"]
    agents["Claude Code · Codex · other agents<br/>linggen plugin and its hooks"]
    cli["ling mem CLI"]
    shell["Linggen.app"]
    pages["Web UI · skill pages"]
    ext["Chrome + linggen-browser"]
    ollama["Ollama"]
  end
  mobile["Linggen Mobile"]
  machine["Another machine, approved"]
  site["linggen.dev"]
  third["third-party MCP servers"]
  providers["model providers"]

  agents -->|"MCP · /mcp"| ling
  machine -->|"MCP · /mcp, memory sync"| ling
  cli -->|http| ling
  shell -->|"http · health"| ling
  pages -->|webrtc| ling
  ext -->|websocket| ling
  mobile -->|"webrtc · LAN or relay"| ling
  mobile -->|"https · signaling, model, search"| site
  ling -->|"https · register, offers, cloud"| site
  ling -->|mcp| third
  ling -->|https| providers
  ling -->|http| ollama
```

## The engine

- **Listens** on `0.0.0.0:9527` on a Mac, so a phone reaches it with no
  setting; every off-machine request still needs a paired device. Elsewhere on
  `127.0.0.1:9527`. Settings → Phone → Phone access moves it.
- **Started by** Linggen.app (a LaunchAgent) or `ling`, and stays up.
- **One engine per store.** `memory/.store.lock` names the holder's pid and
  port; `ling status` and `ling mem` find a running engine there.

## Edges

**Into the engine**

| From | Transport | Path |
|:--|:--|:--|
| An agent on this machine, through the plugin or its own MCP entry | HTTP MCP | `/mcp`, the one door: memory, agents, browser, apps (`mcp-spec.md`) |
| Plugin hooks | HTTP MCP | `/mcp`: recall each turn, `memory_upkeep` at session start |
| Another machine, approved | HTTP MCP, its token in `x-linggen-device` | `/mcp`, the memory tools only |
| A replica of this memory | HTTP, the same token | `/mem/api/sync/*` |
| A machine asking to connect | HTTP, no token | `/mem/api/connect/request`, `/mem/api/connect/status/<id>` |
| `ling mem` CLI | HTTP | `/mem/api/memory/<verb>`; with no engine running, the store itself under the lock |
| Linggen's own agents | MCP, inside the process | `/mem/mcp`, this machine only |
| Linggen.app | HTTP | `/api/health`, every 15 s; three misses restart the engine |
| Web UI, phone on the LAN | WebRTC | `/api/rtc/token`, `/api/rtc/whip`, then every call on the channel (`webrtc-spec.md`) |
| Skill pages | WebRTC | the same, through `/shared/channel.js` (`webrtc-spec.md` § Skill pages) |
| A page holding a live voice | WebRTC, the same channel | `/api/live/*` (`session.md` § A live talk). The talk's own calls answer a loopback socket only, so a device's plain HTTP is refused |
| Phone off the LAN | WebRTC through the relay | an offer collected from linggen.dev |
| linggen-browser | WebSocket, the extension dials in | `/api/bridge/socket` |
| Skill scripts that use the browser | HTTP | `POST /api/bridge/call` |
| Yinyue on the phone, for memory | the data channel | `POST /api/memory/<verb>`, scoped to the phone's person |
| An old plugin | HTTP | `/mcp/memory` answers 410 `UPGRADE_PLUGIN` and forwards nothing (retired) |

**Out of the Mac**

| To | Why |
|:--|:--|
| Model providers, `linggen.dev/api/llm`, a local Ollama | inference |
| linggen.dev | register the machine, collect offers, account and entitlement, cloud voice and pictures, push to a closed phone |
| `linggen.dev/api/saves`, `/api/meters` | a skill's declared cloud save and token meter (`skill-spec.md` § Cloud) |
| GitHub (our repositories), then `linggen.dev/dl/*` | updates, the Python runtime, built-in skills. The mirror is used only on a connect failure, a timeout, a rate limit or a 5xx; a 404 is GitHub's word |
| npm, else GitHub, for the latest `openai/codex` version | the client version shown to ChatGPT: a plain GET with no token, only while signed in to ChatGPT, about once a day |
| The ChatGPT backend's model list | the account's models; a family moves to a newer model only after one tiny request on it answers |
| MCP servers the user added | their tools (`mcp-client-spec.md`) |

The phone itself calls linggen.dev for signaling, Yinyue's model and web
search. Everything else it does rides the data channel, so it works the same
on the LAN and through the relay.

### Why the phone's memory has its own door

Yinyue's tool loop runs on the phone, so she is the one caller that needs the
store from off the machine, and off the LAN there is no IP route to it: only
`http_request` frames on the channel. `POST /api/memory/<verb>` passes one verb
to the store and returns its answer whole. It declares no tool and no schema,
so it is transport, not a second copy of the memory tools for a model to choose
between. The phone's Ling tab needs none of it: it drives a session on the Mac.

## Where an address comes from

Two different questions. **Serve at** is a machine's declaration about its own
engine; **connect to** is a client's declaration about where to look. On one
machine they coincide, which makes them easy to merge by mistake; on a second
machine they are facts about different computers.

| Who | Reads |
|:--|:--|
| Serve at: the engine | `--port` or `LINGGEN_PORT`, else `[server].url` in the config (the older `host` + `port` still parse) |
| Connect to: plugin hooks | `~/.linggen/client.json`, else `LINGGEN_HOST` / `LINGGEN_PORT` / `LINGGEN_TOKEN`, else `127.0.0.1:9527` |
| Connect to: the plugin's `.mcp.json` | the environment only, since Claude Code expands it before any hook runs. `/linggen:config` mirrors `client.json` into it |
| Connect to: `ling status`, `ling mem` | the store lock |

**Nothing else asserts a bind address.** Linggen.app and the plugin's autostart
read `[server].url` and pass no port of their own. A second default, kept in
step by hand, once started a second engine at every session and split the
phone's traffic between two.

## Open network — a box nobody pairs with

A machine with no screen and no account (a team's shared server) cannot pair
a phone or sign in. **One switch, off by default**, `[server].open_lan`, moved
by `ling open-lan on|off` on the machine or by Settings → People at the
machine. While it is on, a caller that is neither paired nor on this machine is
let in **as the owner, as a caller on this machine is**: the web UI opens and
`/mcp` answers. There are no levels for people coming in this way. The decision
is "whoever comes in acts as the owner", made for a machine whose network is
trusted, so such a caller may also do what only someone at the machine may:
approve machines, set people's levels, open apps to agents, move this switch.

**One place decides**: the gate (`lan_gate` in `src/server/mod.rs`) asks
`src/server/open_lan.rs`, and no one else does (a test holds that). The gate
sends the request on as this machine's own, so no handler knows of the switch.
Its order: open paths, then a paired device's token (its own person, switch or
no switch), then the switch, then `pairing_required`.

What stays shut, on or off:
- a source address outside private networks (loopback, 10/8, 172.16/12,
  192.168/16, 169.254/16, IPv6 `::1`, `fc00::/7`, `fe80::/10`; not 100.64/10);
- a `Host` that is not an IP address or this machine's own name; names are
  read when the engine starts;
- an `Origin` that is not the address the caller reached us at, and a
  cross-site request with no `Origin` that does more than load a page.

It is visible: `ling status` and `ling doctor` print a `[WARN]` line while it is
on, and Settings shows the same sentence. The engine must listen beyond
loopback for anyone to reach it at all.

## Open

**A second machine, end to end.** Machines share memory as one primary and its
replicas, each with its own store (`memory-spec.md` § Across machines); a
machine with only the plugin points it at another machine's `/mcp` with a token.
Both paths ran between two engines on one Mac over its LAN address. Nobody has
yet done it from a real second machine.
