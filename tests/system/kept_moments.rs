//! Waiting news outlives a restart (doc/agent-spec.md § App moments): a
//! moment its app keeps past the default quarter hour is on disk while it
//! waits, and the engine after a restart tells it; a moment of minutes is
//! never written. The incident of 2026-12-19: the ripe herbs were handed
//! over five seconds before a restart, and the word never came.

use crate::support::model::Agent;
use crate::support::{say, text, Setup, World};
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

/// An app learns whether its news was really said (`about`): a wake that said
/// nothing leaves the key open and the news may be offered again; one that
/// spoke is answered as said, still so after a restart.
#[tokio::test]
async fn an_app_is_told_which_of_its_news_was_said() {
    let setup = Setup::default().script(Agent::Yinyue, vec![text("SILENT"), say("Your herbs are ripe.")]);
    let mut w = World::start(setup).await;
    let news = json!({"app": "dice", "text": HERBS, "big": true, "news": true, "keep": 3600, "about": ["0@day"]});
    let beat = json!({"surface": "main-ui", "focused": true, "typing": false, "idle_ms": 200_000, "app": "dice"});
    let queued = json!({"queued": true, "said": []});

    // Shown right now, so each is told at once, whatever was said before it.
    let mut now = news.clone();
    now["now"] = json!(true);
    for _ in 0..2 {
        w.api.post("/api/presence", beat.clone()).await;
        let mark = w.mark();
        assert_eq!(w.api.post("/api/yinyue/event", now.clone()).await, queued);
        w.wait_agent(Agent::Yinyue, mark).await;
        // The wake is over once the engine has read her reply.
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
    let told = json!({"queued": false, "said": ["0@day"]});
    assert_eq!(w.api.post("/api/yinyue/event", news.clone()).await, told);
    w.engine.restart(&w.home).await;
    assert_eq!(w.api.post("/api/yinyue/event", news.clone()).await, told);

    // Keys that cannot be kept are refused, never dropped.
    let mut long = news;
    long["about"] = json!(["k".repeat(81)]);
    assert_eq!(w.api.post_with_status("/api/yinyue/event", long).await.0, 400);
}

/// One tap opens one window: a page that opens the app itself (`here`) only
/// learns its address, and no other window is told to open it too.
#[tokio::test]
async fn a_tap_that_opens_the_app_itself_tells_no_other_window() {
    let w = World::start(Setup::default()).await;
    let launches = |events: &[serde_json::Value]| events.iter().filter(|e| e["kind"] == "app_launched").count();
    let ask = |here: bool| json!({"skill": "dice", "here": here});

    let (status, page) = w.api.post_with_status("/api/apps/launch", ask(true)).await;
    assert_eq!((status, page["url"].as_str()), (200, Some("/apps/dice/index.html")), "{page}");
    // Asked without it, the windows are told; that this is the only one says
    // the first was not.
    let (status, _) = w.api.post_with_status("/api/apps/launch", ask(false)).await;
    assert_eq!(status, 200);
    let events = w.events_when(|e| launches(e) > 0).await;
    assert_eq!(launches(&events), 1, "{events:?}");
}
