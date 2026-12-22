//! Every road a soul takes to a model carries what Ling and Yinyue do when
//! someone may not be safe (`agents/shared/care.md`), whole and once. A new
//! road is a row here; it takes the text from `with_care`, never written beside it.

use super::persona_tests::{engine_as, seat_at, skill, LING, YINYUE};
use super::{soul_text, PromptPurpose, CARE};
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
    assert_eq!(prompt.matches(CARE.trim()).count(), 1, "{road}:\n{prompt}");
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

/// It is said in one file: no soul, place or prompt says it a second time.
#[test]
fn it_is_written_in_one_place() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for dir in ["agents", "agents/places", "agents/shared", "prompts"] {
        for entry in std::fs::read_dir(root.join(dir)).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() || path.ends_with("care.md") {
                continue;
            }
            let text = std::fs::read_to_string(&path)
                .unwrap_or_default()
                .to_lowercase();
            for word in ["hurt themselves", "do not want to live", "crisis line"] {
                assert!(
                    !text.contains(word),
                    "{}: {word:?} belongs in agents/shared/care.md",
                    path.display()
                );
            }
        }
    }
}

/// It rides on every turn, so it stays short, and it has no `###` part: a
/// live voice drops those.
#[test]
fn it_is_short_and_a_voice_keeps_it_whole() {
    assert!(
        CARE.split_whitespace().count() <= 430,
        "{} words",
        CARE.split_whitespace().count()
    );
    assert!(!CARE.contains("###"));
}
