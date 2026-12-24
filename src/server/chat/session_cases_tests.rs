//! The session spec's rows, exported for the phone's.
//!
//! The phone runs the same sessions and turns in its own code
//! (`linggen-mobile` `lib/services/session/`): one table with this engine's
//! names and rows. What the engine says of them is built here, by calling its
//! own functions, and kept in `src/server/chat/session_cases.json`. The
//! phone's tests read a copy of that file and fail when its table says
//! otherwise, unless the difference is listed there with its reason; this
//! test fails when the file is not what the engine says now.
//!
//! Rewrite it after a change on purpose:
//! `LINGGEN_WRITE_CASES=1 scripts/scratch-test.sh chat::session_cases_tests`,
//! then give the phone its copy (`tool/sync_copies.sh` there).
//!
//! Not in it: what a look keeps and a practice place
//! (`live_talk/watch_cases.json`), and the view a voice's text side keeps
//! (`live_talk/talk_view_cases.json`).

use super::TurnStart;
use crate::engine::permission::PermissionMode;
use crate::engine::session_policy::{ConsumerCeiling, SessionPolicy, Whose};
use crate::engine::session_spec::{
    delegate, takes_a_live_talk, Context, Memory, Preset, SessionSpec, HANDOFF_PREFIX,
};
use crate::state_fs::sessions::{SessionMeta, SessionRuntime};
use serde_json::{json, Value};

const FILE: &str = "src/server/chat/session_cases.json";

/// The preset after this one, none after the last: a new preset does not
/// compile until it is in the file.
fn next(preset: Preset) -> Option<Preset> {
    Some(match preset {
        Preset::Chat => Preset::App,
        Preset::App => Preset::Daily,
        Preset::Daily => Preset::Companion,
        Preset::Companion => Preset::Handoff,
        Preset::Handoff => Preset::Mission,
        Preset::Mission => Preset::Delegate,
        Preset::Delegate => Preset::OneOff,
        Preset::OneOff => Preset::OldClaude,
        Preset::OldClaude => return None,
    })
}

/// The sessions kept on disk that are `preset`, by what their meta holds.
fn kept(preset: Preset) -> Vec<(&'static str, SessionMeta)> {
    let meta = |id: &str, creator: &str| SessionMeta {
        id: id.into(),
        creator: creator.into(),
        ..Default::default()
    };
    let at_an_app = |id: &str, creator: &str| SessionMeta {
        skill: Some("an-app".into()),
        ..meta(id, creator)
    };
    match preset {
        Preset::Chat => vec![("a person's chat", meta("sess-1", "user"))],
        Preset::App => vec![("an app's chat", at_an_app("sess-1", "skill"))],
        Preset::Daily => vec![("the day's session", meta("sess-day-2026-12-22", "user"))],
        Preset::Companion => vec![("the companion's own thread", meta("sess-yinyue", "user"))],
        Preset::Handoff => vec![
            (
                "a hand-off to an app",
                at_an_app(&format!("{HANDOFF_PREFIX}1"), "agent"),
            ),
            (
                "a hand-off to home",
                meta(&format!("{HANDOFF_PREFIX}1"), "agent"),
            ),
        ],
        Preset::Mission => vec![("a mission's run", meta("sess-1", "mission"))],
        Preset::Delegate => vec![(
            "an outside caller's run",
            SessionMeta {
                params: [(
                    delegate::TOOLS_PARAM.to_string(),
                    delegate::toolset_param(false).to_string(),
                )]
                .into(),
                ..meta("sess-1", "external")
            },
        )],
        Preset::OneOff => vec![
            (
                "an app's one-off job, tools withheld",
                SessionMeta {
                    withheld_tools: vec!["A".into()],
                    ..at_an_app("sess-1", "skill")
                },
            ),
            (
                "an app's session bound to its values (a save)",
                SessionMeta {
                    params: [("save".to_string(), "1".to_string())].into(),
                    ..at_an_app("sess-1", "skill")
                },
            ),
        ],
        Preset::OldClaude => vec![(
            "an old Claude session",
            SessionMeta {
                runtime: SessionRuntime::ClaudeAgentSdk,
                ..meta("sess-1", "user")
            },
        )],
    }
}

/// The word of a closed set's value: its variant's name.
fn word(value: &impl std::fmt::Debug) -> String {
    let said = format!("{value:?}");
    said.split(|c: char| !c.is_alphanumeric())
        .next()
        .unwrap_or_default()
        .to_string()
}

fn context(context: Context) -> Value {
    match context {
        Context::Own { threshold } => json!({"is": "Own", "threshold": threshold}),
        Context::Daily => {
            json!({"is": "Daily", "starts_at_hour": crate::state_fs::day_session::DAY_STARTS_AT_HOUR})
        }
        Context::Rolling { fraction, live } => {
            json!({"is": "Rolling", "fraction": (f64::from(fraction) * 100.0).round() / 100.0, "live": live})
        }
    }
}

fn presets() -> Vec<Value> {
    std::iter::successors(Some(Preset::Chat), |preset| next(*preset))
        .flat_map(|preset| {
            kept(preset)
                .into_iter()
                .map(move |(name, meta)| (preset, name, meta))
        })
        .map(|(preset, name, meta)| {
            let spec = SessionSpec::of(&meta);
            assert_eq!(spec.preset, preset, "{name}: its meta is another preset's");
            json!({
                "preset": word(&spec.preset),
                "name": name,
                "seat": word(&spec.seat),
                "folder": word(&spec.folder),
                "tools": word(&spec.tools),
                "memory": word(&spec.memory),
                "framing": word(&spec.framing),
                "permission": word(&spec.permission),
                "context": context(spec.context),
                "takes_work": preset.takes_work(),
                "is_open_talk": preset.is_open_talk(),
                "takes_a_live_talk": takes_a_live_talk(&meta),
            })
        })
        .collect()
}

/// A typed turn of the day's session: who sent it, where it stands, at what
/// level, and what is left of the row.
fn narrowed() -> Vec<Value> {
    let owner = SessionPolicy::owner;
    let another = || SessionPolicy {
        whose: Whose::NoAccount,
        ..SessionPolicy::owner()
    };
    let guest = || SessionPolicy::consumer(ConsumerCeiling::default());
    let rows: Vec<(&str, SessionPolicy, &str, Option<PermissionMode>)> = vec![
        ("the owner at home", owner(), "user", None),
        ("the owner at an app", owner(), "skill", None),
        ("a mission's turn", owner(), "mission", None),
        (
            "the owner's device at admin",
            owner(),
            "user",
            Some(PermissionMode::Admin),
        ),
        (
            "a device at edit",
            owner(),
            "user",
            Some(PermissionMode::Edit),
        ),
        (
            "a device at read",
            owner(),
            "user",
            Some(PermissionMode::Read),
        ),
        ("another account's turn", another(), "user", None),
        ("a room's guest", guest(), "user", None),
    ];
    let (_, day) = kept(Preset::Daily).remove(0);
    rows.into_iter()
        .map(|(name, policy, turn_of, ceiling)| {
            let spec = SessionSpec::of(&day).typed(policy, Memory::of_turn(turn_of), ceiling);
            json!({
                "name": name,
                "turn_of": turn_of,
                "level": ceiling.as_ref().map(word),
                "gets": {
                    "memory": word(&spec.memory),
                    "permission": word(&spec.permission),
                    "ceiling": spec.ceiling.as_ref().map(word),
                },
            })
        })
        .collect()
}

/// Which day a talk begun at a local clock belongs to: the clock's face
/// alone, wherever it hangs, so the phone reads its own the same way.
fn days() -> Vec<Value> {
    use crate::state_fs::day_session::day_of;
    [
        "2026-12-22T00:00:00",
        "2026-12-22T03:59:59",
        "2026-12-22T04:00:00",
        "2026-12-22T23:59:59",
        "2026-12-01T01:30:00",
        "2027-01-01T03:00:00",
        "2028-03-01T03:59:00",
        // The nights the clock jumps, in Halifax: 04:00 is still the hour.
        "2026-03-08T03:30:00",
        "2026-03-08T04:30:00",
        "2026-11-01T03:30:00",
        "2026-11-01T04:00:00",
    ]
    .into_iter()
    .map(|clock| {
        let face: chrono::NaiveDateTime = clock.parse().unwrap();
        json!({"clock": clock, "day": day_of(&face.and_utc()).to_string()})
    })
    .collect()
}

/// `past_talk` on the days of a made-up person: what each question answers.
fn past_talk() -> Value {
    use crate::state_fs::past_talk::{answer, Line, DAY, DESCRIPTION, TOOL, WORDS};
    let line = |who: &str, said: &str| Line {
        who: who.into(),
        said: said.into(),
        at: None,
    };
    let long = format!("{}The spare key is under the blue pot.{}", "It rained again. ".repeat(30), " Then it stopped.".repeat(30));
    let at_an_app = Line {
        at: Some("cfo".into()),
        ..line("them", "Lunch was 14 dollars.")
    };
    let days: Vec<(&str, Vec<Line>)> = vec![
        ("2026-12-22", vec![line("them", "Is the flight on time today?")]),
        (
            "2026-12-21",
            vec![
                line("them", "My sister Mia is flying in on Thursday, her flight lands at 6:40 pm."),
                line("ling", "That sounds fun! Shall I remind you to leave for the airport?"),
                line("them", "She is allergic to peanuts."),
                line("yinyue", "Then no satay for Mia."),
                at_an_app,
            ],
        ),
        (
            "2026-12-19",
            vec![
                line("them", "妹妹周四的航班晚上六点四十到。"),
                line("ling", "好，我记下了。"),
                line("them", &long),
            ],
        ),
        (
            "2026-12-01",
            (0..40).map(|i| line("ling", &format!("{i}: {}", "a long evening ".repeat(20)))).collect(),
        ),
        ("2026-11-30", vec![]),
    ];
    let on = |iso: &str| iso.parse::<chrono::NaiveDate>().unwrap();
    let today = on("2026-12-22");
    let kept: Vec<_> = days.iter().map(|(iso, _)| on(iso)).collect();
    let read = |day| days.iter().find(|(iso, _)| on(iso) == day).map(|(_, lines)| lines.clone()).unwrap_or_default();
    let asks: Vec<(&str, Option<&str>, Option<&str>)> = vec![
        ("yesterday", Some("yesterday"), None),
        ("a day by its date", Some("2026-12-19"), None),
        ("a day too long to be read whole", Some("2026-12-01"), None),
        ("today, when it is asked for", Some(" Today "), None),
        ("a day nothing is kept of", Some("2026-12-20"), None),
        ("a day kept with nothing said in it", Some("2026-11-30"), None),
        ("a day that is none", Some("last week"), None),
        ("a date in another shape", Some("2026-1-5"), None),
        ("neither", None, None),
        ("empty is not given", Some(""), Some(" ")),
        ("words, the best line first, and none of today", None, Some("sister flight land time")),
        ("words in another case, a number", None, Some("MIA 6:40")),
        ("Chinese words, by their pairs", None, Some("妹妹航班几点")),
        ("words deep in a long line", None, Some("spare key")),
        ("words nobody said", None, Some("dentist zebra")),
        ("only common words", None, Some("what did you say")),
        ("words in one day", Some("2026-12-21"), Some("lunch")),
        ("words in one day that has none", Some("yesterday"), Some("spare key")),
    ];
    let cases: Vec<Value> = asks
        .into_iter()
        .map(|(name, day, words)| json!({"name": name, "day": day, "words": words, "answer": answer(day, words, today, &kept, read)}))
        .collect();
    let kept: serde_json::Map<String, Value> = days
        .iter()
        .map(|(iso, lines)| {
            let lines = lines.iter().map(|l| json!({"who": l.who, "said": l.said, "at": l.at})).collect();
            (iso.to_string(), Value::Array(lines))
        })
        .collect();
    json!({
        "tool": TOOL, "description": DESCRIPTION, "day": DAY, "words": WORDS,
        "today": today.to_string(), "kept": kept, "cases": cases,
    })
}

/// The file as the engine says it now.
fn exported() -> Value {
    use crate::engine::tools::{HANG_UP, HANG_UP_TAKEN, HANG_UP_WHEN};
    let hands: serde_json::Map<String, Value> = crate::engine::turn_place::hands()
        .iter()
        .map(|(name, tools)| (name.to_string(), json!(tools)))
        .collect();
    json!({
        "about": "The session spec (engine/session_spec), a turn's start (server/chat/turn_start.rs) and the hands (engine/turn_place/toolset.rs), as cases: built by the engine's test (chat::session_cases) through its own functions, and read by the phone's table (linggen-mobile: lib/services/session/, the same file). presets: each kind of session as its meta makes it, and its row. turns: each start of a turn and what it says of the turn. hands: the closed lists of tools, by the engine's names. narrowed: a typed turn of the day's session by who sent it, where it stands (turn_of: user is home, skill an app) and the device's level. days: which day a talk begun at a local clock belongs to (state_fs/day_session.rs day_of). past_talk: the tool that reads an earlier day back (state_fs/past_talk.rs), its words, a few kept days and what each question of them answers. hang_up: the words of the tool that ends a live talk (engine/tools/builtin/hang_up.rs): when she calls it, and what it answers.",
        "presets": presets(),
        "turns": TurnStart::exported(),
        "hands": hands,
        "narrowed": narrowed(),
        "days": days(),
        "past_talk": past_talk(),
        "hang_up": {"tool": HANG_UP, "when": HANG_UP_WHEN, "taken": HANG_UP_TAKEN},
    })
}

/// Lock: the case file is what the engine says now.
#[test]
fn the_case_file_for_the_phone_is_current() {
    let now = format!("{}\n", serde_json::to_string_pretty(&exported()).unwrap());
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE);
    if std::env::var_os("LINGGEN_WRITE_CASES").is_some() {
        std::fs::write(&path, &now).unwrap();
    }
    let kept = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(kept == now, "{FILE} is not what the engine says now: rewrite it (LINGGEN_WRITE_CASES=1) and give the phone its copy");
}
