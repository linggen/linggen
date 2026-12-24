//! The merge law's floor, in one place: who may replace, rewrite or move
//! down a row in the user's voice (`from=user`). `add` with `replace_ids`
//! and `update` both ask [`guard_user_voice`]; the rule itself is
//! [`allowed`], a table over a closed set of actions, so a new way to
//! change such a row is a compile error here, not a gap.
//!
//! - **Anyone** may rewrite a short-term row that is open (`todo`, `active`): a talk still
//!   open, corrected as it goes, its log lines kept (`settle`). So turning
//!   an ordinary one into an open one is guarded like a rewrite.
//! - **The person** (`user_directed`) may do all.
//! - **The dream** may do two. It replaces a long-term row that is not a
//!   standing rule (`semantic`, not in its directory's index) with a newer truth: the
//!   replaced row is archived (`expired_at` + `superseded_by`), never
//!   deleted. And it adds one dated line to a long-term row (`log_line`:
//!   the store writes it, the person's text stays to the letter). Anything
//!   else of his — replacing a core row, a standing rule or a short-term row
//!   (replacing deletes it), rewriting his text in place, moving it down
//!   (the sweep would then delete his words) — it leaves for the solve, its
//!   doubt said in such a line.
//! - **Anyone else** may do no more.

use crate::error::MemError;
use crate::handle::Memory;
use crate::memory::index::in_index;
use crate::memory::Memory as Row;
use crate::memory::{Origin, Tier};
use crate::ops::memory::place::Warrant;
use std::sync::Arc;

/// The ways a write changes a row that already exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VoiceAction {
    /// `add` with `replace_ids`: the row is retired for a successor.
    Replace,
    /// The same, by a fact written from a day's `notes`: the day is judged,
    /// nothing was looked up, so a row in the person's words stays beside it.
    Gather,
    /// `update` with new `content`: the row's own words change in place.
    Rewrite,
    /// `update` with a lower `tier`: the row leaves long-term.
    MoveDown,
    /// Reopen an ordinary short-term row in the person's words.
    Reopen,
    /// `update` with `log_line`: one dated line after the row's own text.
    AddLine,
}

/// May this warrant do this to this row? Rows not in the user's voice are
/// not the guard's concern.
pub(super) fn allowed(warrant: Warrant, action: VoiceAction, row: &Row) -> bool {
    if row.origin != Origin::User {
        return true;
    }
    match warrant {
        Warrant::Person => true,
        // Who may rewrite it may add a line to it.
        Warrant::None => {
            matches!(action, VoiceAction::Rewrite | VoiceAction::AddLine)
                && super::settle::short_unsettled(row)
        }
        Warrant::Dream => match action {
            VoiceAction::Replace => row.tier == Tier::Semantic && !in_index(row),
            VoiceAction::AddLine => row.tier != Tier::Episodic,
            VoiceAction::Gather | VoiceAction::Rewrite | VoiceAction::MoveDown | VoiceAction::Reopen => false,
        },
    }
}

/// Refuse the write when it would change one of `rows` without the warrant
/// to. The rows are the ones the write names, already read.
pub(super) fn check(rows: &[Row], action: VoiceAction, warrant: Warrant) -> Result<(), MemError> {
    let offending: Vec<String> = rows
        .iter()
        .filter(|row| !allowed(warrant, action, row))
        .map(|row| {
            let gist: String = row.content.chars().take(60).collect();
            format!("{} \"{gist}\"", row.id)
        })
        .collect();
    if offending.is_empty() {
        return Ok(());
    }
    let rows = offending.join(", ");
    Err(MemError::bad_request(match warrant {
        Warrant::Dream => dream_refusal(&rows),
        _ => person_needed(&rows),
    }))
}

/// [`check`] for the rows `ids` name, wherever they live. A missing id is
/// not the guard's problem — the real call reports it.
pub(super) async fn guard_user_voice(
    state: &Memory,
    ids: &[String],
    action: VoiceAction,
    warrant: Warrant,
) -> Result<(), MemError> {
    if warrant == Warrant::Person || ids.is_empty() {
        return Ok(());
    }
    let mut rows = Vec::new();
    for id in ids {
        for store in [Arc::clone(&state.store), Arc::clone(&state.episodic)] {
            if let Some(row) = store.get(id).await? {
                rows.push(row);
                break;
            }
        }
    }
    check(&rows, action, warrant)
}

/// What a caller with no warrant reads: how to get the person's word.
fn person_needed(rows: &str) -> String {
    format!(
        "BLOCKED by the user-voice merge guard: this write replaces, rewrites or reopens (status=todo or active) rows in the USER'S VOICE (from=user): {rows}. The user's voice changes only with the user (merge law). Recovery — pick ONE: (1) if the user's CURRENT message states this change as SETTLED — a command (\"update X to Y\", \"forget X\"), a declaration (\"my X is now Y\"), or a commitment (\"from now on, X\") — retry the exact same call with \"user_directed\": true; a hedged reflection (\"X feels about right to me\") does NOT qualify; (2) otherwise ask the user to choose (the host's ask-user primitive, or a plain question in chat), then retry with \"user_directed\": true after their answer. Do NOT work around it by writing a new row without replace_ids — that creates the drift this guard exists to prevent."
    )
}

/// What the dream reads: it may not retry its way past this, it says its
/// doubt on the row.
fn dream_refusal(rows: &str) -> String {
    format!(
        "NOT FOR THE DREAM: this write changes rows in the USER'S VOICE (from=user): {rows}. The dream may replace only a long-term row that is not a standing rule (semantic, no summary), with a newer truth — never a core row, a row with a summary or a short-term row, never rewrite his text in place, never move it down. Do not retry: leave a long-term row for the solve with memory_update id, status=todo and log_line = the question and your recommendation in one line; leave a short-term row as it is."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::MemoryType;

    fn row(from: Origin, tier: Tier, rule: bool) -> Row {
        let mut r = Row::new("Alex keeps bees", MemoryType::Fact, from);
        r.tier = tier;
        r.summary = rule.then(|| "bees".to_string());
        r
    }

    /// The whole table. A new warrant or a new action fails to
    /// compile in [`allowed`]; a changed answer fails here.
    #[test]
    fn who_may_change_a_row_in_the_users_voice() {
        use VoiceAction::*;
        let plain = row(Origin::User, Tier::Semantic, false);
        let rule = row(Origin::User, Tier::Semantic, true);
        let core = row(Origin::User, Tier::Core, false);
        let staged = row(Origin::User, Tier::Episodic, false);
        for action in [Replace, Rewrite, MoveDown, AddLine] {
            for r in [&plain, &rule, &core, &staged] {
                assert!(allowed(Warrant::Person, action, r), "{action:?}");
                assert!(!allowed(Warrant::None, action, r), "{action:?}");
            }
        }
        assert!(allowed(Warrant::Dream, Replace, &plain));
        for r in [&rule, &core, &staged] {
            assert!(!allowed(Warrant::Dream, Replace, r));
        }
        for r in [&plain, &rule, &core, &staged] {
            assert!(!allowed(Warrant::Dream, Rewrite, r));
            assert!(!allowed(Warrant::Dream, MoveDown, r));
        }
        for r in [&plain, &rule, &core] {
            assert!(allowed(Warrant::Dream, AddLine, r));
        }
        assert!(!allowed(Warrant::Dream, AddLine, &staged));
        // Not the user's voice: nobody's concern.
        let note = row(Origin::Agent, Tier::Core, true);
        for w in [Warrant::None, Warrant::Dream, Warrant::Person] {
            for action in [Replace, Rewrite, MoveDown, AddLine] {
                assert!(allowed(w, action, &note));
            }
        }
    }

    #[test]
    fn the_dreams_refusal_has_it_say_its_doubt_on_the_row_and_teaches_no_flag() {
        let rule = row(Origin::User, Tier::Semantic, true);
        let err = check(&[rule], VoiceAction::Replace, Warrant::Dream).unwrap_err();
        let text = err.message;
        assert!(text.contains("status=todo and log_line"), "{text}");
        assert!(!text.contains("user_directed"), "{text}");
    }
}
