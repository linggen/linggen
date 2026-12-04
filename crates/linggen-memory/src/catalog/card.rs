//! A tool's short card: one line and the few arguments worth saying, for a
//! live voice, whose prompt has no room for the full description beside it.
//! The type lives here for the reason the catalogue's does (`super`): the
//! engine's own tools use it too, and the engine depends on memory.

/// The card of one tool. It stands beside the tool's full description and
/// says less, never something else: each argument is one of the tool's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Card {
    pub line: &'static str,
    pub args: &'static [CardArg],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardArg {
    pub name: &'static str,
    /// Its JSON type.
    pub kind: &'static str,
    pub says: &'static str,
    pub required: bool,
}

impl CardArg {
    pub const fn needed(name: &'static str, kind: &'static str, says: &'static str) -> Self {
        Self { name, kind, says, required: true }
    }

    pub const fn may(name: &'static str, kind: &'static str, says: &'static str) -> Self {
        Self { name, kind, says, required: false }
    }
}
