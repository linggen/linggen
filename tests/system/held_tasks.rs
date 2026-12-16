//! A run that would end while its session still holds `active` tasks is told
//! once, as one more turn (`engine/held_tasks.rs`; doc/memory-spec.md § tasks,
//! the Claim bullet's "Stop reminder"). A run holding none ends as before.

use crate::support::model::Agent;
use crate::support::{text, tool, Setup, World};
use serde_json::{json, Value};

const REMINDER: &str = "You still hold these tasks as active";

fn agent_run(args: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "agent_run", "arguments": args}})
}

async fn run(w: &World) -> String {
    let ran = w
        .api
        .post("/mcp", agent_run(json!({"prompt": "Do the work.", "write_dir": w.work(), "work": "none"})))
        .await;
    ran["result"]["content"][0]["text"].as_str().unwrap_or_else(|| panic!("{ran}")).to_string()
}

/// The run's session took a task `active`: when its model would end the turn
/// it is handed the store's reminder as one more turn, the reply to that is
/// the run's result, and the reminder is not sent a second time.
#[tokio::test]
async fn a_run_ending_with_an_active_task_is_told_once() {
    if !crate::support::memory::embedder_available() {
        crate::support::skipped("a_run_ending_with_an_active_task_is_told_once", "no embedding model");
        return;
    }
    let w = World::start(Setup { embedder: true, ..Setup::default() }.script(
        Agent::Ling,
        vec![
            tool(
                "mcp__memory__memory_add",
                json!({"content": "Weigh the hives\n[2026-12-16] started", "status": "active"}),
            ),
            text("Started the weighing."),
            text("Left it active, it goes on."),
        ],
    ))
    .await;

    assert_eq!(run(&w).await, "Left it active, it goes on.");

    let calls = w.model.calls_of(Agent::Ling);
    assert_eq!(calls.len(), 3, "one more turn, once: {}", calls.len());
    let told = calls[2].last_user();
    assert!(told.contains(REMINDER) && told.contains("Weigh the hives"), "{told}");
    assert!(!calls[1].last_user().contains(REMINDER), "told before it ended");
    w.assert_all_scripted();
}

/// Nothing held: the run ends on its first reply, no turn added.
#[tokio::test]
async fn a_run_holding_no_task_ends_as_before() {
    let w = World::start(Setup::default().script(Agent::Ling, vec![text("Nothing to track.")])).await;

    assert_eq!(run(&w).await, "Nothing to track.");

    assert_eq!(w.model.calls_of(Agent::Ling).len(), 1);
    w.assert_all_scripted();
}
