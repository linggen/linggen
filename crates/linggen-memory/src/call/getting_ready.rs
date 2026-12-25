//! What a model is told of a search that came before the embedding model was
//! ready (loading, or a first fetch of about 1.2 GB): nothing was searched,
//! which is neither a failure nor "nothing found". Whether it is ready is
//! decided in `embed::load_once` (`Warmup::ready`) alone; a warm-up that
//! FAILED is not this, and stays the call's error.
//!
//! - Every tool door of a model (chat, voice, `/mcp`, a phone's turn on this
//!   Mac) reads memory's answer through `catalog::memory::read_envelope`,
//!   which gives [`answer`] for the refusal.
//! - The turn's own recall says [`RECALL_LINE`] (`ops::reminders`).
//! - A program (`ling mem`, a page, the phone's own reads) gets the refusal
//!   as it is: `WARMING_UP`, 503. It asked for rows, and there are none.

use crate::error::ErrorCode;
use serde_json::{json, Value};

/// The search's answer to a model.
pub const NOTE: &str = "Memory is still getting ready on this computer (its model is loading), so nothing was searched. This is not an error, and it does not mean nothing is known. Saving works: memory_add as usual. Do not search again in this reply; answer the person from what you have. Only if they ask what you remember, say memory is still getting ready.";

/// The recall's line, in place of its rows. It leaves one search open: right
/// after a restart memory is ready within seconds, and a search waits for it. It says
/// that saving works: a newcomer's first lines are when she learns the most,
/// and a write is kept meanwhile (`call::kept`).
pub const RECALL_LINE: &str = "Memory is still getting ready, so nothing was recalled for this message; that does not mean nothing is known. Saving works: keep what they tell you about themselves with memory_add as usual. If you need to look something up, one memory_search is enough: it waits a little for memory.";

/// [`NOTE`] as a search's result.
pub fn answer() -> Value {
    json!({ "action": "getting_ready", "note": NOTE })
}

/// Whether `verb`'s envelope is a search refused because memory is getting
/// ready. A write's never is: it is kept, or its refusal must be seen.
pub(crate) fn is_refusal(verb: &str, envelope: &Value) -> bool {
    verb == "search" && envelope["code"] == ErrorCode::WarmingUp.code()
}

#[cfg(test)]
mod tests {
    use crate::catalog::memory::read_envelope;
    use serde_json::json;

    /// A write refused so (by a primary of an older version) is not told as
    /// "nothing was searched": it may be lost, and must be seen.
    #[test]
    fn only_a_search_is_answered_that_memory_is_getting_ready() {
        let refused = || json!({"ok": false, "error": "Memory is warming up (2.4s elapsed).", "code": "WARMING_UP"});
        assert_eq!(read_envelope("search", refused()).unwrap(), super::answer());
        assert!(read_envelope("add", refused()).is_err());
        let broken = json!({"ok": false, "error": "disk full", "code": "INTERNAL"});
        assert!(read_envelope("search", broken).is_err());
    }
}
