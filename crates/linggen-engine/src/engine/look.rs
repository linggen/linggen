//! A look: a turn of Ling's text side beside a live talk, started by the
//! talk's watch alone (`server::live_talk::watch`, the one starter of a
//! turn beside the talk). The turn carries it in its settings
//! (`TurnSettings::look`); its presence says the turn is a look, and through
//! it the engine reads what the talk holds while the look runs.
//!
//! What it is read for: a look's memory writes (`tools::memory_mcp`, the
//! one place that decides, by [`look_write_refusal`]). While the talk is
//! open, a look keeps memory only while her voice's own `remember` ask is
//! open: it is started by her asks alone, and a look that read old rows as
//! new once kept a name nobody said (Hanli 2026-12-21; doc/session.md § Two
//! sides). The last look, after the hang-up, keeps what they told about
//! themselves; at a practice place (`Skill::practice`, `memory-scan:
//! false`) it too needs her `remember`. The talk's asks are the server's
//! record, so it is asked at the moment of the write: an ask may join a
//! look that is already running.
//!
//! The rule itself, and its words, are [`look_write_refusal`],
//! [`TALK_OPEN`] and [`PRACTICE_PLACE`]: the phone's text side keeps the
//! same rule for its own looks, held to the cases the engine exports
//! (`server::live_talk::watch::cases`, `practice`).

use std::sync::Arc;

/// What a look's write refused at a practice place is told.
pub const PRACTICE_PLACE: &str = "practice place: not kept. A line said in practice is not a fact about them; facts are kept after class, or when your voice asks you to remember one.";

/// What a look's write refused while the talk is open is told.
pub const TALK_OPEN: &str = "not kept now: while the talk is open you keep only what your voice asks you to remember. What they told about themselves is kept when the talk ends.";

/// Whether a look's memory write is refused, and what it is told: while
/// the talk is open, or at a practice place, unless a `remember` ask of her
/// voice's is open (asked only then). The last look at a place that
/// declares nothing refuses nothing.
pub fn look_write_refusal(
    talk_is_open: bool,
    at_a_practice_place: bool,
    remember_is_open: impl FnOnce() -> bool,
) -> Option<&'static str> {
    if !talk_is_open && !at_a_practice_place || remember_is_open() {
        return None;
    }
    Some(if talk_is_open {
        TALK_OPEN
    } else {
        PRACTICE_PLACE
    })
}

/// What a look reads of its talk.
pub trait TalkAsks: Send + Sync {
    /// The talk is still open: it has not hung up.
    fn talk_is_open(&self) -> bool;
    /// Her voice asked her text side to keep something (`text_side`
    /// `remember`), and that ask is still open: not dropped, and the run
    /// serving it not over.
    fn remember_is_open(&self) -> bool;
}

/// The talk beside a look, as its turn's settings carry it.
#[derive(Clone)]
pub struct Look(pub Arc<dyn TalkAsks>);

impl Look {
    /// Whether the talk is still open now.
    pub fn talk_is_open(&self) -> bool {
        self.0.talk_is_open()
    }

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
