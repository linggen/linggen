use super::*;
use crate::server::resident::{end_held_turns, gives_way, GivesWay, Origin, RunningOrigin};

fn call(id: &str) -> LiveCall {
    LiveCall {
        id: id.into(),
        tool: "Read".into(),
        args: json!({}),
        asked_anew: false,
    }
}

/// The talk as its turn serves it, without an engine.
fn served(talk: &Arc<Talk>) -> Served {
    Served {
        talk: talk.clone(),
        rows: Vec::new(),
    }
}

fn gave(end: CallEnd, text: &str) -> LiveAnswer {
    LiveAnswer {
        end,
        text: text.into(),
        sound: false,
    }
}

const SOON: Duration = Duration::from_millis(30);

#[tokio::test]
async fn a_call_runs_once_and_one_at_a_time() {
    let (talk, _opening) = Talk::new("s-once", "ling", 0, Default::default(), Default::default());
    let mut turn = served(&talk);
    talk.ask(call("a"));
    talk.ask(call("a"));
    talk.ask(call("b"));
    assert_eq!(turn.next_call().await.unwrap().id, "a");
    assert_eq!(talk.answer("a", SOON).await["state"], "working");
    turn.answered("a", gave(CallEnd::Done, "fig"));
    assert_eq!(
        talk.answer("a", SOON).await,
        json!({"state": "done", "result": "fig"})
    );
    assert_eq!(turn.next_call().await.unwrap().id, "b");
    turn.answered("b", gave(CallEnd::Refused, "no"));
    talk.ask(call("a"));
    assert!(
        tokio::time::timeout(SOON, turn.next_call()).await.is_err(),
        "nothing runs again"
    );
    assert_eq!(talk.answer("b", SOON).await["state"], "refused");
}

/// A call answered `working` tells its end by `next`; one answered at once
/// does not; a page whose answer was lost is told again.
#[tokio::test]
async fn a_late_result_comes_by_next_until_the_page_has_it() {
    let (talk, _opening) = Talk::new("s-late", "ling", 0, Default::default(), Default::default());
    let mut turn = served(&talk);
    for id in ["quick", "slow"] {
        talk.ask(call(id));
        turn.next_call().await.unwrap();
        if id == "slow" {
            assert_eq!(talk.answer(id, SOON).await["state"], "working");
        }
        turn.answered(id, gave(CallEnd::Done, id));
    }
    let want = json!({"events": [{"n": 1, "kind": "call", "call_id": "slow", "state": "done", "result": "slow"}]});
    assert_eq!(talk.next(0, SOON).await, want);
    assert_eq!(talk.next(0, SOON).await, want);
    assert_eq!(talk.next(1, SOON).await, json!({"events": []}));
}

#[tokio::test]
async fn a_question_on_the_screen_is_told_at_once_and_once() {
    let (talk, _opening) = Talk::new("s-card", "ling", 0, Default::default(), Default::default());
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
    assert_eq!(
        talk.next(0, SOON).await["events"],
        json!([{"n": 1, "kind": "card_open", "call_id": "a"}])
    );
    turn.answered("a", gave(CallEnd::Done, "ok"));
    assert_eq!(talk.next(1, SOON).await["events"][0]["state"], "done");
}

/// The first reason stays; what waited never starts; everyone waiting is told.
#[tokio::test]
async fn an_ended_talk_starts_nothing_and_says_why() {
    let (talk, opening) = Talk::new("s-ended", "ling", 0, Default::default(), Default::default());
    let mut turn = served(&talk);
    talk.ask(call("a"));
    let standing = tokio::spawn({
        let talk = talk.clone();
        async move { talk.next(0, Duration::from_secs(60)).await }
    });
    tokio::task::yield_now().await;
    talk.end(Ended::Stopped);
    talk.end(Ended::PageGone);
    assert_eq!(
        standing.await.unwrap(),
        json!({"events": [], "ended": "stopped"})
    );
    assert!(turn.next_call().await.is_none());
    talk.ask(call("b"));
    for id in ["a", "b"] {
        assert_eq!(
            talk.answer(id, SOON).await,
            json!({"state": "ended", "reason": "stopped"})
        );
    }
    assert!(
        opening.await.is_err(),
        "whoever opened it is not left waiting"
    );
}

/// Silence is counted from when the last `next` was let go, not while one
/// stands there — also when its page hung up.
#[tokio::test]
async fn a_talk_is_silent_only_while_nobody_stands_at_next() {
    let (talk, _opening) = Talk::new(
        "s-silent",
        "ling",
        0,
        Default::default(),
        Default::default(),
    );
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
    let (talk, _opening) = Talk::new("s-find", "ling", 0, Default::default(), Default::default());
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

/// A talk never gives way: what the person types is answered by the text
/// side beside it, and anything else sent to the session waits for its end.
/// The text side's turns are on record beside it, and only theirs give way.
#[tokio::test]
async fn a_talk_goes_on_when_the_person_types() {
    let (talk, _opening) = Talk::new("s-way", "ling", 0, Default::default(), Default::default());
    assert_eq!(gives_way("s-way", true), GivesWay::No);
    let _running = RunningOrigin::of_talk(talk.clone(), Origin::Person);
    assert_eq!(gives_way("s-way", false), GivesWay::Waits);
    assert_eq!(gives_way("s-way", true), GivesWay::No);
    assert_eq!(gives_way("s-elsewhere", true), GivesWay::No);
    assert!(!end_held_turns("s-way"));
    assert_eq!(talk.ended(), None, "typing ends no talk");
    // A typed turn beside it is the text side's, on record as one.
    let typed = RunningOrigin::in_turn("s-way", Origin::Person).expect("recorded beside the talk");
    assert_eq!(
        crate::server::resident::running_origin("s-way"),
        Some(Origin::Person)
    );
    assert!(crate::server::resident::running_talk("s-way").is_some());
    drop(typed);
    // A held turn of the text side still ends for typing, the talk not.
    let held = RunningOrigin::at_lock("s-way", Origin::Glance, std::time::Instant::now()).unwrap();
    assert_eq!(gives_way("s-way", true), GivesWay::Ends);
    assert!(end_held_turns("s-way"));
    assert!(held.was_ended());
    assert_eq!(talk.ended(), None);
}

/// A restart's end stops no call: it may be the one that asked for it.
#[tokio::test]
async fn every_end_but_a_restarts_stops_the_running_call() {
    for (why, stops) in [
        (Ended::ByPage, true),
        (Ended::PageGone, true),
        (Ended::EngineRestart, false),
    ] {
        let (talk, _opening) = Talk::new(
            "s-unwind",
            "ling",
            0,
            Default::default(),
            Default::default(),
        );
        assert!(!talk.to_unwind());
        talk.ask(call("a"));
        served(&talk).next_call().await.unwrap();
        assert!(!talk.to_unwind());
        talk.end(why);
        assert_eq!(talk.to_unwind(), stops, "{why:?}");
    }
}

// ---- what a page is told, from the file its own tests read too ----

fn page_cases() -> Value {
    serde_json::from_str(include_str!("page_cases.json")).unwrap()
}

fn answer_in(step: &Value) -> LiveAnswer {
    let end = match step["end"].as_str().unwrap() {
        "done" => CallEnd::Done,
        "refused" => CallEnd::Refused,
        "failed" => CallEnd::Failed,
        other => panic!("{other}"),
    };
    LiveAnswer {
        sound: step["sound"] == true,
        ..gave(end, step["text"].as_str().unwrap())
    }
}

/// Every reason, so a new one is in the file before a page can meet it.
const REASONS: [Ended; 6] = [
    Ended::ByPage,
    Ended::Stopped,
    Ended::PageGone,
    Ended::OpenedAgain,
    Ended::EngineRestart,
    Ended::Failed,
];

#[tokio::test]
async fn a_page_is_told_what_the_shared_cases_say() {
    for case in page_cases()["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let (talk, _opening) =
            Talk::new("s-cases", "ling", 0, Default::default(), Default::default());
        let mut turn = served(&talk);
        for step in case["steps"].as_array().unwrap() {
            let id = step["id"].as_str().unwrap_or_default();
            let got = match (step["page"].as_str(), step["engine"].as_str()) {
                (Some("call"), _) => {
                    talk.ask(call(id));
                    if talk.look(|t| t.running.is_none()) {
                        let _ = tokio::time::timeout(SOON, turn.next_call()).await;
                    }
                    if step.get("in_time").is_some() {
                        turn.answered(id, answer_in(&step["in_time"]));
                    }
                    talk.answer(id, SOON).await
                }
                (Some("next"), _) => talk.next(step["after"].as_u64().unwrap(), SOON).await,
                (_, Some("answers")) => {
                    turn.answered(id, answer_in(step));
                    continue;
                }
                (_, Some("asks")) => {
                    talk.card_is(Some("card".into()));
                    continue;
                }
                // Shown to the voice in a view it was told (`tell_view`).
                (_, Some("shows_card")) => {
                    talk.change(|t| t.cards.insert(id.to_string(), ShownCard::default()));
                    continue;
                }
                (_, Some("answers_card_unasked")) => {
                    talk.card_unasked(id);
                    continue;
                }
                (_, Some("closes_card")) => {
                    talk.card_answered(id.trim_start_matches("card-"));
                    continue;
                }
                (_, Some("ends")) => {
                    talk.end(
                        *REASONS
                            .iter()
                            .find(|why| step["why"] == why.word())
                            .unwrap(),
                    );
                    continue;
                }
                _ => panic!("{name}: {step}"),
            };
            assert_eq!(got, step["gets"], "{name}");
        }
    }
}

#[tokio::test]
async fn the_shared_file_names_every_reason_and_refusal() {
    use axum::response::IntoResponse;
    let file = page_cases();
    let words: Vec<&str> = REASONS.iter().map(|why| why.word()).collect();
    assert_eq!(file["ended"], json!(words));
    let refusals = [
        Refusal::BadRequest,
        Refusal::PlaceTooLong,
        Refusal::NotThisMac,
        Refusal::NotTheirs,
        Refusal::NoSession,
        Refusal::NotHere,
        Refusal::WrongSession("s".into()),
        Refusal::Busy,
        Refusal::NotSaved,
        Refusal::Restarting,
        Refusal::ModeNotHere,
    ];
    let mut told = serde_json::Map::new();
    for refusal in refusals {
        let answer = refusal.into_response();
        let status = answer.status().as_u16();
        let body = axum::body::to_bytes(answer.into_body(), 4096)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        told.insert(body["error"].as_str().unwrap().into(), json!(status));
    }
    assert_eq!(file["refusals"], Value::Object(told));
    assert_eq!(file["limits"]["place_chars"], json!(turn::MAX_PLACE_CHARS));
    assert_eq!(file["limits"]["line_chars"], json!(rows::MAX_LINE_CHARS));
}

/// Her line that asked a card aloud names it as the shared file says: the
/// page sends that shape, and the engine reads the card from it.
#[test]
fn a_line_that_asks_a_card_names_it() {
    let contract = &page_cases()["asks_a_card"]["line"];
    let line: rows::Line = serde_json::from_value(contract.clone()).unwrap();
    assert_eq!(line.asks.as_deref(), contract["asks"].as_str());
    let plain: rows::Line =
        serde_json::from_value(json!({"id": "l1", "who": "person", "text": "Yes."})).unwrap();
    assert_eq!(plain.asks, None);
}

/// Only her line that puts a question asked the card it is marked with: a "yes"
/// after "It's already done." answers no permission card (seen 2026-12-18).
#[test]
fn only_a_line_that_puts_a_question_asks_its_card() {
    let line = |who: &str, text: &str| -> rows::Line {
        serde_json::from_value(json!({"id": "l", "who": who, "text": text, "asks": "card-1"})).unwrap()
    };
    let contract: rows::Line =
        serde_json::from_value(page_cases()["asks_a_card"]["line"].clone()).unwrap();
    assert_eq!(contract.asked_card(), Some("card-1"), "the page contract's line asks");
    assert_eq!(line("ling", "May I edit notes.txt?").asked_card(), Some("card-1"));
    assert_eq!(line("ling", "可以帮你改吗").asked_card(), Some("card-1"));
    assert_eq!(line("ling", "要我改这个文件？").asked_card(), Some("card-1"));
    assert_eq!(line("ling", "It's already done.").asked_card(), None);
    assert_eq!(line("ling", "Great, noted.").asked_card(), None);
    assert_eq!(line("person", "Can you?").asked_card(), None, "only hers");
}

/// The voice goes on by the newest words: whole rows, in their order.
#[test]
fn the_newest_rows_that_fit_are_told() {
    let rows = |sizes: &[usize]| {
        sizes
            .iter()
            .map(|n| ("ling", "x".repeat(*n)))
            .collect::<Vec<_>>()
    };
    let sizes =
        |kept: Vec<(&str, String)>| kept.iter().map(|(_, text)| text.len()).collect::<Vec<_>>();
    assert_eq!(sizes(turn::newest(rows(&[5, 3, 4]), 12)), [5, 3, 4]);
    assert_eq!(sizes(turn::newest(rows(&[5, 3, 4]), 8)), [3, 4]);
    assert_eq!(
        sizes(turn::newest(rows(&[1, 9, 4]), 8)),
        [4],
        "no hole in the talk"
    );
    assert!(turn::newest(rows(&[9]), 8).is_empty());
}

// ---- the sides of Ling (design-one-agent-many-models § 12) ----

/// Files (with a count each) whose production code holds `needle`.
fn found(needle: &str) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> =
        crate::server::lock_scan::production_code(&["src", "crates/linggen-engine/src"])
            .into_iter()
            .filter(|(rel, _)| !rel.ends_with("tests.rs"))
            .map(|(rel, code)| {
                let n = code.matches(needle).count();
                (rel, n)
            })
            .filter(|(_, n)| *n > 0)
            .collect();
    out.sort();
    out
}

/// What a side does is decided by one match, `Side::facts` (and its value
/// on a row by `Side::on_row` / `of_row`): no other production code matches
/// on a side, so a new side fails to compile there alone. Elsewhere a side is
/// compared only to select one side's entries, in the listed files.
#[test]
fn a_side_is_matched_in_one_place() {
    let files = |needles: &[&str]| -> Vec<String> {
        let mut all: Vec<String> = needles
            .iter()
            .flat_map(|n| found(n))
            .map(|(rel, _)| rel)
            .collect();
        all.sort();
        all.dedup();
        all
    };
    let arms = [
        "Side::Voice =>",
        "Side::Text =>",
        "Side::Voice |",
        "| Side::Voice",
        "Side::Text |",
        "| Side::Text",
    ];
    assert_eq!(files(&arms), ["crates/linggen-engine/src/engine/side.rs"]);
    assert_eq!(
        files(&["== Side::", "!= Side::", "matches!(side", "if let Side::"]),
        [
            // The text side's live engines, the ones a change reaches.
            "crates/linggen-engine/src/engine/agent/mod.rs",
            // Whether the person's newest line was spoken (`Tools::their_lines`).
            "crates/linggen-engine/src/engine/tools/builtin/leave_it.rs",
            // A row names a side unless it is the default (`Side::on_row`).
            "crates/linggen-engine/src/state_fs/side.rs",
            // The chat's history reads each side's runs apart (`run_calls`).
            "src/server/chat/run_calls.rs",
            // The watch reads the voice's spoken lines (`watch::said`).
            "src/server/live_talk/watch.rs",
            // The running turns of one side: the text side's give way, the voice's is the talk.
            "src/server/resident/spoken.rs",
            // The view reads each side's rows for what that side adds to it.
            "src/server/talk_view.rs",
        ]
    );
}

/// The voice's own engine is a live talk's alone: made in the engine, asked
/// for by the talk's turn and nothing else.
#[test]
fn voice_engine_is_the_talks_alone() {
    let want = |rel: &str, n: usize| (rel.to_string(), n);
    assert_eq!(
        found("voice_engine("),
        [
            want("crates/linggen-engine/src/engine/agent/mod.rs", 1),
            want("src/server/live_talk/turn.rs", 1),
        ]
    );
    // The floor is the talk's; every other turn reaches it through the
    // session's line of turns (`turn_line`).
    assert_eq!(
        found("session_floor("),
        [
            want("crates/linggen-engine/src/engine/agent/mod.rs", 2),
            want("src/server/live_talk/turn.rs", 1),
        ]
    );
    // Only a person's typed words, the text side's looks, and a task's end
    // while a talk of its agent is open (`watch::task_end_beside_the_talk`)
    // run beside a talk.
    assert_eq!(
        found("take_turn_place_beside_the_talk("),
        [
            want("src/server/chat/handler.rs", 1),
            want("src/server/chat/helpers.rs", 1),
            want("src/server/live_talk/watch.rs", 2),
        ]
    );
}

/// A card is answered in one place, `tool_exec::answer_card`: a tap, an
/// `agent_run` caller, Yinyue's relay and a live voice all go through it, so
/// the first answer wins and every one is checked under the lock that takes
/// the card. Only there is a card's waiting run sent an answer, and no
/// server code takes a card from the open ones.
#[test]
fn one_place_answers_a_card() {
    let squeezed = |needle: &str| -> Vec<(String, usize)> {
        let mut out: Vec<(String, usize)> =
            crate::server::lock_scan::production_code(&["src", "crates/linggen-engine/src"])
                .into_iter()
                .filter(|(rel, _)| !rel.ends_with("tests.rs"))
                .map(|(rel, code)| {
                    let code: String = code.split_whitespace().collect();
                    let n = code.matches(needle).count();
                    (rel, n)
                })
                .filter(|(_, n)| *n > 0)
                .collect();
        out.sort();
        out
    };
    let here = [(
        "crates/linggen-engine/src/engine/tool_exec.rs".to_string(),
        1,
    )];
    assert_eq!(squeezed(".sender.send("), here);
    assert_eq!(squeezed("pending.remove(card)"), here);
    assert!(squeezed("pending_ask_user.lock().await.remove(").is_empty());
    assert!(squeezed("pending.remove(&req").is_empty());
}

/// Which talks a new open ends: the session's own, whoever opened it; the
/// same person's in another session; never another account's, and never
/// on the word of a person who carries no account.
#[test]
fn an_open_ends_its_sessions_talk_and_its_persons_never_another_accounts() {
    use super::mode::Mode;
    use crate::account::data::DataAccount;
    let of = |who: Option<DataAccount>| Opened {
        mode: Mode::default(),
        account: who,
    };
    let mine = || Some(DataAccount::Account("u-me".into()));
    let theirs = || Some(DataAccount::Account("u-friend".into()));
    let talk = |session: &str, who| Talk::new(session, "ling", 0, Default::default(), of(who)).0;
    let (here, elsewhere, friends, no_ones) = (
        talk("s-1", mine()),
        talk("s-2", mine()),
        talk("s-3", theirs()),
        talk("s-4", None),
    );
    let ends = |opened: &Opened, session: &str| -> Vec<&str> {
        [&here, &elsewhere, &friends, &no_ones]
            .into_iter()
            .filter(|t| t.ends_for(session, opened))
            .map(|t| t.session.as_str())
            .collect()
    };
    assert_eq!(
        ends(&of(mine()), "s-9"),
        ["s-1", "s-2"],
        "the same person's, in any session"
    );
    assert_eq!(
        ends(&of(mine()), "s-3"),
        ["s-1", "s-2", "s-3"],
        "and the session's own, whoever's"
    );
    assert_eq!(
        ends(&of(theirs()), "s-9"),
        ["s-3"],
        "another account's never"
    );
    assert_eq!(
        ends(&of(None), "s-9"),
        Vec::<&str>::new(),
        "no account is no one's to end"
    );
    assert_eq!(
        ends(&of(Some(DataAccount::Local)), "s-9"),
        Vec::<&str>::new(),
        "a signed-out Mac's is its own"
    );
}

/// Her question that names a card's folder or file asks it, whichever came
/// first: the card shown to her, or her question (she learns of a card from
/// the text side's answer, before its note reaches her: cardJ / cardK runs,
/// 2026-12-18). Hanli 2026-12-19 「可以」.
#[test]
fn her_question_naming_a_cards_folder_asks_it_in_either_order() {
    let card = "May I read the folder /Users/alex/work/lingyu-flow-real?";
    let asked = |talk: &Talk| talk.look(|t| t.cards.get("card-1").and_then(|c| c.asked_at));

    let (talk, _) = Talk::new("s-named-1", "ling", 0, Default::default(), Default::default());
    talk.change(|t| t.saw_card("card-1", Some("c1"), card));
    talk.change(|t| t.she_asked("Can I open lingyu-flow-real for you?", 7));
    assert_eq!(asked(&talk), Some(7), "the card first, then her naming question");

    let (talk, _) = Talk::new("s-named-2", "ling", 0, Default::default(), Default::default());
    talk.change(|t| t.she_asked("要我看看 lingyu-flow-real 这个文件夹吗？", 5));
    talk.change(|t| t.saw_card("card-1", Some("c1"), card));
    assert_eq!(asked(&talk), Some(5), "her naming question first, then the card");
}

/// A real voice, 2026-12-22: one "Yes" to a folder also answered the command
/// that came next and names the folder.
#[test]
fn a_yes_answers_the_cards_of_one_call_only() {
    let (talk, _) = Talk::new("s-one-yes", "ling", 0, Default::default(), Default::default());
    let asked = |card: &str| talk.shown_card(card).unwrap().asked_at;
    let folder = "Read /Users/alex/work";
    talk.change(|t| t.saw_card("card-read", Some("c1"), folder));
    talk.change(|t| t.saw_card("card-open", Some("c2"), "Bash ls /Users/alex/work"));
    talk.change(|t| t.she_asked("May I read your work folder?", 5));
    assert_eq!((asked("card-read"), asked("card-open")), (Some(5), Some(5)));
    talk.change(|t| t.yes_is_spent("card-read"));
    talk.change(|t| t.saw_card("card-next", Some("c1"), folder));
    talk.change(|t| t.saw_card("card-later", Some("c3"), "Bash find /Users/alex/work"));
    assert_eq!(asked("card-next"), Some(5), "the same call's next folder");
    assert_eq!((asked("card-open"), asked("card-later")), (None, None), "another call is asked again");
    talk.change(|t| t.she_asked("May I list your work folder?", 9));
    assert_eq!(asked("card-later"), Some(9));
}

/// A question that names nothing the card offers never asks it: with a card
/// open, "How was your day?" and then "yes" must not grant file access
/// (ca508efd). A line that names it but asks nothing never reaches here
/// (`Line::her_question`).
#[test]
fn a_question_that_names_nothing_on_the_card_asks_nothing() {
    let (talk, _) = Talk::new("s-named-3", "ling", 0, Default::default(), Default::default());
    talk.change(|t| t.she_asked("How was your day?", 3));
    talk.change(|t| t.saw_card("card-1", None, "May I edit notes.txt in /Users/alex/work?"));
    talk.change(|t| t.she_asked("Shall we go on with the lesson?", 4));
    assert_eq!(talk.look(|t| t.cards.get("card-1").and_then(|c| c.asked_at)), None);

    let line = |text: &str| -> rows::Line {
        serde_json::from_value(json!({"id": "l", "who": "ling", "text": text})).unwrap()
    };
    assert_eq!(line("I've asked to edit notes.txt.").her_question(), None, "names it, asks nothing");
    assert!(line("May I edit notes.txt?").her_question().is_some());
}

/// A card's words name the last part of each path and each file name.
#[test]
fn a_cards_words_name_its_folders_and_files() {
    assert_eq!(card_names("May I read the folder /Users/alex/work/lingyu-flow-real?"), ["lingyu-flow-real"]);
    assert_eq!(card_names("Edit notes.txt in ~/work/site/ (可以吗？)"), ["notes.txt", "site"]);
    assert!(card_names("Run npm test?").is_empty(), "a command names no folder");
}
