//! What a row's `status` means, decided here and nowhere else (the test
//! below holds it; `memory::Status` only names the values). Empty is an
//! ordinary row; `todo` and `active` are open; `close` is done or given up.
//!
//! A short-term open row is a task, the person's unfinished business: the
//! sweep and the dream leave it, it does not go up to long-term, and its
//! text is kept like minutes, with one `[YYYY-MM-DD HH:MM] …` line per change
//! that an edit may not drop (`doc/memory-spec.md`). Who may change it is
//! `voice`'s.
//!
//! A long-term row that is `todo` is an old row to check: the dream (or a
//! write that lost a conflict) put its doubt on it as such a line, and
//! `/linggen:solve` goes through them; a long-term `close` means checked,
//! never a closed task. Which rows a scan reads is decided here too
//! ([`scanned`], [`plain`], [`to_check`]).

use chrono::SubsecRound;

use super::place::Warrant;
use crate::error::MemError;
use crate::memory::{AccountScope, Filters, Memory as Row, MemoryPatch, Status, Tier};

/// The open values, the ones a task is worked on under.
const OPEN: [Status; 3] = [Status::Todo, Status::Active, Status::Waiting];

pub(crate) fn waiting(status: Status) -> bool {
    status == Status::Waiting
}

/// Is this status open?
pub(crate) fn open(status: Status) -> bool {
    OPEN.contains(&status)
}

/// The order tasks are read in (`ops::tasks`): what is worked on, what
/// waits, what is done.
pub(crate) fn work_order(status: Status) -> u8 {
    match status {
        Status::Active => 0,
        Status::Todo => 1,
        Status::Waiting => 2,
        Status::Close => 3,
        Status::None => 4,
    }
}

/// Within one status, which comes first: todos by when they were decided,
/// oldest first (Hanli 2026-12-17: 「先定的应该先做」 — a new line on an old
/// todo does not move it); every other status by its last change, newest
/// first.
pub(crate) fn oldest_first(status: Status) -> bool {
    status == Status::Todo
}

/// Free for any session to take: not started, nobody holds it (the next
/// todo a recall and a Stop hook name, `ops::tasks::next_todo`).
pub(crate) fn to_take(status: Status) -> bool {
    status == Status::Todo
}

/// Is a todo's start condition met today (Hanli 2026-12-17)? Its date has
/// come and none of the tasks it waits on is still open. `awaited` holds the
/// live rows its ids name: one closed or no longer there counts as done.
/// Decided at read time, never stored.
pub(crate) fn start_met(
    start: &crate::ops::tasks::Start,
    today: chrono::NaiveDate,
    awaited: &std::collections::HashMap<String, Row>,
) -> bool {
    let dated = start.date.is_none_or(|date| today >= date);
    dated && !start.ids.iter().any(|id| awaited.get(id).is_some_and(|r| is_task(r) && open(r.status)))
}

/// Not settled yet: an open task, or an old row to check.
pub(crate) fn unsettled(row: &Row) -> bool {
    open(row.status)
}

/// Nobody doubted it or ruled on it.
pub(crate) fn plain(row: &Row) -> bool {
    row.status == Status::None
}

/// A machine's doubt put on a row: the line added, the row `todo`. (An
/// agent's goes through `update`.)
pub(crate) fn doubt(row: &Row, day: &str, text: &str) -> MemoryPatch {
    MemoryPatch {
        content: Some(with_line(&row.content, day, text)),
        status: Some(Status::Todo),
        ..Default::default()
    }
}

/// An `active` task nobody has written to for this many hours goes back to
/// `todo` (`ops::tasks::expire_untouched`): the session that held it may be
/// dead, and a living one takes it back with its next line.
pub(crate) const ACTIVE_FOR_HOURS: i64 = 2;

/// The `active` rows, whoever's: what the expiry pass walks.
pub(crate) fn active_rows(whose: AccountScope) -> Filters {
    Filters {
        status: vec![Status::Active],
        ..Filters::of(whose)
    }
}

/// An `active` task whose last write (`updated_at`, else `created_at`) is
/// more than [`ACTIVE_FOR_HOURS`] before `now`.
pub(crate) fn lapsed(row: &Row, now: chrono::DateTime<chrono::Utc>) -> bool {
    row.status == Status::Active
        && now - row.activity_timestamp() > chrono::Duration::hours(ACTIVE_FOR_HOURS)
}

/// The text both expiry and resumption recognize.
fn lapse_text() -> String {
    format!("untouched {ACTIVE_FOR_HOURS} h, back to todo")
}

/// What the expiry does to a [`lapsed`] task: the line added, `todo`. It
/// names no writer, so the row's last writer stays as it was.
pub(crate) fn untouched(row: &Row, stamp: &str) -> MemoryPatch {
    doubt(row, stamp, &lapse_text())
}

/// The last writer takes a lapsed todo back on its next update, unless it
/// explicitly chose another status. Anonymous writes never take a task.
pub(super) fn resume_lapsed(row: &Row, status: Option<Status>, writer: &super::claim::Writer) -> Option<Status> {
    let same_writer = writer.last_writer().is_some_and(|who| {
        row.last_writer() == Some((who.host.as_deref(), who.session.as_str()))
    });
    let lapsed = row.content.lines().last().is_some_and(|line| {
        stamp_len(line).is_some_and(|n| line[n..].trim() == lapse_text())
    });
    if status.is_none() && row.status == Status::Todo && same_writer && lapsed {
        Some(Status::Active)
    } else {
        status
    }
}

/// A task, open or closed: short-term, with a status. The one test of it —
/// a commit may name only such a row (`ops::tasks::task_commit`), and a task's
/// link to one is answered with its status (`ops::tasks` `link_item`).
pub(crate) fn is_task(row: &Row) -> bool {
    makes_task(row.tier, row.status)
}

/// [`is_task`] for a row not made yet.
pub(super) fn makes_task(tier: Tier, status: Status) -> bool {
    tier == Tier::Episodic && status != Status::None
}

/// What a commit naming a task does to it: one dated line, and a `todo`
/// turns `active` (work started); `closes` (`Task: <id> close`) closes it. A
/// closed task stays closed: a later commit is a line, not a reopening.
pub(crate) fn committed(row: &Row, day: &str, text: &str, closes: bool) -> MemoryPatch {
    let status = match (closes, row.status) {
        (true, _) => Status::Close,
        (false, Status::Todo) => Status::Active,
        (false, other) => other,
    };
    MemoryPatch {
        content: Some(with_line(&row.content, day, text)),
        status: Some(status),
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

/// What the scans read: a doubted row waits for the solve. A settled one
/// comes round again in the review, and stands beside a [`plain`] one in a
/// merge scan: a newer note may well be about it.
pub(crate) fn scanned(whose: AccountScope) -> Filters {
    Filters {
        status_not: OPEN.to_vec(),
        ..Filters::of(whose)
    }
}

/// The old rows to check, asked of the long-term table: what
/// `/linggen:solve` goes through and the upkeep line counts.
pub(crate) fn to_check(whose: AccountScope) -> Filters {
    Filters {
        status: vec![Status::Todo],
        ..Filters::of(whose)
    }
}

/// The open rows: asked of the short-term table, the open tasks.
pub(crate) fn open_rows(whose: AccountScope) -> Filters {
    Filters {
        status: OPEN.to_vec(),
        ..Filters::of(whose)
    }
}

/// Would this status open a short-term row that is not open?
pub(super) fn reopening(row: &Row, status: Option<Status>) -> bool {
    row.tier == Tier::Episodic && !unsettled(row) && status.is_some_and(open)
}

/// A row set to `todo` that was not says why in a new dated line, or the
/// write is refused: an open row with no reason is a doubt nobody can
/// settle. `was` is the row before the write (none for an add); `content`
/// its text after it.
pub(super) fn why_todo(
    was: Option<&Row>,
    status: Option<Status>,
    content: &str,
) -> Result<(), MemError> {
    if !matches!(status, Some(Status::Todo | Status::Waiting)) || was.is_some_and(|row| Some(row.status) == status) {
        return Ok(());
    }
    let old: Vec<&str> = was
        .map(|row| row.content.lines().collect())
        .unwrap_or_default();
    if content
        .lines()
        .any(|line| log_line(line) && !old.contains(&line))
    {
        return Ok(());
    }
    Err(MemError::bad_request(
        "status=todo or waiting needs a new line \"[YYYY-MM-DD HH:MM] why it is open\" in the text (or log_line) of the same write",
    ))
}

/// Every resulting waiting task names the person's action (also used on the wall).
pub(super) fn require_waiting_for(status: Status, content: &str) -> Result<(), MemError> {
    if waiting(status) && crate::ops::tasks::waiting_for(content).is_none() {
        return Err(MemError::bad_request("status=waiting needs a line \"等你: what the person must do\""));
    }
    Ok(())
}

/// A row does not leave short-term while it is open (`status`: as it will
/// be after the write), but for the person.
pub(super) fn raise(
    row: &Row,
    status: Status,
    target: Tier,
    warrant: Warrant,
) -> Result<(), MemError> {
    if waiting(status) && target != Tier::Episodic {
        return Err(MemError::bad_request("status=waiting requires a short-term row"));
    }
    if row.tier == Tier::Episodic
        && target != Tier::Episodic
        && open(status)
        && warrant != Warrant::Person
    {
        return Err(MemError::bad_request(
            "not moved up — this row is open; set status=close first",
        ));
    }
    Ok(())
}

/// The status of a row an equal text was written onto: the one the write
/// names, else its own.
pub(super) fn candidate_status(existing: Status, candidate: Status) -> Status {
    if candidate == Status::None {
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

/// The status of a row that replaces `rows` and names none: the most
/// advanced open one among them, else empty.
pub(super) fn inherited(rows: &[Row]) -> Status {
    [Status::Active, Status::Todo, Status::Waiting]
        .into_iter()
        .find(|status| rows.iter().any(|row| row.status == *status))
        .unwrap_or(Status::None)
}

/// New words on a checked long-term row that name no status: it is to be
/// looked at again. A closed task keeps its status: a commit line or a
/// typo fix does not take it off the board.
pub(super) fn changed_status(
    row: &Row,
    status: Option<Status>,
    content: Option<&str>,
) -> Option<Status> {
    if status.is_none()
        && row.tier != Tier::Episodic
        && row.status == Status::Close
        && content.is_some_and(|c| c != row.content)
    {
        Some(Status::None)
    } else {
        status
    }
}

/// The stamp a newly written log line carries: local time, `YYYY-MM-DD HH:MM`
/// (24 h). The one writer of it; every log line the engine writes asks here.
/// (`today_local` stays for day bookkeeping, which wants a day and no hour.)
pub(crate) fn line_stamp() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M").to_string()
}

/// How many bytes the `[stamp]` opening `line` takes: 12 for `[YYYY-MM-DD]`
/// (rows written before the hour was added keep it), 18 for
/// `[YYYY-MM-DD HH:MM]`; `None` when the line is not a log line. The one
/// recogniser of a dated line; [`log_line`] and [`line_text`] ask it.
fn stamp_len(line: &str) -> Option<usize> {
    let b = line.as_bytes();
    let digits = |at: &[usize]| at.iter().all(|&i| b.get(i).is_some_and(u8::is_ascii_digit));
    let day = b.first() == Some(&b'[')
        && digits(&[1, 2, 3, 4, 6, 7, 9, 10])
        && b.get(5) == Some(&b'-')
        && b.get(8) == Some(&b'-');
    if !day {
        return None;
    }
    match b.get(11) {
        Some(b']') => Some(12),
        Some(b' ') if digits(&[12, 13, 15, 16]) && b.get(14) == Some(&b':') && b.get(17) == Some(&b']') => Some(18),
        _ => None,
    }
}

/// `[YYYY-MM-DD] …` or `[YYYY-MM-DD HH:MM] …`.
pub(crate) fn log_line(line: &str) -> bool {
    stamp_len(line).is_some()
}

/// The longest text of one added line, in characters.
const LINE_MAX_CHARS: usize = 300;

/// A line a caller asks the store to add (`log_line`), or why not: one line
/// of plain text, so it can carry nothing but itself.
pub(super) fn line_text(text: &str) -> Result<&str, MemError> {
    let text = text.trim();
    let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    if text.is_empty() || text.contains(breaks) {
        return Err(MemError::bad_request(
            "log_line is one line of text, no line breaks",
        ));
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

/// `content` with `text` as its next log line, stamped now: what `log_line`
/// means, for the store's update and the command line's offline one.
pub(crate) fn add_line(content: &str, text: &str) -> Result<String, MemError> {
    Ok(with_line(content, &line_stamp(), line_text(text)?))
}

/// When `sent` is `row`'s own words and one log line after them
/// (`[YYYY-MM-DD HH:MM] text`), that line's text.
pub(super) fn appended_line(row: &str, sent: &str) -> Option<String> {
    let line = sent.strip_prefix(row)?.strip_prefix('\n')?.trim_end();
    if line.contains('\n') || !log_line(line) {
        return None;
    }
    Some(line[stamp_len(line)?..].trim().to_owned())
}

/// The date of a log line, `YYYY-MM-DD`.
fn line_date(line: &str) -> Option<&str> {
    log_line(line).then(|| &line[1..11])
}

/// The person's words a text quotes, each `「…」` with its brackets.
fn quotes(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('「') {
        let Some(len) = rest[open..].find('」') else {
            break;
        };
        let end = open + len + '」'.len_utf8();
        out.push(&rest[open..end]);
        rest = &rest[end..];
    }
    out
}

/// The put-back rule (`doc/memory-spec.md`, "kept like minutes"): an old
/// log line is gone from `content` when no log line there carries its date,
/// or one of its `「…」` quotes appears nowhere in it. A line reworded or
/// merged keeps both, and is the edit, not a loss.
fn gone(old: &str, content: &str) -> bool {
    let Some(date) = line_date(old) else {
        return false;
    };
    let dated = content.lines().any(|line| line_date(line) == Some(date));
    !dated || quotes(old).iter().any(|q| !content.contains(q))
}

/// What an edit of `row` says itself: `content` without the log lines that
/// stand for the ones an open row already holds — by the rule of [`gone`],
/// lines of a date the old log has, up to as many characters as the old
/// lines of that date hold (a reworded or merged line, not a new long one).
/// They are the store's to keep ([`preserve`]), so the length cap does not
/// count them against the edit.
pub(super) fn said(row: &Row, content: &str) -> String {
    if !unsettled(row) {
        return content.to_owned();
    }
    let mut room: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for line in row.content.lines() {
        if let Some(date) = line_date(line) {
            *room.entry(date).or_default() += line.chars().count();
        }
    }
    let own: Vec<&str> = content
        .lines()
        .filter(|line| {
            let Some(left) = line_date(line).and_then(|date| room.get_mut(date)) else {
                return true;
            };
            let len = line.chars().count();
            if len > *left {
                return true;
            }
            *left -= len;
            false
        })
        .collect();
    own.join("\n")
}

/// `lines` with `restored` added to its log, the log in date order inside
/// the places it holds (a line of the same date keeps its place among them)
/// and said once; what is not a log line stays where it is. Lines beyond
/// the places go after the last one, or at the end.
fn ordered<'a>(lines: &[&'a str], restored: &[&'a str]) -> Vec<&'a str> {
    let mut log: Vec<&str> = lines.iter().copied().filter(|l| log_line(l)).collect();
    log.extend(restored);
    let mut seen = std::collections::HashSet::new();
    log.retain(|line| seen.insert(*line));
    log.sort_by_key(|line| line_date(line));
    let last = lines.iter().rposition(|l| log_line(l));
    let mut log = log.into_iter();
    let mut out = Vec::with_capacity(lines.len() + restored.len());
    for (i, line) in lines.iter().enumerate() {
        if log_line(line) {
            out.extend(log.next());
        } else {
            out.push(*line);
        }
        if Some(i) == last {
            out.extend(log.by_ref());
        }
    }
    out.extend(log);
    out
}

/// `content` with the log lines of an open row it dropped put back by the
/// rule of [`gone`], the log in date order and no line said twice.
pub(super) fn preserve(row: &Row, content: &str) -> String {
    if !unsettled(row) {
        return content.to_owned();
    }
    let restored: Vec<&str> = row
        .content
        .lines()
        .filter(|line| gone(line, content))
        .collect();
    let lines: Vec<&str> = content.lines().collect();
    let out = ordered(&lines, &restored);
    if out == lines {
        return content.to_owned();
    }
    out.join("\n")
}

/// A log out of date order, or saying a line twice: what the store's step
/// to v3 lists for a person to tidy (it holds their words).
pub(crate) fn untidy_log(content: &str) -> bool {
    let lines: Vec<&str> = content.lines().collect();
    ordered(&lines, &[]) != lines
}

/// What [`check_log`] saw an edit of an open row come to.
#[derive(Debug, PartialEq)]
pub(super) struct LogCheck {
    /// Old log lines the store put back.
    pub restored: Vec<String>,
    /// The log was put in date order, or a line said twice was said once.
    pub reordered: bool,
    /// The lines above and around the log changed: what holds now was said.
    pub top_changed: bool,
}

impl LogCheck {
    /// The note on the write's answer.
    pub(super) fn to_json(&self) -> serde_json::Value {
        let mut out = serde_json::json!({
            "restored": self.restored,
            "reordered": self.reordered,
            "top_changed": self.top_changed,
        });
        if !self.top_changed {
            out["note"] =
                serde_json::json!("the top is as it was; correct it if what holds now changed");
        }
        out
    }
}

/// The one check after every edit of an open row: `before` is the row's
/// text, `sent` what the edit asked, `after` what the store will write.
/// After it, no old log line is gone by the rule of [`gone`], none is said
/// twice, the dates are in order, and every `「…」` quote of the old log
/// is still in the text; else the write is refused. It says what was put
/// back or reordered, and whether the top changed.
pub(super) fn check_log(before: &str, sent: &str, after: &str) -> Result<LogCheck, MemError> {
    let refuse = |why: String| {
        Err(MemError::internal(anyhow::anyhow!(
            "the log check refused this edit: {why}"
        )))
    };
    let log: Vec<&str> = after.lines().filter(|l| log_line(l)).collect();
    if let Some(old) = before.lines().find(|line| gone(line, after)) {
        return refuse(format!("the line {old:?} would be lost"));
    }
    if let Some(pair) = log.windows(2).find(|w| line_date(w[0]) > line_date(w[1])) {
        return refuse(format!("{:?} comes before {:?}", pair[0], pair[1]));
    }
    let mut seen = std::collections::HashSet::new();
    if let Some(twice) = log.iter().find(|line| !seen.insert(**line)) {
        return refuse(format!("{twice:?} is said twice"));
    }
    let old_log = before.lines().filter(|l| log_line(l));
    if let Some(quote) = old_log.flat_map(quotes).find(|q| !after.contains(q)) {
        return refuse(format!("the quote {quote} would be lost"));
    }
    let sent_log: Vec<&str> = sent.lines().filter(|l| log_line(l)).collect();
    let restored: Vec<String> = log
        .iter()
        .filter(|line| !sent_log.contains(line))
        .map(|line| line.to_string())
        .collect();
    let kept: Vec<&str> = log
        .iter()
        .copied()
        .filter(|line| sent_log.contains(line))
        .collect();
    let top = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|l| !log_line(l))
            .map(str::to_owned)
            .collect()
    };
    Ok(LogCheck {
        restored,
        reordered: kept != sent_log,
        top_changed: top(before) != top(after),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{MemoryType, Origin};

    fn open(content: &str) -> Row {
        let mut row = Row::new(content, MemoryType::Fact, Origin::Agent);
        row.tier = Tier::Episodic;
        row.status = Status::Todo;
        row
    }

    /// The edit as the store writes it, held to the check.
    fn edit(before: &str, sent: &str) -> (String, LogCheck) {
        let after = preserve(&open(before), sent);
        let check = check_log(before, sent, &after).unwrap();
        (after, check)
    }

    const OLD: &str = "Alex moves the shop. Now: plan written.\n\
        [2026-12-09] Alex asked for it: 「搬到周三」.\n\
        [2026-12-10] the sign goes up first: 「先挂招牌」.\n\
        [2026-12-10] lease signed: abc1234.";

    #[test]
    fn dated_lines_accept_the_old_day_and_the_new_minute_stamp() {
        assert!(log_line("[2026-12-16] old"));
        assert!(log_line("[2026-12-16 13:25] new"));
        assert!(!log_line("[2026-12-16 1:25] short") && !log_line("[2026-12-16 13:25 x") && !log_line("[2026-12-16 13-25] dash"));
        // What the writer writes, the recogniser reads: 18 bytes of stamp.
        let written = with_line("top", &line_stamp(), "moved");
        assert!(log_line(written.lines().last().unwrap()), "{written}");
        assert_eq!(stamp_len(written.lines().last().unwrap()), Some(18));
        assert_eq!(appended_line("top", "top\n[2026-12-16 13:25] new").as_deref(), Some("new"));
    }

    #[test]
    fn a_reworded_line_is_not_doubled() {
        let sent = "Alex moves the shop. Now: building.\n\
            [2026-12-09] Alex asked for it on Monday: 「搬到周三」.\n\
            [2026-12-10] the sign goes up first: 「先挂招牌」.\n\
            [2026-12-10] lease signed: abc1234.";
        let (after, check) = edit(OLD, sent);
        assert_eq!(after, sent);
        assert!(check.restored.is_empty() && !check.reordered && check.top_changed);
    }

    #[test]
    fn a_merged_line_is_not_doubled() {
        let sent = "Alex moves the shop. Now: building.\n\
            [2026-12-09] Alex asked for it: 「搬到周三」.\n\
            [2026-12-10] the sign goes up first: 「先挂招牌」. Lease signed: abc1234.";
        let (after, check) = edit(OLD, sent);
        assert_eq!(after, sent);
        assert!(check.restored.is_empty());
    }

    #[test]
    fn a_line_whose_date_is_gone_comes_back_at_its_date() {
        let sent = "Alex moves the shop. Now: building.\n\
            [2026-12-10] the sign goes up first: 「先挂招牌」. Lease signed: abc1234.\n\
            [2026-12-11] started.";
        let (after, check) = edit(OLD, sent);
        assert_eq!(
            after,
            "Alex moves the shop. Now: building.\n\
            [2026-12-09] Alex asked for it: 「搬到周三」.\n\
            [2026-12-10] the sign goes up first: 「先挂招牌」. Lease signed: abc1234.\n\
            [2026-12-11] started."
        );
        assert_eq!(
            check.restored,
            ["[2026-12-09] Alex asked for it: 「搬到周三」."]
        );
    }

    #[test]
    fn a_line_whose_quote_is_gone_comes_back() {
        let sent = "Alex moves the shop. Now: building.\n\
            [2026-12-09] Alex asked for it: 「搬到周三」.\n\
            [2026-12-10] the sign goes up first; lease signed: abc1234.";
        let (after, check) = edit(OLD, sent);
        assert_eq!(
            check.restored,
            ["[2026-12-10] the sign goes up first: 「先挂招牌」."]
        );
        assert!(after.contains("「先挂招牌」"));
    }

    /// The clean rewrite that the old put-back set above the whole log.
    #[test]
    fn put_back_lines_sit_in_date_order() {
        let sent = "Alex moves the shop. Now: building.\n\
            Left: the sign.\n\
            [2026-12-11] started.";
        let (after, check) = edit(OLD, sent);
        assert_eq!(
            after,
            "Alex moves the shop. Now: building.\n\
            Left: the sign.\n\
            [2026-12-09] Alex asked for it: 「搬到周三」.\n\
            [2026-12-10] the sign goes up first: 「先挂招牌」.\n\
            [2026-12-10] lease signed: abc1234.\n\
            [2026-12-11] started."
        );
        assert_eq!(check.restored.len(), 3);
        // A log already out of order, or said twice, comes out in order and once.
        let messy = "top\n[2026-12-10] b\n[2026-12-09] a\n[2026-12-10] b";
        let (after, check) = edit(messy, messy);
        assert_eq!(after, "top\n[2026-12-09] a\n[2026-12-10] b");
        assert!(check.reordered && !check.top_changed);
        // A row that is not open is written as sent.
        let mut closed = open(OLD);
        closed.status = Status::Close;
        assert_eq!(preserve(&closed, "x"), "x");
    }

    #[test]
    fn said_follows_the_same_rule() {
        let row = open(OLD);
        // A reworded line of a date the log holds is the store's, not the edit's.
        let sent =
            "new top\n[2026-12-10] reworded, 「先挂招牌」, abc1234.\n[2026-12-11] today's talk";
        assert_eq!(said(&row, sent), "new top\n[2026-12-11] today's talk");
        // A long new line under an old date is the edit's own words.
        let long = format!("new top\n[2026-12-10] {}", "x".repeat(200));
        assert_eq!(said(&row, &long), long);
        let mut closed = row.clone();
        closed.status = Status::Close;
        assert_eq!(said(&closed, sent), sent);
    }

    /// The four properties, on every edit of a set of logs: nothing gone
    /// by the rule, nothing said twice, dates in order, every quote kept.
    #[test]
    fn every_edit_of_an_open_row_passes_the_check() {
        let lines = [
            "[2026-12-01] a 「一」",
            "[2026-12-02] b",
            "[2026-12-02] c 「二」",
            "[2026-12-03] d",
            "[2026-12-04] e 「三」 「四」",
        ];
        let rewrites = [
            "[2026-12-02] b and c",
            "[2026-12-04] e 「三」",
            "[2026-12-05] new",
            "Left: x",
        ];
        for mask in 0u32..(1 << lines.len()) {
            for extra in 0..=rewrites.len() {
                let mut sent = vec!["top now"];
                sent.extend(
                    lines
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| mask & (1 << i) != 0)
                        .map(|(_, l)| *l),
                );
                sent.extend(rewrites.iter().take(extra));
                let sent = sent.join("\n");
                let before = format!("top then\n{}", lines.join("\n"));
                let after = preserve(&open(&before), &sent);
                check_log(&before, &sent, &after)
                    .unwrap_or_else(|e| panic!("{sent:?} → {after:?}: {}", e.message));
            }
        }
        // And it refuses what breaks them.
        let before = "top\n[2026-12-01] a 「一」\n[2026-12-02] b";
        for after in [
            "top\n[2026-12-02] b",
            "top\n[2026-12-02] b\n[2026-12-01] a 「一」",
            "top\n[2026-12-01] a\n[2026-12-02] b",
            "top\n[2026-12-01] a 「一」\n[2026-12-01] a 「一」\n[2026-12-02] b",
        ] {
            assert!(check_log(before, after, after).is_err(), "{after:?}");
        }
    }

    /// The put-back and its check run from one call site, the update of a
    /// row by id, and are written nowhere else.
    #[test]
    fn the_put_back_and_its_check_have_one_call_site() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut sites = Vec::new();
        let mut stack = vec![src];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().and_then(|s| s.to_str()) != Some("rs")
                    || path.ends_with("settle.rs")
                {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let production = text.split("#[cfg(test)]").next().unwrap();
                for call in ["preserve(", "check_log(", "fn gone(", "fn quotes("] {
                    if production.contains(call) {
                        sites.push(format!(
                            "{}: {call}",
                            path.file_name().unwrap().to_string_lossy()
                        ));
                    }
                }
            }
        }
        sites.sort();
        assert_eq!(sites, ["update.rs: check_log(", "update.rs: preserve("]);
    }

    /// Every value of `Status` is named in production code here and in
    /// `memory/types.rs` (which spells them) only: anywhere else a row's
    /// status is asked through this module. Over the memory crate, the
    /// engine crate and the binary.
    #[test]
    fn status_decisions_live_here() {
        fn names_a_value(line: &str) -> Option<&'static str> {
            [
                "Status::None",
                "Status::Todo",
                "Status::Active",
                "Status::Waiting",
                "Status::Close",
            ]
            .into_iter()
            .find(|name| {
                line.match_indices(name).any(|(at, _)| {
                    !line[..at]
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
                })
            })
        }
        fn scan(dir: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    scan(&path, found);
                    continue;
                }
                let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if path.extension().and_then(|s| s.to_str()) != Some("rs")
                    || name == "settle.rs"
                    || (name == "types.rs" && path.ends_with("memory/types.rs"))
                    || name.ends_with("_tests.rs")
                {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let production = text.split("#[cfg(test)]").next().unwrap();
                for line in production.lines() {
                    if let Some(value) = names_a_value(line) {
                        found.push(format!("{}: {value}: {line}", path.display()));
                    }
                }
            }
        }
        let crate_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut found = Vec::new();
        for dir in ["src", "../linggen-engine/src", "../../src"] {
            scan(&crate_dir.join(dir), &mut found);
        }
        assert!(
            found.is_empty(),
            "a status value named outside settle:\n{}",
            found.join("\n")
        );
    }
}
