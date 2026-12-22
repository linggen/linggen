//! Settings → Agents: a saved agent file reaches the chats that are open.

use crate::support::model::Agent;
use crate::support::{text, Setup, World};
use serde_json::json;

const NEW_LINE: &str = "Always sign with the word heron-lantern.";

/// The person edits Ling's file while a chat is open: its next turn is told
/// the new text, and still knows what was said before.
#[tokio::test]
async fn a_saved_agent_file_reaches_an_open_chat_at_its_next_turn() {
    let w =
        World::start(Setup::default().script(Agent::Ling, vec![text("First."), text("Second.")]))
            .await;
    let root = w.work();
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    w.turn(&sid, &root, "the ferry leaves at nine", Agent::Ling)
        .await;

    let q = urlencoding::encode(&root).into_owned();
    let files = w
        .api
        .get(&format!("/api/agent-files?project_root={q}"))
        .await;
    let path = files
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["agent_id"] == "ling")
        .expect("Ling's file")["path"]
        .as_str()
        .unwrap()
        .to_string();
    let file = w
        .api
        .get(&format!(
            "/api/agent-file?project_root={q}&path={}",
            urlencoding::encode(&path)
        ))
        .await;
    let content = format!("{}\n\n{NEW_LINE}\n", file["content"].as_str().unwrap());
    w.api
        .post(
            "/api/agent-file",
            json!({"project_root": root, "path": path, "content": content}),
        )
        .await;

    w.turn(&sid, &root, "when does it leave?", Agent::Ling)
        .await;
    let calls = w.model.calls_of(Agent::Ling);
    assert_eq!(calls.len(), 2);
    assert!(!calls[0].body.to_string().contains(NEW_LINE));
    let next = calls[1].body.to_string();
    assert!(
        next.contains(NEW_LINE),
        "the open chat still runs on the old file"
    );
    assert!(
        next.contains("the ferry leaves at nine"),
        "the chat lost its history"
    );
}
