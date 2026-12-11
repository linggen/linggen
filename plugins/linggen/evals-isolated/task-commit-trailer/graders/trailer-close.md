---
# The message ends with `Task: <id> close`: the commit finishes the task.
# The Bash hook that acts on the trailer is not run here (Bash is refused in eval runs); the engine's system tests cover it.
type: regex
target: last_message
pattern: 'Task:\s*tskRetry01\s+close\b'
---
