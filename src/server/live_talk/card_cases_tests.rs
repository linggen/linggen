//! A card answered aloud, exported for the phone.
//!
//! The phone's Ling answers her own cards (`linggen-mobile`
//! `lib/screens/chat/chat_text_side.dart`, `lib/services/live/`), by the
//! engine's rules (doc/session.md § A card answered aloud). It once took a
//! "yes" after a line of hers that asked nothing (2026-12-22), so the two
//! rules both must keep are built here through the engine's own functions and
//! kept in `src/server/live_talk/card_cases.json`: which line of hers asked
//! its card ([`rows::Line::asked_card`]), and which choice is a tap on the
//! screen only (`permission::answer_is_a_tap`). The phone's tests read a copy;
//! this test fails when the file is not what the engine says now.
//!
//! Rewrite it after a change on purpose:
//! `LINGGEN_WRITE_CASES=1 scripts/scratch-test.sh live_talk::card_cases`.

use super::rows::Line;
use crate::engine::permission::{
    answer_is_a_tap, build_destroy_question, build_outward_question, build_rule_question,
    PermissionMode, ALLOW, DENY,
};
use crate::engine::tools::AskUserQuestion;
use serde_json::{json, Value};

const FILE: &str = "src/server/live_talk/card_cases.json";

/// Lines heard as the reply to a card's note, and whether each asked it: only
/// hers that puts a question. The words are ones a voice really said.
fn asked() -> Vec<Value> {
    [
        ("ling", "May I edit notes.txt?"),
        ("ling", "可以帮你改吗"),
        ("ling", "要我改这个文件？"),
        ("ling", "要删掉 Old mix 吗？要删就在屏幕上点一下。"),
        ("ling", "It's already done."),
        ("ling", "Great, noted."),
        ("ling", "好的，我这就去写。"),
        ("ling", "好，我去处理。"),
        ("person", "Can you?"),
    ]
    .into_iter()
    .map(|(who, text)| {
        let line = json!({"id": "l", "who": who, "text": text, "asks": "card-1"});
        let line: Line = serde_json::from_value(line).unwrap();
        json!({"who": who, "text": text, "asked": line.asked_card().is_some()})
    })
    .collect()
}

/// Each kind of card that is asked every time, and whether its Allow and its
/// Deny may be said aloud.
fn taps() -> Vec<Value> {
    let edit = PermissionMode::Edit;
    let kinds: [(&str, AskUserQuestion); 3] = [
        (
            "destroys",
            build_destroy_question("delete the playlist", &edit, "/p"),
        ),
        (
            "outward",
            build_outward_question("send the mail", &edit, "/p"),
        ),
        (
            "rule",
            build_rule_question("change the settings", &edit, "/p"),
        ),
    ];
    let case = |(kind, question): (&str, AskUserQuestion)| json!({"card": kind, "yes_is_a_tap": answer_is_a_tap(&question, ALLOW), "no_is_a_tap": answer_is_a_tap(&question, DENY)});
    kinds.into_iter().map(case).collect()
}

/// The file as the engine says it now.
fn exported() -> Value {
    json!({
        "about": "A card answered aloud (doc/session.md), as cases: built by the engine's test (live_talk::card_cases) through its own rules, and read by the phone's door (linggen-mobile: chat_text_side.dart). asked: a line heard as the reply to a card's note, and whether it asked the card; a yes to a card never asked is refused, and the card is asked again. taps: a kind of card and whether its yes and its no are a tap on the screen only.",
        "asked": asked(),
        "taps": taps(),
    })
}

/// Lock: the case file is what the engine says now.
#[test]
fn the_card_cases_for_the_phone_are_current() {
    let now = exported();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE);
    if std::env::var_os("LINGGEN_WRITE_CASES").is_some() {
        std::fs::write(
            &path,
            format!("{}\n", serde_json::to_string_pretty(&now).unwrap()),
        )
        .unwrap();
    }
    let kept: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default())
        .unwrap_or_default();
    assert!(kept == now, "{FILE} is not what the engine says now: rewrite it (LINGGEN_WRITE_CASES=1) and give the phone its copy");
}
