---
type: spec
reader: Coding agent and users
guide: |
  Product specification — describe what the system should do and why.
  Keep it brief. Aim to guide design and implementation, not document code.
  Avoid implementation details like function signatures, variable types, or code snippets.
---

# Models

Which models Linggen can use, which one a turn runs on, what happens when it
refuses, and what a call cost.

## Related docs

- `agent-spec.md`: an agent's own model.
- `product-spec.md`: the multi-model principle.
- `storage-spec.md`: where credentials and usage are kept.

## Providers

| How a person gets a model | `provider` | Sign-in or key |
|:---------|:-----|:-----|
| Linggen Cloud | set by the engine | linggen.dev account |
| ChatGPT subscription | `chatgpt` | `ling auth login`, or Settings → Models |
| Claude | `anthropic` | API key, or the Claude subscription sign-in |
| OpenAI, Google Gemini, DeepSeek, Qwen Cloud, OpenRouter, Groq | `openai`, `gemini`, `deepseek`, `qwen`, `openrouter`, `groq` | API key |
| Ollama | `ollama` | none, local |
| Any other address | a name the person types | API key; OpenAI-compatible or Claude wire |

Claude runs on Anthropic's own wire and ChatGPT on the Responses API. The rest
speak OpenAI-compatible chat completions. The presets are one table,
`provider/models/presets.rs`.

### Default: Linggen Cloud

New installs start on `qwen3.8-flash` through Linggen Cloud. It needs no key,
only a sign-in (`ling account login`, or in the app). The chat models are the
site's list: the engine reads `GET /api/cloud/models`, keeps the last good
answer in `~/.linggen/cache/cloud-models.json` for offline, and before its
first read knows only that starter. The list also declares each model's
thinking levels, "off" among them. The person ticks models in Settings →
Models; only ticked ones reach a chat's picker. Usage shows as a percentage.

Linggen Cloud means who pays (Linggen's keys, the subscription), not the path
the traffic takes. It offers exactly four uses:

1. **Chat**: the models the site lists, through linggen.dev.
2. **Live voice**: Qwen's realtime audio, for the chat's live talk and Lingyu's
   lessons. A subscriber's device gets a short-lived key from linggen.dev and
   connects straight to the provider. Usage is metered. The person's own key
   never pays for it. Gemini Live is for development only
   (`LINGGEN_LIVE_DEV`).

   Each entry of `live::PROVIDERS` serves one **role** of a talk:

   | Role | Model |
   |:--|:--|
   | `talk`, the realtime voice | `qwen-audio-3.1-realtime-flash` |
   | `hear`, streaming recognition | `qwen3-asr-flash-realtime` |
   | `speak`, streaming speech | `qwen-audio-3.1-tts-flash`, in Ling's voice `longanqian_v3.1` |

   A page asks `/api/live/token {provider, role}` (default `talk`) and opens
   that socket itself, at most ten grants a minute. `hear` and `speak` serve a
   cascade talk (`session.md` § A talk's two modes).

   A realtime talk runs two models of one Ling: the voice, and the session's
   text model beside it, resolved as for a typed turn (`session.md` § Two sides
   and the shared view). Changing one drops only its own cache.
3. **Read-aloud**: Yinyue's voice, `qwen3-tts-flash`, the default for
   subscribers. The local voice is the free and offline choice, and takes over
   when the Cloud voice is refused or unreachable.
4. **Pictures**: `GenerateImage` draws only here, with `qwen-image-3.0`, for
   subscribers (a trial is refused), $0.03 a picture from the one allowance.
   Square, portrait or landscape; a prompt of at most 2,000 characters. The
   tool is offered when this Mac knows the account may spend on Linggen Cloud.
   There is no local picture model and no ChatGPT drawing.

Dictation is not Linggen Cloud's: it is Apple's, on the device, and local
Whisper elsewhere.

### ChatGPT sign-in

Three built-in models, one per family: Sol, Terra and Luna (Luna is the
default). They update by themselves. Once a day and at sign-in the engine reads
the backend's list and moves a family to its newest model, after one tiny
request on it has answered. Defaults and paired phones follow the family; a
session or mission pinned to an older id keeps it while the backend lists it.
Settings says when a family moved and can stay on the previous model. Offline
or signed out, the compiled models stand. Tokens live in
`~/.linggen/codex_auth.json` and refresh themselves; `ling auth logout` signs
out.

### Configuration

Models are rows in `linggen.runtime.toml`:

```toml
[[models]]
id = "gemini-flash"
provider = "gemini"
url = "https://generativelanguage.googleapis.com/v1beta/openai"
model = "gemini-2.5-flash"
```

| Optional field | Purpose |
|:------|:--------|
| `context_window` | The window, when the provider does not report it |
| `supports_tools` | Force native function calling on or off |
| `reasoning_effort` | Effort for this row, when nothing nearer chose one (below) |
| `max_output_tokens` | Output limit for an Anthropic model, clamped to the model's cap. Other providers ignore it |

### Web UI setup

Nobody at Linggen maintains a model list for key providers. In **Settings →
Models** the person clicks **Add provider**, picks a preset or **Other…** (a
name, an address, the wire), and pastes the key once. Nothing is ticked for
them. Under the provider is one model input:

- Typing suggests ids from the provider's own list, unfiltered. A full id and
  Enter adds it even when the list cannot be read.
- For Ollama, a name it does not have offers to download it, with progress.
- A wrong pick (a speech or embedding id) fails on first use with the
  provider's own error.

A preset's address is fixed. Changing a typed provider's address asks whether
to keep the key. Removing a provider takes its models and key; the chain goes
on without them, and the confirmation names the default or fallbacks it holds.
The page draws what `GET /api/providers` answers and decides nothing.

A row whose id contains `realtime`, or that `live::PROVIDERS` declares at its
host, is live voice; every other row is chat (`provider/kinds.rs`).

### Defaults by use

Settings → Models holds the chat chain, the effort and the reading voice.
`GET /api/uses` gives the page each option's readable name and source, and what
Automatic comes to now. Pictures and dictation have no choice. Apps follow the
chat default unless the skill declares a `model`.

**Effort (思考强度).** One resolver, `provider/models/effort.rs`, decides after
the call's actual model is known. The first one set wins:

1. the internal turn's own intent (a light turn asks for low),
2. the session's choice, cleared when its model changes,
3. the agent file's,
4. the model's remembered choice in `[uses.model_effort]`, for interactive chat,
5. the row's `reasoning_effort`,
6. the model's **default level**, sent like any other.

The default level is the Codex list's for a ChatGPT model, the site's for a
Linggen Cloud model, high for Claude with a key, and medium otherwise. An old
stored `auto` means the default level. What a model offers:

| Model | Levels |
|:--|:--|
| ChatGPT sign-in | what the Codex list names; low, medium and high before it is read |
| Linggen Cloud | what the site declares; only the person's own choice is sent |
| Claude with a key | low, medium, high, xhigh, max |
| DeepSeek with a key | off, low, high, max; with no choice, nothing is sent |
| Other OpenAI-compatible | low, medium, high, where the model reasons |
| Claude sign-in, Ollama, a room's model | none |

A choice the model does not offer runs at its default level, stays chosen, and
the chat is told once. A provider that refuses the field is asked once more
without it, and that model offers no effort until the engine restarts. The
chat shows the control only where there is something to choose.

## Prompt cache

A provider bills a repeated beginning of a request at a fraction of the price,
so the engine keeps each request's beginning the same from turn to turn:

- The system prompt holds nothing that changes per turn. The clock, presence
  and memory recall go beside the turn as system messages, and stay where they
  were written.
- ChatGPT caches nothing without a key: the engine sends `prompt_cache_key` and
  the `session_id` header.
- Anthropic caches only what a request marks: the engine asks for automatic
  caching, at api.anthropic.com only, since a compatible gateway may not take it.
- A capped session (Yinyue's) trims its history in chunks, so the beginning
  holds between cuts.
- OpenAI keys, Gemini, DeepSeek and Ollama cache by themselves.

## What a session cost

Every model call is counted, per session and per model, in the session's
`usage.json`: `input` (not served from the cache), `output`, `cache_read` and
`cache_write`. A call is counted however it ends (finished, stopped, failed,
dropped, or a summary), because the provider bills it. A call whose provider
reports nothing counts as `unreported`; one refused before it opened is not
counted. Each call keeps the billing class its model had at that moment.

No price is looked up, configured or estimated for a key provider (Hanli,
2026-11-26: 「不设置BYOK的价格上限了」). A session shows tokens, and the person
sets budgets in the provider's own console. Models that bill an account (the
ChatGPT or Claude sign-in, Linggen Cloud, a room's) or run on this machine are
left out of a session's spend. Linggen Cloud is billed by the site, and the
page shows the percentage used. An old ledger that holds amounts is summed as
stored.

One answer (`server/session_cost.rs`) serves the page
(`GET /api/workspace/state`) and a caller of a delegated job (`agent_status`),
as `usage`: each model's counts, their totals, and which tokens have no price.

A skill's Linggen Cloud meter (`cloud.meter`) counts everything but the cache
read: `input + cache_write + output`.

## Output limit (Anthropic)

Anthropic requires an output limit on every request, and one that is too small
cuts a coding run. The engine learns each model's cap once from the Models API:

| Request | Limit |
|:--|:--|
| With tools | the cap, at most 64,000 |
| Text only (a summary, a title) | 8,192 |
| A model the host cannot describe | 8,192 |
| `max_output_tokens` in the row | replaces both, clamped to the cap |

It is 64,000 and not the full 128,000 because the limit counts against the
window and the output rate limit. A request can still overflow the window; the
engine sends it once more with the room left (at least 1,024 tokens), and
otherwise compacts (`session.md` § Compaction).

Other providers get no limit, except 65,536 `max_completion_tokens` for a
reasoning model on chat completions. What the model is told when a reply is cut
is in `agentic-loop.md`.

## Credentials

Keys live in `~/.linggen/credentials.json`, not in the TOML, which may be
committed to git. A key belongs to a provider at an address, so all its models
share it, and adding or removing a model never touches it.

For one call, the first found wins: the row's `api_key` in the TOML (not
recommended), a key kept for that one model, the key of its provider and
address, then the environment: `LINGGEN_API_KEY_{MODEL_ID}`, then
`LINGGEN_API_KEY_{PROVIDER}` (uppercase; `-`, `.` and `/` become `_`).

## Default model

`routing.default_models` holds the default for new sessions, then the
person's fallbacks in order. Settings → Models edits it. Changing the default
keeps the fallbacks, and an unavailable fallback stays listed until removed.

**A sign-in makes work possible.** When a person signs in (ChatGPT or
Linggen) and the default cannot run, the first model that sign-in makes ready
becomes the default, and one line says so. A default that can run is never
changed. A run that cannot start for want of a sign-in says so and names a
ready model, or that none is ready.

## Which model a turn runs on

One rule, `engine/model_choice::resolve`, for a chat turn, the companion's
turn, a mission and a delegated run:

- **Asked**: the picker's model, the one a session keeps for a member, the
  companion's setting (`auto`: Linggen Cloud when signed in), or a mission's
  `model:`. A retired built-in id runs as its successor.
- **Nothing asked**: the app's declared `model`, else the agent's own chain:
  the config's override, the agent file's `model`, the default, the first
  configured model.
- **Asked but cannot run here**: the standing model runs instead, the kept pin
  is cleared, and a notice says which model answers and why. In a session with
  switching off (`model_fallback: false`, the default for `agent_run`) the turn
  fails on the asked model, named.
- **A model named for a helper** (`Task` or `agent_run`) never gives way: one
  the asker may not run is refused before it starts.
- **A room's guest** runs only the models the room shares.

`AgentEngine::run_on` alone sets a turn's model; a lock test fails on any other.
The chat bar's "Default (…)" asks the engine for the same answer.

## Auto-fallback

When a model refuses for a reason about itself, the engine tries the next one
and stays on it for the rest of the run. Such reasons are a rate limit or usage
window, an empty wallet, a context too long, a server error, an unreachable or
silent backend, or an empty answer. A bad request or a missing key is shown
instead: another model would only hide it.

- **Two switches.** `routing.model_fallback` (on by default; Settings → Models)
  and the session's own `model_fallback`. A fallback during a turn needs both.
- **Silence.** No first event within `routing.first_event_timeout_secs`
  (default 30; local models exempt) is a stall: asked once more, then the next
  model.
- **The bench.** A refusing model is skipped by every session until the time
  its provider named, else 60 seconds (30 minutes for an empty wallet), an hour
  at most. A success clears it. A context overflow benches nothing. A later
  turn that skips the model gives the same reason.
- **The last resort** is Linggen Cloud's model, after the person's own list.
  Settings names it; it is the design, not a list entry, so it cannot be
  removed there.
