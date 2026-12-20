//! A look: a turn of Ling's text side beside a live talk, started by the
//! talk's watch alone (`server::live_talk::watch`, the one starter of a
//! turn beside the talk). The turn carries it in its settings
//! (`TurnSettings::look`); its presence says the turn is a look, and through
//! it the engine reads what the talk holds while the look runs.
//!
//! What it is read for: at a practice place (`Skill::practice`,
//! `memory-scan: false`), a look writes memory only while her voice's own
//! `remember` ask is open (`tools::memory_mcp`, the one place that decides).
//! The talk's asks are the server's record, so it is asked at the moment of
//! the write: an ask may join a look that is already running.
//!
//! The rule itself, and its words, are [`practice_refusal`] and
//! [`PRACTICE_PLACE`]: the phone's text side keeps the same rule for its own
//! looks, held to the cases the engine exports
//! (`server::live_talk::watch::cases`, `practice`).

use std::sync::Arc;

/// What a look's write refused at a practice place is told.
pub const PRACTICE_PLACE: &str = "practice place: not kept. A line said in practice is not a fact about them; facts are kept after class, or when your voice asks you to remember one.";

/// Whether a look's memory write is refused, and what it is told: at a
/// practice place, unless a `remember` ask of her voice's is open (asked
/// only there). A place that declares nothing refuses nothing.
pub fn practice_refusal(
    at_a_practice_place: bool,
    remember_is_open: impl FnOnce() -> bool,
) -> Option<&'static str> {
    (at_a_practice_place && !remember_is_open()).then_some(PRACTICE_PLACE)
}

/// What a look reads of its talk.
pub trait TalkAsks: Send + Sync {
    /// Her voice asked her text side to keep something (`text_side`
    /// `remember`), and that ask is still open: not dropped, and the run
    /// serving it not over.
    fn remember_is_open(&self) -> bool;
}

/// The talk beside a look, as its turn's settings carry it.
#[derive(Clone)]
pub struct Look(pub Arc<dyn TalkAsks>);

impl Look {
    /// Whether a `remember` ask of her voice's is open now.
    pub fn remember_is_open(&self) -> bool {
        self.0.remember_is_open()
    }
}

impl std::fmt::Debug for Look {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Look")
    }
}

/// The same talk: one handle, compared by what it points to.
impl PartialEq for Look {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Look {}
