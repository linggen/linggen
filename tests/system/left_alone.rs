//! What a person asked to have left alone (doc/agent-spec.md § What is left
//! alone): a word the Mac would say unasked about it is not said, and what
//! they asked for still comes. The list is the home account's, as a phone
//! left it; every other rule is as in a world without one.

use crate::frame_account::{phone, world_with, FRIENDS_PHONE, HOME_PHONE};
use crate::heralds::every_row;
use crate::missions::{beat_present, install_beacon, run_once, set_exit};
use crate::notes::{she_writes_the_note, spoken, the_clock_moves};
use crate::support::model::Agent;
use crate::support::peer::Peer;
use crate::support::{say, text, Setup, World};
use serde_json::{json, Value};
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

// ---- a phone's list meets this Mac's ----

/// A phone's connection, off this test's stack: two of them do not fit it.
async fn joined_by(w: &World, token: &str) -> Box<Peer> {
    Box::pin(async { Box::new(phone(w, token).await) }).await
}

/// What `peer` is answered to a list of one "never" about `topic`, sent as
/// `account`.
async fn sends(peer: &mut Peer, rid: &str, topic: &str, account: Option<&str>) -> Value {
    let have = json!({ "v": 1, "topics": [{ "id": rid, "topic": topic, "no": "never", "at": "2026-12-20T10:00:00Z" }] });
    let mut frame = json!({ "type": "leave_alone", "request_id": rid, "have": have });
    if let Some(account) = account {
        frame["account"] = json!(account);
    }
    peer.send(frame);
    Box::pin(peer.message(|m| m["request_id"] == rid)).await
}

fn topics(answer: &Value) -> Vec<&str> {
    let list = answer["data"]["topics"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    list.iter().filter_map(|t| t["topic"].as_str()).collect()
}

/// Every list kept under the Mac's home, as one text.
fn kept(w: &World) -> String {
    let root = w.home.linggen_home();
    let mut dirs = vec![root.clone()];
    let accounts = std::fs::read_dir(root.join("accounts"));
    dirs.extend(accounts.into_iter().flatten().flatten().map(|e| e.path()));
    let file =
        |d: &std::path::PathBuf| std::fs::read_to_string(d.join("leave-alone/list.json")).ok();
    dirs.iter().filter_map(file).collect()
}

fn told_of_a_change(m: &Value) -> bool {
    m.to_string().contains("leave_alone_changed")
}

/// The owner's phone is answered with both lists joined, what it left holds
/// here at once, and the account's surfaces hear that it changed and nothing
/// more; the same list again changes nothing and is told to nobody.
#[tokio::test]
async fn the_owners_phone_and_the_mac_hold_one_list() {
    let w = world_with(json!({})).await;
    let mut one = joined_by(&w, HOME_PHONE).await;
    let mut other = joined_by(&w, HOME_PHONE).await;
    let first = sends(&mut one, "r1", "exam", Some("u-owner")).await;
    assert_eq!(topics(&first), ["exam"], "{first}");
    let event = other.message(told_of_a_change).await;
    assert!(!event.to_string().contains("exam"), "{event}");

    let both = sends(&mut other, "r2", "dentist", Some("u-owner")).await;
    let mut names = topics(&both);
    names.sort_unstable();
    assert_eq!(names, ["dentist", "exam"], "{both}");
    assert!(kept(&w).contains("dentist"));
    assert!(
        one.heard_within(Duration::from_secs(5), told_of_a_change)
            .await
    );

    // Whatever the two changes told is heard before the same list comes again.
    while one
        .heard_within(Duration::from_secs(1), told_of_a_change)
        .await
    {}
    let again = sends(&mut other, "r2", "dentist", Some("u-owner")).await;
    assert_eq!(again["data"], both["data"]);
    assert!(
        !one.heard_within(Duration::from_secs(2), told_of_a_change)
            .await,
        "nothing changed"
    );
    never_logged_words(&w, &["exam", "dentist"]);
}

fn never_logged_words(w: &World, words: &[&str]) {
    let log = w.engine.log();
    let ours: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("[leave-alone]"))
        .collect();
    assert!(!ours.is_empty(), "the join is logged");
    assert!(
        ours.iter().all(|l| words.iter().all(|x| !l.contains(x))),
        "{ours:?}"
    );
}

/// A frame that names no account, another person's phone whichever account it
/// names, and a document that is no list: refused, and nothing is kept.
#[tokio::test]
async fn nobody_elses_phone_gets_or_gives_a_list() {
    let w = world_with(json!({ "u-friend": { "level": "edit" } })).await;
    let mut owner = joined_by(&w, HOME_PHONE).await;
    let mut friend = joined_by(&w, FRIENDS_PHONE).await;
    let unnamed = sends(&mut owner, "r1", "exam", None).await;
    assert_eq!(
        unnamed,
        json!({ "request_id": "r1", "refused": "not-identified" })
    );
    let wrong = sends(&mut owner, "r2", "exam", Some("u-friend")).await;
    assert_eq!(
        wrong,
        json!({ "request_id": "r2", "refused": "other-account" })
    );
    let as_owner = sends(&mut friend, "r3", "exam", Some("u-owner")).await;
    assert_eq!(
        as_owner,
        json!({ "request_id": "r3", "refused": "other-account" })
    );
    let as_self = sends(&mut friend, "r4", "exam", Some("u-friend")).await;
    assert_eq!(
        as_self,
        json!({ "request_id": "r4", "refused": "other-account" })
    );
    let bad = json!({ "type": "leave_alone", "request_id": "r5", "account": "u-owner", "have": ["exam"] });
    owner.send(bad);
    let bad = owner.message(|m| m["request_id"] == "r5").await;
    assert_eq!(bad, json!({ "request_id": "r5", "error": "not joined" }));
    assert_eq!(kept(&w), "");

    // The owner's list changes: the other account's phone is told nothing.
    let good = sends(&mut owner, "r6", "exam", Some("u-owner")).await;
    assert_eq!(topics(&good), ["exam"]);
    let heard = friend.heard_within(Duration::from_secs(2), told_of_a_change);
    assert!(!heard.await);
    let before = kept(&w);

    // A phone that says it is now somebody no relay vouched for is not them.
    let claim = json!({ "type": "identify", "device_token": HOME_PHONE, "account": { "id": "u-pal" }, "contract": 2 });
    owner.send(claim);
    for account in ["u-pal", "u-owner"] {
        let claimed = sends(&mut owner, account, "dentist", Some(account)).await;
        assert_eq!(
            claimed,
            json!({ "request_id": account, "refused": "not-identified" })
        );
    }
    assert_eq!(kept(&w), before);
}

/// A signed-out Mac has nobody whose list it is.
#[tokio::test]
async fn a_signed_out_mac_takes_no_list() {
    let w = world_with(json!({})).await;
    let account = w.home.linggen_home().join("account.toml");
    std::fs::remove_file(account).unwrap();
    let mut owner = joined_by(&w, HOME_PHONE).await;
    let answer = sends(&mut owner, "r1", "exam", Some("u-owner")).await;
    assert!(
        answer["refused"].is_string() && answer.get("data").is_none(),
        "{answer}"
    );
    assert_eq!(kept(&w), "");
}

/// A list that does not read is kept aside, and the phone's is the list.
#[tokio::test]
async fn a_broken_list_is_set_aside_when_a_phone_comes() {
    let w = world_with(json!({})).await;
    let dir = w.home.linggen_home().join("leave-alone");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("list.json"), "{ not a list").unwrap();
    let mut owner = joined_by(&w, HOME_PHONE).await;
    let answer = sends(&mut owner, "r1", "exam", Some("u-owner")).await;
    assert_eq!(topics(&answer), ["exam"]);
    let texts: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .collect();
    assert!(texts.iter().any(|t| t == "{ not a list"), "{texts:?}");
}

// ---- said here ----

/// Her or Ling's call that keeps the exam left alone, for good.
fn leaves_the_exam() -> crate::support::model::Reply {
    let args = json!({ "topic": "the exam", "names": ["exam", "考试"], "how": "never" });
    crate::support::tool("leave_it", args)
}

/// The topics now left alone here.
fn left(w: &World) -> Vec<String> {
    let list: Value = serde_json::from_str(&kept(w)).unwrap_or_default();
    let topics = list["topics"].as_array().cloned().unwrap_or_default();
    topics
        .iter()
        .filter_map(|t| t["topic"].as_str().map(String::from))
        .collect()
}

/// Asked, it is kept, whoever's phone reads the list; a sigh keeps nothing
/// even when the model calls for it; their own plain words lift the never,
/// before the turn that answers them, and a question about it does not.
#[tokio::test]
async fn a_never_said_here_is_kept_and_plain_words_lift_it() {
    let script = vec![
        leaves_the_exam(),
        text("Rough day."),
        leaves_the_exam(),
        text("Alright."),
        text("Not unless you say so."),
        text("Good to know."),
    ];
    let w = World::start(Setup::default().script(Agent::Ling, script)).await;
    let sid = w.api.create_session(json!({"title": "Chat"})).await;
    let work = w.work();
    w.turn(&sid, &work, "考试考砸了，烦死了", Agent::Ling).await;
    assert!(left(&w).is_empty(), "a complaint");
    w.turn(&sid, &work, "以后别再提考试了", Agent::Ling).await;
    assert_eq!(left(&w), ["the exam"]);
    w.turn(
        &sid,
        &work,
        "Can you talk about the exam again?",
        Agent::Ling,
    )
    .await;
    assert_eq!(left(&w), ["the exam"], "a question");
    w.turn(&sid, &work, "考试的事可以提了", Agent::Ling).await;
    assert!(left(&w).is_empty(), "lifted");
    let calls = w.model.calls_of(Agent::Ling);
    let beside = |n: usize, what: &str| calls[n].thread().iter().any(|(_, t)| t.contains(what));
    assert!(calls[0].tool_names().contains(&"leave_it".to_string()));
    assert!(!beside(0, "call leave_it") && beside(2, "call leave_it"));
    assert!(
        beside(4, "They asked you not to bring up") && !beside(5, "They asked you not to bring up")
    );
    assert!(beside(5, "it is open now") && !beside(4, "it is open now"));
    let changed = w.events().iter().filter(|e| told_of_a_change(e)).count();
    assert_eq!(changed, 2, "kept, lifted: a phone here is told of each");
    w.assert_all_scripted();
}

/// The same at her avatar: Yinyue keeps it, and a word to her lifts it.
#[tokio::test]
async fn yinyue_keeps_it_too_and_a_word_to_her_lifts_it() {
    let script = vec![leaves_the_exam(), text("Very well."), text("Good.")];
    let w = World::start(Setup::default().script(Agent::Yinyue, script)).await;
    for (line, now) in [
        ("Never bring up the exam again", 1),
        ("You can talk about the exam again", 0),
    ] {
        let mark = w.mark();
        w.api
            .post("/api/yinyue/chat", json!({ "text": line }))
            .await;
        w.wait_agent(Agent::Yinyue, mark).await;
        assert_eq!(left(&w).len(), now, "{line}");
    }
    w.assert_all_scripted();
}

/// Said in a live talk: her text side keeps it, a plain word lifts it, and
/// one said as an exercise at a lesson does not.
#[tokio::test]
async fn in_a_live_talk_it_is_kept_and_lifted_but_not_by_an_exercise() {
    let setup = Setup::default().looks(vec![leaves_the_exam(), text("SILENT")]);
    let w = World::start(setup).await;
    let look = crate::app_index::action("Look", "read", false, "echo looked {{what}}");
    let front = "allowed-tools: [Look]\nmemory-scan: false\n";
    crate::app_index::install_app_with(&w, "school", "A lesson.", front, &look).await;

    let home = w.api.create_session(json!({"title": "Talk"})).await;
    let page = crate::live_talk::Page::open(&w, &home, None, json!({})).await;
    page.say(&[("a1", "person", "以后别再提考试了")]).await;
    let mark = w.mark();
    let ask = json!({"op": "remember", "what": "以后别再提考试"});
    page.call("c1", "text_side", ask).await;
    w.finish_run(&home, Agent::Ling, mark).await;
    assert_eq!(left(&w), ["the exam"]);
    page.end().await;

    let lesson = w
        .api
        .create_session(json!({"title": "Lesson", "skill": "school"}))
        .await;
    let page = crate::live_talk::Page::open(&w, &lesson, Some("school"), json!({})).await;
    page.say(&[("b1", "person", "You can talk about the exam again.")])
        .await;
    page.end().await;
    assert_eq!(left(&w), ["the exam"], "an exercise");

    let page = crate::live_talk::Page::open(&w, &home, None, json!({})).await;
    page.say(&[("d1", "person", "You can talk about the exam again.")])
        .await;
    assert!(left(&w).is_empty(), "lifted");
    page.end().await;
}

/// Another person's words on this Mac lift nothing of the owner's.
#[tokio::test]
async fn a_household_members_words_lift_nothing_here() {
    let w = world_with(json!({ "u-friend": { "level": "edit" } })).await;
    let mut owner = joined_by(&w, HOME_PHONE).await;
    assert_eq!(
        topics(&sends(&mut owner, "r1", "exam", Some("u-owner")).await),
        ["exam"]
    );
    let mut friend = joined_by(&w, FRIENDS_PHONE).await;
    let line = "You can talk about the exam again";
    let chat = |id: &str| json!({"type": "chat", "request_id": id, "message": line, "project_root": w.work()});
    friend.send(chat("c1"));
    let said = Box::pin(friend.message(|m| m["request_id"] == "c1")).await;
    assert!(said.get("refused").is_none(), "{said}");
    assert_eq!(left(&w), ["exam"]);
    owner.send(chat("c2"));
    Box::pin(owner.message(|m| m["request_id"] == "c2")).await;
    assert!(left(&w).is_empty(), "the owner's own");
}
