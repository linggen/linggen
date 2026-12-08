//! Live voice for an app's page (`GET /api/live`, `POST /api/live/token`).
//!
//! The page opens the provider's live socket itself and must never hold the
//! provider's key; this engine holds the keys, so it mints a token for ONE
//! live session and hands the page only that (`crate::live`). The engine
//! names no app: any page may ask.
//!
//! Owner only, as hearing is (`/api/stt`): both routes are classed at chat
//! (`routes/classes.rs`) and the handlers keep them to the owner with
//! `person::owners_only` — the one rule that decides who may ask. A caller
//! that is not the owner is told the refusal every owner-only route gives
//! (403 `beyond_level`); `GET /api/live` lists `not_owner` as the reason
//! instead, so a page can say why without failing.
//!
//! Nothing here writes the key or a token anywhere: no log line, event,
//! session row or error text carries either (`crate::live::Secret`; the
//! system test `live_token` reads the engine's log for both). A refusal is a
//! fixed code.

use std::sync::Arc;
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::live::{self, Provider, Refusal};
use crate::server::ServerState;

/// The facts of a refusal, as the page reads them: its fixed word under `name`
/// (`error` on a refused token, `why` on a provider not ready), `limit` for a
/// trial's two, and when the allowance comes back (`resets_at`) for a spent one
/// where the site said so. Nothing here is a sentence.
fn refusal_fields(name: &str, why: Refusal) -> Value {
    let mut fields = json!({ name: why.code() });
    if let Some(limit) = why.limit() {
        fields["limit"] = json!(limit);
    }
    if why == Refusal::AllowanceUsed {
        if let Some(at) = crate::account::cloud_resets_at() {
            fields["resets_at"] = json!(at);
        }
    }
    fields
}

/// Why a provider is not ready for this caller, as `{why, limit?, resets_at?}`;
/// `None`: it is. `no_source` is why no one pays (`live::why_no_source`), asked
/// only when nobody does.
fn why_not_ready(
    owner: bool,
    source_found: bool,
    no_source: impl FnOnce() -> Refusal,
) -> Option<Value> {
    if !owner {
        return Some(json!({ "why": "not_owner" }));
    }
    (!source_found).then(|| refusal_fields("why", no_source()))
}

/// GET /api/live — which live providers this Mac can use now, and who pays
/// (`via`: the person's own key, or Linggen Cloud's allowance). Starts
/// nothing, calls no provider, and says nothing of any key but whether one
/// is stored.
pub(crate) async fn status_handler(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Response {
    let level = crate::server::api::pair::caller_level(&headers);
    let owner = crate::server::person::owners_only(level).is_none();
    let config = state.manager.get_config_snapshot().await;
    // Linggen Cloud's lessons need an account the site lets spend (a cached read, two seconds at most).
    if owner {
        crate::account::learn_entitlement().await;
    }
    let providers: Vec<Value> = live::offered_to_pages().into_iter()
        .map(|p| {
            let source = owner.then(|| live::find_source(p, &config.models)).flatten();
            match why_not_ready(owner, source.is_some(), live::why_no_source) {
                Some(mut why) => {
                    why["id"] = json!(p.id);
                    why["ready"] = json!(false);
                    why
                }
                // `via`: who pays (the person's own key, or Linggen Cloud's allowance).
                None => json!({"id": p.id, "ready": true, "via": source.as_ref().map(live::Source::as_str)}),
            }
        })
        .collect();
    // `talk_open`: a live talk runs on this Mac. The Mac app grants its main
    // window the microphone only then (shell media_gate.rs); the page opens
    // the talk before the microphone (shared/live-talk.js).
    let talk_open = owner && !crate::server::resident::running_talks().is_empty();
    Json(json!({ "providers": providers, "talk_open": talk_open })).into_response()
}

/// The largest request a page may send for a token: a setup is an
/// instruction of a few thousand characters and a few small settings.
const MAX_ASK_BYTES: usize = 64 * 1024;

/// What the page asked: the provider and role it named (`talk` when it names
/// none; an unknown pair is no provider) and the session setup it wants
/// carried in the token (an object in the provider's own shape; absent means
/// none). A body too large, or a setup that is not an object, is refused.
fn asked_of(body: &[u8]) -> Result<(Option<&'static Provider>, Value), Refusal> {
    if body.len() > MAX_ASK_BYTES {
        return Err(Refusal::BadSetup);
    }
    let parsed: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let role = live::Role::named(parsed.get("role").and_then(Value::as_str));
    let provider = parsed
        .get("provider")
        .and_then(Value::as_str)
        .zip(role)
        .and_then(|(id, role)| live::provider_named(id, role));
    let setup = match parsed.get("setup") {
        None | Some(Value::Null) => json!({}),
        Some(setup) if setup.is_object() => setup.clone(),
        Some(_) => return Err(Refusal::BadSetup),
    };
    Ok((provider, setup))
}

/// POST /api/live/token `{provider, role?, setup?}` — a token for one new
/// socket of a talk in `role` (`talk`, `hear`, `speak`; `talk` when none),
/// carrying the setup the page asked for (cut to what a page may ask, the
/// model and output fixed: `crate::live`).
pub(crate) async fn token_handler(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let level = crate::server::api::pair::caller_level(&headers);
    if let Some(refused) = crate::server::person::owners_only(level) {
        return refused;
    }
    let config = state.manager.get_config_snapshot().await;
    crate::account::learn_entitlement().await;
    match asked_of(&body) {
        Ok((provider, setup)) => answer(provider, &setup, &config.models, &state.live_rate).await,
        Err(why) => refuse(why, "?"),
    }
}

/// The decision once the owner is known: the provider named, its key, the
/// rate, then the one request to the provider.
async fn answer(
    asked: Option<&'static Provider>,
    setup: &Value,
    configured: &[crate::config::ModelConfig],
    rate: &live::TokenRate,
) -> Response {
    let Some(p) = asked else {
        return refuse(Refusal::UnknownProvider, "?");
    };
    let Some(source) = live::find_source(p, configured) else {
        return refuse(live::why_no_source(), p.id);
    };
    if !rate.allow(Instant::now()) {
        return refuse(Refusal::SlowDown, p.id);
    }
    match live::grant(p, &source, chrono::Utc::now(), setup).await {
        Ok(minted) => {
            tracing::info!(
                "live token made for {} ({})",
                minted.provider,
                source.as_str()
            );
            let mut res = Json(grant_body(&minted)).into_response();
            // A grant is for one page, once: nothing keeps a copy.
            res.headers_mut().insert(
                header::CACHE_CONTROL,
                "no-store".parse().expect("header value"),
            );
            res
        }
        Err(why) => refuse(why, p.id),
    }
}

/// What a page is given for a new socket: the role it is for, the model, the
/// voice a `speak` socket asks for in its task, and the address with its
/// short key. Linggen Cloud's lesson terms ride
/// along only when it names them: the page ends a lesson at its cap
/// (`max_minutes`); a count of lessons is passed on only if the site sends one
/// (an older site; the current one sends none, and no page shows it).
fn grant_body(minted: &live::Minted) -> Value {
    let mut grant = json!({
        "provider": minted.provider,
        "role": minted.role.word(),
        "model": minted.model,
        "ws_url": minted.ws_url.expose(),
        "token": minted.token.expose(),
        "expires": minted.expires,
    });
    for (name, value) in [
        ("max_minutes", minted.max_minutes),
        ("lessons_left", minted.lessons_left),
    ] {
        if let Some(n) = value {
            grant[name] = json!(n);
        }
    }
    if let Some(voice) = minted.voice {
        grant["voice"] = json!(voice);
    }
    grant
}

/// A refusal: its status and its facts (`{error: <fixed code>, limit?, resets_at?}`),
/// and one log line that names the provider and the code only.
fn refuse(why: Refusal, provider: &str) -> Response {
    tracing::info!("live token refused for {provider}: {}", why.code());
    let status = StatusCode::from_u16(why.status()).expect("a refusal's status is valid");
    (status, Json(refusal_fields("error", why))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::permission::PermissionMode;
    use crate::server::routes::classes::{class_of, CLASSES};

    #[test]
    fn readiness_names_the_first_thing_in_the_way() {
        let reason = || Refusal::NoKey;
        assert_eq!(
            why_not_ready(false, true, reason),
            Some(json!({"why": "not_owner"}))
        );
        assert_eq!(
            why_not_ready(false, false, reason),
            Some(json!({"why": "not_owner"}))
        );
        assert_eq!(
            why_not_ready(true, false, reason),
            Some(json!({"why": "no_key"}))
        );
        assert_eq!(why_not_ready(true, true, reason), None);
        // A spent trial says which, in the page's own words (the word and the limit).
        assert_eq!(
            why_not_ready(true, false, || Refusal::TrialUsed),
            Some(json!({"why": "not_subscribed", "limit": "trial"}))
        );
    }

    /// Each refusal is told to the page as facts: its word, the trial's limit, nothing more —
    /// and today's refusals read exactly as they did.
    #[test]
    fn a_refusal_is_told_as_its_word_and_its_limit() {
        assert_eq!(
            refusal_fields("error", Refusal::NotSubscribed),
            json!({"error": "not_subscribed"})
        );
        assert_eq!(
            refusal_fields("error", Refusal::DailyCap),
            json!({"error": "daily_cap"})
        );
        assert_eq!(
            refusal_fields("error", Refusal::TrialUsed),
            json!({"error": "not_subscribed", "limit": "trial"})
        );
        assert_eq!(
            refusal_fields("error", Refusal::TrialLessonUsed),
            json!({"error": "not_subscribed", "limit": "trial_lessons"})
        );
        // No reset time is known in a test home: the field is left out, not invented.
        assert_eq!(
            refusal_fields("error", Refusal::AllowanceUsed),
            json!({"error": "lessons_used"})
        );
    }

    /// No lesson count in what a page is given when the site names none; a cap alone still rides along.
    #[test]
    fn a_grant_carries_no_lesson_count_unless_the_site_named_one() {
        let minted = |max: Option<u32>, left: Option<u32>| live::Minted {
            provider: "alibaba",
            role: live::Role::Talk,
            model: "m",
            voice: None,
            ws_url: live::Secret::new("wss://h/p"),
            token: live::Secret::new("t"),
            expires: "2027-01-01T00:00:00Z".into(),
            max_minutes: max,
            lessons_left: left,
        };
        let none = grant_body(&minted(Some(20), None));
        assert_eq!(none["max_minutes"], json!(20));
        assert!(none.get("lessons_left").is_none(), "{none}");
        assert!(grant_body(&minted(None, None)).get("max_minutes").is_none());
        assert_eq!(
            grant_body(&minted(Some(20), Some(7)))["lessons_left"],
            json!(7),
            "an older site's count is passed on as it always was"
        );
    }

    /// Lock: the live routes are exactly these seven, all classed; another
    /// fails here until it is looked at (the owner check, the redaction). The
    /// five of a live talk ask `live_talk::routes::who_may`, each of them.
    #[test]
    fn the_live_routes_are_classed_and_there_are_seven() {
        let named: Vec<(&str, &str)> = CLASSES
            .iter()
            .filter(|(_, path, _)| path.starts_with("/api/live"))
            .map(|(m, p, _)| (*m, *p))
            .collect();
        assert_eq!(
            named,
            vec![
                ("GET", "/api/live"),
                ("POST", "/api/live/token"),
                ("POST", "/api/live/open"),
                ("POST", "/api/live/call"),
                ("POST", "/api/live/rows"),
                ("POST", "/api/live/next"),
                ("POST", "/api/live/end"),
            ],
            "a live route was added: class it, keep it to the owner, update this lock"
        );
        for (method, path) in named {
            assert_eq!(
                class_of(method, path).needs(),
                PermissionMode::Chat,
                "{method} {path}"
            );
            // A room's guest reaches none of them, whatever the room allows.
            let guest =
                crate::server::routes::classes::tunnel_allows(PermissionMode::Edit, method, path);
            assert!(!guest, "{method} {path} is open to a room");
        }
    }

    /// Lock: the scratch engines' key knob and the test-only address knob are
    /// named in `live.rs` alone — nothing else reads either.
    #[test]
    fn the_live_knobs_are_read_in_one_file() {
        let mut named_in: Vec<String> =
            crate::server::lock_scan::production_code(&["src", "crates/linggen-engine/src"])
                .into_iter()
                .filter(|(_, code)| code.contains("LINGGEN_LIVE_"))
                .map(|(rel, _)| rel)
                .collect();
        named_in.sort();
        assert_eq!(
            named_in,
            vec!["crates/linggen-engine/src/live.rs".to_string()],
            "another file reads a LINGGEN_LIVE_ knob"
        );
    }

    /// Lock: each handler asks `owners_only`, the key is looked up by these
    /// two handlers alone, only the page's grant opens a secret, and no log
    /// line names one.
    #[test]
    fn both_routes_keep_to_the_owner_and_nothing_logs_a_secret() {
        let code = include_str!("live.rs");
        let production = &code[..code.find("#[cfg(test)]").unwrap()];
        assert_eq!(
            production.matches("person::owners_only(").count(),
            2,
            "each route asks the one owner rule"
        );
        assert_eq!(
            production.matches("live::find_source(").count(),
            2,
            "who pays (the key, or Linggen Cloud) is looked up by the status and the token only"
        );
        assert_eq!(
            production.matches(".expose()").count(),
            2,
            "only the page's grant opens a secret here"
        );
        for line in production.lines().filter(|l| l.contains("tracing::")) {
            for word in ["key", "token}", "ws_url", "minted.token", "expose"] {
                assert!(
                    !line.contains(word),
                    "a log line names a secret ({word}): {line}"
                );
            }
        }
    }
}
