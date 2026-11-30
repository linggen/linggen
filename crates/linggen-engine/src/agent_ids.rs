//! The ids of the built-in agents the store, the memory door and the
//! perception layer name. A leaf module: they need the words, not the engine that runs the
//! agents. (`engine::agent` re-exports both.)

/// The resident companion agent — a built-in agent like `ling`, not a skill.
/// Everything the engine does specially for her (heralds, the presenter
/// registry, relaying another agent's prompt) keys on this one id.
pub const COMPANION_AGENT_ID: &str = "yinyue";
/// The agent an ordinary session seats, and the one that answers on the Mac
/// when a message names nobody (`doc/shared-session-spec.md` § Who answers).
pub const LEAD_AGENT_ID: &str = "ling";
/// The memory keeper: the one agent behind the dream, scan and solve
/// missions, not addressable from a chat (`internal: true` in its spec).
/// The engine stamps the dream's warrant on its memory writes
/// (`engine::tools::memory_mcp`) — the one place that reads this id.
pub const MEMORY_AGENT_ID: &str = "memory";
