//! The sides of Ling in one session: the realtime voice during a live talk,
//! and the text model always (design-one-agent-many-models § 3.2). Both are
//! Ling, one soul, one memory, one thread; they differ in what they hold.
//!
//! `Side` says which part of Ling this is; `Driver` says who runs one turn's
//! loop. They vary apart (a cascade voice, later, is `Side::Voice` with
//! `Driver::Typed`), so a side gives only its default driver.
//!
//! What a side does is read from [`Side::facts`], the one exhaustive match
//! on a side (lock: `server::live_talk::tests::a_side_is_matched_in_one_place`).
//! The value itself lives below the store (`state_fs::side`), as a row
//! carries it.

pub use crate::state_fs::side::Side;

use crate::engine::session_spec::Driver;

/// What a side is, read where a turn of it is set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SideFacts {
    /// The driver a turn of this side has by default.
    pub driver: Driver,
}

impl Side {
    /// Everything a side decides, in one match: a new side does not compile
    /// until it says each.
    pub fn facts(self) -> SideFacts {
        match self {
            Side::Voice => SideFacts {
                driver: Driver::LiveVoice,
            },
            Side::Text => SideFacts {
                driver: Driver::Typed,
            },
        }
    }
}

impl crate::engine::AgentEngine {
    /// The side of Ling this engine is.
    pub fn side(&self) -> Side {
        self.side
    }
}
