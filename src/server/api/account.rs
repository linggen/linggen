//! /api/account endpoints — billing sign-in + entitlement for the gate UIs
//! (app shells, web UI, CLI). The daemon owns the token; callers never see
//! it. See linggensite/doc/entitlement-spec.md.

use crate::account::{self, arrival};
use crate::language::in_chinese;
use crate::server::ServerState;
use crate::util::LockExt;
use axum::{
    extract::{Form, Json, Query, State},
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
    let entitled = developer || account::app_entitled(ent, app, crate::util::now_ts_secs() as i64);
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
    match accept_callback(params).await {
        Err(page) => page,
        Ok(arrival::Arrival::In(_)) => signed_in(&state).await,
        Ok(arrival::Arrival::Asks(switch)) => ask_to_switch(switch),
    }
}

/// What every finished sign-in does, asked about or not.
async fn signed_in(state: &Arc<ServerState>) -> Html<String> {
    super::config::adopt_default_after_sign_in(state, crate::config::SignIn::LinggenAccount).await;
    // Signed in ⇒ this machine is reachable. Registering here is what makes
    // "signed in on the web UI" and "online on the dashboard" the same fact;
    // the relay supervisor picks up the new credential within 30s.
    if let Err(e) = account::register_instance().await {
        tracing::warn!("Signed in, but machine registration failed: {e}");
    }
    crate::server::ling_events::signed_in(state);
    page(match in_chinese() {
        true => "<h2>已登录</h2><p>可以关掉这个页面，回到 Linggen。</p><script>window.close()</script>",
        false => "<h2>Signed in!</h2><p>You can close this tab and return to the app.</p><script>window.close()</script>",
    })
}

/// Another account than this computer used before, waiting for the person's
/// word on the page the callback showed (`arrival`). One at a time; `id` is
/// that page's own, so an older page answers nothing.
struct PendingSwitch {
    id: String,
    switch: arrival::Switch,
}

static PENDING_SWITCH: Mutex<Option<PendingSwitch>> = Mutex::new(None);

/// The question, as a page with its two answers. A plain form: it needs no
/// script, and only a page of this engine's own may post it.
fn ask_to_switch(switch: arrival::Switch) -> Html<String> {
    let id = uuid::Uuid::new_v4().to_string();
    let question = html_text(&switch.question());
    let (yes, no) = match in_chinese() {
        true => ("换成这个账号", "不换，保持原样"),
        false => ("Switch", "Keep it as it is"),
    };
    let page = page(&format!(
        "<h2>{question}</h2><form method=\"post\" action=\"/api/account/switch\">\
         <input type=\"hidden\" name=\"id\" value=\"{id}\">\
         <button name=\"answer\" value=\"no\">{no}</button> \
         <button name=\"answer\" value=\"yes\">{yes}</button></form>"
    ));
    let older = PENDING_SWITCH
        .lock_ok()
        .replace(PendingSwitch { id, switch });
    if let Some(older) = older {
        tokio::spawn(older.switch.refuse());
    }
    page
}

#[derive(serde::Deserialize)]
pub(crate) struct SwitchAnswer {
    id: String,
    answer: String,
}

/// POST /api/account/switch {id, answer} — the person's word on
/// [`ask_to_switch`]'s page: `yes` signs in the new account, anything else
/// leaves the old one as it was.
pub(crate) async fn post_account_switch(
    State(state): State<Arc<ServerState>>,
    Form(said): Form<SwitchAnswer>,
) -> Html<String> {
    let pending = PENDING_SWITCH.lock_ok().take_if(|p| p.id == said.id);
    let Some(PendingSwitch { switch, .. }) = pending else {
        return fail_page(match in_chinese() {
            true => "这个问题已经过去了，请重新登录。",
            false => "This question has passed. Please sign in again.",
        });
    };
    if said.answer != "yes" {
        switch.refuse().await;
        return page(match in_chinese() {
            true => "<h2>没有换</h2><p>账号和数据都和之前一样。可以关掉这个页面了。</p>",
            false => "<h2>Nothing changed</h2><p>The account and its data are as they were. You can close this tab.</p>",
        });
    }
    match switch.agree().await {
        Ok(_) => signed_in(&state).await,
        Err(e) => fail_page(&html_text(&format!("Could not save account: {e}"))),
    }
}

fn page(body: &str) -> Html<String> {
    Html(format!(
        "<html><head><meta charset=\"utf-8\"><style>body{{font:16px/1.5 system-ui;max-width:30em;margin:20vh auto;padding:0 1em;text-align:center}}\
         button{{font:inherit;padding:.5em 1.2em;margin:.3em}}</style></head><body>{body}</body></html>"
    ))
}

/// `text` as words on a page, never as markup: a name is the person's own.
fn html_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Verify the single-use CSRF state, then hand the token to
/// [`arrival::arrive`]. The page to show when it did not work.
async fn accept_callback(
    params: HashMap<String, String>,
) -> Result<arrival::Arrival, Html<String>> {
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
    arrival::arrive(token)
        .await
        .map_err(|e| fail_page(&html_text(&e.to_string())))
}

fn fail_page(reason: &str) -> Html<String> {
    let title = if in_chinese() {
        "登录没有成功"
    } else {
        "Sign-in failed"
    };
    page(&format!("<h2>{title}</h2><p>{reason}</p>"))
}

/// POST /api/account/logout — remove account.toml (billing sign-out).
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
        // The only things that ask whether Cloud may be used: the voice wire, the picture wire, the live lesson's source, which model Ling's event line runs on, and whether her greeting has a model to run on.
        assert_eq!(
            uses_of("cloud_verdict_known("),
            vec![
                "crates/linggen-engine/src/account/cloud_picture.rs".to_string(),
                "crates/linggen-engine/src/account/cloud_voice.rs".to_string(),
                RULE.to_string(),
                "crates/linggen-engine/src/live.rs".to_string(),
                "src/server/chat/light.rs".to_string(),
                "src/server/welcome.rs".to_string(),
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
