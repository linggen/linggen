//! What a person asked to have left alone (doc/agent-spec.md § What is left
//! alone): a word the Mac would say unasked about it is not said, and what
//! they asked for still comes. The list is the home account's, as a phone
//! left it; every other rule is as in a world without one.

use crate::heralds::every_row;
use crate::missions::{beat_present, install_beacon, run_once, set_exit};
use crate::notes::{she_writes_the_note, spoken, the_clock_moves};
use crate::support::model::Agent;
use crate::support::{say, text, Setup, World};
use serde_json::json;
use std::time::{Duration, Instant};

/// A world whose person asked that `topic` never be brought up.
async fn world_leaving(topic: &str, setup: Setup) -> World {
    let list = json!({ "v": 1, "topics": [{ "id": "q1", "topic": topic, "no": "never", "at": "2026-12-20T10:00:00Z" }] });
    World::start_with_home(setup, |home| {
        let dir = home.linggen_home().join("leave-alone");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("list.json"), list.to_string()).unwrap();
    })
    .await
}

/// Waits until the engine's log says `line`.
async fn logged(w: &World, line: &str) {
    let deadline = Instant::now() + Duration::from_secs(40);
    while !w.engine.log().contains(line) {
        assert!(
            Instant::now() < deadline,
            "never logged {line}:\n{}",
            w.engine.log()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Neither `topic` nor a list reached the log.
fn never_logged(w: &World, topic: &str) {
    let log = w.engine.log();
    let ours: Vec<&str> = log.lines().filter(|l| l.contains("left alone")).collect();
    assert!(
        !ours.is_empty() && ours.iter().all(|l| !l.contains(topic)),
        "{ours:?}"
    );
}

/// Row 4: the note's time comes, no turn is spent on it, and it is kept.
#[tokio::test]
async fn a_notes_time_wakes_nobody_about_it() {
    let w = world_leaving("parcel", crate::notes::script(say("The parcel comes."))).await;
    she_writes_the_note(&w).await;
    the_clock_moves(&w);
    logged(&w, "[yinyue-look-again] n1 is about what they left alone").await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(spoken(&w), ["Noted."]);
    assert_eq!(
        w.model.calls_of(Agent::Yinyue).len(),
        2,
        "no turn for the note"
    );
    let kept = std::fs::read_to_string(w.home.linggen_home().join("notes/yinyue.json")).unwrap();
    assert!(kept.contains("the parcel arrives tomorrow"), "{kept}");
    never_logged(&w, "parcel");
}

/// Row 3: an unasked moment is dropped with no turn; one they asked the app
/// for is told, in words that name it.
#[tokio::test]
async fn an_unasked_moment_is_dropped_and_an_asked_one_told() {
    let line = "Snake eyes on the dice.";
    let w = world_leaving(
        "snake eyes",
        Setup::default().script(Agent::Yinyue, vec![say(line)]),
    )
    .await;
    let front = json!({"surface": "main-ui", "focused": true, "typing": false, "idle_ms": 10_000, "app": "dice"});
    w.api.post("/api/presence", front.clone()).await;
    let mut moment = json!({"app": "dice", "text": "The dice came up snake eyes.", "big": true});
    w.api.post("/api/yinyue/event", moment.clone()).await;
    logged(&w, "about what they left alone, dropped").await;
    assert!(w.model.calls_of(Agent::Yinyue).is_empty());
    moment["asked"] = json!(true);
    let mark = w.mark();
    w.api.post("/api/presence", front).await;
    w.api.post("/api/yinyue/event", moment).await;
    w.wait_agent(Agent::Yinyue, mark).await;
    w.events_when(|e| {
        e.iter()
            .any(|x| x["kind"] == "pet_speak" && x["text"] == line)
    })
    .await;
    never_logged(&w, "snake");
}

/// A turn she was right to be woken for, whose own words bring it up: the
/// line is not said, and leaves no row.
#[tokio::test]
async fn a_finished_line_naming_it_is_not_said() {
    let reply = say("The dice are back. How was the exam?");
    let w = world_leaving("exam", Setup::default().script(Agent::Yinyue, vec![reply])).await;
    let front = json!({"surface": "main-ui", "focused": true, "typing": false, "idle_ms": 10_000, "app": "dice"});
    w.api.post("/api/presence", front).await;
    let moment = json!({"app": "dice", "text": "The dice came up six.", "big": true});
    w.api.post("/api/yinyue/event", moment).await;
    logged(&w, "about what they left alone — not said").await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(spoken(&w).is_empty(), "{:?}", spoken(&w));
    assert!(!every_row(&w).contains("How was the exam"));
    let told = w.model.calls_of(Agent::Yinyue)[0].thread();
    assert!(
        told.iter().any(|(_, t)| t.contains("not to bring up")),
        "her prompt was not told"
    );
}

/// Row 5: a mission's fault is its fact, held before a turn is spent on it.
#[tokio::test]
async fn a_missions_fault_wakes_nobody_about_it() {
    let w = world_leaving("beacon", crate::missions::failing_run_script()).await;
    install_beacon(&w.home.linggen_home().join("skills"));
    w.api.post("/api/skills/reload", json!({})).await;
    set_exit(&w, 3);
    beat_present(&w).await;
    run_once(&w).await;
    logged(&w, "a fault is about what they left alone").await;
    assert!(w.model.calls_of(Agent::Yinyue).is_empty());
    assert!(spoken(&w).is_empty());
}

/// Row 1: a glance is spent, and its line naming it is not said.
#[tokio::test]
async fn a_glance_that_names_it_says_nothing() {
    let setup = Setup {
        env: vec![("LINGGEN_AMBIENT_SECS", "3".to_string())],
        ..Setup::default()
    }
    .script(
        Agent::Yinyue,
        vec![text("Hello."), say("How was the exam?")],
    );
    let w = world_leaving("exam", setup).await;
    let mark = w.mark();
    w.api
        .post("/api/yinyue/chat", json!({"text": "Hello"}))
        .await;
    w.wait_agent(Agent::Yinyue, mark).await;
    logged(&w, "about what they left alone — not said").await;
    assert!(
        !spoken(&w).iter().any(|s| s.contains("exam")),
        "{:?}",
        spoken(&w)
    );
}

/// Row 6: Ling's work is what they asked for; it is told, naming it.
#[tokio::test]
async fn lings_finished_work_is_told_all_the_same() {
    let line = "Your exam plan is ready.";
    let slow = crate::support::model::slow(text("Here is the exam plan."));
    let setup = Setup::default()
        .script(Agent::Ling, vec![slow])
        .script(Agent::Yinyue, vec![text("I'm here."), say(line)]);
    let w = world_leaving("exam", setup).await;
    let away =
        json!({"surface": "user-turn", "focused": false, "typing": false, "idle_ms": 600_000});
    let mark = w.mark();
    w.api
        .post("/api/yinyue/chat", json!({"text": "Hello"}))
        .await;
    w.wait_agent(Agent::Yinyue, mark).await;
    let sid = w.api.create_session(json!({"title": "Exam"})).await;
    w.api.chat(&sid, &w.work(), "Plan my exam week").await;
    w.api.post("/api/presence", away).await;
    w.events_when(|e| {
        e.iter()
            .any(|x| x["kind"] == "pet_speak" && x["text"] == line)
    })
    .await;
}
