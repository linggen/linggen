//! The lock: a turn's settings are set when the turn starts and put back
//! when it ends, in one place (`turn_place::turn`), and the agent loop is
//! started from the listed places only. A new writer of a turn's setting,
//! or a new caller of the loop, fails here until it is looked at and
//! listed. The listed counts only ever fall.

use std::path::Path;

/// The engine's fields a turn sets for itself, and what it leaves for its
/// caller to read (its run, its last words, what it spent).
const TURN_FIELDS: &[&str] = &[
    "task",
    "observations",
    "pending_images",
    "reply_held",
    "task_unkept",
    "second_ask",
    "streamed",
    "inbox",
    "plan_mode",
    "turn_language",
    "turn_place_text",
    "turn_fault",
    "turn_aloud",
    "turn_unheard",
    "turn_note",
    "turn_tool_allowlist",
    "withheld_tools",
    "suggest_followups",
    "kickoff_queue",
    "kickoff_stop",
    "kickoff_fresh",
    "kickoff_then",
    "last_run_id",
    "last_assistant_text",
    "session_lead",
    "session_tools",
    "run_usage",
    "run_faults",
    "made_sound",
    "cards_shown",
];

/// The turn's fields only the engine may touch: the binary cannot write
/// them at all. What a turn leaves for its caller (`last_run_id`,
/// `last_assistant_text`) stays readable; the scan above holds its writers.
const PRIVATE: &[&str] = &[
    "task",
    "observations",
    "pending_images",
    "reply_held",
    "second_ask",
    "streamed",
    "inbox",
    "plan_mode",
    "turn_language",
    "turn_place_text",
    "turn_fault",
    "turn_aloud",
    "turn_unheard",
    "turn_note",
    "turn_tool_allowlist",
    "withheld_tools",
    "suggest_followups",
    "kickoff_queue",
    "kickoff_stop",
    "kickoff_fresh",
    "kickoff_then",
    "session_lead",
    "session_tools",
    "run_usage",
    "run_faults",
    "made_sound",
    "cards_shown",
];

/// Calls that change a field in place.
const MUTATORS: &[&str] = &[
    "clear()",
    "extend(",
    "insert(",
    "push(",
    "push_back(",
    "pop_front(",
    "take()",
    "retain(",
    "remove(",
    "drain(",
    "truncate(",
];

/// The writers of a turn's settings outside `turn_place/`, by file: how
/// many, and why.
const LISTED: &[(&str, usize, &str)] = &[
    // The loop itself: what it observes, its last words, the kickoff it drains.
    (
        "crates/linggen-engine/src/engine/mod.rs",
        20,
        "the loop drains a mission's kickoff and keeps its last words (a held turn's plain reply too); tests",
    ),
    (
        "crates/linggen-engine/src/engine/context.rs",
        3,
        "the loop's observations; the reply its caller reads (`keep_last_reply`)",
    ),
    (
        "crates/linggen-engine/src/engine/plan.rs",
        1,
        "a plan leaves plan mode",
    ),
    (
        "crates/linggen-engine/src/engine/light_turn.rs",
        1,
        "a light turn streams nothing",
    ),
    (
        "crates/linggen-engine/src/engine/prompt/mod.rs",
        1,
        "the first message takes the pending images",
    ),
    (
        "crates/linggen-engine/src/engine/types.rs",
        2,
        "a delegated child's task",
    ),
    (
        "crates/linggen-engine/src/engine/tools/delegation.rs",
        1,
        "a delegated child's task (its own fresh engine)",
    ),
    (
        "crates/linggen-engine/src/engine/tool_card.rs",
        1,
        "the card a call brought, so the same one stands once",
    ),
    // Bypasses: a turn's settings written by its caller.
    // Not the engine's: another struct's field of the same name.
    (
        "crates/linggen-engine/src/engine/background.rs",
        1,
        "a background task's entry",
    ),
    (
        "crates/linggen-engine/src/engine/dispatch.rs",
        1,
        "a Task call's arguments",
    ),
    (
        "src/server/day_session.rs",
        1,
        "SessionMeta::withheld_tools",
    ),
    // Tests.
    (
        "crates/linggen-engine/src/engine/tool_card_tests.rs",
        3,
        "tests",
    ),
    (
        "crates/linggen-engine/src/engine/suggestion/mod.rs",
        4,
        "tests",
    ),
    (
        "crates/linggen-engine/src/engine/prompt/notes.rs",
        2,
        "tests",
    ),
    (
        "crates/linggen-engine/src/engine/prompt/care_tests.rs",
        1,
        "tests",
    ),
    (
        "crates/linggen-engine/src/engine/prompt/persona_tests.rs",
        6,
        "tests",
    ),
    (
        "crates/linggen-engine/src/engine/prompt/world/tests.rs",
        1,
        "a test",
    ),
    (
        "crates/linggen-engine/src/engine/session_spec/tests.rs",
        1,
        "a test (SessionMeta)",
    ),
    (
        "crates/linggen-engine/src/engine/session_spec/hands.rs",
        1,
        "a test (SessionMeta)",
    ),
    (
        "crates/linggen-engine/src/engine/steer_loop_tests.rs",
        1,
        "a test",
    ),
    (
        "crates/linggen-engine/src/engine/held_loop_tests.rs",
        1,
        "a test",
    ),
];

/// Callers of the agent loop (`run_agent_loop`, and the chat's wrapper of
/// it, `run_loop_with_tracking`), by file: how many, and why. Each runs
/// inside a turn begun by `begin_turn`.
const LOOP_CALLERS: &[(&str, usize, &str)] = &[
    (
        "src/server/chat/cloud_gate.rs",
        2,
        "every chat run, inside the chat's wrapper",
    ),
    ("src/server/chat/runtime.rs", 1, "the chat's wrapper itself"),
    (
        "src/server/chat/skill_dispatch.rs",
        1,
        "a started skill's run, in run_session_turn",
    ),
    (
        "src/server/chat/structured.rs",
        1,
        "a reply's run, in run_session_turn",
    ),
    (
        "src/server/chat/plan_flow.rs",
        2,
        "a plan's run in run_session_turn; an approved plan's, in its own turn",
    ),
    (
        "crates/linggen-engine/src/extensions/missions/scheduler.rs",
        1,
        "a mission run",
    ),
    ("src/server/mcp_agent.rs", 1, "an agent_run"),
    (
        "crates/linggen-engine/src/engine/tools/delegation.rs",
        1,
        "a Task child, on a fresh engine dropped after it",
    ),
    (
        "crates/linggen-engine/src/engine/steer_loop_tests.rs",
        1,
        "a test",
    ),
    (
        "crates/linggen-engine/src/engine/cut_loop_tests.rs",
        1,
        "a test",
    ),
    (
        "crates/linggen-engine/src/engine/held_loop_tests.rs",
        1,
        "a test",
    ),
    (
        "crates/linggen-engine/src/engine/overflow_loop_tests.rs",
        1,
        "a test",
    ),
];

fn is_ident(c: char) -> bool {
    c == '_' || c.is_ascii_alphanumeric()
}

/// Whether the match of `.field` at `at` is borrowed mutably: `&mut x.field`.
fn borrowed_mut(text: &str, at: usize) -> bool {
    let head = text[..at].trim_end_matches(|c: char| is_ident(c) || c == '.');
    head.ends_with("&mut ")
}

/// Whether what follows a field (past any `.sub` fields) writes it.
fn writes_after(rest: &str) -> bool {
    let mut rest = rest;
    loop {
        let trimmed = rest.trim_start();
        if let Some(op) = trimmed.strip_prefix('=') {
            return !op.starts_with('=');
        }
        let Some(after_dot) = trimmed.strip_prefix('.') else {
            return false;
        };
        if MUTATORS.iter().any(|m| after_dot.starts_with(m)) {
            return true;
        }
        let ident_end = after_dot
            .find(|c: char| !is_ident(c))
            .unwrap_or(after_dot.len());
        if ident_end == 0 {
            return false;
        }
        rest = &after_dot[ident_end..];
    }
}

/// Writes of `.field` in `text`: an assignment (not `==`), a call that
/// changes it in place, or a `&mut` borrow of it.
fn writes(text: &str, field: &str) -> usize {
    let needle = format!(".{field}");
    text.match_indices(&needle)
        .filter(|(at, _)| {
            let rest = &text[at + needle.len()..];
            if rest.starts_with(is_ident) {
                return false;
            }
            writes_after(rest) || borrowed_mut(text, *at)
        })
        .count()
}

fn turn_writes(text: &str) -> usize {
    TURN_FIELDS.iter().map(|f| writes(text, f)).sum()
}

/// Every Rust file of the binary and the engine, by its path from the root,
/// with its text; `turn_place/` itself left out.
fn sources() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in ["src", "crates/linggen-engine/src"] {
        crate::lock_scan::rust_files(&root.join(dir), &mut files);
    }
    files
        .into_iter()
        .map(|file| {
            let rel = file
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .to_string();
            let text = std::fs::read_to_string(&file).unwrap();
            (rel, text)
        })
        .filter(|(rel, _)| !rel.starts_with("crates/linggen-engine/src/engine/turn_place/"))
        .collect()
}

/// Each file whose count is not the listed one, as `(file, found, listed)`;
/// and each listed file that no longer exists.
fn mismatches(
    count: impl Fn(&str) -> usize,
    listed: &[(&str, usize, &str)],
) -> Vec<(String, usize, usize)> {
    let sources = sources();
    let mut wrong: Vec<(String, usize, usize)> = sources
        .iter()
        .filter_map(|(rel, text)| {
            let found = count(text);
            let want = listed.iter().find(|(f, _, _)| *f == rel).map_or(0, |e| e.1);
            (found != want).then(|| (rel.clone(), found, want))
        })
        .collect();
    for (file, want, _) in listed {
        if !sources.iter().any(|(rel, _)| rel == file) {
            wrong.push((file.to_string(), 0, *want));
        }
    }
    wrong.sort();
    wrong
}

#[test]
fn a_turns_settings_are_written_in_one_place() {
    let wrong = mismatches(turn_writes, LISTED);
    assert!(
        wrong.is_empty(),
        "a turn's settings written outside turn_place::turn — begin the turn \
         with them, or list the file (file, found, listed):\n{wrong:#?}"
    );
}

#[test]
fn the_agent_loop_is_started_from_the_listed_places() {
    let calls = |text: &str| {
        text.matches(".run_agent_loop(").count() + text.matches("run_loop_with_tracking(").count()
    };
    let wrong = mismatches(calls, LOOP_CALLERS);
    assert!(
        wrong.is_empty(),
        "a new caller of the agent loop — start a turn through run_session_turn \
         or begin_turn, or list it (file, found, listed):\n{wrong:#?}"
    );
}

/// Every `ServerEvent::Token` named outside its one maker
/// (`ServerEvent::from_agent_event`, off the agent-event queue), by file.
const TOKEN_EVENTS: &[(&str, usize, &str)] = &[
    ("src/server/ui_events/chat.rs", 1, "reads it for the page"),
    ("src/server/ui_events/tests.rs", 2, "tests"),
    ("src/server/mod.rs", 1, "a test"),
];

/// A run's words go out with the rest it sends (`AgentEngine::stream`). Sent
/// to the bus any other way they can come after their finished reply, which
/// the page then shows twice.
#[test]
fn a_runs_words_are_sent_one_way() {
    let wrong = mismatches(|text| text.matches("ServerEvent::Token {").count(), TOKEN_EVENTS);
    assert!(
        wrong.is_empty(),
        "stream a run's words by AgentEngine::stream, or list the reader (file, found, listed):\n{wrong:#?}"
    );
}

/// Who asks whose tools a turn holds at its place (`turn_place::toolset`),
/// by file: how many, and for what.
const PLACE_TOOLS_READERS: &[(&str, usize, &str)] = &[
    (
        "crates/linggen-engine/src/engine/prompt/mod.rs",
        6,
        "what is offered, in hand and may be called, what is withheld, the memory part",
    ),
    (
        "crates/linggen-engine/src/engine/catalogue/tests.rs",
        2,
        "a test",
    ),
    (
        "crates/linggen-engine/src/engine/skill_activation.rs",
        3,
        "a skill taken up here: lent beside hers, or narrowing the turn",
    ),
    (
        "crates/linggen-engine/src/engine/dispatch.rs",
        2,
        "the set a `Task` child is held to, and whose grants it is judged under",
    ),
    (
        "crates/linggen-engine/src/engine/tool_exec.rs",
        3,
        "the grants a call is judged under, its recheck after an Auto review, and the read filter's",
    ),
    (
        "crates/linggen-engine/src/engine/catalogue/mod.rs",
        1,
        "who has a directory of tools",
    ),
];

/// Whose tools a turn holds at an app's place is decided in
/// `turn_place::toolset`, once, as the turn enters (`bind`). A new reader is
/// looked at and listed; a second place that decides it does not pass.
#[test]
fn whose_tools_a_place_gives_is_decided_once() {
    const ASKS: &[&str] = &[
        ".place_tools()",
        ".grants_for(",
        ".tools_for_a_subagent(",
        ".app_a_subagent_works_beside(",
        ".skill_takes_the_turn(",
        ".may_hold_whole_set()",
        ".in_hand(",
        ".in_hand_names(",
        ".offered_names_at_an_app(",
    ];
    let asks = |text: &str| ASKS.iter().map(|ask| text.matches(ask).count()).sum();
    let wrong = mismatches(asks, PLACE_TOOLS_READERS);
    assert!(
        wrong.is_empty(),
        "a new reader of whose tools a place gives (file, found, listed):\n{wrong:#?}"
    );

    let decided = [
        ("bind.rs", include_str!("bind.rs"), 1),
        ("toolset.rs", include_str!("toolset.rs"), 1),
        ("turn.rs", include_str!("turn.rs"), 0),
        ("entrance.rs", include_str!("entrance.rs"), 0),
        ("mod.rs", include_str!("mod.rs"), 0),
    ];
    for (file, text, want) in decided {
        assert_eq!(
            text.matches(".tools = ").count(),
            want,
            "{file} sets whose tools a turn holds"
        );
    }
    // Outside this folder the field cannot be written at all.
    assert!(include_str!("bind.rs").contains("pub(super) tools: PlaceTools,"));
}

/// What is in hand is said by `toolset::in_hand` alone, for every driver and
/// place, and asked where the definitions are made. A driver is told apart
/// in the listed files only: a new one is looked at, and listed.
#[test]
fn what_is_in_hand_is_decided_in_one_place() {
    let asks = |text: &str| text.matches(".in_hand(").count();
    let callers: &[(&str, usize, &str)] = &[
        (
            "crates/linggen-engine/src/engine/prompt/mod.rs",
            1,
            "the definitions in hand",
        ),
        (
            "crates/linggen-engine/src/engine/catalogue/tests.rs",
            2,
            "a test",
        ),
    ];
    let wrong = mismatches(asks, callers);
    assert!(
        wrong.is_empty(),
        "a second asker of what is in hand:\n{wrong:#?}"
    );
    let others = mismatches(
        |text| text.matches("fn in_hand").count(),
        &[(
            "crates/linggen-engine/src/engine/prompt/mod.rs",
            1,
            "in_hand_definitions: the definitions `in_hand` keeps",
        )],
    );
    assert!(
        others.is_empty(),
        "a second decider of what is in hand:\n{others:#?}"
    );
    // The other apps' instant tools a voice holds come from one list too.
    let elsewhere = mismatches(
        |text| text.matches(".instant_elsewhere()").count(),
        &[
            ("crates/linggen-engine/src/engine/prompt/mod.rs", 1, "her tools and her prompt"),
            ("crates/linggen-engine/src/engine/catalogue/mod.rs", 1, "what a call by such a name runs"),
        ],
    );
    assert!(elsewhere.is_empty(), "a new asker of the instant tools from elsewhere:\n{elsewhere:#?}");

    let told_apart = |text: &str| text.matches("Driver::LiveVoice").count();
    let listed: &[(&str, usize, &str)] = &[
        (
            "crates/linggen-engine/src/engine/session_spec/driver.rs",
            1,
            "what it withholds",
        ),
        (
            "crates/linggen-engine/src/engine/session_spec/apply.rs",
            1,
            "its prompt row",
        ),
        (
            "crates/linggen-engine/src/engine/catalogue/mod.rs",
            2,
            "it always has a directory; its wire names",
        ),
        (
            "crates/linggen-engine/src/engine/prompt/mod.rs",
            1,
            "its cards",
        ),
        (
            "crates/linggen-engine/src/engine/live_loop.rs",
            1,
            "a step of the typed loop it may not take",
        ),
        (
            "crates/linggen-engine/src/engine/side.rs",
            1,
            "the voice's driver, its side's fact",
        ),
        ("src/server/chat/turn_start.rs", 1, "its test"),
        (
            "src/server/chat/handler.rs",
            1,
            "the turn's loop: typed, or fed by the voice",
        ),
        ("src/server/chat/admin.rs", 2, "the export's answer"),
        (
            "crates/linggen-engine/src/engine/live_loop/tests.rs",
            2,
            "a test",
        ),
        (
            "crates/linggen-engine/src/engine/catalogue/cards/tests.rs",
            1,
            "a test",
        ),
        (
            "crates/linggen-engine/src/engine/prompt/place.rs",
            1,
            "a test",
        ),
        (
            "crates/linggen-engine/src/engine/prompt/spoken/tests.rs",
            3,
            "a test",
        ),
        (
            "crates/linggen-engine/src/engine/session_spec/tests.rs",
            2,
            "a test",
        ),
    ];
    let wrong = mismatches(told_apart, listed);
    assert!(
        wrong.is_empty(),
        "a driver told apart in a new place (file, found, listed):\n{wrong:#?}"
    );
}

#[test]
fn a_turns_fields_are_private_to_the_engine() {
    let types = include_str!("../types.rs");
    let open: Vec<&str> = PRIVATE
        .iter()
        .copied()
        .filter(|f| !types.contains(&format!("pub(crate) {f}:")))
        .collect();
    assert!(
        open.is_empty(),
        "a turn's field the binary may write: {open:?}"
    );
}

#[test]
fn a_write_is_told_from_a_read() {
    assert_eq!(writes("engine.task = Some(t);", "task"), 1);
    assert_eq!(writes("if engine.task == None {}", "task"), 0);
    assert_eq!(writes("let t = engine.task.clone();", "task"), 0);
    assert_eq!(writes("engine.task_bootstrap = true;", "task"), 0);
    assert_eq!(writes("engine.observations.clear();", "observations"), 1);
    assert_eq!(
        writes("engine.withheld_tools.extend(x);", "withheld_tools"),
        1
    );
    assert_eq!(
        writes(
            "let u = std::mem::take(&mut engine.run_usage);",
            "run_usage"
        ),
        1
    );
    assert_eq!(writes("engine.kickoff_queue.len()", "kickoff_queue"), 0);
    assert_eq!(writes("let x = engine.last_call.take();", "last_run_id"), 0);
    assert_eq!(writes("e.plan.as_ref().map(|p| p.x = 1)", "plan_mode"), 0);
}

/// Which of her turns the companion is in — the person asked her, or it is
/// her own — is decided by `toolset::companion_turn` alone; the tools carry
/// a copy (`companion_asked`) written only as a turn enters its place. A
/// second decider, or a second writer of the copy, does not pass.
#[test]
fn what_the_companion_holds_is_decided_once() {
    let deciders = mismatches(|text| text.matches("fn companion_turn").count(), &[]);
    assert!(deciders.is_empty(), "a second decider of her turn:\n{deciders:#?}");
    assert_eq!(include_str!("toolset.rs").matches("fn companion_turn(").count(), 1);

    let copies = mismatches(
        |text| writes(text, "companion_asked"),
        &[
            ("crates/linggen-engine/src/engine/tools/builtin/app_tool.rs", 1, "a test"),
            ("crates/linggen-engine/src/engine/tool_exec/app_gate_tests.rs", 1, "a test"),
        ],
    );
    assert!(copies.is_empty(), "her turn's copy written outside bind:\n{copies:#?}");
    assert_eq!(writes(include_str!("bind.rs"), "companion_asked"), 2, "set as a turn enters; cleared as it leaves");

    let readers = mismatches(
        |text| text.matches(".companion_turn()").count(),
        &[],
    );
    assert!(readers.is_empty(), "ask `may_hold_whole_set`, `in_hand` or the tools' copy instead:\n{readers:#?}");

    // What a place withholds from an agent is asked at the two ways an agent
    // reaches a skill's tool: registered at its table, and `AppTool`. A new
    // way in is looked at and listed.
    let withheld = mismatches(
        |text| text.matches("skill.withholds(").count(),
        &[
            ("crates/linggen-engine/src/engine/skill_activation.rs", 1, "registered at the table"),
            ("crates/linggen-engine/src/engine/tools/builtin/app_tool.rs", 1, "offered and resolved through AppTool"),
        ],
    );
    assert!(withheld.is_empty(), "a new asker of what a place withholds:\n{withheld:#?}");
}
