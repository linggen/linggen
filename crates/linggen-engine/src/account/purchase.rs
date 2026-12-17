//! A confirmed Linggen Cloud purchase, for Ling's thanks (doc/session.md
//! § A confirmed purchase on the Mac). The one place that decides whether a
//! purchase is new here and confirmed, and keeps, per account, the purchases
//! already thanked.
//!
//! - **The proof is the site's.** linggen.dev returns `purchase` on a fresh
//!   entitlement read (asked with `X-Linggen-Purchase: stripe`) for a paid
//!   Stripe checkout of this account's winning subscription, for a week. A
//!   return URL or a plan change seen in a routine read is never a proof.
//! - **Taken out of every read** ([`heard`], from `account::entitlement_cached`
//!   alone) before it is cached or written to disk, so a cached or offline
//!   entitlement, the account page and the CLI never carry one.
//! - **New here:** a proof already present at the account's first fresh read
//!   on this Mac is a purchase made before (a restore, an upgrade): kept as
//!   `before`, never thanked. A later purchase has its own key.
//! - **Facts or nothing:** an offer needs the fresh plan facts of the same
//!   read (purse `plan`, the month's percent used and its reset). Missing
//!   ones offer nothing and claim nothing; a later read offers it again.
//! - **Once:** [`claim`] keeps the key before Ling's turn starts (the one
//!   caller is `server::welcome`), so no read, window or restart thanks it
//!   twice, and a turn that fails is not retried.

use super::data::{self, DataAccount, Store};
use crate::util::LockExt;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// What the site says the purchase covers. Closed: a use the site names later
/// is not passed on until it is listed here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cover {
    Chat,
    LiveVoice,
    ReadAloud,
}

impl Cover {
    fn of(name: &str) -> Option<Self> {
        match name {
            "chat" => Some(Cover::Chat),
            "live_voice" => Some(Cover::LiveVoice),
            "read_aloud" => Some(Cover::ReadAloud),
            _ => None,
        }
    }
}

/// What the payment source says of the next billing period.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Renewal {
    /// Active, not set to cancel: renews at the period's end.
    Renews(DateTime<Utc>),
    /// Set to cancel: paid through the period's end, no renewal.
    EndsAt(DateTime<Utc>),
    /// Not stated: no billing date is claimed.
    Unknown,
}

/// The facts Ling's thanks is given: never a key, an account id or a billing id.
#[derive(Clone, Debug, PartialEq)]
pub struct Facts {
    /// Share of this month's allowance already used, 0–100.
    pub month_used_percent: f64,
    /// When the monthly allowance starts again (not the billing renewal).
    pub month_resets_at: DateTime<Utc>,
    pub renewal: Renewal,
    pub covers: Vec<Cover>,
}

/// A confirmed new purchase of `who`, with the facts of the read that proved it.
#[derive(Clone, Debug)]
pub struct Offer {
    who: DataAccount,
    key: String,
    confirmed_at: i64,
    pub facts: Facts,
}

impl Offer {
    /// The account it is for.
    pub fn who(&self) -> &DataAccount {
        &self.who
    }
}

// ---- the proof and its facts -------------------------------------------------

/// The site's proof of one paid checkout.
#[derive(Clone, Debug, PartialEq)]
struct Proof {
    key: String,
    confirmed_at: i64,
    covers: Vec<Cover>,
}

fn proof_of(purchase: &Value) -> Option<Proof> {
    let key = purchase.get("key")?.as_str()?;
    let opaque = key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit());
    if !opaque || purchase.get("product")?.as_str()? != "linggen_cloud" {
        return None;
    }
    let covers = purchase
        .get("covers")
        .and_then(Value::as_array)
        .map(|names| {
            names
                .iter()
                .filter_map(|n| Cover::of(n.as_str()?))
                .collect()
        })
        .unwrap_or_default();
    Some(Proof {
        key: key.to_string(),
        confirmed_at: purchase.get("confirmed_at")?.as_i64()?,
        covers,
    })
}

fn instant(v: Option<&Value>) -> Option<DateTime<Utc>> {
    let at = DateTime::parse_from_rfc3339(v?.as_str()?).ok()?;
    Some(at.with_timezone(&Utc))
}

/// The plan facts of the same read, or `None` when one the thanks needs is
/// missing. The month's reset never falls back to the general `resets_at`,
/// which may be the day's.
fn facts_of(ent: &Value, proof: &Proof) -> Option<Facts> {
    let cloud = ent.get("cloud")?;
    if cloud.get("purse")?.as_str()? != "plan" {
        return None;
    }
    let used = cloud.get("month_percent")?.as_f64()?;
    if !(0.0..=100.0).contains(&used) {
        return None;
    }
    let month_resets_at = instant(cloud.get("month_resets_at"))?;
    let plan = ent.get("plan");
    let end = plan
        .and_then(|p| p.get("current_period_end"))
        .and_then(Value::as_i64)
        .and_then(|s| DateTime::from_timestamp(s, 0));
    let renewal = match (
        plan.and_then(|p| p.get("status")).and_then(Value::as_str),
        end,
    ) {
        (Some("active"), Some(end)) => Renewal::Renews(end),
        (Some("canceling"), Some(end)) => Renewal::EndsAt(end),
        _ => Renewal::Unknown,
    };
    Some(Facts {
        month_used_percent: used,
        month_resets_at,
        renewal,
        covers: proof.covers.clone(),
    })
}

// ---- the record --------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum How {
    /// Present at the account's first read on this Mac: bought before.
    Before,
    /// Claimed for Ling's thanks.
    Thanked,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Kept {
    confirmed_at: i64,
    how: How,
}

/// The account's record. Private: read and written in this file alone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Record {
    v: u32,
    owner: String,
    #[serde(default)]
    kept: BTreeMap<String, Kept>,
}

/// Keys older than this are dropped: the site's proof lives a week.
const KEEP_SECS: i64 = 30 * 86_400;

fn path(who: &DataAccount) -> Option<PathBuf> {
    Some(
        data::store(Store::Purchases, who)?
            .dir()
            .join("thanks.json"),
    )
}

fn read(file: &Path, owner: &str) -> Option<Record> {
    let record: Record = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    (record.owner == owner).then_some(record)
}

fn write(file: &Path, record: &Record) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let aside = file.with_extension(format!("json.{}", std::process::id()));
    std::fs::write(&aside, serde_json::to_vec_pretty(record)?)?;
    std::fs::rename(&aside, file)
}

/// Every read-modify-write of a record holds this.
static DISK: Mutex<()> = Mutex::new(());

/// What one fresh read means for the record: the record to write, if it
/// changed, and whether the proof is a new purchase to offer.
fn judge(
    kept: Option<Record>,
    owner: &str,
    proof: Option<&Proof>,
    now: i64,
) -> (Option<Record>, bool) {
    let Some(mut record) = kept else {
        // First read here: whatever is proven now was bought before.
        let mut record = Record {
            v: 1,
            owner: owner.to_string(),
            kept: BTreeMap::new(),
        };
        if let Some(p) = proof {
            record.kept.insert(
                p.key.clone(),
                Kept {
                    confirmed_at: p.confirmed_at,
                    how: How::Before,
                },
            );
        }
        return (Some(record), false);
    };
    let before = record.kept.len();
    record.kept.retain(|_, k| k.confirmed_at > now - KEEP_SECS);
    let pruned = record.kept.len() != before;
    let new = proof.is_some_and(|p| !record.kept.contains_key(&p.key));
    (pruned.then_some(record), new)
}

/// Keep `key` as thanked in the record at `file`; false when it is kept
/// already (or no record of `owner` is there).
fn claim_at(file: &Path, owner: &str, key: &str, confirmed_at: i64) -> bool {
    let _guard = DISK.lock_ok();
    let Some(mut record) = read(file, owner) else {
        return false;
    };
    if record.kept.contains_key(key) {
        return false;
    }
    record.kept.insert(
        key.to_string(),
        Kept {
            confirmed_at,
            how: How::Thanked,
        },
    );
    write(file, &record).is_ok()
}

// ---- the entries -------------------------------------------------------------

/// Only the engine's server hears purchases ([`listen`]); another process
/// reading the entitlement (the CLI) only takes the proof out.
static LISTENING: AtomicBool = AtomicBool::new(false);

/// The latest new purchase offered and not yet taken.
static OFFERED: Mutex<Option<Offer>> = Mutex::new(None);
static RUNG: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// The engine's server hears purchases from now on. Called once at its start,
/// before any read, by `server::welcome::spawn_purchase_thanks` alone.
pub fn listen() {
    LISTENING.store(true, Ordering::SeqCst);
}

/// The next new purchase offered. Awaited by
/// `server::welcome::spawn_purchase_thanks` alone.
pub async fn next_offer() -> Offer {
    loop {
        if let Some(offer) = OFFERED.lock_ok().take() {
            return offer;
        }
        RUNG.notified().await;
    }
}

/// A fresh entitlement read, from `account::entitlement_cached` alone: the
/// proof is taken out of `ent` before it is kept anywhere. `who` is the
/// account the read was for, when this Mac still stands as it (`None`: it
/// changed while the read was out, or none could own it).
pub(super) fn heard(who: Option<&DataAccount>, ent: &mut Value, now: i64) {
    let purchase = ent.as_object_mut().and_then(|o| o.remove("purchase"));
    if !LISTENING.load(Ordering::SeqCst) {
        return;
    }
    let Some(who @ DataAccount::Account(owner)) = who else {
        return;
    };
    let Some(file) = path(who) else { return };
    let proof = purchase.as_ref().and_then(proof_of);
    let new = {
        let _guard = DISK.lock_ok();
        let (changed, new) = judge(read(&file, owner), owner, proof.as_ref(), now);
        if let Some(record) = changed {
            if let Err(e) = write(&file, &record) {
                tracing::warn!("[purchase] could not keep {}: {e}", file.display());
                return;
            }
        }
        new
    };
    let Some(proof) = proof.filter(|_| new) else {
        return;
    };
    let Some(facts) = facts_of(ent, &proof) else {
        tracing::info!("[purchase] a confirmed purchase waits for the plan's facts");
        return;
    };
    let offer = Offer {
        who: who.clone(),
        key: proof.key,
        confirmed_at: proof.confirmed_at,
        facts,
    };
    *OFFERED.lock_ok() = Some(offer);
    RUNG.notify_one();
}

/// Claim `offer` for Ling's thanks: kept before her turn starts. False when
/// it was claimed before, or this Mac no longer stands as its account.
/// Called from `server::welcome` alone.
pub fn claim(offer: &Offer) -> bool {
    let DataAccount::Account(owner) = &offer.who else {
        return false;
    };
    if data::this_mac() != offer.who {
        return false;
    }
    let Some(file) = path(&offer.who) else {
        return false;
    };
    claim_at(&file, owner, &offer.key, offer.confirmed_at)
}

#[cfg(test)]
mod tests;
