//! What a row's `status` means, decided here and nowhere else (the test
//! below holds it): `solve` = not settled yet. Such a row is the person's
//! unfinished business: the sweep and the dream leave it, it does not go up
//! to long-term, and its text is kept like minutes, with one
//! `[YYYY-MM-DD] …` line per talk that an edit may not drop
//! (`doc/memory-spec.md`). Who may change it is `voice`'s.
//!
//! A long-term row that is `solve` is an old row to check: the dream (or a
//! write that lost a conflict) put its doubt on it as such a line, and
//! `/linggen:solve` goes through them. Which rows a scan reads is decided
//! here too ([`merge_scan`], [`review_scan`], [`to_check`]).

use chrono::SubsecRound;

use super::place::Warrant;
use crate::error::MemError;
use crate::memory::{AccountScope, Filters, Memory as Row, MemoryPatch, Status, Tier};

/// Not settled yet.
pub(crate) fn unsettled(row: &Row) -> bool {
    row.status == Status::Solve
}

/// Nobody doubted it or ruled on it.
pub(crate) fn plain(row: &Row) -> bool {
    row.status.is_new()
}

/// A machine's doubt put on a row: the line added, the row `solve`. (An
/// agent's goes through `update`.)
pub(crate) fn doubt(row: &Row, day: &str, text: &str) -> MemoryPatch {
    MemoryPatch {
        content: Some(with_line(&row.content, day, text)),
        status: Some(Status::Solve),
        ..Default::default()
    }
}

/// Text of any shape as one line: what [`doubt`] takes.
pub(crate) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The person's unfinished business, not an old row to check.
pub(super) fn short_unsettled(row: &Row) -> bool {
    row.tier == Tier::Episodic && unsettled(row)
}

/// What the merge scans read: rows nobody doubted or ruled on.
pub(crate) fn merge_scan(whose: AccountScope) -> Filters {
    Filters {
        status: Some(Status::New),
        ..Filters::of(whose)
    }
}

/// What the review scan reads: a settled row comes round again, a doubted
/// one waits for the solve.
pub(crate) fn review_scan(whose: AccountScope) -> Filters {
    Filters {
        not_solve: true,
        ..Filters::of(whose)
    }
}

/// The old rows to check, asked of the long-term table: what
/// `/linggen:solve` goes through and the upkeep line counts.
pub(crate) fn to_check(whose: AccountScope) -> Filters {
    Filters {
        status: Some(Status::Solve),
        ..Filters::of(whose)
    }
}

/// Would this status open a short-term row that is not open?
pub(super) fn reopening(row: &Row, status: Option<Status>) -> bool {
    row.tier == Tier::Episodic && !unsettled(row) && status == Some(Status::Solve)
}

/// A row does not leave short-term while it is open (`status`: as it will
/// be after the write), but for the person.
pub(super) fn raise(
    row: &Row,
    status: Status,
    target: Tier,
    warrant: Warrant,
) -> Result<(), MemError> {
    if row.tier == Tier::Episodic
        && target != Tier::Episodic
        && status == Status::Solve
        && warrant != Warrant::Person
    {
        return Err(MemError::bad_request(
            "not moved up — this row is not settled; set status=solved first",
        ));
    }
    Ok(())
}

/// The status of a row an equal text was written onto: the one the write
/// names, else its own.
pub(super) fn candidate_status(existing: Status, candidate: Status) -> Status {
    if candidate == Status::New {
        existing
    } else {
        candidate
    }
}

/// [`candidate_status`] onto the row itself; a change of it is an edit, and
/// the row's life starts again.
pub(crate) fn merge_status(merged: &mut Row, candidate: &Row) {
    let status = candidate_status(merged.status, candidate.status);
    if status != merged.status {
        merged.status = status;
        merged.updated_at = Some(chrono::Utc::now().trunc_subsecs(6));
    }
}

/// The status of a row that replaces `rows` and names none.
pub(super) fn inherited(rows: &[Row]) -> Status {
    if rows.iter().any(unsettled) {
        Status::Solve
    } else {
        Status::New
    }
}

/// New words on a settled row that name no status: it is to be looked at again.
pub(super) fn changed_status(
    row: &Row,
    status: Option<Status>,
    content: Option<&str>,
) -> Option<Status> {
    if status.is_none() && row.status == Status::Solved && content.is_some_and(|c| c != row.content)
    {
        Some(Status::New)
    } else {
        status
    }
}

/// `[YYYY-MM-DD] …`
fn log_line(line: &str) -> bool {
    let b = line.as_bytes();
    b.len() >= 12
        && b[0] == b'['
        && b[5] == b'-'
        && b[8] == b'-'
        && b[11] == b']'
        && [1, 2, 3, 4, 6, 7, 9, 10]
            .iter()
            .all(|&i| b[i].is_ascii_digit())
}

/// The longest text of one added line, in characters.
const LINE_MAX_CHARS: usize = 300;

/// A line a caller asks the store to add (`log_line`), or why not: one line
/// of plain text, so it can carry nothing but itself.
pub(super) fn line_text(text: &str) -> Result<&str, MemError> {
    let text = text.trim();
    let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    if text.is_empty() || text.contains(breaks) {
        return Err(MemError::bad_request("log_line is one line of text, no line breaks"));
    }
    let chars = text.chars().count();
    if chars > LINE_MAX_CHARS {
        return Err(MemError::bad_request(format!(
            "log_line is {chars} characters, the limit is {LINE_MAX_CHARS}"
        )));
    }
    Ok(text)
}

/// `content`, every character as it is, with the line `[day] text` after it;
/// a line it holds already is not said twice (a call sent again).
pub(crate) fn with_line(content: &str, day: &str, text: &str) -> String {
    let line = format!("[{day}] {text}");
    if content.lines().any(|l| l == line) {
        return content.to_owned();
    }
    format!("{content}\n{line}")
}

/// What an edit of `row` says itself: `content` without the log lines an
/// open row already holds. They are the store's to keep ([`preserve`]), so
/// the length cap does not count them against the edit.
pub(super) fn said(row: &Row, content: &str) -> String {
    if !unsettled(row) {
        return content.to_owned();
    }
    let held: Vec<&str> = row.content.lines().filter(|l| log_line(l)).collect();
    let own: Vec<&str> = content.lines().filter(|l| !held.contains(l)).collect();
    own.join("\n")
}

/// `content` with the log lines of an open row it dropped put back, in their
/// order, before its own.
pub(super) fn preserve(row: &Row, content: &str) -> String {
    if !unsettled(row) {
        return content.to_owned();
    }
    let new_lines: Vec<&str> = content.lines().collect();
    let missing: Vec<&str> = row
        .content
        .lines()
        .filter(|line| log_line(line) && !new_lines.contains(line))
        .collect();
    if missing.is_empty() {
        return content.to_owned();
    }
    let mut lines: Vec<&str> = content.lines().collect();
    let at = lines
        .iter()
        .position(|line| log_line(line))
        .unwrap_or(lines.len());
    lines.splice(at..at, missing);
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    #[test]
    fn status_decisions_live_here() {
        fn scan(dir: &std::path::Path) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    scan(&path);
                    continue;
                }
                if path.extension().and_then(|s| s.to_str()) != Some("rs")
                    || path.file_name().and_then(|s| s.to_str()) == Some("settle.rs")
                    || path.file_name().and_then(|s| s.to_str()) == Some("read.rs")
                {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let production = text.split("#[cfg(test)]").next().unwrap();
                for line in production.lines() {
                    assert!(
                        !(line.contains(".status")
                            && (line.contains("Status::")
                                || line.contains(".is_new()"))),
                        "{}: {line}",
                        path.display()
                    );
                }
            }
        }
        scan(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ops"));
    }
}
