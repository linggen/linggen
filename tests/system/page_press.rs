//! Ling presses a button of an app's open page (`press:`, doc/skill-spec.md
//! § A button of the page): asked by typing or in a live talk, the page's own
//! word is what she is told. This test plays the page.
//!
//! The app is a made-up fixture installed by its test.

use crate::app_index::install_app_with;
use crate::support::model::Agent;
use crate::support::{text, tool, Setup, World};
use serde_json::{json, Value};

const DOOR: &str = "/api/apps/player/presses";

/// An app with a page and one button of it she may press.
async fn install_player(w: &World) {
    let front = "live:\n  instant: [Begin]\napp:\n  launcher: web\n  entry: index.html\n";
    let begin = "  - name: Begin\n    description: Begin on the page.\n    press: begin\n    tier: edit\n    timeout_ms: 5000\n    args:\n      what:\n        type: string\n        description: What to begin.\n";
    install_app_with(w, "player", "Plays music on this Mac.", front, begin).await;
}

/// Stand as the open page until a press comes, and answer it.
async fn page_answers(w: &World, done: bool, said: &str) -> Value {
    for _ in 0..5 {
        let got = w.api.post(DOOR, json!({"page": "p1", "front": true})).await;
        if got["press"].is_null() {
            continue;
        }
        let answer = json!({"id": got["press"]["id"], "done": done, "said": said});
        let heard = w.api.post(&format!("{DOOR}/answer"), answer).await;
        assert_eq!(heard, json!({"heard": true}));
        return got["press"].clone();
    }
    panic!("no press came");
}

#[tokio::test]
async fn a_typed_ask_presses_the_page_and_its_word_is_what_she_is_told() {
    let begin = || {
        tool(
            "use_tool",
            json!({"name": "player/Begin", "args": {"what": "jazz"}}),
        )
    };
    let script = vec![begin(), text("It runs."), begin(), text("It could not.")];
    let w = World::start(Setup::default().script(Agent::Ling, script)).await;
    install_player(&w).await;
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    let work = w.work();
    for (done, said) in [
        (true, "The song runs."),
        (false, "This page has no sound yet."),
    ] {
        let turn = w.turn(&sid, &work, "Begin the music.", Agent::Ling);
        let (_, press) = tokio::join!(turn, page_answers(&w, done, said));
        assert_eq!(
            (&press["button"], &press["args"]),
            (&json!("begin"), &json!({"what": "jazz"}))
        );
    }
    let calls = w.model.calls_of(Agent::Ling);
    assert!(
        calls[1].text().contains("The song runs."),
        "{}",
        calls[1].text()
    );
    assert!(
        calls[3]
            .text()
            .contains("not done: This page has no sound yet."),
        "{}",
        calls[3].text()
    );
    assert!(!calls[3].text().contains("try again"), "a no is no broken call");
    w.assert_all_scripted();
}

#[tokio::test]
async fn a_voice_at_home_presses_it_herself() {
    let w = World::start(Setup::default()).await;
    install_player(&w).await;
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    let opened = w
        .api
        .post("/api/live/open", json!({"session_id": sid}))
        .await;
    let hers = opened["tools"].as_array().unwrap();
    assert!(hers.iter().any(|t| t["name"] == "Begin"), "{opened}");
    let call = json!({"session_id": sid, "talk": opened["talk"], "id": "c1", "name": "Begin", "args": {"what": "figs"}});
    let (answered, press) = tokio::join!(
        w.api.post("/api/live/call", call),
        page_answers(&w, true, "The song runs.")
    );
    assert_eq!(press["args"], json!({"what": "figs"}));
    assert_eq!(answered["state"], "done", "{answered}");
    assert!(
        answered["result"]
            .as_str()
            .unwrap()
            .contains("The song runs."),
        "{answered}"
    );
    w.api
        .post(
            "/api/live/end",
            json!({"session_id": sid, "talk": opened["talk"]}),
        )
        .await;
}

/// Only this Mac's own page stands: one that came through the tunnel, or the
/// LAN, gets no press and answers none.
#[tokio::test]
async fn a_page_from_elsewhere_stands_for_nothing() {
    let w = World::start(Setup {
        lan: true,
        ..Default::default()
    })
    .await;
    install_player(&w).await;
    let client = reqwest::Client::new();
    let lan = format!(
        "http://{}:{}",
        crate::person_lan::lan_address(),
        w.engine.port
    );
    let stands = json!({"page": "p1", "front": true});
    let answers = json!({"id": "x", "done": true, "said": "done"});
    for (door, body) in [
        (DOOR.to_string(), stands.clone()),
        (format!("{DOOR}/answer"), answers),
    ] {
        let tunnelled = client
            .post(format!("{}{door}", w.engine.base_url()))
            .header("x-linggen-tunnel", "owner")
            .json(&body);
        assert_eq!(
            tunnelled.send().await.unwrap().status().as_u16(),
            403,
            "{door} through the tunnel"
        );
        let near = client
            .post(format!("{lan}{door}"))
            .json(&body)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16();
        assert!(near == 401 || near == 403, "{door} over the LAN: {near}");
    }
    assert_eq!(
        w.api.post_status("/api/apps/nothing/presses", stands).await,
        404
    );
}
