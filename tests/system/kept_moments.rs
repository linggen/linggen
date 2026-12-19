//! Waiting news outlives a restart (doc/agent-spec.md § App moments): a
//! moment its app keeps past the default quarter hour is on disk while it
//! waits, and the engine after a restart tells it; a moment of minutes is
//! never written. The incident of 2026-12-19: the ripe herbs were handed
//! over five seconds before a restart, and the word never came.

use crate::support::model::Agent;
use crate::support::{say, Setup, World};
use serde_json::json;

const HERBS: &str = "The herbs on the terrace are ripe.";

fn kept_file(w: &World) -> std::path::PathBuf {
    w.home.linggen_home().join("moments").join("moments.json")
}

#[tokio::test]
async fn news_handed_over_before_a_restart_is_told_after_it() {
    let setup = Setup::default().script(Agent::Yinyue, vec![say("Your herbs are ripe.")]);
    let mut w = World::start(setup).await;
    // A moment of minutes: never written.
    let passing = json!({"app": "dice", "text": "The dice rolled a six."});
    assert_eq!(w.api.post("/api/yinyue/event", passing).await, json!("ok"));
    assert!(!kept_file(&w).exists(), "a moment of minutes was written");
    // No one at the screen: the news waits, and is on disk while it does.
    let news = json!({"app": "dice", "text": HERBS, "big": true, "news": true, "keep": 6 * 3600});
    assert_eq!(w.api.post("/api/yinyue/event", news).await, json!("ok"));
    let kept = std::fs::read_to_string(kept_file(&w)).expect("the news is kept");
    assert!(kept.contains(HERBS) && !kept.contains("rolled a six"), "{kept}");

    w.engine.restart(&w.home).await;
    let mark = w.mark();
    let beat = json!({"surface": "main-ui", "focused": true, "typing": false, "idle_ms": 10_000, "app": "dice"});
    w.api.post("/api/presence", beat).await;
    w.wait_agent(Agent::Yinyue, mark).await;
    let call = w.model.calls_of(Agent::Yinyue).pop().expect("her wake");
    let told = call.text();
    assert!(told.contains(HERBS), "the news was not told after the restart");
    assert!(!told.contains("rolled a six"), "the moment of minutes outlived the restart");
    assert!(!kept_file(&w).exists(), "taken by her wake, it is gone from disk");
}
