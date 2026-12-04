//! What a row's `status` means, decided here and nowhere else (the test
//! below holds it): `solve` = not settled yet. Such a row is the person's
//! unfinished business: the sweep and the dream leave it, it does not go up
//! to long-term, and its text is kept like minutes, with one
//! `[YYYY-MM-DD] …` line per talk that an edit may not drop
//! (`doc/memory-spec.md`). Who may change it is `voice`'s.

use chrono::SubsecRound;

use super::place::Warrant;
use crate::error::MemError;
use crate::memory::{Memory as Row, Status, Tier};

/// Not settled yet.
pub(crate) fn unsettled(row: &Row) -> bool {
    row.status == Status::Solve
}

/// The person's unfinished business, not an old row to check.
pub(super) fn short_unsettled(row: &Row) -> bool {
    row.tier == Tier::Episodic && unsettled(row)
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
