//! What a person asked not to have brought up, and what their phone promised
//! to ask them: the one place that answers "may this be said unasked"
//! (`doc/agent-spec.md` § What is left alone). It says what a line may be
//! about; when one may be said is `server::resident::guard`'s.
//!
//! One list to an account, in its own store. The phone keeps the same list
//! and the two are joined when they meet ([`join`]). A matter is known by its
//! names (`names`), never by likeness. What is on a list is never logged,
//! only how much.
//!
//! `leave_alone_cases.json` holds the names and the joining as cases; the
//! phone's own code reads a copy.

#[cfg(test)]
mod cases_tests;
mod list;
mod names;
mod record;
#[cfg(test)]
mod tests;

use crate::account::data::DataAccount;
use list::List;
use serde_json::Value;

/// Whether `text` — what a line would say, or the facts it would be said
/// from — may be brought up with `who` unasked. No account keeps no list.
pub fn may_raise(who: Option<&DataAccount>, text: &str) -> bool {
    who.is_none_or(|who| record::read(who).may_raise(text))
}

/// What a prompt that answers `who`, or speaks to them, says of their list;
/// `None` when there is nothing to say.
pub fn told(who: Option<&DataAccount>) -> Option<String> {
    record::read(who?).told()
}

/// A line of `who`'s own, typed or spoken: what they raise themselves is open
/// again, but for a "never". Whether that changed their list.
pub fn heard(who: &DataAccount, line: &str) -> std::io::Result<bool> {
    record::change(who, |list| list.heard(line)).map(|(_, changed)| changed)
}

/// A list after a phone's was joined to it.
pub struct Joined {
    pub document: Value,
    /// Whether `who`'s list here is another one now.
    pub changed: bool,
}

/// Join `theirs`, the document one of `who`'s phones holds, to the list here.
/// The answer is the one both now hold.
pub fn join(who: &DataAccount, theirs: &Value) -> Result<Joined, String> {
    let theirs = List::read(theirs).ok_or("no list")?;
    let (list, changed) =
        record::change(who, |mine| mine.join(&theirs)).map_err(|e| e.to_string())?;
    tracing::info!("[leave-alone] joined a phone's list: {}", list.counts());
    Ok(Joined {
        document: list.document(),
        changed,
    })
}
