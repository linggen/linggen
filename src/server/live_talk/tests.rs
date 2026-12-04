use super::*;
use crate::server::resident::{end_held_turns, gives_way, GivesWay, Origin, RunningOrigin};

fn call(id: &str) -> LiveCall {
    LiveCall { id: id.into(), tool: "Read".into(), args: json!({}), asked_anew: false }
}

/// The talk as its turn serves it, without an engine.
fn served(talk: &Arc<Talk>) -> Served {
    Served { talk: talk.clone(), rows: Vec::new() }
}

const SOON: Duration = Duration::from_millis(30);

#[tokio::test]
async fn a_call_runs_once_and_one_at_a_time() {
    let (talk, _opening) = Talk::new("s-once", "ling");
    let mut turn = served(&talk);
    talk.ask(call("a"));
    talk.ask(call("a"));
    talk.ask(call("b"));
    assert_eq!(turn.next_call().await.unwrap().id, "a");
    assert_eq!(talk.answer("a", SOON).await["state"], "working");
    turn.answered("a", CallEnd::Done, "fig".into());
    assert_eq!(talk.answer("a", SOON).await, json!({"state": "done", "result": "fig"}));
    assert_eq!(turn.next_call().await.unwrap().id, "b");
    turn.answered("b", CallEnd::Refused, "no".into());
    talk.ask(call("a"));
    assert!(tokio::time::timeout(SOON, turn.next_call()).await.is_err(), "nothing runs again");
    assert_eq!(talk.answer("b", SOON).await["state"], "refused");
}

/// A call answered `working` tells its end by `next`; one answered at once
/// does not; a page whose answer was lost is told again.
#[tokio::test]
async fn a_late_result_comes_by_next_until_the_page_has_it() {
    let (talk, _opening) = Talk::new("s-late", "ling");
    let mut turn = served(&talk);
    for id in ["quick", "slow"] {
        talk.ask(call(id));
        turn.next_call().await.unwrap();
        if id == "slow" {
            assert_eq!(talk.answer(id, SOON).await["state"], "working");
        }
        turn.answered(id, CallEnd::Done, id.into());
    }
    let want = json!({"events": [{"n": 1, "kind": "call", "call_id": "slow", "state": "done", "result": "slow"}]});
    assert_eq!(talk.next(0, SOON).await, want);
    assert_eq!(talk.next(0, SOON).await, want);
    assert_eq!(talk.next(1, SOON).await, json!({"events": []}));
}

#[tokio::test]
async fn a_question_on_the_screen_is_told_at_once_and_once() {
    let (talk, _opening) = Talk::new("s-card", "ling");
    let mut turn = served(&talk);
    talk.ask(call("a"));
    turn.next_call().await.unwrap();
    let waiting = tokio::spawn({
        let talk = talk.clone();
        async move { talk.answer("a", Duration::from_secs(60)).await }
    });
    talk.card_is(Some("q1".into()));
    talk.card_is(Some("q1".into()));
    assert_eq!(waiting.await.unwrap(), json!({"state": "waiting_for_yes"}));
    assert_eq!(talk.next(0, SOON).await["events"], json!([{"n": 1, "kind": "card_open", "call_id": "a"}]));
    turn.answered("a", CallEnd::Done, "ok".into());
    assert_eq!(talk.next(1, SOON).await["events"][0]["state"], "done");
}

/// The first reason stays; what waited never starts; everyone waiting is told.
#[tokio::test]
async fn an_ended_talk_starts_nothing_and_says_why() {
    let (talk, opening) = Talk::new("s-ended", "ling");
    let mut turn = served(&talk);
    talk.ask(call("a"));
    let standing = tokio::spawn({
        let talk = talk.clone();
        async move { talk.next(0, Duration::from_secs(60)).await }
    });
    tokio::task::yield_now().await;
    talk.end(Ended::TypedMessage);
    talk.end(Ended::PageGone);
    assert_eq!(standing.await.unwrap(), json!({"events": [], "ended": "typed_message"}));
    assert!(turn.next_call().await.is_none());
    talk.ask(call("b"));
    for id in ["a", "b"] {
        assert_eq!(talk.answer(id, SOON).await, json!({"state": "ended", "reason": "typed_message"}));
    }
    assert!(opening.await.is_err(), "whoever opened it is not left waiting");
}

/// Silence is counted from when the last `next` was let go, not while one
/// stands there — also when its page hung up.
#[tokio::test]
async fn a_talk_is_silent_only_while_nobody_stands_at_next() {
    let (talk, _opening) = Talk::new("s-silent", "ling");
    tokio::time::sleep(SOON).await;
    assert!(talk.silent_for(SOON));
    let standing = tokio::spawn({
        let talk = talk.clone();
        async move { talk.next(0, Duration::from_secs(60)).await }
    });
    tokio::time::sleep(SOON * 2).await;
    assert!(!talk.silent_for(SOON));
    standing.abort();
    let _ = standing.await;
    assert!(!talk.silent_for(SOON));
    tokio::time::sleep(SOON).await;
    assert!(talk.silent_for(SOON));
}

/// A running talk is found by its turn's record; an ended one for a while; one
/// of an engine since restarted is told that, and no other session's is found.
#[tokio::test]
async fn a_talk_is_found_in_its_own_session_and_told_of_a_restart() {
    let (talk, _opening) = Talk::new("s-find", "ling");
    let found = |id: &str, session: &str| match find(id, session) {
        Found::Talk(talk) => talk.id.clone(),
        Found::Over(why) => why.word().to_string(),
    };
    let running = RunningOrigin::of_talk(talk.clone(), Origin::Person);
    assert_eq!(found(&talk.id, "s-find"), talk.id);
    assert_eq!(found(&talk.id, "s-other"), "ended");
    talk.keep_ended();
    drop(running);
    assert_eq!(found(&talk.id, "s-find"), talk.id);
    assert_eq!(found("talk-0123456789ab-1", "s-find"), "engine_restart");
}

/// What the person types ends a talk and is answered; anything else sent to
/// the session waits for its end.
#[tokio::test]
async fn a_talk_gives_way_to_what_the_person_types_alone() {
    let (talk, _opening) = Talk::new("s-way", "ling");
    assert_eq!(gives_way("s-way", true), GivesWay::No);
    let _running = RunningOrigin::of_talk(talk.clone(), Origin::Person);
    assert_eq!(gives_way("s-way", false), GivesWay::Waits);
    assert_eq!(gives_way("s-way", true), GivesWay::Ends);
    assert_eq!(gives_way("s-elsewhere", true), GivesWay::No);
    assert!(!end_held_turns("s-way"), "a talk unwinds itself");
    assert_eq!(talk.ended(), Some(Ended::TypedMessage));
    // The turn core keeps no second record of it.
    assert!(RunningOrigin::in_turn("s-way", Origin::Person).is_none());
}

/// A restart's end stops no call: it may be the one that asked for it.
#[tokio::test]
async fn every_end_but_a_restarts_stops_the_running_call() {
    for (why, stops) in [(Ended::ByPage, true), (Ended::PageGone, true), (Ended::EngineRestart, false)] {
        let (talk, _opening) = Talk::new("s-unwind", "ling");
        assert!(!talk.to_unwind());
        talk.ask(call("a"));
        served(&talk).next_call().await.unwrap();
        assert!(!talk.to_unwind());
        talk.end(why);
        assert_eq!(talk.to_unwind(), stops, "{why:?}");
    }
}
