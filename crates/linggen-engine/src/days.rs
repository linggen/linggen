//! Which day it is. There are three answers, each right for its use; a
//! caller picks one by name (the scan below holds it there).
//!
//! - **The talk's day** begins at 04:00 local, so a late night stays in one
//!   day: `state_fs::day_session::today`. The day's session, and nothing
//!   that counts or files things.
//! - **The calendar day** begins at local midnight: [`calendar_day`]. What a
//!   person would write on a file or a chart — activity, trends, pushes, a
//!   backup's folder.
//! - **The allowance day** begins at midnight UTC: [`allowance_today`]. What
//!   a token budget is counted by (`doc/room-spec.md`): the same moment for
//!   everyone in a room, wherever they are.
//!
//! The memory store, a crate below this one, keeps its own calendar day
//! (`ops::days::today_local`).

use chrono::{DateTime, Local, TimeZone, Utc};

const KEY: &str = "%Y-%m-%d";

/// The calendar day of `at` on this machine's clock, `YYYY-MM-DD`.
pub fn calendar_day<Tz: TimeZone>(at: &DateTime<Tz>) -> String {
    at.with_timezone(&Local).format(KEY).to_string()
}

/// The calendar day it is now.
pub fn calendar_today() -> String {
    calendar_day(&Local::now())
}

/// The day a token budget counts against now.
pub fn allowance_today() -> String {
    Utc::now().format(KEY).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_calendar_day_is_the_local_one() {
        let late = Local.with_ymd_and_hms(2026, 11, 2, 23, 50, 0).unwrap();
        assert_eq!(calendar_day(&late), "2026-11-02");
        assert_eq!(calendar_day(&late.with_timezone(&Utc)), "2026-11-02");
    }

    /// A day is made from a clock here alone: elsewhere no clock's time is
    /// formatted as one.
    #[test]
    fn no_other_place_makes_a_day_from_the_clock() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = Vec::new();
        for dir in [root.join("src"), root.join("../../src")] {
            crate::lock_scan::rust_files(&dir, &mut files);
        }
        for file in files {
            if file.ends_with("days.rs") || file.to_string_lossy().ends_with("tests.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&file).unwrap();
            let code: String = text
                .split("#[cfg(test)]")
                .next()
                .unwrap_or("")
                .split_whitespace()
                .collect();
            for clock in [
                "Local::now()",
                "Utc::now()",
                "with_timezone(&Local)",
                "with_timezone(&chrono::Local)",
            ] {
                let made = format!("{clock}.format(\"{KEY}\")");
                assert!(
                    !code.contains(&made),
                    "{}: a day from the clock: pick one of `days`",
                    file.display()
                );
            }
        }
    }
}
