//! Ling's welcome at the Mac's first open (`server::welcome`, doc/session.md
//! § A first open on the Mac): a newcomer is greeted once, by a hidden
//! kickoff that reads the help pages — whose fetch asks nothing; an existing home
//! never is; a line typed while no model could answer leaves the welcome.

use crate::support::model::Agent;
use crate::support::{text, tool, Setup, World};
use axum::routing::get;
use axum::Router;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// The welcome's record, in the home account's place.
fn record(w: &World) -> Value {
    let path = w.home.linggen_home().join("welcome/welcome.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("no record at {}: {e}", path.display()));
    serde_json::from_str(&text).expect("record json")
}

/// A stand-in for linggen.dev's help pages, counting their reads.
async fn help_site() -> (std::net::SocketAddr, Arc<AtomicUsize>) {
    let reads = Arc::new(AtomicUsize::new(0));
    let counted = reads.clone();
    let app = Router::new().route(
        "/docs/help/start.md",
        get(move || {
            let counted = counted.clone();
            async move {
                counted.fetch_add(1, Ordering::SeqCst);
                "# Get started\nLinggen is a personal assistant who knows you."
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind guide");
    let addr = listener.local_addr().expect("guide addr");
    tokio::spawn(async move { axum::serve(listener, app).await });
    (addr, reads)
}

/// Every open question the engine holds.
async fn all_pending(w: &World) -> Vec<Value> {
    w.api.get("/api/pending-ask-user").await.as_array().cloned().unwrap_or_default()
}

/// This Mac's day: where the card stands and she greets.
async fn day(w: &World) -> String {
    let day = w.api.get("/api/sessions/day").await;
    day["id"].as_str().unwrap_or_else(|| panic!("no day: {day}")).to_string()
}

/// A line sent from the chat the page shows (`session_id`, or none on a
/// fresh Mac that has no chat yet), as the page sends it.
async fn chat(w: &World, session: Option<&str>, body: Value) -> Value {
    let mut body = body;
    body["project_root"] = json!(w.work());
    if let Some(sid) = session {
        body["session_id"] = json!(sid);
    }
    w.api.post("/api/chat", body).await
}

#[tokio::test]
async fn a_newcomer_with_a_model_is_greeted_once_and_reading_the_help_asks_nothing() {
    let (site, reads) = help_site().await;
    let page = format!("http://{site}/docs/help/start.md");
    let w = World::start(Setup {
        fixture: Some("fresh"),
        fetch_fixture: Some(site),
        ..Setup::default()
    }
    .script(
        Agent::Ling,
        vec![
            tool("WebFetch", json!({ "url": page })),
            text("Hello, I'm Ling. Linggen is one app with your AI companions."),
            text("Yinyue waits in Lingjing."),
            text("Glad you're here."),
        ],
    ))
    .await;
    assert_eq!(record(&w)["stage"], "welcome", "a fresh Mac with its own model is new here");

    let mark = w.engine.mark();
    let rung = w.api.post("/api/welcome/greet", json!({})).await;
    assert_eq!(rung["started"], true, "{rung}");
    let end = w.engine.wait_run(Some(&day(&w).await), "ling", mark, || all_pending(&w)).await;
    assert!(
        matches!(end, crate::support::engine::RunEnd::Finished),
        "the greeting's turn stopped on a question (a permission card for WebFetch?): {end:?}"
    );
    assert_eq!(reads.load(Ordering::SeqCst), 1, "she read the page once");
    let first = &w.model.calls_of(Agent::Ling)[0];
    let kickoff = first.thread().into_iter().map(|(_, t)| t).collect::<Vec<_>>().join("\n");
    for page in ["start", "companions", "phone-and-mac"] {
        assert!(kickoff.contains(&format!("/{page}.md")), "{kickoff}");
    }
    assert!(kickoff.contains("not signed in; a model of their own"), "{kickoff}");
    assert_eq!(record(&w)["stage"], "asking");
    // Typed Ling there is pointed at the same help (agents/places/mac-chat-typed.md), and knows which version she runs in.
    let at_home = w.api.export(&day(&w).await, "ling", "").await.to_string();
    assert!(at_home.contains("https://linggen.dev/docs/help/index.md"), "Ling's home block has no help line");
    assert!(at_home.contains(concat!("- Linggen: ", env!("CARGO_PKG_VERSION"))), "her prompt names no version");

    // A second ring (another window, a reload) starts nothing.
    let calls = w.model.calls_of(Agent::Ling).len();
    let again = w.api.post("/api/welcome/greet", json!({})).await;
    assert_eq!(again["started"], false, "{again}");
    assert_eq!(w.model.calls_of(Agent::Ling).len(), calls);

    // A tapped question is marked; a line of their own ends the welcome.
    // With no chat of its own, the page opened the day she greeted in.
    let shown = day(&w).await;
    let mark = w.engine.mark();
    chat(&w, Some(&shown), json!({ "message": "Who is Yinyue?", "welcome_question": "yinyue" })).await;
    w.engine.wait_run(None, "ling", mark, || all_pending(&w)).await;
    assert_eq!(record(&w)["asked"], json!(["yinyue"]));
    assert_eq!(record(&w)["stage"], "asking");
    let mark = w.engine.mark();
    chat(&w, Some(&shown), json!({ "message": "thanks" })).await;
    w.engine.wait_run(None, "ling", mark, || all_pending(&w)).await;
    assert_eq!(record(&w)["stage"], "over");
}

#[tokio::test]
async fn a_home_with_history_is_never_welcomed() {
    let w = World::start(Setup::default()).await;
    assert_eq!(record(&w)["stage"], "over", "the fixture home has sessions");
    let rung = w.api.post("/api/welcome/greet", json!({})).await;
    assert_eq!(rung["started"], false, "{rung}");
    assert!(w.model.calls_of(Agent::Ling).is_empty());
}

/// mac-3: typed while signed out with no model of their own — nobody
/// answered, so the welcome stands and her greeting still follows a sign-in.
#[tokio::test]
async fn a_line_typed_while_no_model_could_answer_leaves_the_welcome() {
    let w = World::start(Setup {
        no_config: true,
        ..Setup::default()
    })
    .await;
    assert_eq!(record(&w)["stage"], "welcome");
    // A fresh Mac's page has no chat yet: the line makes the first one.
    let sent = chat(&w, None, json!({ "message": "Hi, what can you do?" })).await;
    let first = sent["session_id"].as_str().unwrap_or_else(|| panic!("no chat made: {sent}")).to_string();
    assert_eq!(record(&w)["stage"], "welcome", "a line no model could answer ends nothing");
    let rung = w.api.post("/api/welcome/greet", json!({ "session_id": first })).await;
    assert_eq!(rung["started"], false, "{rung}");
    assert_eq!(rung["why"], "NoModel", "{rung}");
    assert_eq!(record(&w)["stage"], "welcome");
}

/// She greets in the chat the page shows, where the card stood — a plain
/// chat of theirs, here (mac-3: the line typed signed out made it) — and her
/// read of the help asks nothing there either.
#[tokio::test]
async fn the_greeting_lands_in_the_chat_the_page_shows() {
    let (site, reads) = help_site().await;
    let page = format!("http://{site}/docs/help/start.md");
    let w = World::start(Setup {
        fixture: Some("fresh"),
        fetch_fixture: Some(site),
        ..Setup::default()
    }
    .script(
        Agent::Ling,
        vec![tool("WebFetch", json!({ "url": page })), text("Hello, I'm Ling."), text("Glad you're here.")],
    ))
    .await;
    let shown = w.api.create_session(json!({ "title": "a new chat" })).await;
    let mark = w.engine.mark();
    let rung = w.api.post("/api/welcome/greet", json!({ "session_id": shown })).await;
    assert_eq!(rung["started"], true, "{rung}");
    let end = w.engine.wait_run(Some(&shown), "ling", mark, || all_pending(&w)).await;
    assert!(
        matches!(end, crate::support::engine::RunEnd::Finished),
        "the greeting's turn stopped on a question (a permission card for WebFetch?): {end:?}"
    );
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    // A plain chat of theirs is a chat of theirs: a line typed there ends it.
    let mark = w.engine.mark();
    chat(&w, Some(&shown), json!({ "message": "ok" })).await;
    w.engine.wait_run(Some(&shown), "ling", mark, || all_pending(&w)).await;
    assert_eq!(record(&w)["stage"], "over");
}

fn sign_in(home: &crate::support::home::Home) {
    std::fs::create_dir_all(home.linggen_home()).expect("home");
    std::fs::write(
        home.linggen_home().join("account.toml"),
        "api_token = \"test-token\"\nuser_id = \"u-new\"\n",
    )
    .expect("sign in");
}

/// mac-3 to the end: typed signed out, then signed in (the button, or the
/// app's gate, both through the engine): the same record, a model now, and
/// her greeting starts — in the chat the line made.
#[tokio::test]
async fn signing_in_after_a_typed_line_starts_her_greeting() {
    let w = World::start(Setup {
        no_config: true,
        ..Setup::default()
    })
    .await;
    let sent = chat(&w, None, json!({ "message": "Hi, what can you do?" })).await;
    let first = sent["session_id"].as_str().expect("a chat").to_string();
    assert_eq!(record(&w)["stage"], "welcome");
    sign_in(&w.home);
    let rung = w.api.post("/api/welcome/greet", json!({ "session_id": first })).await;
    assert_eq!(rung["started"], true, "signed in, a Linggen model can answer: {rung}");
    assert_eq!(record(&w)["stage"], "asking", "the record kept its place across the sign-in");
}

/// A Mac signed in when this engine first started was used before: never a
/// welcome, even with no session yet (an upgrader's, and the builder's own).
#[tokio::test]
async fn a_mac_signed_in_at_start_is_never_welcomed() {
    let w = World::start_with_home(
        Setup {
            no_config: true,
            ..Setup::default()
        },
        sign_in,
    )
    .await;
    assert_eq!(record(&w)["stage"], "over");
    let rung = w.api.post("/api/welcome/greet", json!({})).await;
    assert_eq!(rung["started"], false, "{rung}");
    assert_eq!(rung["why"], "NotWelcome", "{rung}");
}

/// Round two on a fresh Mac, signed out: no account can own a name, so the
/// name step is skipped and the survey is offered; one choice completes it,
/// a second tap is refused, and the answer is never kept in the record.
#[tokio::test]
async fn round_two_offers_the_survey_once_and_keeps_no_answer() {
    let (site, _reads) = help_site().await;
    let page = format!("http://{site}/docs/help/start.md");
    let w = World::start(Setup {
        fixture: Some("fresh"),
        fetch_fixture: Some(site),
        ..Setup::default()
    }
    .script(
        Agent::Ling,
        vec![
            tool("WebFetch", json!({ "url": page })),
            text("Hello, I'm Ling."),
            text("Glad you're here."),
        ],
    ))
    .await;
    // A newcomer's record is enrolled for round two at the start.
    let r = record(&w);
    assert_eq!(r["stage"], "welcome", "{r}");
    let key = r["round2"]["key"].as_str().expect("round two enrolled").to_string();
    assert_eq!(r["round2"]["name_step"], "unseen");
    assert_eq!(r["round2"]["survey_step"], "unseen");

    let mark = w.engine.mark();
    let rung = w.api.post("/api/welcome/greet", json!({})).await;
    assert_eq!(rung["started"], true, "{rung}");
    w.engine.wait_run(Some(&day(&w).await), "ling", mark, || all_pending(&w)).await;
    let r = record(&w);
    assert_eq!(r["round2"]["name_step"], "skipped", "signed out, no account owns a name: {r}");
    assert_eq!(r["round2"]["survey_step"], "offered", "the survey follows at once: {r}");

    // A wrong key changes nothing.
    assert_eq!(w.api.post_status("/api/welcome/act", json!({ "key": "nope", "kind": "survey", "purpose": "work" })).await, 409);
    // One choice completes it; a second tap is refused (a double tap cannot send twice).
    let chosen = w.api.post("/api/welcome/act", json!({ "key": key, "kind": "survey", "purpose": "learning" })).await;
    assert_eq!(chosen["done"], true, "{chosen}");
    assert_eq!(record(&w)["round2"]["survey_step"], "answered");
    assert_eq!(w.api.post_status("/api/welcome/act", json!({ "key": key, "kind": "survey", "purpose": "work" })).await, 409);
    // The answer itself is never kept in the record.
    let kept = record(&w).to_string();
    assert!(!kept.contains("learning"), "the answer is not stored: {kept}");
}

/// Signed in before she greets: the name is asked once, an answer is kept
/// for the account (not in the welcome record), and the survey follows it.
#[tokio::test]
async fn round_two_asks_a_signed_in_newcomers_name_once() {
    let (site, _reads) = help_site().await;
    let page = format!("http://{site}/docs/help/start.md");
    let w = World::start(Setup {
        fixture: Some("fresh"),
        fetch_fixture: Some(site),
        ..Setup::default()
    }
    .script(
        Agent::Ling,
        vec![
            tool("WebFetch", json!({ "url": page })),
            text("Hello, I'm Ling."),
            text("Glad you're here."),
        ],
    ))
    .await;
    // Signed in after this engine's start: their account's record is made
    // when it is first seen, and a new account enrols for round two there.
    sign_in(&w.home);
    let mark = w.engine.mark();
    let rung = w.api.post("/api/welcome/greet", json!({})).await;
    assert_eq!(rung["started"], true, "{rung}");
    w.engine.wait_run(Some(&day(&w).await), "ling", mark, || all_pending(&w)).await;
    // The first account adopted on a fresh Mac keeps the machine's own
    // welcome record (the home account's place), already enrolled.
    let r = record(&w);
    assert_eq!(r["round2"]["name_step"], "offered", "she asks the name once: {r}");
    assert_eq!(r["round2"]["survey_step"], "unseen", "not the survey yet: {r}");
    let key = r["round2"]["key"].as_str().expect("key").to_string();
    let kickoff = w.model.calls_of(Agent::Ling)[0]
        .thread()
        .into_iter()
        .map(|(_, t)| t)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(kickoff.contains("preferred name is unknown") && kickoff.contains("name input"), "{kickoff}");

    // A name is kept for the account, and the survey follows it.
    let saved = w.api.post("/api/welcome/act", json!({ "key": key, "kind": "name", "value": "小林" })).await;
    assert_eq!(saved["done"], true, "{saved}");
    let r = record(&w);
    assert_eq!(r["round2"]["name_step"], "answered", "{r}");
    assert_eq!(r["round2"]["survey_step"], "offered", "{r}");
    assert!(!r.to_string().contains("小林"), "the name is the account's, not the welcome record's");
    // The name follows the interface that reads it.
    let name = w.api.get("/api/user/name").await;
    assert_eq!(name["name"], "小林", "{name}");
}
