//! What the person asked to have left alone, in every prompt that speaks with
//! them: beside a typed turn, in a live voice's instruction, in a light turn
//! (a pushed line's is `push::compose`). Built per request, never kept in the
//! thread or the cached system prompt. `left_alone_tests` walks the roads.

use crate::engine::session_policy::person_under;
use crate::engine::AgentEngine;

impl AgentEngine {
    /// The list of the person this turn speaks with (`leave_alone::told`);
    /// `None` when it holds nothing, and for a mission, which speaks with
    /// nobody.
    pub(super) fn left_alone_note(&self) -> Option<String> {
        if self.active_mission.is_some() {
            return None;
        }
        let who = person_under(self.session_spec().policy.as_ref())?;
        crate::leave_alone::told(Some(&who))
    }

    /// What the turn that answers a line of theirs about leaving a thing
    /// alone, or no longer, is told of it (`leave_alone::told_of`); `None`
    /// where it could keep nothing.
    pub(super) fn asked_to_leave_note(&self) -> Option<String> {
        if !self.keeps_a_no() {
            return None;
        }
        let who = person_under(self.session_spec().policy.as_ref())?;
        crate::leave_alone::told_of(&who, &self.tools.builtins.their_lines()?)
    }
}
