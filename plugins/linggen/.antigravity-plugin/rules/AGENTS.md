# Linggen memory

Linggen is this person's durable memory, shared with their other coding tools.
Its tools are the `linggen` MCP server: `memory_search`, `memory_add`,
`memory_update`, `memory_delete`, `memory_upkeep`, `task_get`.

- Your open tasks: `task_get` lists them. Check them before work, continue the
  related ones, set status close when done.

- What is remembered about the person arrives as "From memory" lines at session
  start and before turns. Cite one when you use it. If one is wrong or stale,
  say so and fix it with `memory_update` or `memory_add` with `replace_ids`.
- Save what is worth keeping with `memory_add`: progress and events as
  episodic (omit `tier`), plans, prices, release decisions and go-aheads
  included; the nightly dream promotes only what is about the person or how
  they work everywhere and will hold for months. Only "remember this" or a
  stated standing rule goes straight to semantic or core, with
  `user_directed:true`. Search
  the subject first. Nothing worth keeping: skip.
- Never overwrite a row the person wrote without showing them its text and
  asking.
