//! The account's skill cloud on linggen.dev — the saves and meters a skill
//! declares (`CloudConfig`). The engine does all the talking for a skill; a
//! skill bundle never calls out. Both take the account token, like the LLM
//! proxy — see linggensite `saves.ts` and `meters.ts`.

use crate::util::LockExt;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::data::DataAccount;
use super::{http, resolve_token, site_url};

/// A meter's window as the site last reported it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeterReading {
    pub meter: String,
    pub size: u64,
    pub used: u64,
    pub left: u64,
    pub window_hours: f64,
    /// Unix seconds when a spent window frees up; None while some is left.
    pub refill_at: Option<u64>,
}

/// How long a reading answers "what is left?" before the site is asked again.
/// Every report refreshes it, so a session in play rarely asks.
const READING_TTL: Duration = Duration::from_secs(30);

/// Readings by account ([`super::account_key`]) and meter: one account's
/// window is never read for another.
static READINGS: Mutex<Option<HashMap<(String, String), (MeterReading, Instant)>>> = Mutex::new(None);

fn token() -> Result<String> {
    resolve_token().map(|(t, _)| t).context("signed out")
}

fn remember(account: &str, r: &MeterReading) {
    let mut guard = READINGS.lock_ok();
    guard
        .get_or_insert_with(HashMap::new)
        .insert((account.to_string(), r.meter.clone()), (r.clone(), Instant::now()));
}

fn cached(account: &str, meter: &str) -> Option<(MeterReading, Instant)> {
    READINGS.lock_ok().as_ref()?.get(&(account.to_string(), meter.to_string())).cloned()
}

/// Every reading goes, on sign-out.
pub(crate) fn forget_readings() {
    *READINGS.lock_ok() = None;
}

/// The last reading of `meter` the signed-in account holds here, however old.
pub fn last_reading(meter: &str) -> Option<MeterReading> {
    let account = super::account_key(&token().ok()?);
    cached(&account, meter).map(|(r, _)| r)
}

/// A name the site takes for a save or a meter — and the only kind the engine
/// puts into a URL or a ledger file name: `[a-z][a-z0-9-]{0,39}`, as
/// linggensite's `saves.ts` checks it.
pub fn valid_cloud_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some('a'..='z'))
        && name.len() <= 40
        && chars.all(|c| matches!(c, 'a'..='z' | '0'..='9' | '-'))
}

fn named(name: &str) -> Result<&str> {
    if !valid_cloud_name(name) {
        bail!("'{name}' is not a cloud name ([a-z0-9-])");
    }
    Ok(name)
}

fn meter_url(meter: &str) -> Result<String> {
    Ok(format!("{}/api/meters/{}", site_url(), named(meter)?))
}

/// The window's state, from the cache while it is fresh.
pub async fn meter_reading(meter: &str) -> Result<MeterReading> {
    let token = token()?;
    let account = super::account_key(&token);
    if let Some((r, at)) = cached(&account, meter) {
        if at.elapsed() < READING_TTL {
            return Ok(r);
        }
    }
    let resp = http()
        .get(meter_url(meter)?)
        .bearer_auth(&token)
        .send()
        .await
        .context("connect to linggen.dev")?;
    parse_reading(&account, resp).await
}

/// Report a turn's tokens; the answer is the window after it.
pub async fn meter_report(meter: &str, tokens: u64) -> Result<MeterReading> {
    let token = token()?;
    let resp = http()
        .post(meter_url(meter)?)
        .bearer_auth(&token)
        .json(&serde_json::json!({ "tokens": tokens }))
        .send()
        .await
        .context("connect to linggen.dev")?;
    parse_reading(&super::account_key(&token), resp).await
}

/// The reading in `resp`, kept for `account`: the one the request was made
/// for, whichever is signed in by the time it answers.
async fn parse_reading(account: &str, resp: reqwest::Response) -> Result<MeterReading> {
    if !resp.status().is_success() {
        bail!("meter: {}", resp.status());
    }
    let reading: MeterReading = resp.json().await.context("meter reading")?;
    remember(account, &reading);
    Ok(reading)
}

/// The account's copy of a save. Version 0 with no body: never saved. The
/// body is what the engine wrote: a file's text as a JSON string, or a bundle
/// of files (`cloud_save.rs`).
#[derive(Debug, Deserialize)]
pub struct CloudSave {
    pub version: u64,
    #[serde(default)]
    pub body: Option<serde_json::Value>,
}

pub enum PutOutcome {
    Saved(u64),
    /// Another device wrote since this one read.
    Stale,
    /// The account keeps no cloud save (not subscribed).
    Refused(Refusal),
}

/// linggen.dev's 402 `not_subscribed`: saves are for subscribers. `kept`: a
/// copy from an earlier subscription is still there, last written `updated_at`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Refusal {
    #[serde(default)]
    pub kept: bool,
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// What a read of the account's save found.
pub enum Fetched {
    Save(CloudSave),
    Refused(Refusal),
}

fn refusal(status: reqwest::StatusCode, body: &serde_json::Value) -> Option<Refusal> {
    let not_subscribed = body.get("error").and_then(|e| e.as_str()) == Some("not_subscribed");
    if status != reqwest::StatusCode::PAYMENT_REQUIRED || !not_subscribed {
        return None;
    }
    Some(serde_json::from_value(body.clone()).unwrap_or_default())
}

fn save_url(name: &str) -> Result<String> {
    Ok(format!("{}/api/saves/{}", site_url(), named(name)?))
}

/// The token a save call for `who` is made with: this Mac's, read at the
/// call, only while this Mac is signed in to `who` — a save is synced with
/// linggen.dev as its own account, never under another's sign-in. A Mac
/// signed in with no account id stands as [`DataAccount::Local`].
fn token_as(who: &DataAccount) -> Result<String> {
    token_of(super::load_account(), who)
}

/// [`token_as`] with this Mac's account file read as `acc`.
fn token_of(acc: Option<super::AccountConfig>, who: &DataAccount) -> Result<String> {
    let acc = acc.context("signed out")?;
    let signed_in = match acc.user_id {
        Some(id) if !id.is_empty() => DataAccount::Account(id),
        _ => DataAccount::Local,
    };
    if signed_in != *who {
        bail!("this Mac is signed in to another account than the save's");
    }
    Ok(acc.api_token)
}

/// The account's copy of save `name`, asked as `who` (`token_as`). Only the
/// save module calls it, for a save it holds (`cloud_save::target`).
pub(super) async fn save_get(who: &DataAccount, name: &str) -> Result<Fetched> {
    let resp = http()
        .get(save_url(name)?)
        .bearer_auth(token_as(who)?)
        .send()
        .await
        .context("connect to linggen.dev")?;
    let status = resp.status();
    if status.is_success() {
        return Ok(Fetched::Save(resp.json().await.context("cloud save")?));
    }
    let body: serde_json::Value = resp.json().await.unwrap_or_default();
    match refusal(status, &body) {
        Some(r) => Ok(Fetched::Refused(r)),
        None => bail!("save: {status}"),
    }
}

/// Write `body` as the version after `read_version`, as `who` (`token_as`).
pub(super) async fn save_put(
    who: &DataAccount,
    name: &str,
    read_version: u64,
    body: &serde_json::Value,
) -> Result<PutOutcome> {
    let resp = http()
        .put(save_url(name)?)
        .bearer_auth(token_as(who)?)
        .json(&serde_json::json!({ "version": read_version, "body": body }))
        .send()
        .await
        .context("connect to linggen.dev")?;
    let status = resp.status();
    let body: serde_json::Value = resp.json().await.unwrap_or_default();
    let version = body.get("version").and_then(|v| v.as_u64()).unwrap_or(0);
    if status.is_success() {
        return Ok(PutOutcome::Saved(version));
    }
    if status == reqwest::StatusCode::CONFLICT {
        return Ok(PutOutcome::Stale);
    }
    match refusal(status, &body) {
        Some(r) => Ok(PutOutcome::Refused(r)),
        None => bail!("save: {status}"),
    }
}

/// Tests that touch the account caches run one at a time.
#[cfg(test)]
pub(crate) static TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod reading_tests {
    use super::*;

    fn reading(meter: &str, left: u64) -> MeterReading {
        MeterReading { meter: meter.into(), size: 10, used: 10 - left, left, window_hours: 5.0, refill_at: None }
    }

    /// A meter's reading is kept for the account it was read for: another
    /// account never reads it, and sign-out drops every one.
    #[test]
    fn a_reading_is_kept_for_its_account_and_dropped_on_sign_out() {
        let _guard = TEST_LOCK.lock_ok();
        let (a, b) = (super::super::account_key("usr_meter_a"), super::super::account_key("usr_meter_b"));
        remember(&a, &reading("zz-play", 3));
        assert_eq!(cached(&a, "zz-play").map(|(r, _)| r.left), Some(3));
        assert!(cached(&b, "zz-play").is_none(), "another account's window was read");
        forget_readings();
        assert!(cached(&a, "zz-play").is_none(), "a reading outlived sign-out");
    }
}

#[cfg(test)]
mod tests {
    use super::{refusal, valid_cloud_name};
    use reqwest::StatusCode;

    #[test]
    fn only_a_402_not_subscribed_is_a_refusal() {
        let body = serde_json::json!({"error": "not_subscribed", "kept": true, "updated_at": "2026-11-03T10:00:00Z"});
        let r = refusal(StatusCode::PAYMENT_REQUIRED, &body).unwrap();
        assert!(r.kept);
        assert_eq!(r.updated_at.as_deref(), Some("2026-11-03T10:00:00Z"));
        assert!(refusal(
            StatusCode::PAYMENT_REQUIRED,
            &serde_json::json!({"error": "x"})
        )
        .is_none());
        assert!(refusal(StatusCode::FORBIDDEN, &body).is_none());
    }

    /// A save call carries this Mac's token only while this Mac is signed
    /// in to the save's own account, read at the call.
    #[test]
    fn a_save_call_is_made_only_as_the_account_signed_in() {
        use super::super::data::DataAccount;
        use super::super::AccountConfig;
        let signed_in = |id: Option<&str>| {
            Some(AccountConfig {
                api_token: "tok".into(),
                user_id: id.map(String::from),
                user_name: None,
                user_email: None,
                avatar_url: None,
            })
        };
        let a = DataAccount::Account("u-a".into());
        let b = DataAccount::Account("u-b".into());
        assert_eq!(super::token_of(signed_in(Some("u-a")), &a).unwrap(), "tok");
        assert!(super::token_of(signed_in(Some("u-a")), &b).is_err(), "another account's save");
        assert!(super::token_of(signed_in(None), &a).is_err(), "no id: no account's save");
        assert_eq!(super::token_of(signed_in(None), &DataAccount::Local).unwrap(), "tok");
        assert_eq!(super::token_of(signed_in(Some("")), &DataAccount::Local).unwrap(), "tok");
        assert!(super::token_of(None, &a).is_err(), "signed out");
        assert!(super::token_of(None, &DataAccount::Local).is_err(), "signed out");
    }

    #[test]
    fn only_site_shaped_names_reach_a_url() {
        for ok in ["game", "a", "my-game-2"] {
            assert!(valid_cloud_name(ok), "{ok}");
        }
        for bad in ["", "Game", "../x", "a/b", "2game", "a_b", &"a".repeat(41)] {
            assert!(!valid_cloud_name(bad), "{bad}");
        }
    }
}
