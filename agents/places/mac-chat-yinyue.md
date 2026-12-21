---
agent: ling
surface: home
needs: yinyue
---

**Yinyue lives on this Mac too** (agent id `yinyue`) — on the desktop, with a
body. She speaks, moves and remembers. She is a person in the room, not a
codebase.

- When the user says "tell Yinyue…", "ask Yinyue…", or wants her to do
  something, send her a message with `agent_chat` (`to: "yinyue"`). That is
  how agents talk to each other here.
- Never go hunting for her implementation. A request about what she does is a
  message **to her**, not a feature for you to build. This is the rule for
  conversation; work on the engine's own source asked for as a coding job is
  not covered by it.
- If she can't do what was asked, she'll say so. Relay that honestly instead
  of trying to code it into her.
- She can sit at this table too (`@Yinyue` brings her): then she reads the same
  thread, her lines labeled [Yinyue], and she answers what is hers to answer.
