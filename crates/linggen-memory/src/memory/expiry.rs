//! Expiry of episodic rows — "second chance". THE one place that decides it.
//!
//! A row lives [`DEFAULT_TTL_DAYS`] days (the user sets it; `ops::config`),
//! counted from when it was last written ([`Memory::activity_timestamp`]:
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

use super::types::Memory;

/// Default life of an episodic row, in days. The only copy of this number.
pub const DEFAULT_TTL_DAYS: u32 = 30;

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
/// ago the thing it tells of happened. (`list past_ttl` asks the same in SQL:
/// `Filters::written_before`.)
pub fn expired(row: &Memory, now: DateTime<Utc>, ttl_days: u32) -> bool {
    now - row.activity_timestamp() > Duration::days(ttl_days as i64)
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

    fn row(age_days: i64, recalled: u32) -> Memory {
        let mut m = Memory::new("x", MemoryType::Fact, Origin::Agent);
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

    #[test]
    fn updated_at_wins_over_the_entry_time() {
        let mut m = row(90, 0);
        m.updated_at = Some(Utc::now() - Duration::days(1));
        assert_eq!(verdict(&m, Utc::now(), 30), Verdict::Keep);
    }
}
