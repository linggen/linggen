//! Which side of Ling wrote a row: the data half of `engine::side`, kept
//! below the store because a row carries it (`ChatMsg::side`). What a side
//! does is read from `Side::facts()` (`engine/side.rs`), the one match.

use serde::{Deserialize, Serialize};

/// One part of Ling in a session (design: one Ling, two models). A closed
/// set: a new side needs new code, and the compiler lists where.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    /// The realtime voice, during a live talk only.
    Voice,
    /// The session's text model: always there, every tool in hand.
    #[default]
    Text,
}

impl Side {
    /// The side as a row keeps it: the text side is the default and is not
    /// written, so every row from before sides reads as it always did.
    /// [`Side::of_row`] is its one reader.
    pub fn on_row(self) -> Option<Side> {
        (self != Side::default()).then_some(self)
    }

    /// The side a row's stored mark names ([`Side::on_row`]).
    pub fn of_row(kept: Option<Side>) -> Side {
        kept.unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::Side;

    /// A text row stays as it was on disk; a voice row says so; both read back.
    #[test]
    fn only_the_voice_is_named_on_a_row_and_both_read_back() {
        assert_eq!(Side::Text.on_row(), None);
        assert_eq!(Side::Voice.on_row(), Some(Side::Voice));
        for side in [Side::Voice, Side::Text] {
            assert_eq!(Side::of_row(side.on_row()), side);
        }
        assert_eq!(serde_json::to_string(&Side::Voice).unwrap(), "\"voice\"");
    }
}
