//! A device that reads slower than the engine writes loses events: it is
//! told to load its chat again once it has caught up (`rtc/peer`, `behind`).

use std::time::Duration;

use serde_json::json;

use crate::support::engine::RunEnd;
use crate::support::model::Agent;
use crate::support::peer::Peer;
use crate::support::{text, tool, Setup, World};

/// The device stops reading while a command prints far more lines than the
/// engine holds for one device; the reply comes in that time. When it reads
/// again it is told what it missed is to be loaded, and the load has it.
#[tokio::test]
async fn a_device_that_fell_behind_is_told_to_load_its_chat_again() {
    let w = World::start(Setup::default().script(
        Agent::Ling,
        vec![
            tool("Bash", json!({"cmd": "seq 1 20000"})),
            text("Counted to the end."),
        ],
    ))
    .await;
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    let mut device = Peer::connect(&w.engine.base_url(), None).await;
    device.send(json!({"type": "set_view_context", "view": "main", "session_id": sid, "project_root": w.work()}));
    device.open_session(&sid).await;

    let mark = w.mark();
    w.api.chat(&sid, &w.work(), "count").await;
    if let RunEnd::Asked(ask) = w.wait_run(&sid, Agent::Ling, mark).await {
        w.api.answer(&ask, "grant:all").await;
        w.finish_run(&sid, Agent::Ling, mark).await;
    }
    let told = device
        .heard_within(Duration::from_secs(60), |m| {
            m["kind"] == "run" && m["phase"] == "resync"
        })
        .await;
    assert!(told, "the device missed events and was never told");
    let history = w.api.history(&sid, &w.work()).await.to_string();
    assert!(history.contains("Counted to the end."), "{history}");
}
