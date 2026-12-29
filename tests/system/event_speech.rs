//! A turn the engine started for her shows only what she chose to say: one
//! `<say>…</say>` that is the last thing she wrote. Anything else — bare
//! prose, the reason she is silent, a broken envelope — reaches no thread,
//! no live event and no voice. Driven through three wakes that run end to
//! end: a look-again note, an unasked app moment, and a mission's fault.

use crate::missions::{beat_present, failing_run_script, install_beacon, pet_lines, run_once, set_exit};
use crate::notes::{she_writes_the_note, spoken, the_clock_moves};
use crate::support::model::{Agent, Reply};
use crate::support::{say, text, Setup, World};
use serde_json::json;
use std::time::Duration;

/// What she writes in the turn, and why none of it may reach anyone.
fn unspoken() -> [(&'static str, &'static str); 4] {
    [
        ("bare prose", "BARE-PROSE the parcel comes tomorrow."),
        ("a reason for silence", "他不在，先不说。 WHY-SILENT"),
        ("an unclosed envelope", "<say>UNCLOSED-LINE the parcel"),
        ("text after the envelope", "<say>AFTER-LINE</say> and then more words"),
    ]
}

/// Every row of every session's thread, as one text.
fn every_row(w: &World) -> String {
    let dir = w.home.linggen_home().join("sessions");
    let mut all = String::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path().join("messages.jsonl");
        all.push_str(&std::fs::read_to_string(path).unwrap_or_default());
    }
    all
}

fn marker(reply: &str) -> &str {
    ["BARE-PROSE", "WHY-SILENT", "UNCLOSED-LINE", "AFTER-LINE"]
        .into_iter()
        .find(|m| reply.contains(m))
        .expect("a marker")
}

fn nothing_shown(w: &World, why: &str, reply: &str) {
    let m = marker(reply);
    assert!(!every_row(w).contains(m), "{why}: reached a thread");
    let events = serde_json::to_string(&w.events()).unwrap();
    assert!(!events.contains(m), "{why}: reached a live event");
}

#[tokio::test]
async fn a_woken_note_that_does_not_use_the_envelope_says_nothing() {
    for (why, reply) in unspoken() {
        let w = World::start(crate::notes::script(text(reply))).await;
        she_writes_the_note(&w).await;
        let mark = w.mark();
        the_clock_moves(&w);
        w.wait_agent(Agent::Yinyue, mark).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        nothing_shown(&w, why, reply);
        assert_eq!(spoken(&w), ["Noted."], "{why}: a line was spoken");
    }
}

#[tokio::test]
async fn thinking_then_one_final_envelope_speaks_exactly_that_line_once() {
    let reply = "He is away. Let me think. <say>The parcel comes tomorrow.</say>";
    let w = World::start(crate::notes::script(text(reply))).await;
    she_writes_the_note(&w).await;
    let mark = w.mark();
    the_clock_moves(&w);
    w.wait_agent(Agent::Yinyue, mark).await;
    w.events_when(|e| e.iter().any(|x| x["kind"] == "pet_speak" && x["text"] == "The parcel comes tomorrow.")).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let said = spoken(&w);
    let line = "The parcel comes tomorrow.";
    assert_eq!(said.iter().filter(|s| *s == line).count(), 1, "{said:?}");
    let rows = every_row(&w);
    assert_eq!(rows.matches(line).count(), 1, "one row for the line: {rows}");
    assert!(!rows.contains("Let me think"), "her thinking reached a thread");
}

async fn dice_in_front(w: &World) {
    let body = json!({"surface": "main-ui", "focused": true, "typing": false, "idle_ms": 10_000, "app": "dice"});
    w.api.post("/api/presence", body).await;
}

#[tokio::test]
async fn an_app_moment_answered_without_the_envelope_says_nothing() {
    for (why, reply) in unspoken() {
        let setup = Setup::default().script(Agent::Yinyue, vec![text(reply)]);
        let w = World::start(setup).await;
        let mark = w.mark();
        dice_in_front(&w).await;
        let moment = json!({"app": "dice", "text": "The dice came up snake eyes.", "big": true});
        w.api.post("/api/yinyue/event", moment).await;
        w.wait_agent(Agent::Yinyue, mark).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        nothing_shown(&w, why, reply);
        assert!(spoken(&w).is_empty(), "{why}: {:?}", spoken(&w));
    }
}

#[tokio::test]
async fn a_fault_answered_without_the_envelope_says_nothing() {
    for (why, reply) in unspoken() {
        let setup = failing_run_script_with(vec![text(reply)]);
        let w = World::start(setup).await;
        install_beacon(&w.home.linggen_home().join("skills"));
        w.api.post("/api/skills/reload", json!({})).await;
        set_exit(&w, 3);
        beat_present(&w).await;
        let mark = w.mark();
        run_once(&w).await;
        w.wait_agent(Agent::Yinyue, mark).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        nothing_shown(&w, why, reply);
        assert!(pet_lines(&w).is_empty(), "{why}: {:?}", pet_lines(&w));
    }
}

/// The mission script, with her replies chosen.
fn failing_run_script_with(replies: Vec<Reply>) -> Setup {
    let _ = failing_run_script;
    Setup::default()
        .script(
            Agent::Ling,
            vec![
                crate::support::tool("Ping", json!({})),
                text("The lamp check did not complete. DONE"),
            ],
        )
        .script(Agent::Yinyue, replies)
}

#[tokio::test]
async fn a_person_started_turn_is_shown_as_it_always_was() {
    let w = World::start(Setup::default().script(Agent::Yinyue, vec![text("Here, with you.")])).await;
    let mark = w.mark();
    w.api.post("/api/yinyue/chat", json!({"text": "Are you there?"})).await;
    w.wait_agent(Agent::Yinyue, mark).await;
    w.events_when(|e| e.iter().any(|x| x["kind"] == "pet_speak")).await;
    assert_eq!(spoken(&w), ["Here, with you."]);
    let _ = say("unused");
}

/// A host on an old plugin calls the engine: the condition `old-plugin` is
/// there to be told.
pub(crate) async fn an_old_plugin_calls(w: &World) {
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "memory_list", "arguments": {}}});
    let host = reqwest::Client::builder().user_agent("codex_cli_rs/0.167.0").build().unwrap();
    let url = format!("{}/mcp", w.engine.base_url());
    host.post(url).json(&call).send().await.unwrap();
}

pub(crate) fn conditions_told(w: &World) -> String {
    std::fs::read_to_string(w.home.linggen_home().join("activity/conditions.json")).unwrap_or_default()
}

/// Wait until `topic` is marked told. Its line goes out first and the mark is
/// written right after (`resident::triggers::deliver`: published, then
/// `conditions::spoken` — told only once the line is out), so a read straight
/// after the line's event can come before the write.
pub(crate) async fn told_after_its_line(w: &World, topic: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !conditions_told(w).contains(topic) {
        assert!(std::time::Instant::now() < deadline, "{topic} was never marked told: {}", conditions_told(w));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A condition waits for a page: with none in front there is no model call
/// and nothing told; when one comes to the front she is woken once, her line
/// is shown and the condition is told — then never again at that level.
#[tokio::test]
async fn a_condition_waits_for_a_page_is_told_once_and_not_again() {
    let setup = Setup {
        env: vec![("LINGGEN_AMBIENT_SECS", "3".to_string())],
        ..Setup::default()
    }
    .script(Agent::Yinyue, vec![text("Hello."), say("Your Codex plugin is old. Update it."), say("SECOND-LINE")]);
    let w = World::start(setup).await;
    // She has been met: a chat of her own.
    let mark = w.mark();
    w.api.post("/api/yinyue/chat", json!({"text": "Hello"})).await;
    w.wait_agent(Agent::Yinyue, mark).await;
    let before = w.model.calls_of(Agent::Yinyue).len();
    an_old_plugin_calls(&w).await;

    // No page in front: several glances pass; no call, nothing told.
    let away = json!({"surface": "main-ui", "focused": false, "typing": false, "idle_ms": 900_000});
    w.api.post("/api/presence", away).await;
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(w.model.calls_of(Agent::Yinyue).len(), before, "a model call with nothing in front");
    assert!(!conditions_told(&w).contains("old-plugin"), "told to no one: {}", conditions_told(&w));

    // A page comes to the front: one line, told.
    let mark = w.mark();
    beat_present(&w).await;
    w.wait_agent(Agent::Yinyue, mark).await;
    let line = "Your Codex plugin is old. Update it.";
    w.events_when(|e| e.iter().any(|x| x["kind"] == "pet_speak" && x["text"] == line)).await;
    told_after_its_line(&w, "old-plugin").await;
    let spoke = spoken(&w).iter().filter(|s| *s == line).count();
    assert_eq!(spoke, 1, "{:?}", spoken(&w));

    // Several glances later, still in front: not said again.
    tokio::time::sleep(Duration::from_secs(10)).await;
    beat_present(&w).await;
    tokio::time::sleep(Duration::from_secs(6)).await;
    // The glances go on as quiet moments; the condition is not raised again.
    let raised = |c: &crate::support::model::Call| {
        let thread = c.thread();
        let last = thread.iter().rev().find(|(role, _)| role == "user");
        last.is_some_and(|(_, t)| t.contains("Something crossed a line"))
    };
    let kickoffs = w.model.calls_of(Agent::Yinyue).iter().filter(|c| raised(c)).count();
    assert_eq!(kickoffs, 1, "a told condition was raised again");
}

/// She was woken for it with a page in front and stayed silent: it is not
/// told, and stays due.
#[tokio::test]
async fn a_condition_she_stays_silent_on_is_not_told() {
    let setup = Setup {
        env: vec![("LINGGEN_AMBIENT_SECS", "3".to_string())],
        ..Setup::default()
    }
    .script(Agent::Yinyue, vec![text("Hello."), text("他不在，先不说。 WHY-SILENT")]);
    let w = World::start(setup).await;
    let mark = w.mark();
    w.api.post("/api/yinyue/chat", json!({"text": "Hello"})).await;
    w.wait_agent(Agent::Yinyue, mark).await;
    an_old_plugin_calls(&w).await;
    let mark = w.mark();
    beat_present(&w).await;
    w.wait_agent(Agent::Yinyue, mark).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!conditions_told(&w).contains("\"old-plugin\""), "{}", conditions_told(&w));
    assert!(!every_row(&w).contains("WHY-SILENT"), "her reason reached a thread");
    assert_eq!(spoken(&w), ["Hello."]);
}

/// A condition is told only where its line and buttons are drawn: with only
/// an app's page in front (it draws no bubble of hers) there is no model call
/// and nothing told; with the main page in front there is one line, as text
/// only, and it is told.
#[tokio::test]
async fn a_condition_is_told_only_where_her_line_is_drawn() {
    let setup = Setup {
        env: vec![("LINGGEN_AMBIENT_SECS", "3".to_string())],
        ..Setup::default()
    }
    .script(Agent::Yinyue, vec![text("Hello."), say("Your Codex plugin is old. Update it.")]);
    let w = World::start(setup).await;
    let mark = w.mark();
    w.api.post("/api/yinyue/chat", json!({"text": "/unmute"})).await;
    w.api.post("/api/yinyue/chat", json!({"text": "Hello"})).await;
    w.wait_agent(Agent::Yinyue, mark).await;
    let before = w.model.calls_of(Agent::Yinyue).len();
    an_old_plugin_calls(&w).await;

    // Only an app's page is in front: nothing to draw her line on.
    let app = json!({"surface": "dice-page", "focused": true, "typing": false, "idle_ms": 5_000, "app": "dice"});
    for _ in 0..4 {
        w.api.post("/api/presence", app.clone()).await;
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    assert_eq!(w.model.calls_of(Agent::Yinyue).len(), before, "a model call with only an app page in front");
    assert!(!conditions_told(&w).contains("old-plugin"), "told with no bubble to show it: {}", conditions_told(&w));

    // The main page comes to the front: one line, words only, told.
    let mark = w.mark();
    beat_present(&w).await;
    w.wait_agent(Agent::Yinyue, mark).await;
    let line = "Your Codex plugin is old. Update it.";
    let events = w.events_when(|e| e.iter().any(|x| x["kind"] == "pet_speak" && x["text"] == line)).await;
    let cue = events.iter().find(|x| x["kind"] == "pet_speak" && x["text"] == line).unwrap();
    assert_eq!(cue["data"]["voice"], false, "a seen line was spoken aloud: {cue}");
    told_after_its_line(&w, "old-plugin").await;
}

/// A condition is not attempted while it cannot be published: with a turn
/// running in her thread there is no model call for it that glance; once the
/// thread is free it is raised and told.
#[tokio::test]
async fn a_condition_is_not_attempted_while_her_thread_is_busy() {
    let setup = Setup {
        env: vec![("LINGGEN_AMBIENT_SECS", "3".to_string())],
        ..Setup::default()
    }
    .script(
        Agent::Yinyue,
        vec![
            text("Hello."),
            crate::support::model::slow(text(&"y".repeat(120))),
            say("Your Codex plugin is old. Update it."),
        ],
    );
    let w = World::start(setup).await;
    let mark = w.mark();
    w.api.post("/api/yinyue/chat", json!({"text": "Hello"})).await;
    w.wait_agent(Agent::Yinyue, mark).await;
    an_old_plugin_calls(&w).await;
    beat_present(&w).await;
    // A slow answer to the person: her thread is busy for ~18 s.
    let mark = w.mark();
    w.api.post("/api/yinyue/chat", json!({"text": "Tell me a long one"})).await;
    let raised = |w: &World| {
        w.model.calls_of(Agent::Yinyue).iter().filter(|c| c.text().contains("Something crossed a line")).count()
    };
    for _ in 0..4 {
        beat_present(&w).await;
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    assert_eq!(raised(&w), 0, "a condition's model call while her thread was busy");
    w.wait_agent(Agent::Yinyue, mark).await;
    let line = "Your Codex plugin is old. Update it.";
    for _ in 0..30 {
        beat_present(&w).await;
        if w.events().iter().any(|x| x["kind"] == "pet_speak" && x["text"] == line) {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    told_after_its_line(&w, "old-plugin").await;
}

/// What the engine asks once when a reply of an engine-started turn is bare
/// text (`row_author::SAY_AGAIN`).
const ASKED_AGAIN: &str = "Nobody has seen that reply.";
const RIPE: &str = "The radishes are ripe.";

/// An unasked app moment, answered by `replies` one call after the other.
async fn a_moment_answered_by(replies: Vec<Reply>) -> World {
    let w = World::start(Setup::default().script(Agent::Yinyue, replies)).await;
    let mark = w.mark();
    dice_in_front(&w).await;
    let moment = json!({"app": "dice", "text": "The radishes ripened.", "big": true});
    w.api.post("/api/yinyue/event", moment).await;
    w.wait_agent(Agent::Yinyue, mark).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    w
}

/// She left the tags out: asked once in the same turn, her line is said once,
/// and one row keeps it.
#[tokio::test]
async fn a_bare_line_is_asked_about_once_and_said_once() {
    let w = a_moment_answered_by(vec![text(RIPE), say(RIPE), say("THIRD-LINE")]).await;
    let calls = w.model.calls_of(Agent::Yinyue);
    assert_eq!(calls.len(), 2, "one second ask");
    assert!(!calls[0].text().contains(ASKED_AGAIN));
    assert!(calls[1].last_user().contains(ASKED_AGAIN), "{:?}", calls[1].thread());
    assert_eq!(spoken(&w), [RIPE]);
    let rows = every_row(&w);
    assert_eq!(rows.matches(RIPE).count(), 1, "{rows}");
    assert!(!rows.contains(ASKED_AGAIN), "the second ask became a row");
}

/// Thinking, a silence, nothing, or a tool call after the one second ask:
/// nothing is said, no tool runs and she is not asked a third time.
#[tokio::test]
async fn a_second_reply_that_is_no_line_says_nothing_and_ends_the_turn() {
    let act = crate::support::tool("note_write", json!({"text": "SECOND-ACT"}));
    for second in [text("BARE-PROSE again: he is busy."), text("SILENT"), text(""), act] {
        let why = format!("{second:?}");
        let w = a_moment_answered_by(vec![text("BARE-PROSE he is busy."), second, say("THIRD-LINE")]).await;
        assert_eq!(w.model.calls_of(Agent::Yinyue).len(), 2, "{why}");
        nothing_shown(&w, &why, "BARE-PROSE");
        assert!(spoken(&w).is_empty(), "{why}: {:?}", spoken(&w));
        let notes = std::fs::read_to_string(w.home.linggen_home().join("notes/yinyue.json"));
        assert!(!notes.unwrap_or_default().contains("SECOND-ACT"), "a tool ran on the second ask");
    }
}

/// Her woken note is answered by `woken`; then a mission's fault wakes her on
/// the turn that carries any failure of hers held for the person. Whether one
/// of her later turns was handed such a failure.
async fn a_failure_is_held_after(woken: Vec<Reply>) -> bool {
    let first = 2 + woken.len();
    let mut hers = vec![
        crate::support::tool("note_write", json!({"text": "the parcel arrives tomorrow", "look_again": "+40m"})),
        text("Noted."),
    ];
    hers.extend(woken);
    hers.extend([say("LATER-ONE"), say("LATER-TWO")]);
    let w = World::start(failing_run_script_with(hers)).await;
    install_beacon(&w.home.linggen_home().join("skills"));
    w.api.post("/api/skills/reload", json!({})).await;
    she_writes_the_note(&w).await;
    let mark = w.mark();
    the_clock_moves(&w);
    w.wait_agent(Agent::Yinyue, mark).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    set_exit(&w, 3);
    beat_present(&w).await;
    run_once(&w).await;
    crate::notes::wait_for("a later turn of hers", || w.model.calls_of(Agent::Yinyue).len() > first).await;
    let calls = w.model.calls_of(Agent::Yinyue);
    calls[first..].iter().any(|c| c.text().contains("one of your own turns"))
}

/// A model that answers an engine-started turn with nothing, to the end: that
/// is silence, and no failure is held for the person.
#[tokio::test]
async fn an_engine_started_turn_that_comes_back_empty_holds_no_failure() {
    assert!(!a_failure_is_held_after(vec![text(""), text(""), text("")]).await);
}

/// A failure the person cannot mend is the log's alone; one that wants their
/// sign-in is held and handed to her.
#[tokio::test]
async fn of_her_own_failures_only_a_missing_sign_in_is_held() {
    assert!(!a_failure_is_held_after(vec![crate::support::error(400, "her model refused")]).await);
    assert!(a_failure_is_held_after(vec![crate::support::error(400, "AUTH_REQUIRED")]).await);
}
