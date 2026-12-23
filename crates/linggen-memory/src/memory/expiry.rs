//! Expiry of episodic rows — "second chance". THE one place that decides it.
//!
//! A note of the person's life ([`about_the_person`]) lives [`LIFE_DAYS`]
//! (Hanli 2026-12-23: 「你定的留一年, 可以」): the fact the dream made of it can
//! be made again, and a particular the fact left out is still found. Every
//! other row lives [`DEFAULT_TTL_DAYS`] days (the user sets it; `ops::config`).
//! Both are counted from when it was last written ([`Memory::activity_timestamp`]:
//! `updated_at`, else `created_at`) — never from `occurred_at`, or a row
//! about June told in December would be past its life the day it is told.
//! Past its life:
//!
//! - never recalled (`recalled == 0`) → [`Verdict::Delete`];
//! - recalled (handed to a model, `ops::recalls`) → [`Verdict::Renew`]: the
//!   sweep sets `recalled = 0` and `updated_at = now`, one more period.
//!
//! `recalled` is read ONLY here: not by recall ranking, not by the prompt,
//! not by promotion.
//! Rows of a day the dream has not judged are never reaching this function
//! (the sweep filters them first).

use chrono::{DateTime, Duration, Utc};

use super::bars::about_the_person;
use super::types::Memory;

/// Default life of an episodic row, in days. The only copy of this number.
pub const DEFAULT_TTL_DAYS: u32 = 30;

/// Life of a note of the person's life, in days. A longer choice in Settings
/// holds for it too; a shorter one is for the rest.
pub const LIFE_DAYS: u32 = 365;

/// How many days this row lives when `ttl_days` is the setting.
fn lives(row: &Memory, ttl_days: u32) -> u32 {
    if about_the_person(row) { ttl_days.max(LIFE_DAYS) } else { ttl_days }
}

/// Settings range for the user's choice.
pub const TTL_DAYS_RANGE: std::ops::RangeInclusive<u32> = 1..=365;

/// What the sweep does with one judged episodic row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Keep,
    Delete,
    /// `recalled` back to 0 and `updated_at` to now.
    Renew,
}

/// The moment that says which day a row belongs to (the dream's days, the
/// calendar): last touched, else when the thing happened, else when written.
/// How long the row lives is not counted from it ([`expired`]).
pub fn day_clock(row: &Memory) -> DateTime<Utc> {
    row.updated_at.unwrap_or_else(|| row.effective_timestamp())
}

/// Is the row past its life? A full period from its last write, however long
/// ago the thing it tells of happened. (`list past_ttl` reads the rows older
/// than the setting, `Filters::written_before`, and asks this of each.)
pub fn expired(row: &Memory, now: DateTime<Utc>, ttl_days: u32) -> bool {
    now - row.activity_timestamp() > Duration::days(lives(row, ttl_days).into())
}

/// The second-chance rule.
pub fn verdict(row: &Memory, now: DateTime<Utc>, ttl_days: u32) -> Verdict {
    if !expired(row, now, ttl_days) {
        Verdict::Keep
    } else if row.recalled == 0 {
        Verdict::Delete
    } else {
        Verdict::Renew
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::types::{MemoryType, Origin};

    /// A note of work; [`life`] is one of the person's life.
    fn row(age_days: i64, recalled: u32) -> Memory {
        let mut m = Memory::new("x", MemoryType::Learned, Origin::Agent);
        m.created_at = Utc::now() - Duration::days(age_days);
        m.recalled = recalled;
        m
    }

    #[test]
    fn unexpired_is_kept_even_never_recalled() {
        assert_eq!(verdict(&row(29, 0), Utc::now(), 30), Verdict::Keep);
    }

    #[test]
    fn expired_is_deleted_unless_it_was_recalled() {
        assert_eq!(verdict(&row(31, 0), Utc::now(), 30), Verdict::Delete);
        assert_eq!(verdict(&row(31, 3), Utc::now(), 30), Verdict::Renew);
    }

    #[test]
    fn a_row_told_late_lives_a_full_period_from_the_telling() {
        let told = |age_days: i64| {
            let mut m = row(age_days, 0);
            m.occurred_at = Some(Utc::now() - Duration::days(205));
            m
        };
        assert_eq!(verdict(&told(1), Utc::now(), 30), Verdict::Keep);
        assert_eq!(verdict(&told(31), Utc::now(), 30), Verdict::Delete);
    }

    fn life(age_days: i64) -> Memory {
        Memory { r#type: MemoryType::Fact, ..row(age_days, 0) }
    }

    #[test]
    fn a_note_of_a_life_lives_a_year_whatever_shorter_time_is_set() {
        assert_eq!(verdict(&life(364), Utc::now(), 30), Verdict::Keep);
        assert_eq!(verdict(&life(366), Utc::now(), 30), Verdict::Delete);
        assert_eq!(verdict(&life(366), Utc::now(), 400), Verdict::Keep);
        let about_work = Memory { scope: Some("/work/rowtool".into()), ..life(31) };
        assert_eq!(verdict(&about_work, Utc::now(), 30), Verdict::Delete);
    }

    #[test]
    fn updated_at_wins_over_the_entry_time() {
        let mut m = row(90, 0);
        m.updated_at = Some(Utc::now() - Duration::days(1));
        assert_eq!(verdict(&m, Utc::now(), 30), Verdict::Keep);
    }
}
