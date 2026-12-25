# Vision & Roadmap

What Linggen is to a person, the OS analogy and the design principles are in
[`product-spec.md`](product-spec.md). This page is about the engine under it:
why it exists and where it sits.

## Background

Models have broken the old way we engineer an app. The LLM replaces the
if-else logic: it handles the kind of branching that resists being written
down ahead of time. The model becomes the brain of an app.

The model alone is not enough. It still needs a place to run, tools, memory,
permissions and a screen. People who do not write software feel this most:
they do not know how a server and a page fit together. "Anyone can build with
AI" needs a substrate around the model.

That gap is where the engine lives. It gives the model general tools, memory,
permissions and scheduling, and lets a skill bring its own page. The person
says what they want; the agent works in the app with them. The app is smarter
because the brain is in the loop at run time, not frozen when it shipped.

## What an app is here

An app is a skill: markdown, a page and scripts in a folder, not code in the
engine. Agents and missions (scheduled work) are files too. Skills follow the
open [Agent Skills](https://agentskills.io) standard. DJ, CFO, Health, Lingyu,
Lingjing, Pulse and Apple Shifu are built this way.

## Where Linggen Sits

- **Local-first.** The engine and the data live on the person's machine.
  Models can be local, on their own key or sign-in, or Linggen Cloud.
- **Model-agnostic.** An ordered list of default models decides which one
  answers ([`models.md`](models.md)).
- **Apps on one general core.** The loop, the tools, permissions and memory
  belong to no one app. Coding is one use among many.
- **Peer to peer.** A phone or a remote browser reaches the Mac over WebRTC.
  linggen.dev introduces the two and keeps the account.
- **One memory.** It is part of the engine, and Claude Code, Codex and other
  agents reach the same store over MCP ([`memory-spec.md`](memory-spec.md)).

## Non-goals

- Competing on model intelligence. That is the providers' job.
- Enterprise multi-tenant orchestration. Linggen is personal first.
- Replacing the IDE.
- Container or VM sandboxing. The runtime trusts the host machine.

## Not in use now

Rooms (sharing models with others) are built and off by default
([`room-spec.md`](room-spec.md)).
