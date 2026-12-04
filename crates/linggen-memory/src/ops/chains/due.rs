//! Review scan: the long-term rows the dream looks at again.
//!
//! Every long-term row comes round (`rows` is every one but those that wait
//! for the solve, `settle::review_scan`): those that read as true for a
//! period first — a plan, a price, a version — then the rest, each the
//! longest untouched first (`updated_at`, else `created_at`). It is a
//! worklist, never a verdict: the dream reads the evidence and rules.
//!
//! A ruling takes the row off the front by itself: "still true" is
//! `status: solved`, which moves `updated_at`, so the row goes to the back;
//! a correction moves it too; a move down takes it out of long-term, a doubt
//! (`solve`) out of the list.

use super::public_row;
use crate::memory::Memory as Row;
use chrono::{DateTime, Duration, Utc};
use serde_json::{json, Value};

/// The most rows one night's review hands out, whatever `limit` asks: the
/// dream's review turn reads each row's evidence, and what is left waits
/// for the next night.
pub(super) const DUE_NIGHTLY_CAP: usize = 10;

/// A row touched more recently than this has just been judged (a promotion
/// is a judgment, and so is a ruling).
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
pub(super) fn due_rows(rows: &[Row], limit: usize, now: DateTime<Utc>) -> Value {
    let settled_before = now - Duration::days(SETTLING_DAYS);
    let mut due: Vec<(bool, &Row)> = rows
        .iter()
        .filter(|r| r.activity_timestamp() < settled_before)
        .map(|r| (reads_time_bound(&r.content), r))
        .collect();
    due.sort_by_key(|(dated, r)| (!dated, r.activity_timestamp(), r.id.clone()));

    let candidates: Vec<Value> = due
        .iter()
        .take(limit.min(DUE_NIGHTLY_CAP))
        .map(|(dated, row)| {
            let why = if *dated { "time-bound" } else { "longest untouched" };
            json!({ "why": why, "row": public_row(row) })
        })
        .collect();

    json!({
        "kind": "due",
        "scanned": rows.len(),
        "total": due.len(),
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
    use crate::memory::{Origin, Tier};
    use crate::ops::chains::row;

    /// A row last touched `days` ago.
    fn old(id: &str, content: &str, days: i64) -> Row {
        let mut r = row(id, content, Origin::User);
        r.tier = Tier::Semantic;
        r.created_at = Utc::now() - Duration::days(days);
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

    #[test]
    fn a_night_hands_out_at_most_ten_whatever_is_asked() {
        let rows: Vec<Row> = (0..25)
            .map(|i| old(&format!("r{i:02}"), "the plan", 100 - i))
            .collect();
        for asked in [3, 10, 50, usize::MAX] {
            let out = due_rows(&rows, asked, Utc::now());
            assert_eq!(ids(&out).len(), asked.min(10), "asked {asked}");
        }
        let out = due_rows(&rows, 50, Utc::now());
        assert_eq!(ids(&out)[0], "r00", "the longest untouched first");
        assert_eq!(out["total"], 25);
    }

    /// Time-bound readings first, then the rest, each by its last touch; a
    /// `review_at`, past or to come, and the tier decide nothing.
    #[test]
    fn the_longest_untouched_come_first_dated_looking_ones_before_the_rest() {
        let mut core = old("core", "Alex lives in Lisbon", 400);
        core.tier = Tier::Core;
        let mut passed = old("passed", "Alex keeps bees", 300);
        passed.review_at = Some(Utc::now() - Duration::days(200));
        let mut to_come = old("to-come", "the plan ships soon", 200);
        to_come.review_at = Some(Utc::now() + Duration::days(200));
        let mut ruled = old("ruled", "the plan for winter", 500);
        ruled.updated_at = Some(Utc::now() - Duration::days(20));
        let mut touched = old("touched", "the plan for spring", 500);
        touched.updated_at = Some(Utc::now() - Duration::days(2));
        // Promoted two days ago, about a day long past: judged just now.
        let mut promoted = old("promoted", "the plan for May", 2);
        promoted.occurred_at = Some(Utc::now() - Duration::days(400));
        let rows = vec![
            promoted,
            passed,
            old("price", "3.0 launches at $9 a month", 100),
            old("young", "the plan ships Friday", 2),
            core,
            ruled,
            touched,
            to_come,
        ];
        let out = due_rows(&rows, 10, Utc::now());
        assert_eq!(ids(&out), ["to-come", "price", "ruled", "core", "passed"]);
        assert_eq!(out["candidates"][0]["why"], "time-bound");
        assert_eq!(out["candidates"][3]["why"], "longest untouched");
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
