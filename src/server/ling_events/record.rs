//! What Ling is still to say to one account, and what she has said to it
//! once: the account's own record (`account::data::store`), read and written
//! in this file alone. The rules of the queue are here — once per key, the
//! newest of a pair, thirty minutes and no longer — and so is whether a fresh
//! read of the account's standing is news ([`Record::judge`]).

use super::LingEvent;
use crate::account::data::{self, DataAccount, Store};
use crate::account::standing::{Allowance, Limit, Standing};
use crate::util::LockExt;
use serde::{Deserialize, Deserializer, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Said late is worse than not said: an event waits this long and is dropped.
pub(super) const KEEP_SECS: i64 = 30 * 60;

/// How many once-keys an account keeps, the oldest let go first.
const ONCE_KEPT: usize = 50;

/// A trial is running low from this share left on.
const LOW_PERCENT: u8 = 20;

/// The key a state is told once under; `None` for what simply happened.
fn once_key(event: &LingEvent) -> Option<String> {
    match event {
        LingEvent::TrialLow { .. } => Some("trial_low".to_string()),
        LingEvent::AllowanceSpent { limit, returns_at } => {
            let which = match limit {
                Some(Limit::Day) => "day",
                Some(Limit::Month) => "month",
                None => "unnamed",
            };
            let until = returns_at.map_or(0, |at| at.timestamp());
            Some(format!("spent.{which}.{until}"))
        }
        LingEvent::Installed
        | LingEvent::Updated { .. }
        | LingEvent::SignedIn
        | LingEvent::SignedOut
        | LingEvent::PhoneJoined { .. }
        | LingEvent::Subscribed
        | LingEvent::SubscriptionEnded { .. }
        | LingEvent::StarterTip => None,
    }
}

/// An event waiting to be said.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Waiting {
    #[serde(flatten)]
    pub(super) event: LingEvent,
    pub(super) at: i64,
}

impl Waiting {
    /// Still worth saying at `now`; one from a clock that ran ahead is not.
    fn stands(&self, now: i64) -> bool {
        (self.at..self.at + KEEP_SECS).contains(&now)
    }
}

/// The account's record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Record {
    v: u32,
    /// Whose it is: a Mac with no home account keeps its record in the place
    /// the first account signed in then takes over.
    owner: String,
    #[serde(default)]
    once: Vec<String>,
    #[serde(default, deserialize_with = "known_events")]
    waiting: Vec<Waiting>,
    /// Whether the account subscribed at its last fresh read here; `None`
    /// before the first.
    #[serde(default)]
    subscribed: Option<bool>,
}

/// The events this build knows; one a newer build kept is dropped alone.
fn known_events<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Waiting>, D::Error> {
    let kept = Vec::<serde_json::Value>::deserialize(d)?;
    Ok(kept
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect())
}

impl Record {
    fn new(owner: String) -> Self {
        Self {
            v: 1,
            owner,
            once: Vec::new(),
            waiting: Vec::new(),
            subscribed: None,
        }
    }

    /// Let go what waited past its time. What was never said is not counted
    /// as said: a later read that still finds it so tells it, as it is then.
    fn expire(&mut self, now: i64) {
        let (kept, late) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|w| w.stands(now));
        self.waiting = kept;
        let late: Vec<Waiting> = late;
        let unsaid: Vec<String> = late.iter().filter_map(|w| once_key(&w.event)).collect();
        self.once.retain(|k| !unsaid.contains(k));
    }

    /// Whether `event`, which a state gives rise to, is new here; its key is
    /// kept from now on.
    fn new_state(&mut self, event: LingEvent) -> Option<LingEvent> {
        self.first_time(&once_key(&event)?).then_some(event)
    }

    /// Queue `event`; it takes the place of the same one, and of the one it
    /// makes stale.
    fn raise(&mut self, event: LingEvent, now: i64) {
        let stale = [Some(event.name()), event.undoes()];
        self.waiting
            .retain(|w| !stale.contains(&Some(w.event.name())));
        self.waiting.push(Waiting { event, at: now });
    }

    /// Whether `key` is new here; it is kept from now on.
    fn first_time(&mut self, key: &str) -> bool {
        if self.once.iter().any(|k| k == key) {
            return false;
        }
        self.once.push(key.to_string());
        let over = self.once.len().saturating_sub(ONCE_KEPT);
        self.once.drain(..over);
        true
    }

    /// What a fresh read of the account's standing is news of — one event at
    /// most. The first read here only takes note of a subscription and a
    /// spent allowance; a trial already low is told once whenever it is seen.
    fn judge(&mut self, standing: &Standing) -> Option<LingEvent> {
        let before = self.subscribed.replace(standing.subscribed);
        if standing.subscribed {
            self.waiting
                .retain(|w| !matches!(w.event, LingEvent::SubscriptionEnded { .. }));
        }
        let ended = before == Some(true) && !standing.subscribed;
        let ended = ended.then(|| LingEvent::SubscriptionEnded {
            status: standing.status.clone(),
        });
        let allowance = match standing.allowance {
            Allowance::Trial {
                left_percent: Some(left),
            } if left <= LOW_PERCENT => self.new_state(LingEvent::TrialLow { left_percent: left }),
            Allowance::Spent { limit, returns_at } => self
                .new_state(LingEvent::AllowanceSpent { limit, returns_at })
                .filter(|_| before.is_some()),
            _ => None,
        };
        ended.or(allowance)
    }

    /// The standing is told in another line (a sign-in's): what a read of it
    /// would raise is not said again.
    fn told(&mut self, standing: &Standing) {
        self.judge(standing);
        self.waiting.retain(|w| match w.event {
            LingEvent::TrialLow { .. }
            | LingEvent::AllowanceSpent { .. }
            | LingEvent::SubscriptionEnded { .. } => false,
            LingEvent::Installed
            | LingEvent::Updated { .. }
            | LingEvent::SignedIn
            | LingEvent::SignedOut
            | LingEvent::PhoneJoined { .. }
            | LingEvent::Subscribed
            | LingEvent::StarterTip => true,
        });
    }
}

// ---- on disk -----------------------------------------------------------------

/// Every read-modify-write of a record holds this.
static DISK: Mutex<()> = Mutex::new(());

fn path(who: &DataAccount) -> Option<PathBuf> {
    Some(
        data::store(Store::LingEvents, who)?
            .dir()
            .join("events.json"),
    )
}

fn owner(who: &DataAccount) -> String {
    match who {
        DataAccount::Account(id) => format!("account:{id}"),
        DataAccount::Local => "local".to_string(),
    }
}

fn read(file: &Path, owner: &str) -> Option<Record> {
    let record: Record = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    (record.owner == owner).then_some(record)
}

pub(super) fn write_json(file: &Path, value: &impl Serialize) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let aside = file.with_extension(format!("json.{}", std::process::id()));
    std::fs::write(&aside, serde_json::to_vec_pretty(value)?)?;
    std::fs::rename(&aside, file)
}

/// Apply `change` to `who`'s record; what it answers, or `None` when the
/// account has no place yet or the change could not be kept — nothing is said
/// that could be said twice.
fn change<T>(who: &DataAccount, change: impl FnOnce(&mut Record) -> T) -> Option<T> {
    let file = path(who)?;
    let owner = owner(who);
    let _guard = DISK.lock_ok();
    let kept = read(&file, &owner).unwrap_or_else(|| Record::new(owner));
    let mut record = kept.clone();
    let out = change(&mut record);
    if record != kept {
        if let Err(e) = write_json(&file, &record) {
            tracing::warn!("[ling-events] could not keep {}: {e}", file.display());
            return None;
        }
    }
    Some(out)
}

pub(super) fn raise(who: &DataAccount, event: LingEvent, now: i64) {
    change(who, |r| r.raise(event, now));
}

/// Queue what the fresh read `standing` is news of, in its own account.
pub(super) fn hear(standing: &Standing, now: i64) {
    change(standing.who(), |r| {
        if let Some(event) = r.judge(standing) {
            r.raise(event, now);
        }
    });
}

pub(super) fn told(standing: &Standing) {
    change(standing.who(), |r| r.told(standing));
}

/// The oldest event still worth saying to `who`; the ones past their time go.
pub(super) fn next(who: &DataAccount, now: i64) -> Option<Waiting> {
    change(who, |r| {
        r.expire(now);
        r.waiting.first().cloned()
    })?
}

/// Take `waiting` off the queue before it is said; false when it is gone.
pub(super) fn take(who: &DataAccount, waiting: &Waiting) -> bool {
    change(who, |r| {
        let before = r.waiting.len();
        r.waiting.retain(|w| w != waiting);
        r.waiting.len() < before
    })
    .unwrap_or(false)
}

/// `event` is no longer to be said.
pub(super) fn withdraw(who: &DataAccount, name: &str) {
    change(who, |r| r.waiting.retain(|w| w.event.name() != name));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::CloudVerdict;
    use serde_json::json;

    fn record() -> Record {
        Record::new("local".into())
    }

    fn names(r: &Record) -> Vec<&'static str> {
        r.waiting.iter().map(|w| w.event.name()).collect()
    }

    fn standing(
        subscribed: bool,
        status: &str,
        cloud: serde_json::Value,
        verdict: CloudVerdict,
    ) -> Standing {
        let ent = json!({ "plan": { "status": status }, "cloud": cloud });
        Standing::for_test(
            &DataAccount::Account("u-a".into()),
            &ent,
            subscribed,
            verdict,
        )
    }

    fn trial(used: u32) -> Standing {
        standing(
            false,
            "",
            json!({ "purse": "trial", "percent": used }),
            CloudVerdict::Usable,
        )
    }

    fn plan() -> Standing {
        standing(
            true,
            "active",
            json!({ "purse": "plan", "month_percent": 10 }),
            CloudVerdict::Usable,
        )
    }

    fn spent(limit: &str, day: &str) -> Standing {
        let cloud = json!({ "purse": "plan", "limit": limit, "resets_at": day, "month_resets_at": "2027-02-01T00:00:00Z" });
        standing(true, "active", cloud, CloudVerdict::AllowanceUsed)
    }

    #[test]
    fn the_newest_of_a_pair_and_of_a_kind_waits() {
        let mut r = record();
        r.raise(LingEvent::SignedIn, 1);
        r.raise(
            LingEvent::Updated {
                version: "1.0.0".into(),
            },
            2,
        );
        r.raise(LingEvent::SignedOut, 3);
        assert_eq!(names(&r), ["updated", "signedOut"]);
        r.raise(LingEvent::SignedIn, 4);
        r.raise(LingEvent::SignedIn, 5);
        assert_eq!(names(&r), ["updated", "signedIn"]);
        assert_eq!(r.waiting[1].at, 5);
    }

    #[test]
    fn an_event_waits_thirty_minutes_by_the_clock() {
        let w = Waiting {
            event: LingEvent::SignedIn,
            at: 1_000,
        };
        assert!(w.stands(1_000) && w.stands(1_000 + KEEP_SECS - 1));
        assert!(
            !w.stands(1_000 + KEEP_SECS),
            "a Mac that slept past it says nothing"
        );
        assert!(!w.stands(999));
    }

    /// Dropped unsaid with nobody at the screen, it is told when next read as
    /// it then is; once said, or while it waits, never again.
    #[test]
    fn a_state_dropped_unsaid_may_still_be_told_later() {
        let mut r = record();
        let low = r.judge(&trial(83)).unwrap();
        r.raise(low, 0);
        r.expire(KEEP_SECS - 1);
        assert_eq!(r.judge(&trial(84)), None, "still waiting");
        r.expire(KEEP_SECS);
        assert!(r.waiting.is_empty());
        let later = r.judge(&trial(90)).unwrap();
        assert_eq!(later, LingEvent::TrialLow { left_percent: 10 });
        r.raise(later, KEEP_SECS);
        r.waiting.clear(); // said
        r.expire(KEEP_SECS * 3);
        assert_eq!(r.judge(&trial(96)), None);
    }

    #[test]
    fn a_trial_running_low_is_told_once_ever() {
        let mut r = record();
        assert_eq!(r.judge(&trial(79)), None);
        assert_eq!(
            r.judge(&trial(80)),
            Some(LingEvent::TrialLow { left_percent: 20 })
        );
        assert_eq!(r.judge(&trial(95)), None);
        let used = standing(
            false,
            "",
            json!({ "purse": "none", "percent": 100 }),
            CloudVerdict::NoPlan,
        );
        assert_eq!(r.judge(&used), None);
    }

    #[test]
    fn a_spent_allowance_is_told_once_per_spend() {
        let first = spent("day", "2027-01-15T00:00:00Z");
        assert_eq!(
            record().judge(&first),
            None,
            "spent before this Mac first looked"
        );
        let mut r = record();
        assert_eq!(r.judge(&plan()), None);
        assert!(matches!(
            r.judge(&first),
            Some(LingEvent::AllowanceSpent {
                limit: Some(Limit::Day),
                ..
            })
        ));
        assert_eq!(r.judge(&first), None);
        assert_eq!(r.judge(&plan()), None);
        assert_eq!(r.judge(&first), None, "the same day again");
        assert!(
            r.judge(&spent("day", "2027-01-16T00:00:00Z")).is_some(),
            "the next day's"
        );
        assert!(matches!(
            r.judge(&spent("month", "2027-01-16T00:00:00Z")),
            Some(LingEvent::AllowanceSpent {
                limit: Some(Limit::Month),
                ..
            })
        ));
    }

    #[test]
    fn a_subscription_ends_only_from_one_this_mac_knew() {
        let gone = || {
            standing(
                false,
                "canceled",
                json!({ "purse": "none" }),
                CloudVerdict::NoPlan,
            )
        };
        let mut r = record();
        assert_eq!(r.judge(&gone()), None, "never seen subscribed here");
        assert_eq!(r.judge(&plan()), None);
        let ended = r.judge(&gone());
        assert_eq!(
            ended,
            Some(LingEvent::SubscriptionEnded {
                status: Some("canceled".into())
            })
        );
        assert_eq!(r.judge(&gone()), None);
        r.raise(ended.unwrap(), 1);
        r.judge(&plan());
        assert!(r.waiting.is_empty(), "subscribed again before she said it");
    }

    #[test]
    fn a_sign_in_that_told_the_standing_leaves_nothing_more_to_tell() {
        let mut r = record();
        r.told(&trial(90));
        assert_eq!(r.judge(&trial(91)), None);
    }

    #[test]
    fn an_event_of_a_newer_build_costs_the_record_nothing_else() {
        let kept = json!({ "v": 1, "owner": "local", "once": ["trial_low"],
            "waiting": [{ "event": "somethingNew", "at": 5 }, { "event": "signedIn", "at": 6 }] });
        let r: Record = serde_json::from_value(kept).unwrap();
        assert_eq!((names(&r), r.once.len()), (vec!["signedIn"], 1));
    }

    /// Each account's record is its own, and a home place handed over by a
    /// signed-out Mac to its first account carries nothing across.
    #[test]
    fn a_record_is_read_by_its_owner_alone() {
        let dir = std::env::temp_dir().join(format!("ling-events-owner-{}", std::process::id()));
        let file = dir.join("events.json");
        let mut r = record();
        r.raise(LingEvent::SignedOut, 1);
        write_json(&file, &r).unwrap();
        assert!(read(&file, "local").is_some());
        assert!(read(&file, &owner(&DataAccount::Account("u-a".into()))).is_none());
        assert!(read(&file, &owner(&DataAccount::Account("local".into()))).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
