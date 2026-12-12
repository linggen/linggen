use super::*;
use crate::engine::skill::{Skill, SkillSource};
use crate::engine::{AgentRole, EngineConfig, InterfaceMode};
use std::sync::Arc;

fn skill(name: &str, extra: &str) -> Skill {
    let text = format!("---\nname: {name}\ndescription: Find useful songs. Another sentence.\n{extra}tools:\n  - name: Search\n    description: Find a song.\n    cmd: echo\n    tier: read\n    reach: anywhere\n    args:\n      query:\n        type: string\n        required: true\n---\nbody");
    crate::extensions::skills::parse_skill_text(&text, SkillSource::Project).unwrap()
}
pub(super) fn engine() -> AgentEngine {
    let cfg = EngineConfig::from_app_config(
        &crate::config::Config::default(),
        std::env::temp_dir(),
        InterfaceMode::Web,
    );
    let models = Arc::new(crate::provider::models::ModelManager::new_with_credentials(
        Vec::new(),
        &crate::credentials::Credentials::default(),
    ));
    let mut e = AgentEngine::new(cfg, models, "m".into(), AgentRole::Lead).unwrap();
    e.installed_skills = vec![
        skill("music", "app:\n  launcher: web\n  entry: index.html\n"),
        skill("secret", ""),
        skill("useronly", "disable-model-invocation: true\n"),
    ];
    e
}
#[test]
fn catalogue_folder_table_covers_model_facing_tools() {
    for d in crate::engine::tools::json_schema::oai_tool_definitions(None) {
        let name = d["function"]["name"].as_str().unwrap();
        assert!(
            name.starts_with("mcp__") || matches!(name, "find_tools" | "use_tool") || folder(name).is_some(),
            "missing folder: {name}"
        );
    }
}
#[test]
fn catalogue_reach_and_unique_names() {
    let mut e = engine();
    e.tools.builtins.session_id = Some("sess-day-2026-11-21".into());
    let c = e.catalogue(None);
    let names: HashSet<_> = c.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names.len(), c.entries.len());
    assert!(
        names.contains("music/Search")
            && names.contains("music/open")
            && names.contains("skill/music")
    );
    assert!(
        names.contains("secret/Search")
            && names.contains("skill/secret")
            && !names.contains("skill/useronly")
    );
    crate::engine::session_policy::SessionPolicy::person(
        vec!["secret".into()],
        vec![],
        Some(crate::account::data::this_mac()),
    )
    .apply(&mut e);
    let c = e.catalogue(None);
    assert!(!c
        .entries
        .iter()
        .any(|x| x.name == "music/open" || x.name == "skill/music"));
    e.begin_turn(crate::engine::turn_place::TurnSettings {
        withheld: ["AppTool".to_string()].into(),
        ..Default::default()
    });
    assert!(!e
        .catalogue(None)
        .entries
        .iter()
        .any(|x| x.name == "music/Search"));
}
#[test]
fn catalogue_directory_scales() {
    for n in [10, 200, 2000] {
        let entries = (0..n)
            .map(|i| {
                entry(
                    format!("item{i}"),
                    format!("folder{}", i % 5),
                    "A useful description.".into(),
                    Kind::Tool,
                    json!({}),
                    json!({}),
                )
            })
            .collect();
        let c = Catalogue { entries };
        let d = c.directory(300, &HashSet::new());
        assert!(d.chars().count() <= 300);
        for i in 0..5 {
            assert!(d.contains(&format!("folder{i}")), "{d}");
        }
    }
}
#[test]
fn catalogue_line_sentence_boundaries() {
    assert_eq!(
        line("Use e.g. this on 3.0 today. Next."),
        "Use e.g. this on 3.0 today."
    );
    assert!(line(&"a".repeat(100)).ends_with('…'));
}
/// With the meanings ready, words find the nearest entries, said to be no
/// more than that; before, and with no memory here, the words alone decide.
#[tokio::test]
async fn catalogue_finds_by_meaning_once_it_is_learned() {
    use crate::memory_host::{TestHost, TEST_HOST};
    let dir = tempfile::tempdir().unwrap();
    let store = ling_mem::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
    let c = engine().catalogue(None);
    TEST_HOST
        .scope(TestHost::Store(store.clone()), async {
            c.learn_meanings();
            assert!(matches!(c.find("nonexistentword").await, Found::Nothing(_)), "the model is not loaded for this");
            store.embedder().await.unwrap();
            c.learn_meanings();
            let near = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    if let Found::Nearest(near) = c.find("songs").await {
                        break near;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("the meanings are learned");
            assert!(near[0].name.starts_with("music/"), "{}", near[0].name);
            assert!(near.len() <= MOST_FOUND);
            assert!(matches!(c.find("music/Search").await, Found::Entry(_)));
        })
        .await;
    assert!(matches!(c.find("nonexistentword").await, Found::Nothing(_)), "no memory in this process");
}

#[tokio::test]
async fn catalogue_find_and_calls() {
    let c = engine().catalogue(None);
    assert!(matches!(c.find("MUSIC/Search").await, Found::Entry(_)));
    assert!(matches!(c.find("music").await, Found::Entries(_)));
    assert!(matches!(c.find("useful songs").await, Found::Entries(_)));
    assert!(matches!(c.find("nonexistentword").await, Found::Nothing(_)));
    assert!(c
        .call("music/Search", json!({}))
        .unwrap_err()
        .contains("query"));
    for args in [json!({"query":"a"}), json!("{\"query\":\"a\"}")] {
        assert_eq!(
            c.call("music/Search", args).unwrap(),
            (
                "AppTool".into(),
                json!({"app":"music","tool":"Search","args":{"query":"a"}})
            )
        );
    }
    assert_eq!(c.call("music/open", json!({})).unwrap().0, "RunApp");
    assert_eq!(
        c.call("skill/music", json!({})).unwrap().1["skill"],
        "music"
    );
    assert_eq!(c.call("Read", json!({"path":"a"})).unwrap().0, "Read");
    assert!(c
        .call("music/Search", json!("not json"))
        .unwrap_err()
        .contains("Invalid JSON"));
    assert_eq!(
        c.call("MUSIC/Search", json!({"query":"a"})).unwrap().0,
        "AppTool"
    );
    assert!(!c
        .entries
        .iter()
        .any(|e| ["AppTool", "RunApp", "Skill"].contains(&e.name.as_str())));
    assert!(c
        .call("missing", json!({}))
        .unwrap_err()
        .contains("Nearest"));
}

fn listed(name: &str, args: Value, id: &str) -> super::super::types::ToolUse {
    super::super::types::ToolUse {
        action: super::super::actions::ModelAction { tool: "use_tool".into(), args: json!({"name":name,"args":args}) },
        id: Some(id.into()),
    }
}

#[tokio::test]
async fn catalogue_translation_keeps_ids_order_and_errors() {
    let mut e = engine();
    e.tools.builtins.catalogue = Some(Arc::new(e.catalogue(None)));
    let actions = e.translate_listed_calls(vec![listed("music/Search", json!({"query":"song"}), "one"), listed("missing", json!({}), "two")]);
    assert_eq!(actions[0].id.as_deref(), Some("one"));
    assert_eq!(actions[0].action.tool, "AppTool");
    assert_eq!(actions[1].id.as_deref(), Some("two"));
    assert_eq!(actions[1].action.tool, "use_tool");
    let call = crate::engine::tools::ToolCall { tool: "use_tool".into(), args: actions[1].action.args.clone(), block_id: None };
    assert!(e.tools.builtins.execute(call).await.unwrap_err().to_string().contains("Unknown entry"));
    let direct = super::super::types::ToolUse { action: super::super::actions::ModelAction { tool: "music/Search".into(), args: json!({"query":"song"}) }, id: Some("three".into()) };
    assert_eq!(e.translate_listed_calls(vec![direct])[0].action.tool, "AppTool");
}

#[test]
fn catalogue_eligibility_and_mission() {
    use crate::engine::session_spec::Preset;
    let mut e = engine();
    e.session_spec.preset = Preset::Chat;
    assert!(e.uses_catalogue(None));
    for preset in [Preset::Mission, Preset::Delegate, Preset::OneOff, Preset::Companion] {
        e.session_spec.preset = preset;
        assert!(!e.uses_catalogue(None));
        assert_eq!(e.translate_listed_calls(vec![listed("Read", json!({"path":"x"}), "a")])[0].action.tool, "use_tool");
    }
    e.session_spec.preset = Preset::Chat;
    e.agent_id = Some(crate::engine::agent::COMPANION_AGENT_ID.into());
    assert!(!e.uses_catalogue(None));
    e.agent_id = None;
    e.active_mission = Some(crate::engine::types::ActiveMission { body: "test".into(), mission_dir: None });
    assert!(!e.uses_catalogue(None));
    assert!(!e.catalogue(None).entries.iter().any(|x| x.name == "music/Search"));
    e.active_mission = None;
    e.session_spec.preset = Preset::App;
    e.begin_turn(crate::engine::turn_place::TurnSettings { withheld: ["AppTool".to_string()].into(), ..Default::default() });
    assert!(!e.uses_catalogue(None));
}

#[test]
fn catalogue_an_absent_agent_cannot_reach_app() {
    let mut e = engine();
    e.agent_id = Some("ling".into());
    e.tools.builtins.set_context({
        let (manager, _) = crate::engine::agent::AgentManager::new(crate::config::Config::default(), None, Arc::new(crate::engine::test_registries::Empty), Arc::new(crate::engine::test_registries::Empty), Arc::new(crate::engine::test_registries::Empty), InterfaceMode::Web);
        manager
    }, "ling".into());
    e.installed_skills.push(skill("away", "place:\n  ling:\n    absent_until: {file: state.json, path: companion}\n"));
    assert!(!e.catalogue(None).entries.iter().any(|x| x.folder == "away"));
}

#[test]
fn catalogue_offering_and_prompt_follow_the_same_allowed_set() {
    let _registry = crate::mcp_client::test_memory::global_registry_blocking();
    let mut e = engine();
    e.available_skills_metadata = vec![("music".into(), "songs".into(), true)];
    let names = |e: &AgentEngine, allowed: Option<&HashSet<String>>| -> HashSet<String> {
        e.offered_tool_definitions(allowed).iter().filter_map(|d| d["function"]["name"].as_str().map(str::to_owned)).collect()
    };
    let offered = names(&e, None);
    assert!(offered.contains("find_tools") && offered.contains("use_tool"));
    assert!(!["AppTool", "RunApp", "Skill"].iter().any(|n| offered.contains(*n)));
    let prompt = e.system_message("", true, None);
    assert!(prompt.contains("## Your other tools") && !prompt.contains("## Available Skills"));
    assert!(prompt.contains("music/Search"));
    let limited: HashSet<String> = ["Read".to_string()].into();
    assert_eq!(e.offered_tool_definitions(Some(&limited)), e.callable_tool_definitions(Some(&limited)));
    let prompt = e.system_message("", true, Some(&limited));
    assert!(!prompt.contains("## Your other tools") && prompt.contains("## Available Skills"));
    for preset in [crate::engine::session_spec::Preset::Mission, crate::engine::session_spec::Preset::Delegate, crate::engine::session_spec::Preset::OneOff, crate::engine::session_spec::Preset::Companion] {
        e.session_spec.preset = preset;
        assert_eq!(e.offered_tool_definitions(None), e.callable_tool_definitions(None));
        assert!(!e.system_message("", true, None).contains("## Your other tools"));
    }
}

/// A skill taken up in the chat brings its own tools; they stay in hand, and
/// so does plan mode. What leaves is only what grows with what is installed.
#[test]
fn catalogue_in_hand_keeps_the_running_skills_tools_and_plan_mode() {
    let mut e = engine();
    let running = skill("running", "");
    e.tools.register_skill_tool(running.tool_defs[0].clone());
    let names = |defs: Vec<Value>| -> HashSet<String> {
        defs.iter().filter_map(|d| d["function"]["name"].as_str().map(str::to_owned)).collect()
    };
    let callable = names(e.callable_tool_definitions(None));
    let offered = names(e.offered_tool_definitions(None));
    assert!(offered.contains("Search") && offered.contains("ExitPlanMode"));
    let mut left: Vec<&String> = callable.difference(&offered).filter(|n| !n.starts_with("mcp__")).collect();
    left.sort();
    assert_eq!(left, ["AppTool", "RunApp", "Skill"]);
    assert!(e.in_hand("mcp__memory__memory_search") && !e.in_hand("mcp__example__read"));
}

/// Installing more adds lines to the directory, never a definition.
#[test]
fn catalogue_definitions_do_not_grow_with_what_is_installed() {
    let mut e = engine();
    // The MCP servers' list is the process's: a test beside this one may fill
    // it in between.
    let offered = |e: &AgentEngine| {
        let mut defs = e.offered_tool_definitions(None);
        defs.retain(|d| !d["function"]["name"].as_str().unwrap().starts_with("mcp__"));
        defs
    };
    let before = offered(&e);
    e.installed_skills.push(skill("gallery", "app:\n  launcher: web\n  entry: index.html\n"));
    assert_eq!(offered(&e), before);
    let directory = e.catalogue(None).directory(6000, &HashSet::new());
    for name in ["gallery/Search", "gallery/open", "skill/gallery"] {
        assert!(directory.contains(name), "{name}: {directory}");
    }
}

/// A person allowed some skills reads no other in the directory, to open or
/// to take up.
#[test]
fn catalogue_of_a_limited_person_names_only_their_skills() {
    let mut e = engine();
    e.installed_skills.push(skill("gallery", "app:\n  launcher: web\n  entry: index.html\n"));
    e.respec(|spec| {
        spec.policy = Some(crate::engine::session_policy::SessionPolicy {
            allowed_skills: Some(["music".to_string()].into()),
            ..crate::engine::session_policy::SessionPolicy::owner()
        })
    });
    let cat = e.catalogue(None);
    let has = |name: &str| cat.entries.iter().any(|x| x.name == name);
    assert!(has("music/open") && has("skill/music"));
    assert!(!has("gallery/open") && !has("skill/gallery") && !has("gallery/Search"));
}

#[test]
fn catalogue_prompt_directory_with_many_skills_is_bounded() {
    let _registry = crate::mcp_client::test_memory::global_registry_blocking();
    let mut e = engine();
    e.installed_skills = (0..300).map(|n| skill(&format!("skill{n}"), "")).collect();
    let prompt = e.system_message("", true, None);
    let section = prompt.split("## Your other tools").nth(1).unwrap();
    let directory = section.split("\n\n## ").next().unwrap();
    assert!(directory.chars().count() < 6250, "{}", directory.chars().count());
}

#[test]
fn catalogue_mcp_translation() {
    let c = Catalogue { entries: vec![entry("mcp__example__read".into(), "mcp/example".into(), "Read".into(), Kind::Tool, json!({}), json!({"type":"object"}))] };
    assert_eq!(c.call("mcp__example__read", json!({"key":"v"})).unwrap(), ("mcp__example__read".into(), json!({"key":"v"})));
}
