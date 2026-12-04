use super::*;
use crate::engine::skill::{Skill, SkillSource};
use crate::engine::{AgentRole, EngineConfig, InterfaceMode};
use std::sync::Arc;

fn skill(name: &str, extra: &str) -> Skill {
    let text = format!("---\nname: {name}\ndescription: Find useful songs. Another sentence.\n{extra}tools:\n  - name: Search\n    description: Find a song.\n    cmd: echo\n    tier: read\n    reach: anywhere\n    args:\n      query:\n        type: string\n        required: true\n---\nbody");
    crate::extensions::skills::parse_skill_text(&text, SkillSource::Project).unwrap()
}
fn engine() -> AgentEngine {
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
        skill("secret", "private-talk: true\n"),
        skill("useronly", "disable-model-invocation: true\n"),
    ];
    e
}
#[test]
fn catalogue_folder_table_covers_model_facing_tools() {
    for d in crate::engine::tools::json_schema::oai_tool_definitions(None) {
        let name = d["function"]["name"].as_str().unwrap();
        assert!(
            name.starts_with("mcp__") || folder(name).is_some(),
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
        !names.contains("secret/Search")
            && !names.contains("skill/secret")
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
#[test]
fn catalogue_find_and_calls() {
    let c = engine().catalogue(None);
    assert!(matches!(c.find("MUSIC/Search"), Found::Entry(_)));
    assert!(matches!(c.find("music"), Found::Entries(_)));
    assert!(matches!(c.find("useful songs"), Found::Entries(_)));
    assert!(matches!(c.find("nonexistentword"), Found::Nothing(_)));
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
