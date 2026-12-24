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
//! Their own words alone keep a matter ([`leave`]) and lift one ([`heard`]):
//! `said` reads them.
//!
//! `leave_alone_cases.json` holds the names, their words and the joining as
//! cases; the phone's own code reads a copy.

#[cfg(test)]
mod cases_tests;
mod list;
mod names;
mod record;
mod said;
#[cfg(test)]
mod tests;

use crate::account::data::DataAccount;
use list::List;
pub use list::No;
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::Mutex;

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
/// again, and a "never" when the line plainly says it may be talked about.
/// Whether that changed their list.
pub fn heard(who: &DataAccount, line: &str) -> std::io::Result<bool> {
    let mut opened = BTreeSet::new();
    let changed = record::change(who, |list| {
        opened = list.topics_opened_by(line);
        list.heard(line)
    });
    let mut last = JUST_OPENED.lock().unwrap_or_else(|e| e.into_inner());
    last.retain(|(whose, ..)| whose != who);
    if !opened.is_empty() && changed.is_ok() {
        last.push((who.clone(), line.trim().to_string(), opened));
    }
    changed.map(|(_, changed)| changed)
}

/// What the newest line of each account opened, when it opened something: the
/// turn that answers it is told, for the list has no word of it any more.
static JUST_OPENED: Mutex<Vec<(DataAccount, String, BTreeSet<String>)>> = Mutex::new(Vec::new());

/// The tool an agent keeps a no with (`engine::tools::builtin::leave_it`).
pub const TOOL: &str = "leave_it";

/// Their own lines of late, oldest first, and whether they were said aloud.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TheirLines {
    pub lines: Vec<String>,
    pub aloud: bool,
}

/// Why a matter was not kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotKept {
    /// Their own words ask for nothing of the kind.
    NotAsked,
    /// Nor do they now, but they did before: it is left alone already.
    Already,
    /// Their line says the opposite: that something may be talked about again.
    Opened,
    /// Nothing it is called can be looked for.
    NoName,
    NotWritten,
}

/// Leave `topic` alone for `who`, by the `names` it goes by, when their own
/// lines (`said`) ask for it. Whether that changed their list.
pub fn leave(
    who: &DataAccount,
    said: &TheirLines,
    (topic, names, no): (&str, &[String], No),
) -> Result<bool, NotKept> {
    if !said::asked(&said.lines, said.aloud) {
        let opened = said.lines.last().and_then(|line| just_opened(who, line));
        return Err(match record::read(who).leaves(topic, names) {
            true => NotKept::Already,
            false if opened.is_some() => NotKept::Opened,
            false => NotKept::NotAsked,
        });
    }
    let mut called = true;
    let changed = record::change(who, |list| {
        list.leave(topic, names, no).unwrap_or_else(|| {
            called = false;
            list.clone()
        })
    });
    match changed {
        _ if !called => Err(NotKept::NoName),
        Ok((_, changed)) => Ok(changed),
        Err(why) => {
            tracing::warn!("[leave-alone] not written: {why}");
            Err(NotKept::NotWritten)
        }
    }
}

/// What a turn that answers `said` is told of it, for the words alone let a
/// local model promise and keep nothing; `None` for any other line.
pub fn told_of(who: &DataAccount, said: &TheirLines) -> Option<String> {
    if said::asked(&said.lines, said.aloud) {
        return Some(ASKED.to_string());
    }
    let line = said.lines.last()?;
    if let Some(opened) = just_opened(who, line) {
        return Some(opened);
    }
    let not_opened = said::may_open(line) && record::read(who).leaves_any();
    not_opened.then(|| NOT_OPENED.to_string())
}

fn just_opened(who: &DataAccount, line: &str) -> Option<String> {
    let last = JUST_OPENED.lock().unwrap_or_else(|e| e.into_inner());
    let same = |(whose, said, _): &&(_, String, _)| whose == who && said == line.trim();
    let (_, _, topics) = last.iter().find(same)?;
    let topics: Vec<String> = topics.iter().map(|t| format!("{t:?}")).collect();
    Some(format!("They had asked you not to bring up {}, and with this line they say that it may be talked about again: it is open now, and nothing is left for you to do. Say so in a few words; do not look it up.", topics.join(", ")))
}

/// Beside a line that asks to leave a thing alone (the phone's
/// `AskBack.noteFor` says the same).
const ASKED: &str = "If they ask you there to leave a thing alone, call leave_it with it before you answer: only that call keeps it, your word alone does not, and it is no fact for memory.";

/// Beside a line that may be about lifting one, while others stand.
const NOT_OPENED: &str = "If they say there that a thing may be talked about again: what is on the list of what they asked you not to bring up is still left alone, for their line did not plainly open it. Do not say that it is open; if they mean one of those, ask them to say that it can be talked about again, with its name.";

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

/// The account `id`, its list made anew: `never` and nothing else on it, for a
/// test. Each test takes an `id` of its own.
#[cfg(any(test, feature = "test-support"))]
pub fn left_for_test(id: &str, never: &[&str]) -> DataAccount {
    let who = DataAccount::Account(id.to_string());
    let place = crate::account::data::store(crate::account::data::Store::LeaveAlone, &who);
    let _ = std::fs::remove_dir_all(place.expect("a home account").dir());
    let topic = |(i, topic): (usize, &&str)| serde_json::json!({ "id": format!("q{i}"), "topic": topic, "no": "never", "at": "2026-12-20T10:00:00Z" });
    let topics: Vec<Value> = never.iter().enumerate().map(topic).collect();
    join(&who, &serde_json::json!({ "v": 1, "topics": topics })).expect("a list");
    who
}
