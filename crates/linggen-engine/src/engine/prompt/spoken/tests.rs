use super::*;
use crate::engine::prompt::profile::PromptProfile;
use crate::engine::session_policy::SessionPolicy;
use crate::engine::session_spec::{Driver, Memory, SessionSpec};
use crate::engine::{AgentRole, EngineConfig, InterfaceMode};
use std::sync::Arc;

const LING: &str = include_str!("../../../../../../agents/ling.md");

fn body(spec: &str) -> &str {
    crate::extensions::frontmatter::split(spec).1.trim()
}

fn ling(driver: Driver) -> AgentEngine {
    let cfg = EngineConfig::from_app_config(&crate::config::Config::default(), std::env::temp_dir(), InterfaceMode::Web);
    let models = Arc::new(crate::provider::models::ModelManager::new_with_credentials(
        Vec::new(),
        &crate::credentials::Credentials::default(),
    ));
    let mut e = AgentEngine::new(cfg, models, "m".into(), AgentRole::Lead).unwrap();
    e.agent_id = Some("ling".into());
    e.spec_system_prompt = Some(body(LING).to_string());
    SessionSpec::unclaimed(None)
        .typed(SessionPolicy::owner(), Memory::Full, None)
        .driven_by(driver)
        .apply(&mut e);
    e
}

/// Her soul as the agent file has it, less its four working manuals: a new
/// `###` part is looked at before a voice loses it.
#[test]
fn the_voice_keeps_every_word_of_who_she_is() {
    let soul = body(LING);
    let manuals: Vec<&str> = soul.lines().filter(|l| l.starts_with("### ")).collect();
    assert_eq!(manuals, ["### Handing work to a helper", "### Planning", "### Looking things up in memory", "### Memory writes"]);
    let kept = without_manuals(soul);
    assert_eq!(kept, soul[..soul.find("### Handing work").unwrap()].trim_end());
    for part in ["## Who you are", "## Who you belong to", "## How you work"] {
        assert!(kept.contains(part), "{part}");
    }
    assert_eq!(without_manuals("a\n### x\nb\n## c\nd"), "a\n## c\nd");
}

#[test]
fn a_voice_is_told_how_she_speaks_and_carries_no_manual() {
    let _registry = crate::mcp_client::test_memory::global_registry_blocking();
    let mut e = ling(Driver::LiveVoice);
    let said = e.system_message("", true, None);
    for kept in ["## Who you are", "## Where you are", "## Linggen", "## How you speak here", "Your text side is you too", "You answer them yourself", "It does not hear this talk", "Never wait for it", "say once that you will keep it", "When an answer says it waits for their yes"] {
        assert!(said.contains(kept), "{kept}\n{said}");
    }
    // No directory and no ways to one: what she does not hold, her text side does.
    for dropped in ["### Planning", "## How to respond", "## Your other tools", "find_tools", "use_tool", "speak first, then call", "Do NOT narrate", "EnterPlanMode", "MCP server `", "ws_root", "[missing prompt"] {
        assert!(!said.contains(dropped), "{dropped}\n{said}");
    }
    let mut typed = ling(Driver::Typed);
    let typed = typed.system_message("", true, None);
    assert!(typed.contains("### Planning") && !typed.contains("## How you speak here"));
}

/// The date is always there, and everything is in the one instruction.
#[test]
fn a_voice_has_one_instruction_and_nothing_beside_it() {
    let _registry = crate::mcp_client::test_memory::global_registry_blocking();
    let mut e = ling(Driver::LiveVoice);
    let (messages, _, _) = e.prepare_loop_messages("(export)", true, PromptPurpose::Preview);
    let system: Vec<_> = messages.iter().filter(|m| m.role == "system").collect();
    assert_eq!(system.len(), 1);
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    assert!(system[0].content.contains("This talk was opened on ") && system[0].content.contains(&today));
}

/// The row takes from what the asker had and gives nothing back.
#[test]
fn the_voices_row_never_widens_the_askers() {
    let guest = PromptProfile::consumer().for_a_live_voice();
    assert!(!guest.include_core && !guest.include_memory && guest.consumer_frame && guest.spoken);
    let owner = PromptProfile::owner().for_a_live_voice();
    assert!(owner.include_core && owner.include_memory && !owner.include_environment);
    assert!(!PromptProfile::owner().spoken && !PromptProfile::autonomous().spoken && !PromptProfile::consumer().spoken);
}

/// The tools the place she stands in names instant are named to her; with
/// none named, no line.
#[test]
fn a_voice_is_told_the_places_instant_tools() {
    let _registry = crate::mcp_client::test_memory::global_registry_blocking();
    let mut e = ling(Driver::LiveVoice);
    assert!(!e.system_message("", true, None).contains("instant tools are"));
    let text = "---\nname: zz-lesson\ndescription: A lesson.\nlive:\n  instant: [write_board, next_unit]\n---\nRULES.";
    let app = crate::extensions::skills::parse_skill_text(text, crate::engine::skill::SkillSource::Global).unwrap();
    e.active_skill.set_for_test(Some(app));
    let said = e.system_message("", true, None);
    assert!(said.contains("Here your instant tools are: write_board, next_unit."), "{said}");
}
