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
//! What is in it: which kept line starts a look; what a look's reply keeps
//! and whether the look failed; how a notice quotes a spoken line; when the
//! rate limit's floor holds; how what a look tells or does reaches the
//! voice (`told`: what was asked for is said aloud, what is found or done
//! unasked stays quiet, built through the view, `talk_view::Section::weight`;
//! the whole view is held by `talk_view_cases.json`); whether a look's
//! memory write is kept at a practice place (`practice`: the words, and
//! the rule `engine::look::practice_refusal` over the talk's asks, read as
//! `Talk::remembers` reads them). Not in it: the order of looks (one at a time,
//! what comes meanwhile), and where an ask goes — the phone differs there on
//! purpose (`talk_watch.dart`'s header).

use super::super::rows::Who;
use super::*;
use crate::cannot_run::CannotRun;
use crate::engine::look::{practice_refusal, PRACTICE_PLACE};
use crate::provider::error::ProviderErrorKind;
use crate::server::talk_view::{FOR_THEM, TELL_VOICE, TEXT_SIDE};
use serde_json::{json, Value};

const FILE: &str = "src/server/live_talk/watch_cases.json";

/// The agent a look runs as in the cases.
const AGENT: &str = "ling";

/// Which kept lines start a look.
fn lines() -> Vec<Value> {
    let case = |name: &str, who: Who, word: &str| json!({"name": name, "who": word, "gets": {"looks": who.starts_a_look()}});
    vec![
        case("a person's line starts a look", Who::Person, "person"),
        case(
            "her own line starts no look: the look would tell her what she said, and she would say it again",
            Who::Ling,
            "ling",
        ),
    ]
}

/// How a look ended: its reply (a run that completed), or how its model
/// refused it. `error`: `failed` (a provider failure), `rate_limit`,
/// `usage_limit`.
fn looks() -> Vec<Value> {
    let reply = |name: &str, reply: &str| json!({"name": name, "reply": reply});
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
        reply(
            "a final paragraph that is SILENT keeps nothing",
            "Checked it.\n\nSILENT",
        ),
        reply("SILENT inside a sentence is words", "I will stay silent"),
        error("a provider failure fails the look", "failed"),
        error(
            "a rate limit fails the look and holds the next",
            "rate_limit",
        ),
        error(
            "a used-up allowance fails the look and holds the next",
            "usage_limit",
        ),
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
    let provider = |kind| CannotRun::Provider { model: None, kind };
    let (status, why) = match case["error"].as_str() {
        None => (AgentRunStatus::Completed, None),
        Some("failed") => (
            AgentRunStatus::Failed,
            Some(provider(ProviderErrorKind::Server5xx)),
        ),
        Some("rate_limit") => (
            AgentRunStatus::Failed,
            Some(provider(ProviderErrorKind::RateLimit)),
        ),
        Some("usage_limit") => (
            AgentRunStatus::Failed,
            Some(CannotRun::UsageLimit {
                model: None,
                resets_at: "later".into(),
                resets_in_secs: 60,
            }),
        ),
        Some(other) => panic!("no such error: {other}"),
    };
    let ended = ended_of(Some("r1".into()), Some((status, why)));
    let kept = case["reply"]
        .as_str()
        .and_then(|reply| reply_kept(AGENT, reply));
    json!({"kept": kept, "failed": ended.failed, "rate_limited": ended.rate_limited})
}

/// How a notice quotes a spoken line.
fn quotes() -> Vec<Value> {
    let long = "word ".repeat(200);
    [
        ("person", "  I moved to Halifax.  "),
        ("ling", "Since when?"),
        ("person", long.as_str()),
    ]
    .into_iter()
    .map(|(who, words)| json!({"who": who, "words": words, "gets": quoted(who == "person", words)}))
    .collect()
}

/// When a person's row waits for the floor: `ends_in_ms` from now (null:
/// no floor; 0: it is over now).
fn floor() -> Vec<Value> {
    let now = Instant::now();
    let case = |name: &str, ends_in_ms: Option<u64>, hung_up: bool| {
        let st = State {
            floor_until: ends_in_ms.map(|ms| now + Duration::from_millis(ms)),
            hung_up,
            ..Default::default()
        };
        json!({"name": name, "ends_in_ms": ends_in_ms, "hung_up": hung_up,
               "gets": {"holds": floor_holds(&st, now).is_some()}})
    };
    vec![
        case("no floor holds nothing", None, false),
        case(
            "a floor still ahead holds a person's row",
            Some(1_000),
            false,
        ),
        case("a floor that is over holds nothing", Some(0), false),
        case(
            "the hang-up's last look waits for no floor",
            Some(1_000),
            true,
        ),
    ]
}

/// How what a look tells or does reaches the voice (Hanli 2026-12-11: what
/// the person asked for is said aloud; what the text side finds or does
/// unasked stays quiet). Each case: what was said and asked, then one thing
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
            "a find for what they asked aloud is told",
            "found",
            Some(FOR_THEM),
        ),
        tell("a find for her ask is told", "found", Some("a1")),
        tell("a find nobody asked for stays quiet", "found", None),
        tell("a find for no ask open stays quiet", "found", Some("a9")),
        tell("a correction is told", "correct", None),
        tell("a question for them is told", "ask_them", None),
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
/// practice is not a fact about them). Each case: the place (`practice`: it
/// declares `memory-scan: false`; `other`: nothing), and the voice's asks
/// in this talk, `a1` on, each a `remember` or a plain `ask`, maybe
/// `dropped`, and `over` once the run serving it ended (`failed` or not;
/// null: still served). A typed turn and the after-class turn are no looks,
/// and are not here: they write as ever.
fn practice() -> Vec<Value> {
    let ask = |op: &str, dropped: bool, over: Option<bool>| json!({"op": op, "dropped": dropped, "over": over});
    let case = |name: &str, place: &str, asks: Vec<Value>| json!({"name": name, "place": place, "asks": asks});
    let open = |op| ask(op, false, None);
    vec![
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
            "a place that declares nothing keeps the write",
            "other",
            vec![],
        ),
        case(
            "a place that declares nothing needs no ask",
            "other",
            vec![ask("remember", true, None)],
        ),
    ]
    .into_iter()
    .map(|mut case| {
        case["gets"] = json!({"kept": practice_kept(&case)});
        case
    })
    .collect()
}

/// Whether one `practice` case's write is kept: its asks as the watch holds
/// them, read through the engine's own rule.
fn practice_kept(case: &Value) -> bool {
    let mut asks = HashMap::new();
    for (n, ask) in case["asks"].as_array().unwrap().iter().enumerate() {
        let mut serving = Serving {
            by: By::Look(1),
            over: ask["over"].as_bool(),
            remember: ask["op"] == "remember",
        };
        if ask["dropped"] == true {
            serving.dropped();
        }
        asks.insert(format!("a{}", n + 1), serving);
    }
    practice_refusal(case["place"] == "practice", || remember_open(&asks)).is_none()
}

/// The file as the engine says it now.
fn exported() -> Value {
    json!({
        "about": "The watch beside a live talk (src/server/live_talk/watch.rs, rows.rs), as cases: built by the engine's test (live_talk::watch::cases) through its own rules, and read by the phone's text side (linggen-mobile: talk_watch.dart, the same file). lines: which kept line starts a look. looks: a look's last answer (reply: the run completed with these words; error: how the model refused it) and what is kept of it and whether the look failed. quotes: how a notice quotes a spoken line. floor: whether the rate limit's floor holds a person's row back. told: how one thing a look tells (tell_voice) or does (an app's write action) reaches the voice, after they said a line and the voice asked a1 (served: run r1 serves a1): what was asked for is told, what is found or done unasked stays quiet. practice: whether a look's memory write is kept (engine/look.rs practice_refusal), at a place that declares memory-scan: false (practice) or nothing (other), given the voice's asks a1.. (remember or ask, dropped, over: the run serving it ended, failed or not; null: still served); refused: what a refused write is told.",
        "floor_secs": WATCH_FLOOR.as_secs(),
        "said_chars": SAID_CHARS,
        "lines": lines(),
        "looks": looks(),
        "quotes": quotes(),
        "floor": floor(),
        "told": told(),
        "practice": {"refused": PRACTICE_PLACE, "cases": practice()},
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

/// The two rules the phone broke, said plainly: her line starts no look;
/// an empty answer is SILENT and no failure.
#[test]
fn her_line_starts_no_look_and_an_empty_look_is_silent() {
    assert!(Who::Person.starts_a_look());
    assert!(!Who::Ling.starts_a_look());
    let empty = looks()
        .into_iter()
        .find(|case| case["reply"] == "")
        .unwrap();
    assert_eq!(
        empty["gets"],
        json!({"kept": null, "failed": false, "rate_limited": false})
    );
}
