//! How the account stands with Linggen Cloud, as one fresh entitlement read
//! says it: subscribed or not, and what is left of its allowance. Facts for
//! Ling's lines about a trial running low, an allowance spent and a
//! subscription ended (`server::ling_events`, which alone decides whether one
//! of them is news); nothing here decides whether Linggen Cloud may be used —
//! that verdict comes in with the read (`account::cloud_verdict_of`).
//!
//! Heard from `account::entitlement_cached` alone, on a fresh read: a cached
//! or offline answer changes nothing.

use super::data::DataAccount;
use super::CloudVerdict;
use crate::util::LockExt;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Mutex;

/// Which of a plan's allowances is spent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Limit {
    Day,
    Month,
}

/// What the account may still spend on Linggen Cloud.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Allowance {
    /// The developer account: not metered.
    Unmetered,
    /// The free trial, with this share of it left when the site says so.
    Trial { left_percent: Option<u8> },
    /// A plan, with this share of the month left when the site says so.
    Plan { left_percent: Option<u8> },
    /// A plan's allowance used up: which one, and when it comes back, as far
    /// as the site says.
    Spent {
        limit: Option<Limit>,
        returns_at: Option<DateTime<Utc>>,
    },
    /// Nothing to spend; `trial_used`: the free trial was used up.
    Nothing { trial_used: bool },
}

/// One account's standing, from one fresh read.
#[derive(Clone, Debug, PartialEq)]
pub struct Standing {
    who: DataAccount,
    pub subscribed: bool,
    /// The site's own word for the plan (`canceled`, `past_due`, …).
    pub status: Option<String>,
    pub allowance: Allowance,
}

impl Standing {
    /// The account it is about.
    pub fn who(&self) -> &DataAccount {
        &self.who
    }

    /// A standing as a read of `ent` would make it, for another crate's tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(
        who: &DataAccount,
        ent: &Value,
        subscribed: bool,
        verdict: CloudVerdict,
    ) -> Self {
        Self::of(who, ent, subscribed, verdict)
    }

    fn of(who: &DataAccount, ent: &Value, subscribed: bool, verdict: CloudVerdict) -> Self {
        let status = ent
            .get("plan")
            .and_then(|p| p.get("status"))
            .and_then(Value::as_str);
        Self {
            who: who.clone(),
            subscribed,
            status: status.map(str::to_string),
            allowance: allowance_of(ent.get("cloud"), verdict),
        }
    }
}

fn left(cloud: &Value, used: &str) -> Option<u8> {
    let used = cloud.get(used)?.as_f64()?;
    Some((100.0 - used).round().clamp(0.0, 100.0) as u8)
}

fn instant(cloud: &Value, at: &str) -> Option<DateTime<Utc>> {
    let at = DateTime::parse_from_rfc3339(cloud.get(at)?.as_str()?).ok()?;
    Some(at.with_timezone(&Utc))
}

fn allowance_of(cloud: Option<&Value>, verdict: CloudVerdict) -> Allowance {
    let Some(cloud) = cloud else {
        return match verdict {
            CloudVerdict::Usable => Allowance::Plan { left_percent: None },
            _ => Allowance::Nothing { trial_used: false },
        };
    };
    let purse = cloud.get("purse").and_then(Value::as_str);
    match (purse, verdict) {
        (Some("developer"), _) => Allowance::Unmetered,
        (Some("trial"), CloudVerdict::Usable) => Allowance::Trial {
            left_percent: left(cloud, "percent"),
        },
        (Some("plan"), CloudVerdict::Usable) => Allowance::Plan {
            left_percent: left(cloud, "month_percent").or_else(|| left(cloud, "percent")),
        },
        (Some("plan"), _) => spent(cloud),
        // A used-up trial is sent as no purse at all, all of it used.
        _ => Allowance::Nothing {
            trial_used: left(cloud, "percent") == Some(0),
        },
    }
}

/// The month's return is its own field; any other limit's is the general one.
fn spent(cloud: &Value) -> Allowance {
    let limit = match cloud.get("limit").and_then(Value::as_str) {
        Some("day") => Some(Limit::Day),
        Some("month") => Some(Limit::Month),
        _ => None,
    };
    let returns_at = match limit {
        Some(Limit::Month) => instant(cloud, "month_resets_at"),
        Some(Limit::Day) | None => instant(cloud, "resets_at"),
    };
    Allowance::Spent { limit, returns_at }
}

/// The last standing heard, and whether it was taken by [`next`] yet.
static HEARD: Mutex<Option<(Standing, bool)>> = Mutex::new(None);
static RUNG: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// A fresh entitlement read of `who`, from `account::entitlement_cached` alone.
pub(super) fn heard(who: &DataAccount, ent: &Value, subscribed: bool, verdict: CloudVerdict) {
    *HEARD.lock_ok() = Some((Standing::of(who, ent, subscribed, verdict), false));
    RUNG.notify_one();
}

/// The next standing heard. Awaited by `server::ling_events` alone. Only the
/// newest is kept: it is judged against what the account's record holds, so
/// one missed between two reads loses nothing.
pub async fn next() -> Standing {
    loop {
        if let Some((standing, taken)) = HEARD.lock_ok().as_mut().filter(|(_, taken)| !*taken) {
            *taken = true;
            return standing.clone();
        }
        RUNG.notified().await;
    }
}

/// How `who` stood at the last fresh read of this run; `None` when none was
/// theirs.
pub fn last(who: &DataAccount) -> Option<Standing> {
    let heard = HEARD.lock_ok();
    heard
        .as_ref()
        .map(|(s, _)| s)
        .filter(|s| s.who == *who)
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn allowance(cloud: Value, verdict: CloudVerdict) -> Allowance {
        allowance_of(Some(&cloud), verdict)
    }

    #[test]
    fn the_allowance_is_read_as_the_site_sends_it() {
        use CloudVerdict::{AllowanceUsed, NoPlan, Usable};
        let trial = json!({ "purse": "trial", "percent": 83.6 });
        assert_eq!(
            allowance(trial, Usable),
            Allowance::Trial {
                left_percent: Some(16)
            }
        );
        let plan = json!({ "purse": "plan", "percent": 90, "month_percent": 12.4 });
        assert_eq!(
            allowance(plan, Usable),
            Allowance::Plan {
                left_percent: Some(88)
            }
        );
        assert_eq!(
            allowance(json!({ "purse": "developer" }), Usable),
            Allowance::Unmetered
        );
        let used = json!({ "purse": "none", "percent": 100 });
        assert_eq!(
            allowance(used, NoPlan),
            Allowance::Nothing { trial_used: true }
        );
        let none = json!({ "purse": "none", "percent": null });
        assert_eq!(
            allowance(none, NoPlan),
            Allowance::Nothing { trial_used: false }
        );
        let both = |limit: Value| {
            json!({ "purse": "plan", "limit": limit, "resets_at": "2027-01-15T00:00:00Z",
                "month_resets_at": "2027-02-01T00:00:00Z" })
        };
        let at = |s: &str| Some(s.parse::<DateTime<Utc>>().unwrap());
        for (sent, limit, returns_at) in [
            (json!("day"), Some(Limit::Day), at("2027-01-15T00:00:00Z")),
            (
                json!("month"),
                Some(Limit::Month),
                at("2027-02-01T00:00:00Z"),
            ),
            (json!(null), None, at("2027-01-15T00:00:00Z")),
        ] {
            assert_eq!(
                allowance(both(sent), AllowanceUsed),
                Allowance::Spent { limit, returns_at }
            );
        }
    }
}
