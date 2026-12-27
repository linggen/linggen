//! Ling speaks first (`server::ling_events`, doc/agent-spec.md § Speaking
//! first): each event of the app and the account is caused as it happens, and
//! she says one line of it, from the right facts, in the chat of the account
//! it is about — and none on a repeat or a restart. linggen.dev is a stand-in
//! on loopback (`LINGGEN_SITE_URL`); nothing leaves this machine.

use crate::support::model::Agent;
use crate::support::{error, text, Setup, World};
use axum::extract::State;
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) const LINE: &str = "A line of Ling's own.";

/// What the site says of the account's entitlement, switched by the test.
type Says = Arc<Mutex<Value>>;

#[derive(Clone)]
struct Told {
    says: Says,
    /// The model calls that reached Linggen Cloud.
    cloud: Arc<AtomicUsize>,
}

pub(crate) struct Site {
    url: String,
    told: Told,
}

impl Site {
    pub(crate) async fn start(says: Value) -> Self {
        let told = Told {
            says: Arc::new(Mutex::new(says)),
            cloud: Arc::default(),
        };
        let app = Router::new()
            .route(
                "/api/entitlement",
                get(|State(t): State<Told>| async move { Json(t.says.lock().unwrap().clone()) }),
            )
            .route("/api/llm/{*rest}", post(cloud))
            // The account a test's token is of is in the token: `usr_u-a`.
            .route(
                "/api/auth/me",
                get(|h: HeaderMap| async move {
                    let sent = h
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default();
                    Json(json!({ "id": sent.trim_start_matches("Bearer usr_"), "display_name": "Alex" }))
                }),
            )
            .route("/api/instances", post(|| async { Json(json!({})) }))
            .route(
                "/api/auth/token",
                delete(|| async { Json(json!({ "ok": true })) }),
            )
            .with_state(told.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind site");
        let url = format!("http://{}", listener.local_addr().expect("site addr"));
        tokio::spawn(async move { axum::serve(listener, app).await });
        Self { url, told }
    }

    fn say(&self, says: Value) {
        *self.told.says.lock().unwrap() = says;
    }

    /// How many model calls reached Linggen Cloud.
    fn cloud_calls(&self) -> usize {
        self.told.cloud.load(Ordering::SeqCst)
    }

    pub(crate) fn setup(&self) -> Setup {
        Setup {
            env: vec![("LINGGEN_SITE_URL", self.url.clone())],
            ..Setup::default()
        }
    }
}

/// Linggen Cloud's chat: a reply while the account may spend, else the
/// month's refusal.
async fn cloud(State(t): State<Told>) -> Response {
    t.cloud.fetch_add(1, Ordering::SeqCst);
    if t.says.lock().unwrap()["cloud"]["may_spend"] == false {
        let refused = json!({ "error": { "code": "monthly_cap_exceeded", "message": "spent" } });
        return (StatusCode::TOO_MANY_REQUESTS, Json(refused)).into_response();
    }
    let chunk = json!({ "id": "c", "object": "chat.completion.chunk", "choices": [{ "index": 0,
        "delta": { "role": "assistant", "content": LINE }, "finish_reason": "stop" }] });
    let body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
    ([(CONTENT_TYPE, "text/event-stream")], body).into_response()
}

pub(crate) fn trial(used: u32) -> Value {
    json!({ "developer": false, "apps": {}, "plan": null,
        "cloud": { "purse": "trial", "may_spend": true, "percent": used, "resets_at": null, "trial_lessons_left": 1 } })
}

fn plan() -> Value {
    json!({ "developer": false, "apps": {},
        "plan": { "entitled": true, "status": "active", "current_period_end": 1_802_000_000 },
        "cloud": { "purse": "plan", "may_spend": true, "percent": 40, "resets_at": "2099-01-15T00:00:00Z",
            "month_percent": 12, "month_resets_at": "2099-02-01T00:00:00Z", "limit": null } })
}

fn spent(limit: &str) -> Value {
    let mut says = plan();
    says["cloud"]["may_spend"] = json!(false);
    says["cloud"]["limit"] = json!(limit);
    says
}

fn ended(status: &str) -> Value {
    json!({ "developer": false, "apps": {},
        "plan": { "entitled": false, "status": status, "current_period_end": 1_700_000_000 },
        "cloud": { "purse": "none", "may_spend": false, "percent": null, "resets_at": null } })
}

fn write_account(home: &std::path::Path, id: &str) {
    std::fs::create_dir_all(home).expect("home");
    let account = format!("api_token = \"usr_{id}\"\nuser_id = \"{id}\"\n");
    std::fs::write(home.join("account.toml"), account).expect("account.toml");
}

/// [`write_account`] on a Mac already told of this version: Ling has no update
/// to speak of at the start.
fn told_of_this_version(home: &crate::support::home::Home) {
    write_account(&home.linggen_home(), "u-a");
    let last = json!({ "version": env!("CARGO_PKG_VERSION") }).to_string();
    std::fs::write(home.linggen_home().join("last-version.json"), last).expect("last-version.json");
}

/// A Mac signed in to `u-a`, used before, where Ling has `lines` to say.
async fn signed_in(setup: Setup, lines: usize) -> World {
    let setup = setup.script(Agent::Ling, vec![text(LINE); lines]);
    World::start_with_home(setup, |home| write_account(&home.linggen_home(), "u-a")).await
}

/// A Linggen page in front (its presence beat).
async fn page_in_front(w: &World) {
    let beat = json!({ "surface": "web", "focused": true, "typing": false, "idle_ms": 0 });
    w.api.post("/api/presence", beat).await;
}

/// A page back in front, reading the account as it does on focus.
async fn look(w: &World) {
    page_in_front(w).await;
    w.api.get("/api/account").await;
}

/// [`look`], waiting until that read is kept: an engine stopped before then
/// takes its next read as the account's first.
async fn look_kept(w: &World) {
    look(w).await;
    let file = w.home.linggen_home().join("ling-events/events.json");
    let deadline = Instant::now() + Duration::from_secs(15);
    let kept = || {
        let text = std::fs::read(&file).ok()?;
        let record: serde_json::Value = serde_json::from_slice(&text).ok()?;
        record["subscribed"].as_bool()
    };
    while kept().is_none() {
        assert!(
            Instant::now() < deadline,
            "the account's read was never kept"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The model calls a kickoff holding `fact` opened, scripted or not.
fn told(w: &World, fact: &str) -> Vec<String> {
    w.model
        .calls()
        .iter()
        .map(|c| c.last_user())
        .filter(|t| t.contains(fact))
        .collect()
}

/// [`told`], waiting up to `secs` for at least `n`, a page in front meanwhile.
async fn told_after(w: &World, fact: &str, n: usize, secs: u64) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while told(w, fact).len() < n && Instant::now() < deadline {
        page_in_front(w).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    told(w, fact)
}

/// How many event kickoffs reached a model, of any event.
fn all_told(w: &World) -> usize {
    told(w, "Nobody asked you anything. This just happened").len()
}

async fn day(w: &World) -> String {
    let day = w.api.get("/api/sessions/day").await;
    day["id"]
        .as_str()
        .unwrap_or_else(|| panic!("no day: {day}"))
        .to_string()
}

/// The rows of the day this Mac shows now that `from` wrote, waiting for one.
async fn said_by(w: &World, from: &str) -> Vec<String> {
    let sid = day(w).await;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let rows = w.rows_opt(&sid).unwrap_or_default();
        let said: Vec<String> = rows
            .iter()
            .filter(|r| r.from_id == from)
            .map(|r| r.content.clone())
            .collect();
        if !said.is_empty() || Instant::now() >= deadline {
            return said;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// One line, of these facts and in the day; none after a restart that reads
/// the same again.
async fn said_once(w: &mut World, happened: &str, facts: &[&str]) -> String {
    let said = told_after(w, happened, 1, 20).await;
    assert_eq!(said.len(), 1, "one line for: {happened}");
    for fact in facts {
        assert!(
            said[0].contains(fact),
            "`{fact}` is not among the facts: {}",
            said[0]
        );
    }
    assert!(
        said[0].starts_with("[HIDDEN]") && !said[0].contains("u-a"),
        "{}",
        said[0]
    );
    assert_eq!(
        said_by(w, "ling").await,
        [LINE],
        "her line is in the day's chat, once"
    );
    let shown = |events: &[Value]| events.iter().any(|e| e.to_string().contains(LINE));
    assert!(
        shown(&w.events_when(shown).await),
        "and an open page was sent it"
    );
    w.engine.restart(&w.home).await;
    look(w).await;
    assert_eq!(
        told_after(w, happened, 2, 6).await.len(),
        1,
        "said once: {happened}"
    );
    assert_eq!(all_told(w), 1, "and nothing beside it");
    said[0].clone()
}

/// Sign in as the page does: the button, then the site's return.
pub(crate) async fn sign_in(w: &World, id: &str) {
    let started = w.api.post("/api/account/login", json!({})).await;
    let url = started["url"].as_str().expect("a sign-in page");
    let state = url
        .split("state=")
        .nth(1)
        .and_then(|s| s.split('&').next())
        .expect("its state");
    let (status, _) = w
        .api
        .call(
            "GET",
            &format!("/api/account/callback?state={state}&token=usr_{id}"),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(w.api.get("/api/account").await["signed_in"], true);
}

async fn sign_out(w: &World) {
    let out = w.api.post("/api/account/logout", json!({})).await;
    assert_eq!(out["removed"], true, "{out}");
}

// ---- L2 ----

#[tokio::test]
async fn an_update_is_told_once_with_what_the_version_adds() {
    let mut w = World::start_with_home(
        Setup::default().script(Agent::Ling, vec![text(LINE); 2]),
        |home| {
            std::fs::write(
                home.linggen_home().join("last-version.json"),
                r#"{ "version": "0.9.0" }"#,
            )
            .unwrap();
        },
    )
    .await;
    assert_eq!(told_after(&w, "nothing", 0, 0).await.len(), 0);
    let this = format!("just updated to version {}", env!("CARGO_PKG_VERSION"));
    let list: Value =
        serde_json::from_str(include_str!("../../src/server/ling_events/whats-new.json")).unwrap();
    let first = list[env!("CARGO_PKG_VERSION")][0]["en"]
        .as_str()
        .expect("an entry for this version");
    said_once(&mut w, &this, &[first, "Never mention fixes"]).await;
    let kept = std::fs::read_to_string(w.home.linggen_home().join("last-version.json")).unwrap();
    assert!(kept.contains(env!("CARGO_PKG_VERSION")), "{kept}");
}

/// The same version again — every dev build and restart — says nothing.
#[tokio::test]
async fn the_same_version_started_again_says_nothing() {
    let mut w = World::start(Setup::default()).await;
    w.engine.restart(&w.home).await;
    assert_eq!(told_after(&w, "just updated", 1, 5).await.len(), 0);
}

/// A new install is greeted, and never told of an update as well — nor is
/// the greeting's failure a line of the chat.
#[tokio::test]
async fn an_install_is_no_update_and_a_failed_greeting_leaves_no_error() {
    let setup = Setup {
        fixture: Some("fresh"),
        ..Setup::default()
    }
    .script(Agent::Ling, vec![error(400, "no")]);
    let mut w = World::start(setup).await;
    page_in_front(&w).await;
    let rung = w.api.post("/api/welcome/greet", json!({})).await;
    assert_eq!(rung["started"], true, "{rung}");
    let sid = day(&w).await;
    let until = Instant::now() + Duration::from_secs(30);
    while w.model.calls_of(Agent::Ling).is_empty() {
        assert!(
            Instant::now() < until,
            "her greeting never reached the model"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(w.raw_rows(&sid).is_empty(), "{:?}", w.raw_rows(&sid));
    w.engine.restart(&w.home).await;
    assert_eq!(told_after(&w, "just updated", 1, 5).await.len(), 0);
}

// ---- L3, L4 ----

#[tokio::test]
async fn a_sign_in_is_greeted_each_time_and_a_start_never_is() {
    let site = Site::start(trial(40)).await;
    let setup = Setup {
        no_account: true,
        ..site.setup()
    }
    .script(Agent::Ling, vec![text(LINE); 3]);
    let mut w = World::start(setup).await;
    look(&w).await;
    assert_eq!(
        told_after(&w, "just signed in", 1, 3).await.len(),
        0,
        "a start is no sign-in"
    );
    sign_in(&w, "u-a").await;
    let facts = [
        "free Linggen Cloud trial",
        "60% of its allowance is left",
        "No phone of theirs",
    ];
    said_once(&mut w, "just signed in to linggen.dev on this Mac", &facts).await;
}

#[tokio::test]
async fn a_sign_out_is_told_in_the_signed_out_macs_own_chat() {
    let site = Site::start(trial(40)).await;
    let mut w = signed_in(site.setup(), 2).await;
    look(&w).await;
    let theirs = day(&w).await;
    sign_out(&w).await;
    assert_ne!(day(&w).await, theirs, "a chat of its own");
    let facts = [
        "stay on this Mac",
        "Linggen Cloud",
        "Models they set up themselves keep working",
    ];
    said_once(&mut w, "signed out of linggen.dev on this Mac", &facts).await;
    let rows = w.rows_opt(&theirs).unwrap_or_default();
    assert!(
        !rows.iter().any(|r| r.content == LINE),
        "the account's own chat has no part of it"
    );
}

/// Signed out with no model of their own: one status row, no model call, no
/// error.
#[tokio::test]
async fn a_sign_out_with_no_model_left_keeps_a_status_row() {
    let site = Site::start(trial(40)).await;
    let setup = Setup {
        no_config: true,
        ..site.setup()
    };
    let mut w =
        World::start_with_home(setup, |home| write_account(&home.linggen_home(), "u-a")).await;
    look(&w).await;
    sign_out(&w).await;
    page_in_front(&w).await;
    let rows = said_by(&w, "system").await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].contains("Signed out."), "{rows:?}");
    w.engine.restart(&w.home).await;
    page_in_front(&w).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    let all = w.rows(&day(&w).await);
    assert_eq!(
        all.iter().map(|r| r.from_id.as_str()).collect::<Vec<_>>(),
        ["system"],
        "one row and nothing else"
    );
    assert!(w.model.calls().is_empty());
    assert_eq!(site.cloud_calls(), 0, "Linggen Cloud was not even asked");
}

/// Out and in again before she spoke of it: the sign-in alone is news.
#[tokio::test]
async fn a_sign_out_undone_before_she_spoke_is_not_told() {
    let site = Site::start(trial(40)).await;
    let w = signed_in(site.setup(), 2).await;
    w.api.get("/api/account").await;
    sign_out(&w).await;
    sign_in(&w, "u-a").await;
    assert_eq!(told_after(&w, "just signed in", 1, 20).await.len(), 1);
    assert_eq!(told_after(&w, "signed out of", 1, 4).await.len(), 0);
}

// ---- L7 ----

#[tokio::test]
async fn a_phone_that_joins_is_told_once_per_pairing() {
    let site = Site::start(trial(40)).await;
    let mut w = signed_in(site.setup(), 3).await;
    look(&w).await;
    let paired = scan(&w, "Alex's phone", "install-1", json!(null)).await;
    let facts = [
        "Alex's phone",
        "signed in to no account",
        "Its level here: chat",
        "Members & devices",
    ];
    let happened = "a phone was just paired with this Mac";
    let k = said_once(&mut w, happened, &facts).await;
    assert!(!k.contains(paired["device_id"].as_str().unwrap()), "{k}");
    scan(&w, "Alex's phone", "install-1", json!(null)).await;
    assert_eq!(
        told_after(&w, happened, 2, 5).await.len(),
        1,
        "the same phone scanning again has not joined anew"
    );
    scan(&w, "Another phone", "install-2", json!(null)).await;
    let said = told_after(&w, happened, 2, 15).await;
    assert_eq!(said.len(), 2, "another phone has");
    assert!(said[1].contains("Another phone"), "{}", said[1]);
}

/// A phone scans the code this Mac shows.
async fn scan(w: &World, name: &str, install: &str, account: Value) -> Value {
    let qr = w.api.get("/api/pair/qr?new=true").await;
    let secret = qr["url"]
        .as_str()
        .and_then(|u| u.split("secret=").nth(1))
        .and_then(|s| s.split('&').next())
        .expect("a code");
    let sent =
        json!({ "secret": secret, "device_name": name, "device_id": install, "account": account });
    let paired = w.api.post("/api/pair/qr-confirm", sent).await;
    assert!(paired["device_id"].is_string(), "{paired}");
    paired
}

/// A phone that says it is this account's, with no one's word for it yet, is
/// not called theirs.
#[tokio::test]
async fn a_phones_claim_alone_makes_it_no_ones() {
    let site = Site::start(trial(40)).await;
    let w = signed_in(site.setup(), 1).await;
    look(&w).await;
    let claim = json!({ "id": "u-a", "name": "Alex" });
    scan(&w, "A phone", "install-1", claim).await;
    let said = told_after(&w, "a phone was just paired", 1, 40).await;
    assert_eq!(said.len(), 1);
    assert!(said[0].contains("not confirmed yet"), "{}", said[0]);
    assert!(
        !said[0].contains("Alex") && !said[0].contains("stands as the owner"),
        "{}",
        said[0]
    );
}

// ---- L8, L9, L11 ----

#[tokio::test]
async fn a_trial_running_low_is_told_once() {
    let site = Site::start(trial(70)).await;
    let mut w = signed_in(site.setup(), 2).await;
    look(&w).await;
    assert_eq!(told_after(&w, "running low", 1, 4).await.len(), 0);
    site.say(trial(83));
    w.engine.restart(&w.home).await;
    look(&w).await;
    said_once(
        &mut w,
        "trial allowance is running low",
        &["Trial allowance left: 17%", "At zero"],
    )
    .await;
    site.say(trial(96));
    w.engine.restart(&w.home).await;
    look(&w).await;
    assert_eq!(
        told_after(&w, "running low", 2, 5).await.len(),
        1,
        "once per crossing"
    );
}

#[tokio::test]
async fn an_allowance_spent_is_told_once_per_spend() {
    let site = Site::start(plan()).await;
    let mut w = signed_in(site.setup(), 3).await;
    look(&w).await;
    assert_eq!(told_after(&w, "used up", 1, 4).await.len(), 0);
    site.say(spent("day"));
    w.engine.restart(&w.home).await;
    look(&w).await;
    said_once(
        &mut w,
        "plan's allowance is used up",
        &["the day's allowance", "returns on 2099-01-15"],
    )
    .await;
    site.say(spent("month"));
    w.engine.restart(&w.home).await;
    look(&w).await;
    let said = told_after(&w, "plan's allowance is used up", 2, 30).await;
    assert_eq!(said.len(), 2, "the month's is another spend");
    assert!(
        said[1].contains("the month's allowance") && said[1].contains("returns on 2099-02-01"),
        "{}",
        said[1]
    );
}

#[tokio::test]
async fn a_subscription_that_ended_is_told_once() {
    let site = Site::start(plan()).await;
    let mut w = signed_in(site.setup(), 2).await;
    look(&w).await;
    assert_eq!(told_after(&w, "no longer active", 1, 4).await.len(), 0);
    site.say(ended("canceled"));
    w.engine.restart(&w.home).await;
    look(&w).await;
    said_once(
        &mut w,
        "subscription is no longer active",
        &["its paid time is over", "What stays free"],
    )
    .await;
}

/// With only Linggen Cloud to answer and nothing left to spend, the three
/// leave a row each; a model that fails leaves the row and no error.
#[tokio::test]
async fn where_no_model_can_answer_a_row_stands_and_no_error() {
    let site = Site::start(plan()).await;
    let setup = Setup {
        no_config: true,
        ..site.setup()
    };
    let mut w = World::start_with_home(setup, told_of_this_version).await;
    look_kept(&w).await;
    for (says, row) in [
        (spent("day"), "allowance is used up"),
        (ended("canceled"), "subscription has ended"),
    ] {
        site.say(says);
        w.engine.restart(&w.home).await;
        look(&w).await;
        let deadline = Instant::now() + Duration::from_secs(45);
        while !said_by(&w, "system").await.iter().any(|r| r.contains(row))
            && Instant::now() < deadline
        {
            page_in_front(&w).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        assert_eq!(
            said_by(&w, "system")
                .await
                .iter()
                .filter(|r| r.contains(row))
                .count(),
            1,
            "{row}"
        );
    }
    assert!(w.rows(&day(&w).await).iter().all(|r| r.from_id == "system"));
    assert_eq!(site.cloud_calls(), 0, "Linggen Cloud was not even asked");

    let site = Site::start(trial(90)).await;
    let setup = site
        .setup()
        .script(Agent::Ling, vec![error(400, "refused")]);
    let w = World::start_with_home(setup, told_of_this_version).await;
    look(&w).await;
    assert_eq!(told_after(&w, "running low", 1, 20).await.len(), 1);
    let rows = said_by(&w, "system").await;
    assert!(
        rows.len() == 1 && rows[0].contains("10% of your free Linggen Cloud trial"),
        "{rows:?}"
    );
    let all = w.rows(&day(&w).await);
    assert_eq!(
        all.len(),
        1,
        "no error row: {:?}",
        all.iter().map(|r| &r.content).collect::<Vec<_>>()
    );
}

/// In use, with no restart and no page reading the account: the engine reads
/// it again itself after a run, once its last read is a minute old.
#[tokio::test]
async fn a_trial_that_runs_low_in_use_is_told_after_the_run() {
    let site = Site::start(trial(70)).await;
    let w = signed_in(site.setup(), 3).await;
    look(&w).await;
    site.say(trial(83));
    tokio::time::sleep(Duration::from_secs(61)).await;
    page_in_front(&w).await;
    assert_eq!(told(&w, "running low").len(), 0, "nothing read it yet");
    let sid = day(&w).await;
    w.turn(&sid, &w.work(), "hello", Agent::Ling).await;
    let said = told_after(&w, "running low", 1, 15).await;
    assert_eq!(said.len(), 1);
    assert!(said[0].contains("Trial allowance left: 17%"), "{}", said[0]);
    w.turn(&sid, &w.work(), "and again", Agent::Ling).await;
    assert_eq!(told_after(&w, "running low", 2, 5).await.len(), 1);
}

/// Linggen Cloud refuses a turn on the spent allowance: read again at once,
/// and told by the row, as no other model is there.
#[tokio::test]
async fn an_allowance_refused_in_use_is_told_at_once() {
    let site = Site::start(plan()).await;
    let setup = Setup {
        no_config: true,
        ..site.setup()
    };
    let w = World::start_with_home(setup, |home| write_account(&home.linggen_home(), "u-a")).await;
    look(&w).await;
    let sid = day(&w).await;
    w.turn(&sid, &w.work(), "hello", Agent::Ling).await;
    assert!(site.cloud_calls() > 0, "Linggen Cloud answered");
    site.say(spent("month"));
    for ask in ["one more", "and one more"] {
        let mark = w.mark();
        w.api.chat(&sid, &w.work(), ask).await;
        w.wait_run(&sid, Agent::Ling, mark).await;
        let until = Instant::now() + Duration::from_secs(8);
        while Instant::now() < until {
            page_in_front(&w).await;
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let rows = w.rows(&sid);
        let told = rows
            .iter()
            .filter(|r| r.from_id == "system" && r.content.contains("allowance is used up"));
        assert_eq!(told.count(), 1, "once, after: {ask}");
    }
}

// ---- whose, and when ----

/// What waits for one account is never said while the Mac stands as another,
/// and lands in its own chat once that account is back.
#[tokio::test]
async fn a_line_waits_for_its_own_account() {
    let site = Site::start(trial(90)).await;
    let w = signed_in(site.setup(), 2).await;
    w.api.get("/api/account").await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let theirs = day(&w).await;
    let home = w.home.linggen_home();
    write_account(&home, "u-b");
    assert_eq!(
        told_after(&w, "running low", 1, 6).await.len(),
        0,
        "not under another account"
    );
    assert!(
        !home.join("accounts/u-b/ling-events/events.json").exists() || {
            let kept =
                std::fs::read_to_string(home.join("accounts/u-b/ling-events/events.json")).unwrap();
            !kept.contains("trialLow")
        }
    );
    write_account(&home, "u-a");
    // The account came back unheard (the CLI's sign-in): the idle look finds it.
    assert_eq!(told_after(&w, "running low", 1, 45).await.len(), 1);
    assert_eq!(day(&w).await, theirs);
    assert_eq!(said_by(&w, "ling").await, [LINE]);
}

/// A machine that slept, or a page nobody opened: past half an hour what
/// waited is dropped, however many they were.
#[tokio::test]
async fn what_waited_past_half_an_hour_is_never_said() {
    let site = Site::start(trial(40)).await;
    let setup = site.setup().script(Agent::Ling, vec![text(LINE); 3]);
    let w = World::start_with_home(setup, |home| {
        let home = home.linggen_home();
        write_account(&home, "u-a");
        std::fs::create_dir_all(home.join("ling-events")).unwrap();
        let now = chrono::Utc::now().timestamp();
        let kept = json!({ "v": 1, "owner": "account:u-a", "once": [], "waiting": [
            { "event": "signedIn", "at": now - 1_900 },
            { "event": "trialLow", "left_percent": 12, "at": now - 1_801 },
            { "event": "subscriptionEnded", "status": "canceled", "at": now - 60 },
        ]});
        std::fs::write(home.join("ling-events/events.json"), kept.to_string()).unwrap();
    })
    .await;
    page_in_front(&w).await;
    assert_eq!(
        told_after(&w, "no longer active", 1, 20).await.len(),
        1,
        "a minute old: still said"
    );
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(all_told(&w), 1, "the two past their time are not");
}
