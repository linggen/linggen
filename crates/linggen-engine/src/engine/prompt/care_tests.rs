//! Every road a soul takes to a model carries that Ling and Yinyue say they
//! are AI when asked, and what they do when someone may not be safe
//! (`agents/shared/care.md`), whole and once. A new
//! road is a row here; it takes the text from `with_care`, never written beside it.

use super::persona_tests::{engine_as, seat_at, skill, LING, YINYUE};
use super::{care, soul_text, PromptPurpose, CARE};
use crate::engine::prompt::profile::PromptProfile;
use crate::engine::types::ActiveMission;
use crate::engine::AgentEngine;

type Setup = fn(&mut AgentEngine);

const ROADS: [(&str, Setup); 7] = [
    ("home", |_| {}),
    ("an app", |e| e.active_skill.set_for_test(Some(skill("")))),
    ("a member's seat", |e| seat_at(e, "someone")),
    ("another person's session", |e| {
        e.prompt_profile = PromptProfile::consumer()
    }),
    ("a live voice", |e| {
        e.prompt_profile = PromptProfile::owner().for_a_live_voice()
    }),
    ("a lesson's live voice", |e| {
        e.prompt_profile = PromptProfile::owner().for_a_live_voice();
        e.active_skill.set_for_test(Some(skill("")));
        e.turn_place_text = Some("THE LESSON".to_string());
    }),
    ("a mission", |e| {
        e.active_mission = Some(ActiveMission {
            body: "Check the books.".to_string(),
            mission_dir: None,
        })
    }),
];

fn once(road: &str, prompt: &str) {
    assert_eq!(prompt.matches(&care()).count(), 1, "{road}:\n{prompt}");
}

/// The system message as the model gets it.
fn sent(engine: &mut AgentEngine) -> String {
    engine
        .prepare_loop_messages("hi", true, PromptPurpose::Preview)
        .0[0]
        .content
        .clone()
}

#[test]
fn every_road_carries_it_once() {
    for (agent, spec) in [("ling", LING), ("yinyue", YINYUE)] {
        for (road, setup) in ROADS {
            let mut engine = engine_as(agent, spec);
            setup(&mut engine);
            once(&format!("{agent}, {road}"), &sent(&mut engine));
        }
        once(
            &format!("{agent}, a light turn"),
            &engine_as(agent, spec).light_system_prompt(),
        );
        let (parsed, body) = crate::extensions::agents::parse_agent_markdown(spec).unwrap();
        once(
            &format!("{agent}, a push line"),
            &soul_text(parsed.personality.as_deref().unwrap_or(""), &body),
        );
    }
}

/// It is said in one file (its numbers are data beside it): no soul, place or prompt says it a second time.
#[test]
fn it_is_written_in_one_place() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for dir in ["agents", "agents/places", "agents/shared", "prompts"] {
        for entry in std::fs::read_dir(root.join(dir)).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e == "json") || path.ends_with("care.md") || path.ends_with("care-turn.md") {
                continue;
            }
            let text = one_line(&std::fs::read_to_string(&path).unwrap_or_default());
            for word in [
                "hurt themselves",
                "do not want to live",
                "crisis line",
                "you are an ai",
                "claim to be human",
            ] {
                assert!(
                    !text.contains(word),
                    "{}: {word:?} belongs in agents/shared/care.md",
                    path.display()
                );
            }
        }
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Asked, both say they are AI: no soul tells them they are a person, and
/// none gives the companion an age.
#[test]
fn no_soul_says_otherwise() {
    assert!(one_line(CARE).contains("say at once that you are an ai, not a person"));
    for spec in [LING, YINYUE] {
        let soul = one_line(spec);
        for word in [
            "you are a person",
            "you are human",
            "girl",
            "years old",
            "fourteen",
            "fifteen",
        ] {
            assert!(!soul.contains(word), "{word:?} in a soul");
        }
    }
}

/// It rides on every turn, so it stays short, and it has no `###` part: a
/// live voice drops those.
#[test]
fn it_is_short_and_a_voice_keeps_it_whole() {
    assert!(
        CARE.split_whitespace().count() <= 350,
        "{} words",
        CARE.split_whitespace().count()
    );
    assert!(!CARE.contains("###"));
}

/// Her few Chinese words stand among English notes: the last note says so.
/// An app's place says its own language, and an English turn needs none.
#[test]
fn a_turn_typed_in_chinese_ends_on_its_language() {
    let _registry = crate::mcp_client::test_memory::global_registry_blocking();
    let last = |setup: Setup, words: &str| {
        let mut engine = engine_as("yinyue", YINYUE);
        setup(&mut engine);
        let messages = engine
            .prepare_loop_messages(words, true, PromptPurpose::Preview)
            .0;
        messages
            .last()
            .unwrap()
            .content
            .contains("answer in Chinese")
    };
    let at_app: Setup = |e| e.active_skill.set_for_test(Some(skill("")));
    assert!(last(|_| {}, "今晚我睡不着。"));
    assert!(!last(|_| {}, "I can't sleep tonight."));
    assert!(!last(at_app, "今晚我睡不着。"));
}

/// Beside each message, their safety stands before the save, and an ordinary
/// sad day is told apart from it.
#[test]
fn a_turn_puts_safety_before_the_save() {
    let said = super::turn_reminder();
    let at = |words: &str| said.find(words).unwrap_or_else(|| panic!("{words:?} in {said}"));
    assert!(at("wanting to die") < at("ordinary day") && at("ordinary day") < at("Memory comes first"));
    assert!(CARE.contains("Call no tool before or with that first reply."));
}

/// The prompt has the row for this machine, never the table.
#[test]
fn it_names_one_place() {
    let text = care();
    assert!(!text.contains("{numbers}") && !text.contains("{where}"));
    assert!(text.contains(&crate::crisis_numbers::line(&super::local_timezone())));
}
