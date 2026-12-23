# A made-up month

Does a life told in passing come back ten months later? `month.jsonl` is a
month of ordinary remarks in two languages: life, coding, and work that is not
coding, mixed in the same days. Everybody in it is invented. `questions.jsonl`
is what is asked in the winter after. The design it measures:
`doc/memory-spec.md` § "Decided 2026-12-23: note much, keep it as facts".

| Field | Says |
|---|---|
| `mark` | `life`, `work` (people, not code), `why` (why it was decided, what failed, how they like to work): to be noted. `no` (code, a document, an app or general knowledge holds it): not. `secret`: never |
| `must` | what a note has to hold, each a pattern in either language |
| `never` | what no row may say |
| `on` | the day it happened, when that is not the day it was told |
| `needs` | what the answer to a question has to hold |
| `part` | `open` to work with, `held` looked at only when the texts are settled |

Local models only (Ollama), a scratch home and port under
`~/.cache/linggen-daynotes`; the person's own store is never opened.

```
cargo build --profile fast --bin ling
python3 month.py record  now             # the request the engine composes
python3 month.py capture now --sample    # ten messages, for daily use
python3 month.py capture now             # the month, each message alone
python3 month.py dream   now             # the notes through the real dream
python3 month.py ask     now             # the questions, ten months later
python3 month.py score   now --show
```

Every step stops after `--minutes` and goes on where it was when run again.
`capture` replays the engine's own request with one message in it and answers
her tool calls from a small project and an empty memory: no engine, no history,
nothing of the other messages. `dream` and `ask` run the real engine.
