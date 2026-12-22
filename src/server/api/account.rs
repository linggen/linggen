//! /api/account endpoints — billing sign-in + entitlement for the gate UIs
//! (app shells, web UI, CLI). The daemon owns the token; callers never see
//! it. See linggensite/doc/entitlement-spec.md.

use crate::account;
use crate::server::ServerState;
use crate::util::LockExt;
use axum::{
    extract::{Json, Query, State},
    http::StatusCode,
    response::{Html, IntoResponse},
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct PendingLogin {
    csrf: String,
    created: Instant,
}

/// One sign-in attempt at a time; the CSRF state is single-use.
static PENDING_LOGIN: Mutex<Option<PendingLogin>> = Mutex::new(None);
const LOGIN_WINDOW: Duration = Duration::from_secs(300);

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// GET /api/account?app=<app> — signed-in state, entitlement + trial maps,
/// and (with `app`) a resolved gate verdict so callers stay dumb.
pub(crate) async fn get_account(
    Query(params): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let Some((token, source)) = account::resolve_token() else {
        return Json(serde_json::json!({ "signed_in": false }));
    };
    let acc = account::load_account();
    let (entitlement, offline) = match account::entitlement_cached(&token).await {
        Some((v, off)) => (Some(v), off),
        None => (None, true),
    };
    let mut body = serde_json::json!({
        "signed_in": true,
        "source": source,
        "user_name": acc.as_ref().and_then(|a| a.user_name.clone())
            .or_else(account::resolved_user_name),
        "avatar_url": acc.as_ref().and_then(|a| a.avatar_url.clone()),
        "offline": offline,
        "entitlement": entitlement,
    });
    if let Some(app) = params.get("app") {
        body["gate"] = gate_for(&body["entitlement"], app);
    }
    Json(body)
}

/// Gate verdict for one app: `allowed = entitled || trial.active`. This is the
/// per-app gate the pages read, not "may this account use Linggen Cloud now":
/// that is `account::cloud_verdict_known` alone (lock:
/// `one_place_decides_whether_linggen_cloud_may_be_used`, below).
fn gate_for(ent: &serde_json::Value, app: &str) -> serde_json::Value {
    if ent.is_null() {
        return serde_json::json!({ "app": app, "entitled": false, "trial": null, "allowed": false });
    }
    // The developer account (linggensite: users.tier = admin) is entitled
    // everywhere and metered nowhere; the site says so on the payload.
    let developer = ent
        .get("developer")
        .and_then(|d| d.as_bool())
        .unwrap_or(false);
    let entitled = developer || account::app_entitled(ent, app, unix_now());
    let trial = ent
        .get("trial")
        .and_then(|t| t.get(app))
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let trial_active = trial
        .get("active")
        .and_then(|a| a.as_bool())
        .unwrap_or(false);
    serde_json::json!({
        "app": app,
        "entitled": entitled,
        "developer": developer,
        "trial": trial,
        "allowed": entitled || trial_active,
    })
}

/// POST /api/account/login — open the system browser to linggen.dev sign-in;
/// the token returns to GET /api/account/callback on this daemon. Callers
/// poll GET /api/account until signed_in flips.
pub(crate) async fn post_account_login(State(state): State<Arc<ServerState>>) -> impl IntoResponse {
    let csrf = uuid::Uuid::new_v4().to_string();
    *PENDING_LOGIN.lock_ok() = Some(PendingLogin {
        csrf: csrf.clone(),
        created: Instant::now(),
    });
    let callback = format!("http://127.0.0.1:{}/api/account/callback", state.port);
    // Named so the account page shows this Mac as one device and can sign it
    // out on its own — one token per device (2026-09-09).
    let url = format!(
        "{}/auth/link?callback={}&state={}&device={}",
        account::site_url(),
        urlencoding::encode(&callback),
        urlencoding::encode(&csrf),
        urlencoding::encode(&account::instance_name()),
    );
    // `LINGGEN_NO_BROWSER`: a run with no one at its screen (the system tests).
    let opened = std::env::var_os("LINGGEN_NO_BROWSER").is_none() && open::that(&url).is_ok();
    Json(serde_json::json!({ "ok": true, "opened": opened, "url": url }))
}

/// GET /api/account/callback — browser redirect target: a verified return
/// is the Linggen sign-in. The default model follows it when it could not
/// run (`adopt_default_after_sign_in`).
pub(crate) async fn get_account_callback(
    State(state): State<Arc<ServerState>>,
    Query(params): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    if let Err(page) = accept_callback(params).await {
        return page;
    }
    super::config::adopt_default_after_sign_in(&state, crate::config::SignIn::LinggenAccount).await;
    // Signed in ⇒ this machine is reachable. Registering here is what makes
    // "signed in on the web UI" and "online on the dashboard" the same fact;
    // the relay supervisor picks up the new credential within 30s.
    if let Err(e) = account::register_instance().await {
        tracing::warn!("Signed in, but machine registration failed: {e}");
    }
    crate::server::ling_events::signed_in(&state);
    Html(
        "<html><body><h2>Signed in!</h2><p>You can close this tab and return to the app.</p>\
         <script>window.close()</script></body></html>"
            .to_string(),
    )
}

/// Verify the single-use CSRF state, then store the token in
/// ~/.linggen/account.toml. The page to show when it did not work.
async fn accept_callback(params: HashMap<String, String>) -> Result<(), Html<String>> {
    // Only the matching state spends the pending sign-in: a call with
    // another one changes nothing.
    let state_ok = {
        let mut guard = PENDING_LOGIN.lock_ok();
        let matches = guard.as_ref().is_some_and(|p| {
            p.created.elapsed() < LOGIN_WINDOW
                && params.get("state").map(|s| s.as_str()) == Some(p.csrf.as_str())
        });
        if matches {
            guard.take();
        }
        matches
    };
    if !state_ok {
        return Err(fail_page(
            "Security check failed (state mismatch or expired). Please try again.",
        ));
    }
    let token = match params.get("token") {
        Some(t) if t.starts_with("usr_") => t.clone(),
        _ => return Err(fail_page("No valid token received.")),
    };
    // Best-effort profile fetch; sign-in succeeds even if it fails.
    let me = account::fetch_me(&token).await.unwrap_or_default();
    account::save_account(&account::config_from_me(token, &me))
        .map_err(|e| fail_page(&format!("Could not save account: {e}")))
}

fn fail_page(reason: &str) -> Html<String> {
    Html(format!(
        "<html><body><h2>Sign-in failed</h2><p>{reason}</p></body></html>"
    ))
}

/// POST /api/account/logout — remove account.toml (billing sign-out). Any
/// remote.toml link is transport-only and left untouched; it no longer keeps
/// the daemon signed in for billing.
pub(crate) async fn post_account_logout() -> impl IntoResponse {
    // This Mac's own key is revoked on linggen.dev first (best-effort: offline,
    // the key dies unused), so a sign-out here never reaches another device.
    account::revoke_own_token().await;
    let removed = account::delete_account().unwrap_or(false);
    if removed {
        crate::server::ling_events::signed_out();
    }
    Json(serde_json::json!({ "ok": true, "removed": removed }))
}

#[derive(serde::Deserialize)]
pub(crate) struct CheckoutReq {
    app: String,
}

/// POST /api/account/checkout {app} — returns the Stripe Checkout URL for
/// the caller to open in the system browser.
pub(crate) async fn post_account_checkout(Json(req): Json<CheckoutReq>) -> impl IntoResponse {
    let Some((token, _)) = account::resolve_token() else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "Not signed in" })),
        )
            .into_response();
    };
    match account::create_checkout(&token, &req.app).await {
        Ok(url) => Json(serde_json::json!({ "url": url })).into_response(),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod callback_tests {
    use super::*;

    /// The sign-in's return is reachable from another site, so a call with
    /// another state must leave the pending sign-in as it was.
    #[tokio::test]
    async fn a_wrong_state_leaves_the_pending_sign_in() {
        *PENDING_LOGIN.lock_ok() = Some(PendingLogin {
            csrf: "the-real-state".into(),
            created: Instant::now(),
        });
        let params = HashMap::from([("state".to_string(), "another".to_string())]);
        let _ = accept_callback(params).await;
        let kept = PENDING_LOGIN.lock_ok().take().map(|p| p.csrf);
        assert_eq!(kept.as_deref(), Some("the-real-state"));
    }
}

#[cfg(test)]
mod one_place_tests {
    use crate::server::lock_scan::production_code;

    /// Whether `line` holds `needle` as a whole name (not the tail of a longer one).
    fn holds(line: &str, needle: &str) -> bool {
        line.match_indices(needle).any(|(at, _)| {
            !line[..at]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
    }

    /// The files whose production code, comments left out, holds `needle` as a whole name.
    fn uses_of(needle: &str) -> Vec<String> {
        let mut files: Vec<String> = production_code(&["src", "crates/linggen-engine/src"])
            .into_iter()
            .filter(|(_, code)| {
                code.lines()
                    .any(|l| !l.trim_start().starts_with("//") && holds(l, needle))
            })
            .map(|(rel, _)| rel)
            .collect();
        files.sort();
        files
    }

    /// Lock: "may this account use Linggen Cloud now" is decided in
    /// `account/mod.rs` (`cloud_verdict_of`) and read through `cloud_verdict_known`
    /// alone. Another file that reads the site's `may_spend`, the old
    /// subscription rule, or asks the verdict from a new place, fails here until
    /// the new place is looked at: a second decider is how a trial account was
    /// once refused voice on a Mac that the site would have let spend.
    #[test]
    fn one_place_decides_whether_linggen_cloud_may_be_used() {
        const RULE: &str = "crates/linggen-engine/src/account/mod.rs";
        let only_the_rule = vec![RULE.to_string()];
        assert_eq!(
            uses_of("may_spend"),
            only_the_rule,
            "the site's `cloud.may_spend` is read in one place"
        );
        assert_eq!(
            uses_of("cloud_verdict_of("),
            only_the_rule,
            "the verdict's rule is one function"
        );
        assert_eq!(
            uses_of("entitles_linggen("),
            only_the_rule,
            "today's subscription rule is read by the verdict alone"
        );
        // The per-app gate (`gate_for`) asks a different question: does this app have a subscription.
        assert_eq!(
            uses_of("app_entitled("),
            vec![RULE.to_string(), "src/server/api/account.rs".to_string()],
            "a new reader of the subscription rule: is it asking whether Cloud may be used? Then it asks `cloud_verdict_known`"
        );
        // The only things that ask whether Cloud may be used: the voice wire, the picture wire, the live lesson's source, and which model Ling's event line runs on.
        assert_eq!(
            uses_of("cloud_verdict_known("),
            vec![
                "crates/linggen-engine/src/account/cloud_picture.rs".to_string(),
                "crates/linggen-engine/src/account/cloud_voice.rs".to_string(),
                RULE.to_string(),
                "crates/linggen-engine/src/live.rs".to_string(),
                "src/server/chat/light.rs".to_string(),
            ],
            "a new asker of the verdict: add it here once it is looked at"
        );
        // The cached entitlement is read for display by the account page and the CLI, and by the rule.
        assert_eq!(
            uses_of("entitlement_cached("),
            vec![
                RULE.to_string(),
                "src/cli/account.rs".to_string(),
                "src/server/api/account.rs".to_string()
            ],
            "a new reader of the entitlement"
        );
    }
}
