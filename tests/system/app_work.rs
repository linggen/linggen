//! Work an app's tool only starts (doc/background-tasks-spec.md § App work):
//! the worker's report reaches the agent that asked, in the session it asked
//! in, as a turn of its own; nobody else's report does, and no one is told
//! once the session is cleared or carries another account.
//!
//! The app is a made-up fixture: its worker is a detached shell that waits
//! for a file, then reports.

use crate::app_index::install_app;
use crate::support::engine::RunEnd;
use crate::support::model::Agent;
use crate::support::{text, tool, Setup, World};
use serde_json::json;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn dir(w: &World) -> PathBuf {
    w.home.linggen_home().join("skills/jukebox")
}

/// An app whose Fetch keeps its handle and leaves a worker waiting for `go`.
async fn install(w: &World) {
    std::fs::create_dir_all(dir(w)).unwrap();
    let script = format!(
        "cd \"{dir}\"\nprintf '%s' \"$LINGGEN_WORK\" > handle\n\
         if [ -z \"$LINGGEN_WORK\" ]; then echo '{{\"on_the_way\": 1}}'; exit 0; fi\n\
         nohup sh -c 'while [ ! -e go ]; do sleep 0.1; done; curl -s -o answer -X POST {base}/api/tasks/end \
         -H \"Content-Type: application/json\" -d \"{{\\\"work\\\":\\\"$LINGGEN_WORK\\\",\\\"done\\\":[\\\"Rain.mp3\\\"],\\\"failed\\\":[\\\"Snow: not found\\\"]}}\"; touch reported' \
         >/dev/null 2>&1 &\necho '{{\"on_the_way\": 2}}'\n",
        dir = dir(w).display(),
        base = w.engine.base_url(),
    );
    std::fs::write(dir(w).join("fetch.sh"), script).unwrap();
    let fetch = "  - name: Fetch\n    description: Fetch songs.\n    cmd: \"bash $SKILL_DIR/fetch.sh\"\n    tier: edit\n    ends_later: on_the_way\n    args: {}\n";
    install_app(w, "jukebox", "Plays music on this Mac.", fetch).await;
}

async fn world() -> World {
    let w = World::start(Setup::default().script(
        Agent::Ling,
        vec![
            tool(
                "AppTool",
                json!({"app": "jukebox", "tool": "Fetch", "args": {}}),
            ),
            text("On its way."),
            text("Rain is here."),
        ],
    ))
    .await;
    install(&w).await;
    w
}

async fn ask(w: &World) -> String {
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    let mark = w.mark();
    w.api.chat(&sid, &w.work(), "Get me Rain and Snow").await;
    if let RunEnd::Asked(ask) = w.wait_run(&sid, Agent::Ling, mark).await {
        w.api.answer(&ask, "grant:all").await;
        w.finish_run(&sid, Agent::Ling, mark).await;
    }
    sid
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn calls(w: &World) -> usize {
    w.model.calls_of(Agent::Ling).len()
}

/// Let the worker report, and wait until it has.
async fn worker_reports(w: &World) {
    std::fs::write(dir(w).join("go"), "").unwrap();
    until("the worker's report", || dir(w).join("reported").exists()).await;
}

#[tokio::test]
async fn the_end_of_an_apps_work_is_a_turn_of_the_agent_that_asked() {
    let w = world().await;
    ask(&w).await;
    assert_eq!(calls(&w), 2, "the work goes on; the turn has ended");
    let made_up = json!({"work": "00000000000000000000000000000000", "done": ["Fog.mp3"]});
    assert_eq!(w.api.post_status("/api/tasks/end", made_up).await, 404);

    worker_reports(&w).await;
    until("the end told", || calls(&w) == 3).await;
    let told = w.model.calls_of(Agent::Ling)[2].last_user();
    assert!(
        told.contains("Work you started with jukebox: Fetch"),
        "{told}"
    );
    assert!(
        told.contains("- \"Rain.mp3\"") && told.contains("- \"Snow: not found\""),
        "{told}"
    );

    let handle = std::fs::read_to_string(dir(&w).join("handle")).unwrap();
    assert_eq!(handle.len(), 32);
    assert_eq!(
        w.api
            .post_status(
                "/api/tasks/end",
                json!({"work": handle, "done": ["Fog.mp3"]})
            )
            .await,
        404
    );
    w.assert_all_scripted();
}

/// The page's door runs the same tool with no handle: its call starts no turn.
#[tokio::test]
async fn a_pages_own_call_starts_no_turn() {
    let w = World::start(Setup::default()).await;
    install(&w).await;
    let ran = w
        .api
        .post("/api/skills/jukebox/tools/Fetch", json!({}))
        .await;
    assert_eq!(ran["exit_code"], 0, "{ran}");
    assert_eq!(std::fs::read_to_string(dir(&w).join("handle")).unwrap(), "");
}

#[tokio::test]
async fn a_cleared_session_is_told_nothing() {
    let w = world().await;
    let sid = ask(&w).await;
    w.api
        .post(
            "/api/chat/clear",
            json!({"project_root": w.work(), "session_id": sid}),
        )
        .await;
    worker_reports(&w).await;
    assert!(std::fs::read_to_string(dir(&w).join("answer"))
        .unwrap()
        .contains("no_such_work"));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(calls(&w), 2);
}

#[tokio::test]
async fn work_of_an_account_no_longer_signed_in_here_is_told_to_no_one() {
    let w = world().await;
    ask(&w).await;
    std::fs::write(
        w.home.linggen_home().join("account.toml"),
        "api_token = 'tok-b'\nuser_id = 'u-b'\n",
    )
    .unwrap();
    worker_reports(&w).await;
    until("the end refused", || {
        w.engine
            .log()
            .contains("carries another account now; told to no one")
    })
    .await;
    assert_eq!(calls(&w), 2);
}
