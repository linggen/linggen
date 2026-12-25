---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Browser Control

An agent operates the user's own Chrome — goes to a page, reads it, clicks, types, scrolls, takes a picture — the way Claude in Chrome does. It runs over the [Browser Bridge](browser-bridge-spec.md) as the module `control`, and changes nothing in how the bridge's reads work.

## Model

One **controlled tab**, in a group named "Linggen", visible so the person can watch and step in. The agent reads the page, acts, and reads again.

```
agent ──tool call──> engine ──WS req──> extension ──DevTools protocol──> controlled tab
```

**By reference first, by pixel as a fallback.** `browser_read` `op=page` returns the page's accessibility tree, at most 400 nodes, where each node that can be acted on has a `ref`. Clicking and typing by `ref` is robust and cheap, and any general model can do it. A screenshot and coordinates serve what the tree cannot show. A `ref` goes stale when the page changes: the answer is `element_gone`, and the agent reads again.

Sessions and outside agents share the one tab.

## Tools

Three tools, defined once in `engine/tools/browser_def.rs`. A Linggen session and the MCP door (`mcp-spec.md`) are offered the same names, ops, arguments and texts; only the wording of an answer differs.

| Tool | Op | Does |
|:-----|:---|:-----|
| `browser_open` | `navigate` | Loads an address, or goes back or forward |
| | `tab_open` | Opens an address, making the controlled tab if there is none |
| `browser_read` | `page` | The tree with its refs; `filter: interactive` for only what can be acted on |
| | `screenshot` | A picture of the tab or a region |
| | `console` | Recent console messages |
| | `tabs` | The controlled tab's state |
| `browser_act` | `click` | By `ref`, or by coordinate |
| | `type` | Into a `ref` or the focused field |
| | `key` | A key or chord |
| | `scroll` | The page or an element |
| | `wait` | For the load, a selector or a time (10 s at most) |
| | `tab_switch`, `tab_close` | Brings the tab to the front, closes it |

A call is checked before the browser is asked: an unknown field, a missing `url` or a click with no target is refused with the form that works. An old tool name in a skill's or agent's tool list is read as the tool that now holds it.

**Why sessions have their own tools and do not go through MCP.** The engine and the extension are Linggen's own two halves, and MCP is for tools across vendors. A session's tools also put a screenshot into the conversation and show the waiting line. The door exists for other vendors' agents. It is in the engine because an extension cannot listen, so some program on the machine must.

## Execution

The extension drives the tab through the Chrome DevTools Protocol (`chrome.debugger`): real input, true pictures. Chrome then shows its "started debugging this browser" banner. That is expected, and users are told so it does not read as malware.

Every command has a time limit, since a page behind a dialog may never answer and would hold up all that follow. After attaching, the extension checks that the session answers for the tab it asked for; some Chromium browsers map tab ids to another tab.

## Permission and safety

The gate is in the **extension**, so every caller passes the same one. The engine has none of its own.

- **Reading is free**, and so are `scroll`, `wait`, `tab_switch`, `tab_close`, and going back or forward.
- **Acting asks once for each site.** `navigate`, `tab_open`, `click`, `type` and `key` on a site not yet trusted open a small window: *Always allow this site* (until revoked in the popup), *Allow once* (for this browsing session), *Deny*. No answer in 120 seconds, or closing it, is a deny: `not_permitted`.
- **Some actions always ask**, on a trusted site too: paying, passwords and security, deleting, and posting or sending as the person. It is judged by what the action would reach, however it is made: the thing under a clicked point, the field typed into, the button Enter would press. What cannot be seen is asked about. That prompt never offers "Always", and its answer covers one action.
- The prompt is the extension's own window, so a page cannot draw, press or dismiss it.

## Distribution

The Chrome Web Store. The listing states the browser-control purpose plainly, since the `debugger` permission draws scrutiny. `install.sh` cannot install an extension, so an answer of `no_bridge` tells how to get it.

Out of scope: more than one controlled tab, browsers not built on Chromium, control with no visible tab, and getting past bot checks or CAPTCHAs.
