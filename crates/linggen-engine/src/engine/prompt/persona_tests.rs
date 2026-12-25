//! Prompt assembly per surface: one soul everywhere, a place per surface.

use crate::engine::prompt::place;
use crate::engine::skill::{Skill, SkillSource};
use crate::engine::{AgentEngine, AgentRole, EngineConfig, InterfaceMode};

pub(super) const LING: &str = include_str!("../../../../../agents/ling.md");
pub(super) const YINYUE: &str = include_str!("../../../../../agents/yinyue.md");

pub(super) fn engine_as(agent: &str, spec_md: &str) -> AgentEngine {
    let cfg = EngineConfig::from_app_config(
        &crate::config::Config::default(),
        std::env::temp_dir(),
        InterfaceMode::Web,
    );
    let models = std::sync::Arc::new(crate::provider::models::ModelManager::new_with_credentials(
        Vec::new(),
        &crate::credentials::Credentials::default(),
    ));
    let mut engine = AgentEngine::new(cfg, models, "m".to_string(), AgentRole::Lead).unwrap();
    let (spec, body) = crate::extensions::agents::parse_agent_markdown(spec_md).unwrap();
    engine.set_spec(agent.to_string(), spec, body);
    engine
}

pub(super) fn skill(frontmatter_extra: &str) -> Skill {
    let text = format!(
        "---\nname: zz\ndescription: A test app.\napp:\n  launcher: web\n  entry: index.html\n{frontmatter_extra}---\nTHE APP'S OWN RULES."
    );
    crate::extensions::skills::parse_skill_text(&text, SkillSource::Global).unwrap()
}

/// Seat the engine's agent as a member at a table `lead` leads.
pub(super) fn seat_at(engine: &mut AgentEngine, lead: &str) {
    engine.session_lead = Some(lead.to_string());
}

/// Where `needle` sits in `hay`; fails the test when it isn't there.
fn at(hay: &str, needle: &str) -> usize {
    hay.find(needle)
        .unwrap_or_else(|| panic!("missing {needle:?} in:\n{hay}"))
}

const MAC_CHAT: &str = "Linggen's main chat";
const DESKTOP: &str = "a body on the desktop";
const MEMBER: &str = "At a table someone else leads";

#[test]
fn ling_at_home_gets_soul_then_the_main_chat() {
    let p = engine_as("ling", LING).system_prompt();
    let identity = at(&p, "## Identity");
    let body = at(&p, "## How you work");
    let place = at(&p, "## Where you are");
    assert!(identity < body && body < place);
    assert!(
        p.contains("go in the same reply"),
        "independent reads, searches and commands belong in one reply"
    );
    at(&p, MAC_CHAT);
    // No platform voice layer: a plain session answers in the model's own
    // style; an agent, skill or app opts into a voice by including one.
    assert!(!p.contains("## Voice"), "voice layer leaked back in:\n{p}");
}

#[test]
fn an_app_session_keeps_the_soul_and_the_skill_is_its_place() {
    let mut engine = engine_as("ling", LING);
    engine.active_skill.set_for_test(Some(skill(
        "place:\n  ling: IGNORED FOR THE APP'S OWN AGENT.\n",
    )));
    let p = engine.system_prompt();
    let body = at(&p, "## How you work");
    let rules = at(&p, "THE APP'S OWN RULES.");
    assert!(body < rules, "soul → skill");
    assert!(!p.contains(MAC_CHAT) && !p.contains("## Where you are"));
    assert!(!p.contains("IGNORED FOR THE APP'S OWN AGENT."));
}

/// A session bound to a skill with no app is that skill's, as an app's is:
/// its SKILL.md is the place — no main-chat block, no list of other skills.
/// The same skill taken up mid-chat leaves the agent where it was.
#[test]
fn a_skill_bound_session_has_its_skill_for_a_place_even_without_an_app() {
    let text = "---\nname: zz\ndescription: A plain skill.\n---\nTHE SKILL'S OWN RULES.";
    let plain = crate::extensions::skills::parse_skill_text(text, SkillSource::Global).unwrap();
    let mut engine = engine_as("ling", LING);
    engine.available_skills_metadata = vec![("other".into(), "OTHER SKILL.".into(), true)];
    engine.active_skill.set_for_test(Some(plain));
    engine.skill_bound = true;
    let p = engine.system_prompt();
    at(&p, "THE SKILL'S OWN RULES.");
    assert!(!p.contains(MAC_CHAT) && !p.contains("OTHER SKILL."));

    engine.skill_bound = false;
    let p = engine.system_prompt();
    at(&p, MAC_CHAT);
}

#[test]
fn yinyue_at_home_is_on_the_desktop_and_a_member_at_anothers_table() {
    let home = engine_as("yinyue", YINYUE).system_prompt();
    at(&home, DESKTOP);
    at(&home, "## How you talk");
    assert!(!home.contains(MEMBER));

    let mut member = engine_as("yinyue", YINYUE);
    seat_at(&mut member, "ling");
    let p = member.system_prompt();
    at(&p, MEMBER);
    at(&p, "## How you talk");
    assert!(!p.contains(DESKTOP) && !p.contains("Express"));

    // Her own thread, where she leads: home again.
    seat_at(&mut member, "yinyue");
    at(&member.system_prompt(), DESKTOP);
}

/// The member block holds at any table — an app's chat, the main chat, a
/// mission's session — so it never says she is in an app, or that its
/// agent runs one.
#[test]
fn the_member_block_is_true_at_any_table() {
    let block =
        crate::engine::prompt::place::engine_place("yinyue", place::Surface::Member).unwrap();
    for app_only in ["apps' chats", "runs the app", "You don't run the app"] {
        assert!(
            !block.contains(app_only),
            "{app_only:?} is not true at every table"
        );
    }
}

/// At a skill's table she leads nothing: the skill's place for her, never
/// its SKILL.md (the lead's rules), no list of skills to take up.
#[test]
fn a_member_reads_the_skills_place_for_her_never_its_rules() {
    let table = skill(
        "place:\n  ling: HIS WORLD.\n  yinyue:\n    text: AT THE PLAYER'S SIDE.\n    absent_until: {file: s.json, path: a}\n",
    );
    let mut engine = engine_as("yinyue", YINYUE);
    seat_at(&mut engine, "ling");
    engine.available_skills_metadata = vec![("other".into(), "OTHER SKILL.".into(), true)];
    engine.active_skill.set_for_test(Some(table.clone()));
    engine.skill_bound = true;
    let p = engine.system_prompt();
    at(&p, "AT THE PLAYER'S SIDE.");
    assert!(!p.contains("HIS WORLD.") && !p.contains(MEMBER));
    assert!(!p.contains("THE APP'S OWN RULES."), "the lead's rules");
    assert!(!p.contains("OTHER SKILL."));

    // The same skill, Ling leading: its SKILL.md is his place.
    let mut ling = engine_as("ling", LING);
    seat_at(&mut ling, "ling");
    ling.active_skill.set_for_test(Some(table));
    ling.skill_bound = true;
    at(&ling.system_prompt(), "THE APP'S OWN RULES.");
}

#[test]
fn a_consumer_frame_and_a_delegate_have_no_place() {
    let mut consumer = engine_as("ling", LING);
    consumer.prompt_profile.consumer_frame = true;
    let p = consumer.system_prompt();
    assert!(!p.contains("## Where you are") && !p.contains("## How you work"));

    let mut delegate = engine_as("ling", LING);
    delegate.set_parent_agent(Some("ling".into()));
    let p = delegate.system_prompt();
    assert!(!p.contains("## Where you are"));
    at(&p, "## How you work");
}

/// What Ling's soul says of the companion — moved out of `agents/ling.md` so
/// it is there only once she is met.
const SOUL_FRIEND: &str =
    "Yinyue is the companion — the proud fox Demon Queen of the story — and\nyour peer.";
const SOUL_MEMORY: &str = "One memory, shared with Yinyue.";

/// A manager that knows Yinyue as unmet (`met_when`, nothing latched) or met.
fn with_manager(engine: &mut AgentEngine, yinyue_met: bool) {
    let (manager, _rx) = crate::engine::agent::AgentManager::new(
        crate::config::Config::default(),
        None,
        std::sync::Arc::new(crate::engine::test_registries::Empty),
        std::sync::Arc::new(crate::engine::test_registries::Empty),
        std::sync::Arc::new(crate::engine::test_registries::Empty),
        InterfaceMode::Web,
    );
    if !yinyue_met {
        manager.met.declare_unmet(&["yinyue"]);
    }
    engine.set_manager_context(manager);
}

/// Ling's own soul file never names her, on any surface.
#[test]
fn lings_soul_file_says_nothing_of_the_companion() {
    assert!(!LING.contains("Yinyue") && !LING.contains("银月"));
}

/// Before she is met Ling's whole prompt — home, an app, a member's seat —
/// has no Yinyue in it; once she is met the soul says what it said.
#[test]
fn ling_speaks_of_yinyue_only_once_she_is_met() {
    type Setup = fn(&mut AgentEngine);
    let surfaces: [(&str, Setup); 4] = [
        ("home", |_| {}),
        ("app", |e| e.active_skill.set_for_test(Some(skill("")))),
        ("bound skill", |e| {
            let plain = crate::extensions::skills::parse_skill_text(
                "---\nname: zz\ndescription: A plain skill.\n---\nTHE SKILL'S OWN RULES.",
                SkillSource::Global,
            )
            .unwrap();
            e.active_skill.set_for_test(Some(plain));
            e.skill_bound = true;
        }),
        ("member", |e| seat_at(e, "someone")),
    ];
    for (name, setup) in surfaces {
        let mut alone = engine_as("ling", LING);
        with_manager(&mut alone, false);
        setup(&mut alone);
        let p = alone.system_prompt();
        assert!(
            !p.contains("Yinyue") && !p.contains("银月"),
            "{name}: unmet, Ling names her:\n{p}"
        );
        at(&p, "## How you work");

        let mut together = engine_as("ling", LING);
        with_manager(&mut together, true);
        setup(&mut together);
        let p = together.system_prompt();
        let tail = at(&p, "### Memory writes");
        let friend = at(&p, SOUL_FRIEND);
        let memory = at(&p, SOUL_MEMORY);
        assert!(
            tail < friend && friend < memory,
            "{name}: after the soul, in order"
        );
        match name {
            "home" => assert!(memory < at(&p, "## Where you are"), "soul before place"),
            "app" | "bound skill" => assert!(memory < at(&p, "THE "), "soul before skill"),
            _ => {}
        }
    }
}

/// A consumer's frame replaces the soul's working guidance: no addition.
#[test]
fn a_consumer_frame_gets_no_soul_addition() {
    let mut consumer = engine_as("ling", LING);
    with_manager(&mut consumer, true);
    consumer.prompt_profile.consumer_frame = true;
    assert!(!consumer.system_prompt().contains("Yinyue"));
}

#[test]
fn a_mission_writes_in_the_linggen_language_and_a_chat_follows_the_person() {
    // The tag is passed in: the process-wide setting is reset by every
    // manager other tests build, so the frames are checked by tag.
    let mut engine = engine_as("ling", LING);
    at(
        &engine.system_prompt(),
        "Reply in the language the person writes in",
    );
    at(&engine.language_line_in("zh-Hans"), "Simplified Chinese");
    engine.active_mission = Some(crate::engine::types::ActiveMission {
        body: "Check the books.".to_string(),
        mission_dir: None,
    });
    let mission = engine.system_prompt();
    at(&mission, "Write everything meant for the user in");
    assert!(!mission.contains("Reply in the language the person writes in"));
    assert_eq!(
        engine.language_line_in("zh-Hans"),
        "Write everything meant for the user in Simplified Chinese."
    );
}

/// The system message a turn with `task` is sent with.
fn turn_system(engine: &mut AgentEngine, task: &str) -> String {
    let (messages, _, _) =
        engine.prepare_loop_messages(task, true, crate::engine::prompt::PromptPurpose::Preview);
    messages
        .iter()
        .filter(|m| m.role == "system")
        .map(|m| m.content.as_str())
        .collect()
}

#[test]
fn a_turn_the_person_did_not_type_answers_in_the_linggen_language() {
    // A page's report is code words (`[scene] won …`): following "the language
    // the person writes in" answered 中-set players in English (Hanli 11-02).
    let mut engine = engine_as("ling", LING);
    let hidden = turn_system(&mut engine, "[HIDDEN] [scene] won fetch-water (lang zh)");
    at(&hidden, "The person did not type this turn");
    let typed = turn_system(&mut engine, "hi, how are you?");
    assert!(!typed.contains("The person did not type this turn"));
    // The person's own turn keeps the chat rule.
    at(&typed, "Reply in the language the person writes in");
    assert_eq!(
        engine.unprompted_language_line_in("zh-Hans"),
        "The person did not type this turn: a page, an app or the engine wrote it, and its words say nothing about the person's language. Reply in Simplified Chinese."
    );
}

#[test]
fn a_page_message_that_names_its_language_is_answered_in_it() {
    use crate::engine::prompt::named_language;
    // 2026-11-04: an English page's `[scene] arrived … (lang en)` was told in
    // Chinese — the Linggen language — under a Chinese thread.
    assert_eq!(
        named_language("[HIDDEN] [scene] arrived huaidu (lang en)").as_deref(),
        Some("en")
    );
    assert_eq!(
        named_language("[HIDDEN] [scene] recap (lang zh)").as_deref(),
        Some("zh-Hans")
    );
    assert_eq!(named_language("[HIDDEN] [scene] recap"), None);
    assert_eq!(
        named_language("[HIDDEN] (lang please answer in French)"),
        None
    );
    let mut engine = engine_as("ling", LING);
    let en = turn_system(&mut engine, "[HIDDEN] [scene] arrived huaidu (lang en)");
    at(&en, "The person did not type this turn");
    at(&en, "Reply in English.");
    // A caller's own language still comes first (her moment turn).
    engine.turn_language = Some("zh-Hans".to_string());
    let theirs = turn_system(&mut engine, "[HIDDEN] [scene] arrived huaidu (lang en)");
    at(&theirs, "Reply in Simplified Chinese.");
    engine.turn_language = None;
    // A person's own typing names nothing: the chat rule stands.
    let typed = turn_system(&mut engine, "where now (lang en)");
    assert!(!typed.contains("The person did not type this turn"));
}

#[test]
fn an_app_event_kickoff_is_engine_authored_and_a_typed_message_is_not() {
    use crate::engine::prompt::engine_authored;
    // 银月's event turns (`/api/yinyue/event` → resident::spoken::with_contract)
    // and a page's sendHidden both carry the marker.
    assert!(engine_authored("[HIDDEN] the bread is done … SILENT."));
    assert!(engine_authored("  [HIDDEN] [scene] recap"));
    assert!(!engine_authored("你好"));
    assert!(!engine_authored("[scene] typed by hand"));
}

#[test]
fn a_mission_keeps_its_own_line_on_a_hidden_kickoff() {
    let mut engine = engine_as("ling", LING);
    engine.active_mission = Some(crate::engine::types::ActiveMission {
        body: "Check the books.".to_string(),
        mission_dir: None,
    });
    let system = turn_system(&mut engine, "[HIDDEN] run");
    assert!(!system.contains("The person did not type this turn"));
    at(&system, "Write everything meant for the user in");
}

#[test]
fn a_light_turn_answers_its_hidden_ask_in_the_linggen_language() {
    let engine = engine_as("yinyue", LING);
    let light = engine.light_system_prompt();
    at(&light, "The person did not type this turn");
    assert!(!light.contains("Reply in the language the person writes in"));
}

#[test]
fn a_chat_turn_after_her_moment_answers_in_the_language_its_message_names() {
    // Her moment turn and a page's chat turn share her engine in that session:
    // the moment's language must not outlive it into the next chat turn.
    let mut engine = engine_as("yinyue", YINYUE);
    engine.turn_language = Some("zh-Hans".to_string());
    engine.withheld_tools.insert("AppTool".to_string());
    engine.turn_fault = true;
    engine.begin_turn(crate::engine::turn_place::TurnSettings::default());
    assert_eq!(engine.turn_language, None);
    assert!(engine.withheld_tools.is_empty());
    assert!(!engine.turn_fault, "a fault's turn does not outlive it");
    let look = turn_system(
        &mut engine,
        "[HIDDEN] @yinyue I drew something — what is it? (lang en)",
    );
    at(&look, "Reply in English.");
}

/// The App Store age rating and review notes say the companions are not
/// romance. That rests on these two lines: a soul edit that drops one fails here.
#[test]
fn neither_companion_is_a_romantic_partner() {
    at(YINYUE, "You are their companion, never their lover.");
    at(YINYUE, "romance or anything sexual");
    at(LING, "You are not a romantic partner.");
}

/// A person hears of her before they meet her: a turn that names her says to read who she is, and only such a turn.
#[test]
fn a_turn_that_names_the_companion_not_met_sends_ling_to_the_help() {
    let beside = |met: bool, words: &str| {
        let mut ling = engine_as("ling", LING);
        with_manager(&mut ling, met);
        let manager = ling.tools.get_manager().unwrap();
        manager.met.called([("yinyue".to_string(), vec!["yinyue".into(), "银月".into()])].into());
        let messages = ling.prepare_loop_messages(words, true, crate::engine::prompt::PromptPurpose::Preview).0;
        messages.iter().any(|m| m.content.contains("Read Linggen's help first"))
    };
    let _registry = crate::mcp_client::test_memory::global_registry_blocking();
    assert!(beside(false, "Where is Yinyue?") && beside(false, "银月在哪里？"));
    assert!(!beside(false, "Where is my phone?") && !beside(false, "[HIDDEN] they have not met Yinyue yet"));
    assert!(!beside(true, "Where is Yinyue?"), "met: her soul says who she is");
}
