//! Review scan: the long-term rows the dream looks at again.
//!
//! A row that is true only for a period carries a `review_at` date. This
//! scan hands out, oldest date first, the rows whose date has come; then,
//! while the night's cap has room, long-term rows nobody ever looked at (no
//! date, no `review` item) — those that read as time-bound first, so a plan
//! or a price filed years ago is reached before a biography line. It is a
//! worklist, never a verdict: the dream reads the evidence and rules.
//!
//! A row leaves the list by itself once it is ruled: a "still true" ruling
//! pushes `review_at` forward, a move or an update takes the row out or
//! gives it new words, and a `review` item names every row it was about.

use super::public_row;
use crate::memory::Memory as Row;
use crate::memory::Tier;
use crate::ops::issues::ReviewRuled;
use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Value};

/// The most rows one night's review hands out, whatever `limit` asks: the
/// dream's review turn reads each row's evidence, and what is left waits
/// for the next night.
pub(super) const DUE_NIGHTLY_CAP: usize = 10;

/// A row younger than this has just been judged (a promotion is a
/// judgment); it is not "never reviewed" yet.
const SETTLING_DAYS: i64 = 14;

/// Words that mark a row as true for a period, matched case-insensitively.
/// A fixed list on purpose: this only orders rows, the dream decides.
const TIME_BOUND_WORDS: &[&str] = &[
    "plan",
    "release",
    "price",
    "ship",
    "launch",
    "version",
    "deadline",
    "until",
    "roadmap",
    "milestone",
    "pending",
    "this week",
    "next week",
    "this month",
    "next month",
    "tomorrow",
];

/// The review lists, as `memory_upkeep {"op":"chains","kind":"due"}` answers.
pub(super) fn due_rows(
    rows: &[Row],
    limit: usize,
    now: DateTime<Utc>,
    ruled: &ReviewRuled,
) -> Value {
    let cap = limit.min(DUE_NIGHTLY_CAP);

    // A row an open `review` item names waits for the solve, and one a
    // `review` item was filed on since its date came has been ruled; neither
    // may take a slot every night. A later date (a "still true" ruling) is
    // a new turn: an older item no longer covers it.
    let mut dated: Vec<&Row> = rows
        .iter()
        .filter(|r| {
            r.review_at
                .is_some_and(|at| at <= now && !ruled.waits(&r.id) && !ruled.ruled_since(&r.id, at))
        })
        .collect();
    dated.sort_by_key(|r| (r.review_at, r.created_at, r.id.clone()));

    let settled_before = now - Duration::days(SETTLING_DAYS);
    let mut unreviewed: Vec<&Row> = rows
        .iter()
        .filter(|r| {
            r.review_at.is_none()
                && r.tier != Tier::Core
                && r.created_at < settled_before
                && !ruled.names(&r.id)
        })
        .collect();
    // Time-bound readings first (false sorts before true), then oldest.
    unreviewed.sort_by_key(|r| (!reads_time_bound(&r.content), r.created_at, r.id.clone()));

    let total = dated.len() + unreviewed.len();
    let candidates: Vec<Value> = dated
        .iter()
        .map(|r| ("review_at", *r))
        .chain(unreviewed.iter().map(|r| ("never reviewed", *r)))
        .take(cap)
        .map(|(why, row)| json!({ "why": why, "row": public_row(row) }))
        .collect();

    json!({
        "kind": "due",
        "scanned": rows.len(),
        "total": total,
        "cap": DUE_NIGHTLY_CAP,
        "candidates": candidates,
    })
}

/// Does the row read as true for a period: a time-bound word, a money sign,
/// a version number (`3.0`) or a year (`2026`)?
fn reads_time_bound(content: &str) -> bool {
    let lower = content.to_lowercase();
    TIME_BOUND_WORDS.iter().any(|w| lower.contains(w))
        || lower.contains(['$', '€', '£', '¥'])
        || has_version_or_year(&lower)
}

/// `d.d` anywhere, or four digits starting `20`, with no digit around them.
fn has_version_or_year(text: &str) -> bool {
    let b = text.as_bytes();
    let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    (0..b.len()).any(|i| {
        let version = digit(i) && b.get(i + 1) == Some(&b'.') && digit(i + 2);
        let year = b[i] == b'2'
            && b.get(i + 1) == Some(&b'0')
            && digit(i + 2)
            && digit(i + 3)
            && !digit(i + 4)
            && (i == 0 || !digit(i - 1));
        version || year
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Origin;
    use crate::ops::chains::row;
    use crate::ops::issues::IssueRecord;

    fn at(day: i64) -> DateTime<Utc> {
        Utc::now() + Duration::days(day)
    }

    fn dated(id: &str, review_day: i64) -> Row {
        let mut r = row(id, &format!("plan {id}"), Origin::User);
        r.tier = Tier::Semantic;
        r.review_at = Some(at(review_day));
        r
    }

    fn ids(out: &Value) -> Vec<String> {
        out["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["row"]["id"].as_str().unwrap().to_string())
            .collect()
    }

    fn item(id: &str, status: &str, created_in_days: i64) -> IssueRecord {
        IssueRecord {
            id: format!("i-{id}"),
            kind: "review".into(),
            row_ids: vec![id.to_string()],
            note: "n".into(),
            created_at: at(created_in_days),
            status: status.into(),
            resolved_at: None,
            resolution: None,
        }
    }

    fn none() -> ReviewRuled {
        ReviewRuled::of(&[])
    }

    #[test]
    fn due_rows_come_oldest_date_first_and_future_ones_wait() {
        let rows = vec![
            dated("c", -1),
            dated("a", -30),
            dated("b", -10),
            dated("later", 5),
        ];
        let out = due_rows(&rows, 10, Utc::now(), &none());
        assert_eq!(ids(&out), ["a", "b", "c"]);
        assert_eq!(out["total"], 3);
    }

    #[test]
    fn a_night_hands_out_at_most_ten_whatever_is_asked() {
        let rows: Vec<Row> = (0..25)
            .map(|i| dated(&format!("r{i:02}"), -100 + i))
            .collect();
        for asked in [3, 10, 50, usize::MAX] {
            let out = due_rows(&rows, asked, Utc::now(), &none());
            assert_eq!(ids(&out).len(), asked.min(10), "asked {asked}");
        }
        let out = due_rows(&rows, 50, Utc::now(), &none());
        assert_eq!(ids(&out)[0], "r00", "oldest date first");
        assert_eq!(out["total"], 25);
    }

    /// Every ruling takes the row out of the list: an open item waits for
    /// the solve; a closed one filed since the date came is the record of a
    /// ruling; a later date makes the older item history.
    #[test]
    fn a_ruled_row_is_not_handed_out_again() {
        let rows = vec![
            dated("a", -3),
            dated("b", -3),
            dated("c", -3),
            dated("d", -3),
        ];
        let ruled = ReviewRuled::of(&[
            item("a", "open", -2),
            item("b", "resolved", -2),
            // Filed before c's date came: an earlier cycle's record.
            item("c", "resolved", -10),
        ]);
        let out = due_rows(&rows, 10, Utc::now(), &ruled);
        assert_eq!(ids(&out), ["c", "d"]);
    }

    #[test]
    fn rows_never_reviewed_follow_the_dated_ones_time_bound_first() {
        let old = |id: &str, content: &str, days: i64| {
            let mut r = row(id, content, Origin::User);
            r.tier = Tier::Semantic;
            r.created_at = at(-days);
            r
        };
        let mut core = old("core", "Alex lives in Lisbon", 400);
        core.tier = Tier::Core;
        let rows = vec![
            old("bio", "Alex keeps bees", 300),
            old("price", "3.0 launches at $9 a month", 100),
            old("young", "the plan ships Friday", 2),
            old("ruled", "the plan ships soon", 200),
            core,
            dated("due", -1),
        ];
        let ruled = ReviewRuled::of(&[item("ruled", "resolved", -1)]);
        let out = due_rows(&rows, 10, Utc::now(), &ruled);
        // The dated row, then the time-bound reading, then the biography
        // line; not the core row, the young row or the ruled row.
        assert_eq!(ids(&out), ["due", "price", "bio"]);
        assert_eq!(out["candidates"][0]["why"], "review_at");
        assert_eq!(out["candidates"][1]["why"], "never reviewed");
    }

    #[test]
    fn time_bound_readings() {
        for yes in [
            "the plan is to ship",
            "costs $5",
            "since 3.0",
            "in 2026 we",
            "Release on Friday",
        ] {
            assert!(reads_time_bound(yes), "{yes}");
        }
        for no in [
            "Alex keeps bees",
            "prefers tea",
            "room 12",
            "id 12345",
            "x20y",
            "30000",
        ] {
            assert!(!reads_time_bound(no), "{no}");
        }
    }
}
