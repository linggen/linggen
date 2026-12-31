//! linggen.dev account layer — sign-in, entitlement, checkout, machine link.
//!
//! `~/.linggen/account.toml` (0600) holds the ONE account credential and is the
//! only place a token lives. Everything account-facing reads it: billing,
//! entitlement, the cloud LLM proxy, relay signaling, and rooms. Signing out
//! deletes the file, so cloud models and app gating switch off and the relay
//! goes quiet (BYOK keeps working).
//!
//! Machine identity is separate and is NOT a credential: `~/.linggen/instance_id`
//! is a stable address for this install, like a serial number. Registration with
//! linggen.dev is an idempotent upsert on that id, so the daemon simply asserts
//! it at boot and after sign-in — there is nothing to persist and nothing that
//! can go stale. See linggensite/doc/entitlement-spec.md.

use crate::util::LockExt;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub mod arrival;
pub mod cloud;
pub mod cloud_picture;
pub mod cloud_save;
pub mod cloud_voice;
pub mod data;

pub const DEFAULT_SITE_URL: &str = "https://linggen.dev";

pub fn site_url() -> String {
    std::env::var("LINGGEN_SITE_URL").unwrap_or_else(|_| DEFAULT_SITE_URL.to_string())
}

fn account_path() -> PathBuf {
    crate::paths::linggen_home().join("account.toml")
}

fn entitlement_snapshot_path() -> PathBuf {
    crate::paths::linggen_home().join("account-entitlement.json")
}

fn instance_id_path() -> PathBuf {
    crate::paths::linggen_home().join("instance_id")
}

/// This install's stable address on linggen.dev. Not a secret — it identifies
/// which machine to signal, and survives sign-out, sign-in, and account
/// switches. Created once, on first use.
pub fn instance_id() -> Result<String> {
    let path = instance_id_path();
    if let Ok(existing) = std::fs::read_to_string(&path) {
        let id = existing.trim().to_string();
        if !id.is_empty() {
            return Ok(id);
        }
    }
    let id = format!(
        "inst-{}",
        uuid::Uuid::new_v4()
            .to_string()
            .split('-')
            .take(3)
            .collect::<Vec<_>>()
            .join("")
    );
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).context("create ~/.linggen")?;
    }
    std::fs::write(&path, &id).context("write instance_id")?;
    Ok(id)
}

/// How this machine appears on the dashboard — read fresh, never cached, so a
/// renamed machine corrects itself on the next registration.
pub fn instance_name() -> String {
    gethostname::gethostname().to_string_lossy().to_string()
}

/// Assert this machine's registration with linggen.dev. Idempotent upsert on
/// the instance id, so it is safe to call at boot and after every sign-in —
/// which is exactly what keeps "signed in" and "machine online" the same fact.
/// Returns the user id the server recognised, when it says.
pub async fn register_instance() -> Result<Option<String>> {
    let (token, _) = resolve_token().ok_or_else(|| anyhow!("not signed in"))?;
    let body = serde_json::json!({
        "instance_id": instance_id()?,
        "name": instance_name(),
    });
    let resp = http()
        .post(format!("{}/api/instances", site_url()))
        .bearer_auth(&token)
        .json(&body)
        .send()
        .await
        .context("connect to linggen.dev")?;
    if !resp.status().is_success() {
        bail!("instance registration failed: {}", resp.status());
    }
    let v: serde_json::Value = resp.json().await.unwrap_or_default();
    Ok(v.get("user_id")
        .and_then(|u| u.as_str())
        .map(|s| s.to_string()))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountConfig {
    pub api_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_name: Option<String>,
    /// Tells two accounts of one person apart (`arrival`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
}

pub fn load_account() -> Option<AccountConfig> {
    read_local_account().ok().flatten()
}

/// Read local identity for an offline operation that must distinguish a
/// signed-out machine from an unreadable or damaged account file.
pub fn read_local_account() -> Result<Option<AccountConfig>> {
    let path = account_path();
    match std::fs::read_to_string(&path) {
        Ok(content) => toml::from_str(&content)
            .map(Some)
            .map_err(|_| anyhow!("invalid local account file")),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).context("cannot read local account file"),
    }
}

/// Private on purpose: a sign-in comes in through [`arrival::arrive`], which
/// asks before this computer changes accounts.
fn save_account(config: &AccountConfig) -> Result<()> {
    // A freshly saved key is a new fact; the site has not judged it yet.
    *TOKEN_REJECTED.lock_ok() = None;
    let path = account_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).context("create ~/.linggen")?;
    }
    let toml_str = toml::to_string_pretty(config)?;
    // Whole or not at all: a reader must never take a half-written file for a
    // Mac that is signed out.
    let aside = path.with_extension(format!("toml.{}", std::process::id()));
    std::fs::write(&aside, toml_str).context("write account.toml")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&aside, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&aside, &path).context("write account.toml")?;
    invalidate_entitlement_cache();
    // The first account this Mac signs in to becomes its home (`data`).
    data::adopt_home();
    Ok(())
}

/// One-time migration off the old `remote.toml`, which carried a second copy
/// of the account token and drifted out of sync with `account.toml` (the copy
/// went stale, the relay 401'd, and the machine showed offline while the app
/// looked signed in). Adopt its token only when there is nothing signed in,
/// then delete the file — the machine link no longer needs storing.
pub fn migrate_remote_toml() {
    let path = crate::paths::linggen_home().join("remote.toml");
    if !path.exists() {
        return;
    }
    migrate_from(&path, || load_account(), save_account);
}

/// [`migrate_remote_toml`] from the old file at `path`, with the account
/// read by `load` and kept by `save`. The old file is removed only once its
/// token is written and read back: until then it may be the only copy.
fn migrate_from(
    path: &std::path::Path,
    load: impl Fn() -> Option<AccountConfig>,
    save: impl FnOnce(&AccountConfig) -> Result<()>,
) {
    if load().is_none() {
        if let Some(token) = std::fs::read_to_string(path).ok().and_then(|raw| {
            raw.parse::<toml::Table>()
                .ok()?
                .get("api_token")?
                .as_str()
                .map(|s| s.to_string())
        }) {
            let account = AccountConfig {
                api_token: token.clone(),
                user_id: None,
                user_name: None,
                user_email: None,
                avatar_url: None,
            };
            if let Err(e) = save(&account) {
                tracing::warn!(
                    "remote.toml kept: its token could not be saved into account.toml: {e}"
                );
                return;
            }
            if load().is_none_or(|kept| kept.api_token != token) {
                tracing::warn!("remote.toml kept: account.toml does not read back its token");
                return;
            }
            tracing::info!("Adopted the remote-access token into account.toml");
        }
    }
    if std::fs::remove_file(path).is_ok() {
        tracing::info!("Removed remote.toml — the account token is the single credential now");
    }
}

/// Returns whether a config existed and was removed.
pub fn delete_account() -> Result<bool> {
    let path = account_path();
    if !path.exists() {
        return Ok(false);
    }
    // Whose it was outlives the sign-out, so another account is asked about.
    if let Some(Err(e)) = load_account().map(|a| arrival::remember(&a)) {
        tracing::warn!("[accounts] the account signing out could not be remembered: {e}");
    }
    std::fs::remove_file(&path).context("remove account.toml")?;
    forget_readings();
    Ok(true)
}

/// Let go of what was read of the account that leaves.
fn forget_readings() {
    let _ = std::fs::remove_file(entitlement_snapshot_path());
    invalidate_entitlement_cache();
    cloud::forget_readings();
    cloud_voice::forget();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenSource {
    Account,
}

/// Billing token resolution: the local `account.toml` only. A remote-access
/// link is never a billing fallback (see module docs).
/// DELETE /api/auth/token with this machine's own key: the site revokes that
/// one device row and nothing else. Silent on any failure — a sign-out must
/// not hang on the network, and a key that stays alive unused is harmless.
pub async fn revoke_own_token() {
    if let Some((token, _)) = resolve_token() {
        revoke(&token).await;
    }
}

async fn revoke(token: &str) {
    let _ = http()
        .delete(format!("{}/api/auth/token", site_url()))
        .bearer_auth(token)
        .timeout(std::time::Duration::from_secs(6))
        .send()
        .await;
}

pub fn resolve_token() -> Option<(String, TokenSource)> {
    let acc = load_account()?;
    Some((acc.api_token, TokenSource::Account))
}

/// Display name from the signed-in account.
pub fn resolved_user_name() -> Option<String> {
    load_account().and_then(|a| a.user_name)
}

pub mod preferred;
pub mod purchase;
pub mod standing;

/// The signed-in account's Linggen Cloud purse, as the last entitlement said:
/// `plan`, `trial`, `developer`, `none`, or `None` when nothing is known.
pub fn cloud_purse() -> Option<String> {
    entitlement_known()?
        .get("cloud")?
        .get("purse")?
        .as_str()
        .map(str::to_string)
}

fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap_or_default()
}

/// GET {site}/api/auth/me — display name + avatars for sign-in UX.
pub async fn fetch_me(token: &str) -> Result<serde_json::Value> {
    let resp = http()
        .get(format!("{}/api/auth/me", site_url()))
        .bearer_auth(token)
        .send()
        .await
        .context("connect to linggen.dev")?;
    if !resp.status().is_success() {
        bail!("auth/me failed: {}", resp.status());
    }
    Ok(resp.json().await?)
}

/// Build an AccountConfig from a fresh token + the /api/auth/me payload.
pub fn config_from_me(token: String, me: &serde_json::Value) -> AccountConfig {
    let avatar = ["github_avatar_url", "google_avatar_url"]
        .iter()
        .find_map(|k| me.get(*k).and_then(|v| v.as_str()))
        .map(String::from);
    AccountConfig {
        api_token: token,
        user_id: me.get("id").and_then(|v| v.as_str()).map(String::from),
        user_name: me
            .get("display_name")
            .and_then(|v| v.as_str())
            .map(String::from),
        user_email: me.get("email").and_then(|v| v.as_str()).map(String::from),
        avatar_url: avatar,
    }
}

// --- Entitlement (short-TTL cache + disk snapshot for offline grace) ---

struct CachedEntitlement {
    /// The account it is about ([`account_key`]).
    account: String,
    fetched: Instant,
    value: serde_json::Value,
}

static ENT_CACHE: Mutex<Option<CachedEntitlement>> = Mutex::new(None);
const ENT_TTL: Duration = Duration::from_secs(60);

fn invalidate_entitlement_cache() {
    *ENT_CACHE.lock_ok() = None;
}

/// The key every cached account fact is kept under: the account's token,
/// hashed (the token itself is kept in account.toml alone). A fact fetched
/// for one account is never read for another, however late it arrives.
pub(crate) fn account_key(token: &str) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(token.as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// The cached entitlement of `account`, and whether it is still fresh.
fn entitlement_in_memory(account: &str) -> Option<(serde_json::Value, bool)> {
    let cache = ENT_CACHE.lock_ok();
    let c = cache.as_ref().filter(|c| c.account == account)?;
    Some((c.value.clone(), c.fetched.elapsed() < ENT_TTL))
}

fn keep_entitlement(account: &str, value: &serde_json::Value) {
    *ENT_CACHE.lock_ok() = Some(CachedEntitlement {
        account: account.to_string(),
        fetched: Instant::now(),
        value: value.clone(),
    });
}

/// The offline snapshot at `path`, when it is `account`'s.
fn snapshot_of(path: &std::path::Path, account: &str) -> Option<serde_json::Value> {
    let kept: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    (kept["account"].as_str() == Some(account)).then(|| kept["value"].clone())
}

fn write_snapshot(path: &std::path::Path, account: &str, value: &serde_json::Value) {
    let kept = serde_json::json!({ "account": account, "value": value });
    let _ = std::fs::write(path, kept.to_string());
}

/// The token linggen.dev last refused with 401, if any. A key on disk is
/// presence, not liveness: the site can revoke it (the account page, a
/// device signing out) while the file stays. Every caller that hears a 401
/// records it here, and the auth pre-flight reads it, so the models page and
/// the fallback chain say "sign in" the minute the site does — not after a
/// failed turn (2026-09-09: the page said signed in for two hours on a dead
/// key). Cleared when a fetch succeeds or a new key is saved.
static TOKEN_REJECTED: Mutex<Option<String>> = Mutex::new(None);

/// linggen.dev answered 401 to [token].
pub fn note_token_rejected(token: &str) {
    let mut g = TOKEN_REJECTED.lock_ok();
    if g.as_deref() != Some(token) {
        tracing::warn!("linggen.dev refused the account key; sign in again to replace it");
        *g = Some(token.to_string());
    }
}

/// linggen.dev accepted [token]: any earlier refusal was of a key since replaced.
pub fn note_token_accepted(token: &str) {
    let mut g = TOKEN_REJECTED.lock_ok();
    if g.as_deref() == Some(token) {
        *g = None;
    }
}

/// Whether the key on disk is one the site has refused since it was saved.
pub fn token_rejected(token: &str) -> bool {
    TOKEN_REJECTED.lock_ok().as_deref() == Some(token)
}

async fn fetch_entitlement(token: &str) -> Result<serde_json::Value> {
    let resp = http()
        .get(format!("{}/api/entitlement", site_url()))
        .bearer_auth(token)
        // Asks the site for its proof of a paid checkout, taken out at once
        // (`purchase::heard`) and never cached.
        .header("X-Linggen-Purchase", "stripe")
        .send()
        .await
        .context("connect to linggen.dev")?;
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        note_token_rejected(token);
    }
    if !resp.status().is_success() {
        bail!("entitlement failed: {}", resp.status());
    }
    note_token_accepted(token);
    Ok(resp.json().await?)
}

/// `{ apps, trial }` from linggen.dev, with a 60s memory cache. On fetch
/// failure the last known state is served (memory, then the disk snapshot),
/// flagged offline — consumers bound the grace via `current_period_end` /
/// `expires_at`. None = offline with nothing cached.
pub async fn entitlement_cached(token: &str) -> Option<(serde_json::Value, bool)> {
    let account = account_key(token);
    if let Some((value, true)) = entitlement_in_memory(&account) {
        return Some((value, false));
    }
    let who = data::this_mac();
    match fetch_entitlement(token).await {
        Ok(mut v) => {
            // The read is this account's only while this Mac still stands as it.
            let same = data::this_mac() == who && resolve_token().is_some_and(|(t, _)| t == token);
            purchase::heard(same.then_some(&who), &mut v, unix_secs());
            if same {
                let now = unix_secs();
                standing::heard(&who, &v, subscribed(&v, now), cloud_verdict_of(&v, now));
            }
            keep_entitlement(&account, &v);
            write_snapshot(&entitlement_snapshot_path(), &account, &v);
            Some((v, false))
        }
        Err(e) => {
            tracing::warn!("entitlement fetch failed, serving last known state: {e:#}");
            if let Some((value, _)) = entitlement_in_memory(&account) {
                return Some((value, true));
            }
            snapshot_of(&entitlement_snapshot_path(), &account).map(|v| (v, true))
        }
    }
}

/// Whether Linggen Cloud may be used now, and when it may not, which allowance
/// is the reason. The one answer to that question on this machine: the cloud
/// voice, the live lesson, hearing and pictures all ask it (`cloud_verdict_known`), none
/// reads the entitlement itself (`account::tests::one_place_decides_may_use_cloud`
/// holds that). Chat is not asked here: the site's proxy answers a chat turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudVerdict {
    /// The account may spend on Linggen Cloud.
    Usable,
    /// The site says the free trial is used up.
    TrialUsed,
    /// The site says a plan's allowance is used up. It does not say whether
    /// the day's or the month's, so neither is claimed.
    AllowanceUsed,
    /// Nothing to spend on, or nothing known: signed out, a refused key, no
    /// plan and no trial, or no entitlement read yet.
    NoPlan,
}

/// The verdict on an entitlement payload: `cloud.may_spend` when the site
/// sends `cloud` (its `purse` names the reason when it is false), else today's
/// rule — the developer, or an entitling subscription. A `cloud` without a
/// `may_spend` reads as absent. A trial's remaining lessons are not read here:
/// the site refuses the lesson itself, so there is no second decider.
fn cloud_verdict_of(ent: &serde_json::Value, now: i64) -> CloudVerdict {
    let sent = ent
        .get("cloud")
        .and_then(|c| c.get("may_spend").and_then(|m| m.as_bool()).map(|m| (c, m)));
    let Some((cloud, may_spend)) = sent else {
        return if entitles_linggen(ent, now) {
            CloudVerdict::Usable
        } else {
            CloudVerdict::NoPlan
        };
    };
    if may_spend || reset_has_passed(cloud, now) {
        return CloudVerdict::Usable;
    }
    match cloud.get("purse").and_then(|p| p.as_str()) {
        Some("trial") => CloudVerdict::TrialUsed,
        Some("plan") => CloudVerdict::AllowanceUsed,
        _ => CloudVerdict::NoPlan,
    }
}

/// Whether the time the site gave for a spent allowance to come back
/// (`cloud.resets_at`, an ISO time) is behind us. This verdict is read from a
/// kept answer of any age; once the reset has passed, "spent" is no longer
/// known, so the use goes to the site, which decides. No time given (a trial
/// has none) is not a reset.
fn reset_has_passed(cloud: &serde_json::Value, now: i64) -> bool {
    cloud
        .get("resets_at")
        .and_then(|at| at.as_str())
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .is_some_and(|at| at.timestamp() <= now)
}

/// The signed-in account's entitlement as this machine last learned it (memory,
/// then the disk snapshot, any age), with NO network call; `None` for no key, a
/// key the site has refused, or nothing kept.
fn entitlement_known() -> Option<serde_json::Value> {
    let (token, _) = resolve_token()?;
    if token_rejected(&token) {
        return None;
    }
    let account = account_key(&token);
    entitlement_in_memory(&account)
        .map(|(value, _)| value)
        .or_else(|| snapshot_of(&entitlement_snapshot_path(), &account))
}

/// [`cloud_verdict_of`] for the signed-in account, read from the cached entitlement
/// with NO network call. Cloud voice asks it on paths that must start nothing
/// (a status read, a readiness check, GenerateImage's offer); the entitlement is
/// kept fresh by the account page, `/api/uses`, the live routes and the relay
/// at each sign-in and boot (`learn_entitlement`).
pub fn cloud_verdict_known() -> CloudVerdict {
    entitlement_known().map_or(CloudVerdict::NoPlan, |ent| {
        cloud_verdict_of(&ent, unix_secs())
    })
}

/// When the allowance that is spent comes back (ISO time), as the site last said
/// (`cloud.resets_at`); `None` when it said nothing. A fact for a refusal to carry.
pub fn cloud_resets_at() -> Option<String> {
    let ent = entitlement_known()?;
    let at = ent.get("cloud")?.get("resets_at")?.as_str()?;
    (!at.is_empty()).then(|| at.to_string())
}

/// Today's rule, for a site that sends no `cloud`: the developer account (the
/// site says so on the payload) or any entitling subscription. Read only by
/// [`cloud_verdict_of`].
fn entitles_linggen(ent: &serde_json::Value, now: i64) -> bool {
    ent.get("developer")
        .and_then(|d| d.as_bool())
        .unwrap_or(false)
        || app_entitled(ent, "linggen", now)
}

/// Whether the site says the account subscribes: its plan (`plan.entitled`),
/// or for a site that sends none, any entitling subscription. The developer
/// account always does.
fn subscribed(ent: &serde_json::Value, now: i64) -> bool {
    match ent.get("plan") {
        Some(_) if ent["developer"] == true => true,
        Some(plan) => plan["entitled"] == true,
        None => entitles_linggen(ent, now),
    }
}

/// The one line `ling account status` gives for Linggen Cloud's allowance when the
/// site sends `cloud`: whose allowance, and how much of it is used, as a
/// percentage. A line for every `cloud` it can read, so no token count is ever
/// printed beside it; `None` only without `cloud` (the older lines are printed).
/// Read here with the rest of `cloud`, so the CLI decides nothing.
pub fn cloud_status_line(ent: &serde_json::Value) -> Option<String> {
    let cloud = ent
        .get("cloud")
        .filter(|c| c.get("may_spend").is_some_and(|m| m.is_boolean()))?;
    let used = cloud
        .get("percent")
        .and_then(|p| p.as_f64())
        .map(|p| format!("{}% used", p.round().clamp(0.0, 100.0)));
    let spent = cloud.get("may_spend").and_then(|m| m.as_bool()) == Some(false);
    let state = match (used, spent) {
        (Some(used), _) => used,
        (None, true) => "used up".to_string(),
        (None, false) => "available".to_string(),
    };
    Some(match cloud.get("purse").and_then(|p| p.as_str()) {
        Some("developer") => "  Linggen Cloud: developer account, not metered".to_string(),
        Some(purse @ ("plan" | "trial")) => format!("  Linggen Cloud: {purse} — {state}"),
        Some("none") => "  Linggen Cloud: no plan or trial".to_string(),
        _ => format!("  Linggen Cloud: {state}"),
    })
}

fn unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Make sure the entitlement has been asked for, so [`cloud_verdict_known`] has
/// something to read: one cached fetch (60 s memory cache, offline snapshot),
/// given two seconds — a page waiting on a voice must not wait on a dead network.
pub async fn learn_entitlement() {
    if let Some((token, _)) = resolve_token() {
        let _ = tokio::time::timeout(Duration::from_secs(2), entitlement_cached(&token)).await;
    }
}

/// linggen.dev just refused a use on the allowance: what is kept in memory is
/// out of date, so the entitlement is asked for again now.
pub async fn relearn_entitlement() {
    invalidate_entitlement_cache();
    learn_entitlement().await;
}

/// Whether the entitlement payload entitles `app` right now. Mirrors the
/// site's rowEntitles (active/trialing, else paid-through period end); the
/// site already expands `suite` into per-app keys. Any entitling app covers
/// the bare-engine 'linggen' bucket.
pub fn app_entitled(ent: &serde_json::Value, app: &str, now: i64) -> bool {
    let Some(apps) = ent.get("apps").and_then(|v| v.as_object()) else {
        return false;
    };
    let row_ok = |row: &serde_json::Value| {
        let status = row.get("status").and_then(|s| s.as_str()).unwrap_or("");
        if status == "active" || status == "trialing" {
            return true;
        }
        row.get("current_period_end")
            .and_then(|v| v.as_i64())
            .map(|end| end > now)
            .unwrap_or(false)
    };
    if app == "linggen" {
        return apps.values().any(row_ok);
    }
    apps.get(app).map(row_ok).unwrap_or(false)
}

/// POST {site}/api/checkout — returns the Stripe Checkout URL to open.
pub async fn create_checkout(token: &str, app: &str) -> Result<String> {
    let resp = http()
        .post(format!("{}/api/checkout", site_url()))
        .bearer_auth(token)
        .json(&serde_json::json!({ "app": app }))
        .send()
        .await
        .context("connect to linggen.dev")?;
    let status = resp.status();
    let body: serde_json::Value = resp.json().await.unwrap_or_default();
    if !status.is_success() {
        let msg = body
            .get("error")
            .and_then(|e| e.as_str())
            .unwrap_or("checkout failed");
        bail!("{msg} ({status})");
    }
    body.get("url")
        .and_then(|u| u.as_str())
        .map(String::from)
        .ok_or_else(|| anyhow!("checkout response missing url"))
}

#[cfg(test)]
mod account_cache_tests {
    use super::*;

    /// An entitlement kept for one account is never read for another — in
    /// memory or from the offline snapshot.
    #[test]
    fn a_cached_entitlement_is_read_only_for_its_account() {
        let _guard = cloud::TEST_LOCK.lock_ok();
        let (a, b) = (account_key("usr_cache_a"), account_key("usr_cache_b"));
        assert_ne!(a, b);
        let value = serde_json::json!({"apps": {"cfo": {"status": "active"}}});
        keep_entitlement(&a, &value);
        assert_eq!(entitlement_in_memory(&a), Some((value.clone(), true)));
        assert_eq!(
            entitlement_in_memory(&b),
            None,
            "another account's entitlement was served"
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("account-entitlement.json");
        write_snapshot(&path, &a, &value);
        assert_eq!(snapshot_of(&path, &a), Some(value));
        assert_eq!(
            snapshot_of(&path, &b),
            None,
            "another account's snapshot was served"
        );
        invalidate_entitlement_cache();
    }
}

#[cfg(test)]
mod migrate_tests {
    use super::*;

    fn old_file(dir: &std::path::Path) -> std::path::PathBuf {
        let path = dir.join("remote.toml");
        std::fs::write(&path, "api_token = \"usr_old\"\n").unwrap();
        path
    }

    /// The old file goes only once the token it holds is written and read
    /// back; a save that failed, or one that does not read back, keeps it.
    #[test]
    fn the_old_file_stays_until_its_token_is_kept() {
        let dir = tempfile::tempdir().unwrap();

        let path = old_file(dir.path());
        migrate_from(&path, || None, |_| Err(anyhow!("disk full")));
        assert!(path.exists(), "a failed save keeps the old file");

        migrate_from(&path, || None, |_| Ok(()));
        assert!(
            path.exists(),
            "a save that does not read back keeps the old file"
        );

        let kept = Mutex::new(None::<AccountConfig>);
        migrate_from(
            &path,
            || kept.lock_ok().clone(),
            |a| {
                *kept.lock_ok() = Some(a.clone());
                Ok(())
            },
        );
        assert!(!path.exists(), "kept and read back: the old file goes");
        assert_eq!(kept.lock_ok().as_ref().unwrap().api_token, "usr_old");
    }
}

#[cfg(test)]
mod token_verdict_tests {
    use super::*;

    /// The site's verdict is remembered per key, so a refused key reads as
    /// dead until a fetch accepts it or a new key is saved.
    #[test]
    fn a_refused_key_is_dead_until_accepted_or_replaced() {
        let _guard = TEST_LOCK.lock_ok();
        *TOKEN_REJECTED.lock_ok() = None;
        assert!(!token_rejected("usr_a"));
        note_token_rejected("usr_a");
        assert!(token_rejected("usr_a"));
        assert!(
            !token_rejected("usr_b"),
            "another key is not judged by this one's refusal"
        );
        note_token_accepted("usr_b");
        assert!(
            token_rejected("usr_a"),
            "accepting a different key clears nothing"
        );
        note_token_accepted("usr_a");
        assert!(!token_rejected("usr_a"));
        note_token_rejected("usr_a");
        *TOKEN_REJECTED.lock_ok() = None; // what save_account does
        assert!(!token_rejected("usr_a"));
    }

    static TEST_LOCK: Mutex<()> = Mutex::new(());
}

#[cfg(test)]
mod voice_entitlement_tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_800_000_000;

    /// A site that sends no `cloud` (today's): voice is for the developer and
    /// for any entitling subscription; a trial, or nothing, is not.
    #[test]
    fn without_cloud_voice_is_for_the_developer_and_subscribers_only() {
        let active = json!({"developer": false, "apps": {"suite": {"status": "active", "current_period_end": null}}});
        let lapsed_paid_through =
            json!({"apps": {"suite": {"status": "canceled", "current_period_end": NOW + 100}}});
        let lapsed =
            json!({"apps": {"suite": {"status": "canceled", "current_period_end": NOW - 100}}});
        let trial = json!({"apps": {}, "trial": {"linggen": {"active": true}}});
        let developer = json!({"developer": true, "apps": {}});
        let usable = |ent: &serde_json::Value| cloud_verdict_of(ent, NOW) == CloudVerdict::Usable;
        assert!(usable(&active));
        assert!(usable(&lapsed_paid_through), "paid through its period");
        assert!(usable(&developer));
        assert!(!usable(&lapsed));
        assert!(
            !usable(&trial),
            "today's site: a trial does not cover voice"
        );
        assert!(!usable(&json!({})));
        assert_eq!(cloud_verdict_of(&trial, NOW), CloudVerdict::NoPlan);
    }

    /// With `cloud`, `may_spend` decides, whatever the old fields say; when it is
    /// false the purse names which allowance is spent.
    #[test]
    fn with_cloud_may_spend_decides_for_each_purse() {
        let sent = |purse: &str, may_spend: bool| {
            json!({
                "apps": {}, "cloud": {"purse": purse, "may_spend": may_spend, "percent": 40, "resets_at": null, "trial_lessons_left": null}
            })
        };
        for purse in ["developer", "plan", "trial", "none"] {
            assert_eq!(
                cloud_verdict_of(&sent(purse, true), NOW),
                CloudVerdict::Usable,
                "{purse}"
            );
        }
        assert_eq!(
            cloud_verdict_of(&sent("trial", false), NOW),
            CloudVerdict::TrialUsed
        );
        assert_eq!(
            cloud_verdict_of(&sent("plan", false), NOW),
            CloudVerdict::AllowanceUsed
        );
        assert_eq!(
            cloud_verdict_of(&sent("none", false), NOW),
            CloudVerdict::NoPlan
        );
        assert_eq!(
            cloud_verdict_of(&sent("developer", false), NOW),
            CloudVerdict::NoPlan
        );
        assert_eq!(
            cloud_verdict_of(&sent("somethingnew", false), NOW),
            CloudVerdict::NoPlan
        );
        // A trial account the site lets spend gets voice, which today's rule would refuse.
        let trial = json!({"apps": {}, "trial": {"linggen": {"active": true}}, "cloud": {"purse": "trial", "may_spend": true}});
        assert_eq!(cloud_verdict_of(&trial, NOW), CloudVerdict::Usable);
        // A subscriber the site says may not spend is not given it on the old fields' say-so.
        let subscriber = json!({"apps": {"suite": {"status": "active"}}, "cloud": {"purse": "plan", "may_spend": false}});
        assert_eq!(
            cloud_verdict_of(&subscriber, NOW),
            CloudVerdict::AllowanceUsed
        );
        // The trial's one lesson used does not turn the verdict: the site refuses that lesson itself.
        let lesson_used =
            json!({"cloud": {"purse": "trial", "may_spend": true, "trial_lessons_left": 0}});
        assert_eq!(cloud_verdict_of(&lesson_used, NOW), CloudVerdict::Usable);
    }

    /// A kept "spent" answer stops holding once its reset time has passed: the
    /// site is asked again. Before the reset, or with no time (a trial), it holds.
    #[test]
    fn a_spent_allowance_is_not_known_spent_after_its_reset() {
        let iso = |secs: i64| {
            chrono::DateTime::from_timestamp(secs, 0)
                .expect("a valid time")
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        };
        let spent = |purse: &str, resets_at: serde_json::Value| json!({"cloud": {"purse": purse, "may_spend": false, "resets_at": resets_at}});
        assert_eq!(
            cloud_verdict_of(&spent("plan", json!(iso(NOW + 60))), NOW),
            CloudVerdict::AllowanceUsed
        );
        assert_eq!(
            cloud_verdict_of(&spent("plan", json!(iso(NOW - 60))), NOW),
            CloudVerdict::Usable
        );
        assert_eq!(
            cloud_verdict_of(&spent("trial", json!(null)), NOW),
            CloudVerdict::TrialUsed
        );
        assert_eq!(
            cloud_verdict_of(&spent("plan", json!("not a time")), NOW),
            CloudVerdict::AllowanceUsed
        );
    }

    /// A `cloud` that cannot be read is no `cloud`: today's rule decides.
    #[test]
    fn a_cloud_without_a_may_spend_reads_as_absent() {
        let subscriber = |cloud: serde_json::Value| json!({"apps": {"suite": {"status": "active"}}, "cloud": cloud});
        for cloud in [
            json!(null),
            json!("x"),
            json!({}),
            json!({"purse": "plan"}),
            json!({"may_spend": "yes"}),
        ] {
            assert_eq!(
                cloud_verdict_of(&subscriber(cloud.clone()), NOW),
                CloudVerdict::Usable,
                "{cloud}"
            );
            assert_eq!(
                cloud_verdict_of(&json!({"cloud": cloud.clone()}), NOW),
                CloudVerdict::NoPlan,
                "{cloud}"
            );
        }
    }

    /// `ling account status` states usage as a percentage, for a plan and a trial alike — never a token count.
    #[test]
    fn the_status_line_is_a_percentage_for_a_plan_and_a_trial_alike() {
        let line = |cloud: serde_json::Value| cloud_status_line(&json!({ "cloud": cloud }));
        assert_eq!(
            line(json!({"purse": "plan", "may_spend": true, "percent": 23.4})).as_deref(),
            Some("  Linggen Cloud: plan — 23% used")
        );
        assert_eq!(
            line(json!({"purse": "trial", "may_spend": true, "percent": 40})).as_deref(),
            Some("  Linggen Cloud: trial — 40% used")
        );
        assert_eq!(
            line(json!({"purse": "trial", "may_spend": false, "percent": null})).as_deref(),
            Some("  Linggen Cloud: trial — used up")
        );
        assert_eq!(
            line(json!({"purse": "plan", "may_spend": true, "percent": null})).as_deref(),
            Some("  Linggen Cloud: plan — available")
        );
        assert_eq!(
            line(json!({"purse": "developer", "may_spend": true})).as_deref(),
            Some("  Linggen Cloud: developer account, not metered")
        );
        // Every readable `cloud` has a line, so the token count of the older lines is never printed beside it.
        assert_eq!(
            line(json!({"purse": "none", "may_spend": false})).as_deref(),
            Some("  Linggen Cloud: no plan or trial")
        );
        assert_eq!(
            line(json!({"purse": "somethingnew", "may_spend": false, "percent": 100})).as_deref(),
            Some("  Linggen Cloud: 100% used")
        );
        // No `cloud`, or one without a readable `may_spend`: the older lines print, as before.
        assert_eq!(
            cloud_status_line(
                &json!({"apps": {}, "trial": {"linggen": {"tokens": 5, "budget": 10}}})
            ),
            None
        );
        assert_eq!(
            cloud_status_line(&json!({"cloud": {"purse": "trial"}})),
            None
        );
        assert_eq!(cloud_status_line(&json!({"cloud": null})), None);
    }
}
