//! Ling's welcome at the Mac's first open (`server::welcome`, doc/session.md
//! § A first open on the Mac): a newcomer is greeted once, in one reply that
//! is offered no tool and sent to no page; an existing home never is; a line
//! typed while no model could answer leaves the welcome.

use crate::support::model::Agent;
use crate::ling_events::{trial, Site, LINE};
use crate::support::peer::Peer;
use crate::support::memory::{embedder_available, hold_model, release_model};
use crate::support::{text, tool, Setup, World};
use serde_json::{json, Value};

/// The welcome's record, in the home account's place.
fn record(w: &World) -> Value {
    let path = w.home.linggen_home().join("welcome/welcome.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("no record at {}: {e}", path.display()));
    serde_json::from_str(&text).expect("record json")
}

/// Wait for her greeting to land in session `sid`: the first line of Ling's
/// kept there.
async fn greeted(w: &World, sid: &str) -> String {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let line = w.raw_rows(sid).into_iter().find(|r| r["from_id"] == "ling" && r["is_observation"] != true);
        if let Some(line) = line {
            return line["content"].as_str().unwrap_or_default().to_string();
        }
        assert!(std::time::Instant::now() < until, "no greeting in {sid}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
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

/// A newcomer's Mac, with Ling's lines.
async fn fresh(lines: &[&str]) -> World {
    let script = lines.iter().map(|l| text(l)).collect();
    World::start(Setup { fixture: Some("fresh"), ..Setup::default() }.script(Agent::Ling, script)).await
}

/// No tool is offered and no page named, so her first words can never open
/// with a fetch or a permission card.
#[tokio::test]
async fn a_newcomer_is_greeted_once_with_no_tool_and_no_page_to_read() {
    let w = fresh(&["Hello, I'm Ling. What has been keeping you busy?", "Yinyue waits in Lingjing.", "Glad you're here."]).await;
    assert_eq!(record(&w)["stage"], "welcome", "a fresh Mac with its own model is new here");

    let rung = w.api.post("/api/welcome/greet", json!({})).await;
    assert_eq!(rung["started"], true, "{rung}");
    let line = greeted(&w, &day(&w).await).await;
    assert!(line.starts_with("Hello, I'm Ling."), "{line}");
    let calls = w.model.calls_of(Agent::Ling);
    assert_eq!(calls.len(), 1, "one reply");
    assert!(calls[0].tool_names().is_empty(), "the greeting is offered {:?}", calls[0].tool_names());
    let asked = calls[0].last_user();
    assert!(asked.contains("one short question about them"), "{asked}");
    assert!(!asked.contains("http"), "she is sent to a page: {asked}");
    assert!(all_pending(&w).await.is_empty(), "a card stands on a newcomer's first screen");
    assert_eq!(record(&w)["stage"], "asking");
    // Typed Ling there is pointed at the help (agents/places/mac-chat-typed.md), and knows which version she runs in.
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
/// chat of theirs, here (mac-3: the line typed signed out made it).
#[tokio::test]
async fn the_greeting_lands_in_the_chat_the_page_shows() {
    let w = fresh(&["Hello, I'm Ling.", "Glad you're here."]).await;
    let shown = w.api.create_session(json!({ "title": "a new chat" })).await;
    let rung = w.api.post("/api/welcome/greet", json!({ "session_id": shown })).await;
    assert_eq!(rung["started"], true, "{rung}");
    assert_eq!(greeted(&w, &shown).await, "Hello, I'm Ling.");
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

/// mac-3 to the end: typed signed out, then signed in: the same record, a
/// model now, and her greeting comes at the first ring, before anything else
/// has read the account's allowance — in the chat the line made, and to what
/// they wrote.
#[tokio::test]
async fn signing_in_after_a_typed_line_starts_her_greeting() {
    let site = Site::start(trial(0)).await;
    let w = World::start(Setup { no_config: true, no_account: true, ..site.setup() }).await;
    let sent = chat(&w, None, json!({ "message": "Hi, what can you do?" })).await;
    let first = sent["session_id"].as_str().expect("a chat").to_string();
    assert_eq!(record(&w)["stage"], "welcome");
    crate::ling_events::sign_in(&w, "u-new").await;
    let rung = w.api.post("/api/welcome/greet", json!({ "session_id": first })).await;
    assert_eq!(rung["started"], true, "signed in, a Linggen model can answer: {rung}");
    assert_eq!(record(&w)["stage"], "asking", "the record kept its place across the sign-in");
    greeted(&w, &first).await;
    let lines: Vec<_> = w.raw_rows(&first).iter().map(|r| r["content"].as_str().unwrap_or_default().to_string()).collect();
    assert!(lines.contains(&LINE.to_string()), "{lines:?}");
}

/// Signed in, and the site did not say what the account may use: nothing is
/// claimed, so she greets when it does.
#[tokio::test]
async fn an_allowance_nobody_read_claims_no_greeting() {
    let w = World::start(Setup { no_config: true, ..Setup::default() }).await;
    sign_in(&w.home);
    let rung = w.api.post("/api/welcome/greet", json!({})).await;
    assert_eq!((&rung["started"], &rung["why"]), (&json!(false), &json!("NoModel")), "{rung}");
    assert_eq!(record(&w)["stage"], "welcome");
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

/// Round two on a fresh Mac: the answers to her question are offered with it;
/// one choice completes it, a second tap is refused, and the answer is never
/// kept in the record.
#[tokio::test]
async fn round_two_offers_the_answers_once_and_keeps_none() {
    let w = fresh(&["Hello, I'm Ling."]).await;
    // A newcomer's record is enrolled for round two at the start.
    let r = record(&w);
    assert_eq!(r["stage"], "welcome", "{r}");
    let key = r["round2"]["key"].as_str().expect("round two enrolled").to_string();
    assert_eq!(r["round2"]["name_step"], "unseen");
    assert_eq!(r["round2"]["survey_step"], "unseen");

    let rung = w.api.post("/api/welcome/greet", json!({})).await;
    assert_eq!(rung["started"], true, "{rung}");
    greeted(&w, &day(&w).await).await;
    let r = record(&w);
    assert_eq!(r["round2"]["name_step"], "unseen", "the first day has her one question: {r}");
    assert_eq!(r["round2"]["survey_step"], "offered", "{r}");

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

/// A signed-in newcomer's name is asked on the first later day they come,
/// not beside her first question; an answer is kept for the account (not in
/// the welcome record).
#[tokio::test]
async fn round_two_asks_a_signed_in_newcomers_name_on_a_later_day() {
    let w = fresh(&["Hello, I'm Ling.", "Glad you're here."]).await;
    // Signed in after this engine's start: the first account adopted on a
    // fresh Mac keeps the machine's own welcome record, already enrolled.
    sign_in(&w.home);
    let rung = w.api.post("/api/welcome/greet", json!({})).await;
    assert_eq!(rung["started"], true, "{rung}");
    greeted(&w, &day(&w).await).await;
    let mut r = record(&w);
    let key = r["round2"]["key"].as_str().expect("key").to_string();
    let name = json!({ "key": key, "kind": "name", "value": "小林" });
    assert_eq!(w.api.post_status("/api/welcome/act", name.clone()).await, 409, "not that day");

    // A line of their own answers her; the name still comes on a later day.
    let mark = w.engine.mark();
    chat(&w, Some(&day(&w).await), json!({ "message": "an exam" })).await;
    w.engine.wait_run(None, "ling", mark, || all_pending(&w)).await;
    r = record(&w);
    assert_eq!((&r["stage"], &r["round2"]["name_step"]), (&json!("over"), &json!("unseen")), "{r}");
    r["round2"]["met_day"] = json!("2026-01-01");
    std::fs::write(w.home.linggen_home().join("welcome/welcome.json"), r.to_string()).expect("a later day");
    let mut page = Peer::connect(&w.engine.base_url(), None).await;
    page.send(json!({"type": "set_view_context", "view": "main", "session_id": null, "project_root": null}));
    page.message(|m| m["kind"] == "page_state" && m["data"]["welcome"]["ask_name"] == true).await;
    assert_eq!(w.api.post("/api/welcome/act", name).await["done"], true);
    let r = record(&w);
    assert_eq!(r["round2"]["name_step"], "answered", "{r}");
    assert!(!r.to_string().contains("小林"), "the name is the account's, not the welcome record's");
    // The name follows the interface that reads it.
    let name = w.api.get("/api/user/name").await;
    assert_eq!(name["name"], "小林", "{name}");
}

/// A new Mac fetches memory's model for minutes. A line sent meanwhile is
/// answered: her search says memory is getting ready — no failed row, and no
/// "nothing found" — and a second one holds the turn no longer. What she
/// saved meanwhile is found once the model is there.
#[tokio::test]
async fn a_first_line_while_memory_loads_is_answered_with_no_failed_row() {
    let search = |q: &str| tool("mcp__memory__memory_search", json!({ "query": q }));
    let script = vec![
        search("sleep and exams"),
        search("exam on Friday"),
        tool("mcp__memory__memory_add", json!({ "content": "Alex has an exam on Friday", "type": "fact", "from": "user" })),
        text("That is rough before an exam."),
        search("exam on Friday"),
        text("Friday, you said."),
    ];
    let setup = Setup { fixture: Some("fresh"), ..Setup::default() }.script(Agent::Ling, script);
    let w = World::start_with_home(setup, hold_model).await;

    let mark = w.engine.mark();
    let sent = chat(&w, None, json!({ "message": "I slept badly, and I have an exam on Friday" })).await;
    let sid = sent["session_id"].as_str().unwrap_or_else(|| panic!("no chat made: {sent}")).to_string();
    w.finish_run(&sid, Agent::Ling, mark).await;
    let rows = w.rows(&sid);
    assert!(rows.iter().any(|r| r.said_by("ling") == Some("That is rough before an exam.")), "no answer: {rows:#?}");
    assert!(rows.iter().all(|r| !r.failed), "a failed row: {rows:#?}");
    let calls = w.model.calls_of(Agent::Ling);
    assert!(calls[0].text().contains(ling_mem::call::getting_ready::RECALL_LINE), "the turn's recall said nothing");
    let read = calls[3].text();
    assert_eq!(read.matches("getting_ready").count(), 2, "each search says it: {read}");
    assert!(!read.contains("Memory is warming up"), "{read}");

    if !embedder_available() {
        return crate::support::skipped("a_first_line_while_memory_loads… (once loaded)", "no embedding model");
    }
    release_model(&w.home);
    w.memory.until_loaded().await;
    let mark = w.engine.mark();
    chat(&w, Some(&sid), json!({ "message": "When is my exam again?" })).await;
    w.finish_run(&sid, Agent::Ling, mark).await;
    let calls = w.model.calls_of(Agent::Ling);
    let found = calls.last().expect("a call").thread();
    let (_, answer) = found.last().expect("the search's answer");
    assert!(answer.contains("Alex has an exam on Friday") && !answer.contains("getting_ready"), "{answer}");
}
