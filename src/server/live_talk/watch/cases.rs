//! The watch's decisions, exported for the phone's text side.
//!
//! The phone keeps its own watch beside a live talk (`linggen-mobile`
//! `lib/services/live/talk_watch.dart`, design-chat-voice C1). It drifted
//! from this one once (2026-12-11: her own lines started looks, and an empty
//! look failed), so the rules both must keep are built here, through the
//! engine's own functions, and kept in `src/server/live_talk/watch_cases.json`
//! beside `talk_view_cases.json`. The phone's tests read a copy of that file;
//! this test fails when the file is not what the engine says now.
//!
//! Rewrite it after a change on purpose:
//! `LINGGEN_WRITE_CASES=1 scripts/scratch-test.sh live_talk::watch::cases`.
//!
//! What is in it: what a look's reply keeps (nothing while the talk is open)
//! and whether the look failed;
//! how what a look tells or does reaches the voice (`told`: only the
//! result of what she handed off is said aloud, all else reaches her
//! quietly, built through the view, `talk_view::Section::weight`; the whole
//! view is held by `talk_view_cases.json`); whether a look's memory write is
//! kept (`practice`: the words, and the rule
//! `engine::look::look_write_refusal` over the talk's asks, read as
//! `Talk::remembers` reads them). No spoken line starts a look any more
//! (2026-12-21), so there is no rule of it to export: the phone's lock is
//! its own test, and the 16:48 talk is a case of `talk_view_cases.json`.
//! Not in it: the order of looks (one at a time, what comes meanwhile), and
//! where an ask goes — the phone differs there on purpose
//! (`talk_watch.dart`'s header).

use super::*;
use crate::engine::look::{look_write_refusal, unsaid_number, PRACTICE_PLACE, TALK_OPEN, UNSAID_NUMBER};
use crate::server::talk_view::{FOR_THEM, TELL_VOICE, TEXT_SIDE};
use serde_json::{json, Value};

const FILE: &str = "src/server/live_talk/watch_cases.json";

/// The agent a look runs as in the cases.
const AGENT: &str = "ling";

/// How a look ended: its reply (a run that completed), or that its model
/// failed it (`error: failed`).
fn looks() -> Vec<Value> {
    let reply = |name: &str, reply: &str| json!({"name": name, "reply": reply, "talk_open": false});
    let during = |name: &str, reply: &str| json!({"name": name, "reply": reply, "talk_open": true});
    let error = |name: &str, error: &str| json!({"name": name, "error": error});
    vec![
        reply(
            "a reply with words is kept whole",
            "Found it.\n\nThe exam is in May.",
        ),
        reply(
            "a model that answers nothing ends clean: SILENT, never a failure",
            "",
        ),
        reply("blank space is nothing said", "  \n "),
        reply("SILENT keeps nothing", "SILENT"),
        reply("SILENT is read in any case, its stop dropped", "Silent."),
        reply("SILENT in brackets is silence", "[SILENT]"),
        reply(
            "a final paragraph that is SILENT keeps nothing",
            "Checked it.\n\nSILENT",
        ),
        reply("SILENT inside a sentence is words", "I will stay silent"),
        during(
            "while the talk is open a look's own words are never kept",
            "Nothing to add here: the voice has told them already.",
        ),
        during("nor is its SILENT", "SILENT"),
        error("a provider failure fails the look", "failed"),
    ]
    .into_iter()
    .map(|mut case| {
        case["gets"] = look_outcome(&case);
        case
    })
    .collect()
}

/// What the engine makes of one look case: its run's status as the run
/// loop leaves it (a reply, even none, completes: `held_loop_tests`), then
/// the watch's own rules.
fn look_outcome(case: &Value) -> Value {
    let status = match case["error"].as_str() {
        None => AgentRunStatus::Completed,
        Some("failed") => AgentRunStatus::Failed,
        Some(other) => panic!("no such error: {other}"),
    };
    let ended = ended_of(Some("r1".into()), Some(status));
    let kept = case["reply"]
        .as_str()
        .and_then(|reply| reply_kept(AGENT, reply, case["talk_open"] == false));
    json!({"kept": kept, "failed": ended.failed})
}

/// How what a look tells or does reaches the voice (Hanli 2026-12-21: only
/// the result of work she handed off is said aloud; the text side never
/// answers the talk itself). Each case: what was said and asked, then one thing
/// of the look's (`look`: a `tell_voice`'s args, or an app's write action
/// with the run that made it), and the item it becomes, built through the
/// view (`talk_view::cases::outcome`). `served`: the voice's ask `a1` is
/// served by run `r1`.
fn told() -> Vec<Value> {
    let tell = |name: &str, kind: &str, of: Option<&str>| {
        let args = json!({"kind": kind, "text": "Playing 听海 now.", "for": of});
        json!({"name": name, "look": {"tool": TELL_VOICE, "args": args}, "served": false})
    };
    let did = |name: &str, served: bool| {
        let args = json!({"songs": ["张惠妹 - 听海.mp3"]});
        json!({"name": name, "look": {"tool": "dj_play", "args": args, "run": "r1"}, "served": served})
    };
    vec![
        tell(
            "a find told for them, answering the talk itself, stays quiet",
            "found",
            Some(FOR_THEM),
        ),
        tell("a find for her ask is told", "found", Some("a1")),
        tell("a find nobody asked for stays quiet", "found", None),
        tell("a find for no ask open stays quiet", "found", Some("a9")),
        tell("a correction nobody asked for stays quiet", "correct", None),
        tell("a question nobody asked for stays quiet", "ask_them", None),
        did("a thing done for her ask is told, naming it", true),
        did("a thing done unasked stays quiet, naming it", false),
    ]
    .into_iter()
    .map(|mut case| {
        case["gets"] = told_item(&case);
        case
    })
    .collect()
}

/// The item one `told` case's look becomes.
fn told_item(case: &Value) -> Value {
    let look = &case["look"];
    let mut call =
        json!({"side": "text", "tool": look["tool"], "args": look["args"], "result": "ok"});
    if let Some(run) = look["run"].as_str() {
        call["run"] = json!(run);
    }
    let rows = json!([
        {"side": "voice", "person": "Play me 听海."},
        {"side": "voice", "tool": TEXT_SIDE, "args": {"op": "ask", "what": "play 听海", "asked": "a1"}, "result": "taken a1"},
        call,
    ]);
    let served = match case["served"].as_bool() {
        Some(true) => json!({"asks": {"a1": ["r1", null]}}),
        _ => json!({}),
    };
    let view = crate::server::talk_view::cases::outcome(
        &json!({"rows": rows, "live": {"app_writes": [["", "dj_play"]], "served": served}}),
    );
    let item = view["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["section"] != "asked")
        .cloned()
        .unwrap();
    json!({"section": item["section"], "weight": item["weight"], "text": item["text"]})
}

/// Whether a look's memory write is kept (Hanli 2026-12-19: a line said in
/// practice is not a fact about them; 2026-12-21: while the talk is open a
/// look keeps only what her remember ask hands it). Each case: whether the
/// talk is still open (`talk_open`; the cases that do not say are the last
/// look's, after the hang-up), the place (`practice`: it declares
/// `memory-scan: false`; `other`: nothing), and the voice's asks in this
/// talk, `a1` on, each a `remember` or a plain `ask`, maybe `dropped`, and
/// `over` once the run serving it ended (`failed` or not; null: still
/// served). A typed turn and the after-class turn are no looks, and are not
/// here: they write as ever.
fn practice() -> Vec<Value> {
    let ask = |op: &str, dropped: bool, over: Option<bool>| json!({"op": op, "dropped": dropped, "over": over});
    let case = |name: &str, place: &str, asks: Vec<Value>| json!({"name": name, "place": place, "asks": asks, "talk_open": false});
    let open = |op| ask(op, false, None);
    let during = |name: &str, place: &str, asks: Vec<Value>| json!({"name": name, "place": place, "asks": asks, "talk_open": true});
    vec![
        during(
            "while the talk is open a look's write is refused, at any place",
            "other",
            vec![],
        ),
        during(
            "while the talk is open her plain ask warrants no write",
            "other",
            vec![open("ask")],
        ),
        during(
            "while the talk is open her remember ask warrants the write",
            "other",
            vec![open("remember")],
        ),
        during(
            "while the talk is open her remember ask, dropped, warrants nothing",
            "other",
            vec![ask("remember", true, None)],
        ),
        during(
            "while a practice talk is open her remember ask warrants the write",
            "practice",
            vec![open("remember")],
        ),
        case(
            "at a practice place a look's write is refused",
            "practice",
            vec![],
        ),
        case(
            "a plain ask of hers warrants no write",
            "practice",
            vec![open("ask")],
        ),
        case(
            "her remember ask, still served, warrants the write",
            "practice",
            vec![open("remember")],
        ),
        case(
            "her remember ask, dropped, warrants nothing",
            "practice",
            vec![ask("remember", true, None)],
        ),
        case(
            "her remember ask whose run is over warrants nothing",
            "practice",
            vec![ask("remember", false, Some(false))],
        ),
        case(
            "her remember ask whose run failed warrants nothing",
            "practice",
            vec![ask("remember", false, Some(true))],
        ),
        case(
            "one remember ask open among closed ones warrants the write",
            "practice",
            vec![
                ask("remember", false, Some(false)),
                open("ask"),
                open("remember"),
            ],
        ),
        case(
            "after the hang-up a place that declares nothing keeps the last look's write",
            "other",
            vec![],
        ),
        case(
            "after the hang-up a place that declares nothing needs no ask",
            "other",
            vec![ask("remember", true, None)],
        ),
    ]
    .into_iter()
    .map(|mut case| {
        let refused = practice_kept(&case);
        case["gets"] = json!({"kept": refused.is_none(), "refused": refused});
        case
    })
    .collect()
}

/// Whether one `practice` case's write is refused, and with what words
/// (null: kept): its asks as the watch holds them, read through the
/// engine's own rule.
fn practice_kept(case: &Value) -> Option<&'static str> {
    let mut asks = HashMap::new();
    for (n, ask) in case["asks"].as_array().unwrap().iter().enumerate() {
        let mut serving = Serving {
            by: By::Look(1),
            over: ask["over"].as_bool(),
            remember: ask["op"] == "remember",
            what: String::new(),
        };
        if ask["dropped"] == true {
            serving.dropped();
        }
        asks.insert(format!("a{}", n + 1), serving);
    }
    look_write_refusal(
        case["talk_open"] == true,
        case["place"] == "practice",
        || remember_open(&asks),
    )
}

/// `unsaid`: a new row of a look's, and what was said in the talk.
fn unsaid() -> Vec<Value> {
    [
        ("a number nobody said", "My phone number is 902-555-0134.", "How do I connect my phone?"),
        ("the number they said", "New phone: 902-555-0134.", "It's 902 555 0134 now."),
        ("said in words, over two lines", "New phone: (902) 555-0134.", "nine oh two\nfive five five, zero one three four"),
        ("said in Chinese digits", "新电话 9025550134", "我的新电话是九零二五五五零幺三四"),
        ("with its country code", "Phone +1 902-555-0134", "902-555-0134"),
        ("one digit off", "Phone 902-555-0135", "902-555-0134"),
        ("a date and an hour", "[2026-12-25 12:20] Car repair moved to 2026-12-30 09:15.", "next Wednesday"),
        ("a short number", "Ran 21 km in 1:52, bib 4117.", "I ran a half marathon"),
    ]
    .map(|(name, row, talk)| json!({"name": name, "row": row, "talk": talk, "refused": unsaid_number(row, talk)}))
    .to_vec()
}

/// The file as the engine says it now.
fn exported() -> Value {
    json!({
        "about": "The watch beside a live talk (src/server/live_talk/watch.rs), as cases: built by the engine's test (live_talk::watch::cases) through its own rules, and read by the phone's text side (linggen-mobile: talk_watch.dart, the same file). A look starts only for her ask (text_side ask or remember) and at hang-up; no spoken line starts one (2026-12-21). looks: a look's last answer (reply: the run completed with these words; error: its model failed it) and what is kept of it (nothing while the talk is open: talk_open) and whether the look failed. told: how one thing a look tells (tell_voice) or does (an app's write action) reaches the voice, after they said a line and the voice asked a1 (served: run r1 serves a1): only the result of what she handed off is told, all else stays quiet. practice: whether a look's memory write is kept (engine/look.rs look_write_refusal) and what a refused one is told, while the talk is open (talk_open) or after the hang-up, at a place that declares memory-scan: false (practice) or nothing (other), given the voice's asks a1.. (remember or ask, dropped, over: the run serving it ended, failed or not; null: still served). unsaid: whether a look's new row (row) is refused because it holds a long number that is not in what was said (talk): engine/look.rs unsaid_number.",
        "looks": looks(),
        "told": told(),
        "practice": {"refused": {"talk_open": TALK_OPEN, "practice": PRACTICE_PLACE}, "cases": practice()},
        "unsaid": {"told": UNSAID_NUMBER, "cases": unsaid()},
    })
}

/// Lock: the case file is what the engine says now.
#[test]
fn the_case_file_for_the_phone_is_current() {
    let now = exported();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE);
    let text = format!("{}\n", serde_json::to_string_pretty(&now).unwrap());
    if std::env::var_os("LINGGEN_WRITE_CASES").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let kept: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default())
        .unwrap_or_default();
    assert!(kept == now, "{FILE} is not what the engine says now: rewrite it (LINGGEN_WRITE_CASES=1) and give the phone its copy");
}

/// An empty answer is SILENT and no failure (the phone broke it once,
/// 2026-12-11).
#[test]
fn an_empty_look_is_silent() {
    let empty = looks()
        .into_iter()
        .find(|case| case["reply"] == "")
        .unwrap();
    assert_eq!(empty["gets"], json!({"kept": null, "failed": false}));
}
