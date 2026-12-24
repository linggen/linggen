//! A tool's card (doc/skill-spec.md § A tool that brings a card): asked by a
//! person, it stands beside her words, live and after a reload, and no model
//! is sent it, hers or an outside agent's.

use crate::app_index::install_app;
use crate::support::model::Agent;
use crate::support::{text, tool, Setup, World};
use serde_json::{json, Value};

/// An app whose one read answers a figure and a card of it.
async fn install_ledger(w: &World) {
    let answer = json!({ "spend": 982, "card": {
        "title": "Dec 2026", "view": "2026-12",
        "groups": [{ "figures": [{ "label": "DRAWN", "amount": "$982" }] }],
    }});
    let tools = format!(
        "  - name: Month\n    description: The month.\n    cmd: |\n      echo '{answer}'\n    tier: read\n    reach: anywhere\n    card: figures\n"
    );
    install_app(w, "ledger", "Keeps the money.", &tools).await;
}

fn month() -> Value {
    json!({ "app": "ledger", "tool": "Month", "args": {} })
}

#[tokio::test]
async fn a_persons_question_brings_the_card_live_and_after_a_reload() {
    let w = World::start(Setup::default().script(
        Agent::Ling,
        vec![
            tool("AppTool", month()),
            tool("AppTool", month()),
            text("$982 so far."),
        ],
    ))
    .await;
    install_ledger(&w).await;
    let sid = w.api.create_session(json!({ "title": "t" })).await;
    w.turn(&sid, &w.work(), "Where did my money go?", Agent::Ling)
        .await;

    let history = w.api.history(&sid, &w.work()).await;
    let calls: Vec<Value> = history["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m[0]["tools"].as_array().cloned())
        .flatten()
        .collect();
    assert_eq!(calls.len(), 2, "{history}");
    assert_eq!(calls[0]["card"]["app"], "ledger");
    assert_eq!(
        calls[0]["card"]["body"]["groups"][0]["figures"][0]["amount"],
        "$982"
    );
    assert_eq!(calls[1].get("card"), None, "read twice, it stands once");

    let cards = |events: &[Value]| -> Vec<Value> {
        events
            .iter()
            .filter_map(|e| e["data"].get("card").cloned())
            .collect()
    };
    let events = w.events_when(|e| !cards(e).is_empty()).await;
    assert_eq!(
        cards(&events),
        [calls[0]["card"].clone()],
        "the live block has the same"
    );

    let sent = w
        .model
        .calls_of(Agent::Ling)
        .last()
        .unwrap()
        .body
        .to_string();
    assert!(
        sent.contains("982") && !sent.contains("DRAWN"),
        "the model reads the figure alone: {sent}"
    );
    assert!(
        sent.contains("A card beside your words"),
        "and is told that it stands"
    );
    w.assert_all_scripted();
}

#[tokio::test]
async fn an_outside_agent_is_not_sent_the_card() {
    let w = World::start(Setup::default()).await;
    install_ledger(&w).await;
    let args = json!({ "op": "call", "app": "ledger", "action": "Month", "args": {} });
    let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "app", "arguments": args } });
    let said = w.api.post("/mcp", call).await.to_string();
    assert!(said.contains("982") && !said.contains("DRAWN"), "{said}");
}
