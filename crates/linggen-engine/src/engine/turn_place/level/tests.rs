//! What a turn is offered and what the gates refuse it are one rule: every
//! tool, for every kind of person at every level, is called for real
//! (`pre_execute_tool`) in a session that holds every grant.

use crate::account::data::{declare_for_test, DataAccount};
use crate::engine::permission::{PathMode, PermissionMode};
use crate::engine::session_policy::{ConsumerCeiling, SessionPolicy};
use crate::engine::session_spec::{Memory, SessionSpec};
use crate::engine::skill::{Skill, SkillSource};
use crate::engine::test_registries::{Empty, Installed};
use crate::engine::types::PreExecOutcome;
use crate::engine::{AgentEngine, AgentRole, EngineConfig, InterfaceMode};
use crate::state_fs::sessions::SessionMeta;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::sync::Arc;

const APP: &str = "level-app";

/// An app whose data is kept per account, with an action of each class.
fn app(dir: &Path) -> Skill {
    let action = |name: &str, tier: &str| {
        format!("  - name: {name}\n    description: d\n    cmd: echo ok\n    tier: {tier}\n    reach: anywhere\n")
    };
    let text = format!(
        "---\nname: {APP}\ndescription: An app.\ndata: per-account\napp:\n  launcher: web\n  entry: index.html\ntools:\n{}{}{}{}---\nRULES.",
        action("Look", "read"),
        action("Change", "edit"),
        action("Burn", "destructive"),
        action("Rule", "admin"),
    );
    let mut skill =
        crate::extensions::skills::parse_skill_text(&text, SkillSource::Global).unwrap();
    skill.skill_dir = Some(dir.to_path_buf());
    skill
}

struct Person {
    who: &'static str,
    policy: SessionPolicy,
    ceiling: Option<PermissionMode>,
}

/// The owner on this Mac and on a phone held to a level, a household member
/// and another account with other apps, a phone signed in to none, a guest.
fn everyone() -> Vec<Person> {
    use PermissionMode::{Chat, Edit, Read};
    let person = |apps: &[&str], id: Option<&str>| {
        let account = id.map(|id| DataAccount::Account(id.into()));
        SessionPolicy::person(
            apps.iter().map(|a| a.to_string()).collect(),
            vec!["m".into()],
            account,
        )
    };
    let guest = SessionPolicy::consumer(ConsumerCeiling {
        tools: ["AskUser", "WebSearch", "Read", "Skill", "Board"]
            .map(String::from)
            .to_vec(),
        skills: vec![APP.into()],
        models: vec!["m".into()],
    });
    let kinds = [
        ("the owner", SessionPolicy::owner()),
        ("a household member", person(&[APP], Some("u-home"))),
        ("another account", person(&[], Some("u-friend"))),
        ("a signed-out phone", person(&[APP], None)),
        ("a guest", guest),
    ];
    let mut all = vec![Person {
        who: "the owner here",
        policy: SessionPolicy::owner(),
        ceiling: None,
    }];
    for (who, policy) in kinds {
        all.extend([Chat, Read, Edit].map(|c| Person {
            who,
            policy: policy.clone(),
            ceiling: Some(c),
        }));
    }
    all
}

/// Ling's turn for `person`, working in `cwd`, `skill` installed, her
/// session holding every grant, as the loop opens it.
fn turn(person: &Person, cwd: &Path, skill: &Skill) -> (AgentEngine, Option<HashSet<String>>) {
    let config = crate::config::Config::default();
    let cfg = EngineConfig::from_app_config(&config, cwd.to_path_buf(), InterfaceMode::Web);
    let models = Arc::new(crate::provider::models::ModelManager::new_with_credentials(
        vec![],
        &crate::credentials::Credentials::default(),
    ));
    let mut e = AgentEngine::new(cfg, models, "m".into(), AgentRole::Lead).unwrap();
    let installed = Arc::new(Installed(vec![skill.clone()]));
    let (manager, _) = crate::engine::agent::AgentManager::new(
        config,
        None,
        installed,
        Arc::new(Empty),
        Arc::new(Empty),
        InterfaceMode::Web,
    );
    e.agent_id = Some("ling".into());
    e.tools.builtins.set_context(manager, "ling".into());
    e.installed_skills = vec![skill.clone()];
    let meta = SessionMeta {
        id: "sess-1-level".into(),
        creator: "user".into(),
        ..Default::default()
    };
    e.session_permissions.path_modes = vec![PathMode {
        path: "*".into(),
        mode: PermissionMode::Admin,
        declared: false,
    }];
    SessionSpec::of(&meta)
        .typed(person.policy.clone(), Memory::Full, person.ceiling)
        .apply(&mut e);
    // Tools of the app taken up in the talk, one of them data alone.
    let data: crate::engine::skill_tool::SkillToolDef =
        serde_json::from_value(json!({"name": "Board", "description": "d"})).unwrap();
    for def in skill.tool_defs.iter().cloned().chain([data]) {
        let def = crate::engine::skill_tool::SkillToolDef {
            skill_name: Some(APP.into()),
            ..def
        };
        e.tools.skill_tools.insert(def.name.clone(), def);
    }
    let (_, allowed, _) =
        e.prepare_loop_messages("hi", true, crate::engine::prompt::PromptPurpose::Turn);
    e.tools.builtins.catalogue = e
        .uses_catalogue(allowed.as_ref())
        .then(|| Arc::new(e.catalogue(allowed.as_ref())));
    (e, allowed)
}

/// What the call's gates say: `None` lets it run.
async fn refusal(
    e: &mut AgentEngine,
    allowed: &Option<HashSet<String>>,
    name: &str,
    args: Value,
) -> Option<String> {
    let mut messages = Vec::new();
    let outcome = e
        .pre_execute_tool(
            name.into(),
            args,
            allowed,
            &mut messages,
            &mut Default::default(),
            &mut Default::default(),
            &mut String::new(),
            &mut 0,
            None,
            Some("c1".into()),
        )
        .await;
    match outcome {
        PreExecOutcome::Ready(..) => None,
        PreExecOutcome::Blocked(_) => Some(
            messages
                .last()
                .map(|m| m.content.clone())
                .unwrap_or_default(),
        ),
    }
}

/// The least a call of `name` can ask for.
fn least_args(name: &str, free: &Path) -> Value {
    let file = free.join("new.txt").to_string_lossy().into_owned();
    match name {
        "Bash" => json!({"cmd": format!("ls {}", free.display())}),
        "Read" | "Write" | "Edit" => json!({"path": file, "content": "x"}),
        "Glob" => json!({"pattern": free.join("*").to_string_lossy()}),
        "Grep" => json!({"pattern": "x", "path": free.to_string_lossy()}),
        "Skill" | "RunApp" => json!({"skill": APP}),
        _ => json!({}),
    }
}

/// Every name a model could call: the engine's own, the app's, a server's.
fn every_name() -> BTreeSet<String> {
    let entries = crate::engine::tools::full_tool_schema_entries();
    let built_in = entries
        .iter()
        .filter_map(|t| t["name"].as_str().map(String::from));
    let more = [
        "find_tools",
        "note_write",
        "Look",
        "Change",
        "Rule",
        "Board",
        "mcp__other__do_it",
    ];
    built_in.chain(more.map(String::from)).collect()
}

/// The lock. For every kind of person at every level, in an ordinary folder
/// and in Linggen's own: a tool or an app's action the turn is offered — in
/// hand or in the directory — passes the gates in a session that holds every
/// grant, and one it is not offered for its level is refused there.
#[tokio::test]
async fn what_is_offered_is_what_the_gate_lets_through() {
    let _registry = crate::mcp_client::test_memory::global_registry().await;
    declare_for_test(APP);
    let free = tempfile::tempdir().unwrap();
    let ordinary = tempfile::tempdir_in(dirs::home_dir().unwrap()).unwrap();
    std::fs::create_dir_all(crate::paths::linggen_home()).unwrap();
    let linggens = tempfile::tempdir_in(crate::paths::linggen_home()).unwrap();
    let mut wrong = Vec::new();
    for person in everyone() {
        for (cwd, at) in [
            (ordinary.path(), "ordinary"),
            (linggens.path(), "linggen's"),
        ] {
            for (app_dir, app_at) in [
                (ordinary.path(), "outside"),
                (linggens.path(), "in linggen's"),
            ] {
                let skill = app(app_dir);
                let (mut e, allowed) = turn(&person, cwd, &skill);
                let label = format!(
                    "{} at {:?}, {at} folder, app {app_at}",
                    person.who, person.ceiling
                );
                let names = |defs: Vec<Value>| -> HashSet<String> {
                    defs.iter()
                        .filter_map(|d| d["function"]["name"].as_str().map(String::from))
                        .collect()
                };
                let mut offered = names(e.callable_tool_definitions(allowed.as_ref()));
                offered.extend(names(e.offered_tool_definitions(allowed.as_ref())));
                for name in every_name() {
                    // Reached through one of the app's actions, below.
                    let by_action =
                        name == "AppTool" && at == "linggen's" && person.ceiling.is_some();
                    let said =
                        refusal(&mut e, &allowed, &name, least_args(&name, free.path())).await;
                    let level_alone = !e.is_kept(&name) && e.is_withheld(&name);
                    match (offered.contains(&name), said) {
                        (true, Some(why)) if !by_action => {
                            wrong.push(format!("{label}: offered {name}, refused: {why}"))
                        }
                        (false, None) if level_alone => {
                            wrong.push(format!("{label}: {name} would run, not offered"))
                        }
                        _ => {}
                    }
                }
                let shown: Vec<String> = e
                    .tools
                    .builtins
                    .offered_here(&skill)
                    .into_iter()
                    .map(|t| t.name.clone())
                    .collect();
                let reachable = e
                    .tools
                    .builtins
                    .app_reachable(&skill, crate::engine::skill::reach::Offer::Anywhere)
                    .is_ok();
                for tool in ["Look", "Change", "Burn", "Rule"] {
                    // The owner at this Mac is asked about a destructive one.
                    if tool == "Burn" && person.ceiling.is_none() {
                        continue;
                    }
                    let args = json!({"app": APP, "tool": tool, "args": {}});
                    let said = refusal(&mut e, &allowed, "AppTool", args).await;
                    let listed = shown.iter().any(|t| t == tool);
                    if e.is_kept("AppTool")
                        || allowed.as_ref().is_some_and(|set| !set.contains("AppTool"))
                    {
                        continue;
                    }
                    match (listed, said) {
                        (true, Some(why)) => {
                            wrong.push(format!("{label}: listed {tool}, refused: {why}"))
                        }
                        (false, None) => {
                            wrong.push(format!("{label}: {tool} would run, not listed"))
                        }
                        (true, None)
                            if !offered.contains("AppTool") && !offered.contains("use_tool") =>
                        {
                            wrong.push(format!("{label}: {tool} would run, no way to call it"))
                        }
                        (false, Some(_)) if !reachable => {}
                        _ => {}
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// The names offered to a turn held to chat, and to the owner's own, which no
/// level touches.
#[tokio::test]
async fn at_chat_a_turn_holds_what_talks_and_the_owner_holds_all() {
    let _registry = crate::mcp_client::test_memory::global_registry().await;
    declare_for_test(APP);
    let dir = tempfile::tempdir_in(dirs::home_dir().unwrap()).unwrap();
    let skill = app(dir.path());
    let offered = |person: &Person| -> BTreeSet<String> {
        let (e, allowed) = turn(person, dir.path(), &skill);
        let defs = e.offered_tool_definitions(allowed.as_ref());
        defs.iter()
            .filter_map(|d| d["function"]["name"].as_str().map(String::from))
            .collect()
    };
    for person in everyone()
        .iter()
        .filter(|p| p.ceiling == Some(PermissionMode::Chat))
    {
        // The engine's own data tool stays the owner's.
        let names: Vec<String> = offered(person)
            .into_iter()
            .filter(|n| n != "PageUpdate")
            .collect();
        let given = !matches!(person.who, "another account" | "a signed-out phone");
        let want: &[&str] = if given {
            &["AskUser", "Board", "Skill"]
        } else {
            &["AskUser", "Board"]
        };
        assert_eq!(names, want, "{}", person.who);
    }
    let (e, _) = turn(&everyone()[0], dir.path(), &skill);
    assert!(
        every_name().iter().all(|name| !e.beyond_its_level(name)),
        "no level holds the owner here"
    );
    assert!(offered(&everyone()[0]).contains("find_tools"));
}

/// Whose Mac it is, is told to a person of another account and to one signed
/// in to none; the owner's prompt and a guest's say nothing of it.
#[tokio::test]
async fn whose_mac_it_is_is_told_to_whom_it_is_not() {
    let _registry = crate::mcp_client::test_memory::global_registry().await;
    let dir = tempfile::tempdir_in(dirs::home_dir().unwrap()).unwrap();
    let skill = app(dir.path());
    for person in everyone() {
        let (mut e, allowed) = turn(&person, dir.path(), &skill);
        let typed = e.system_message("hi", true, allowed.as_ref());
        let light = e.light_system_prompt();
        e.respec(|spec| {
            *spec = spec
                .clone()
                .driven_by(crate::engine::session_spec::Driver::LiveVoice)
        });
        let voice = e.system_message("hi", true, allowed.as_ref());
        let told = match person.who {
            "a household member" | "another account" => Some("This Mac belongs to another person"),
            "a signed-out phone" => Some("signed in to no account"),
            _ => None,
        };
        for (road, text) in [("typed", &typed), ("light", &light), ("voice", &voice)] {
            assert_eq!(
                text.contains("## Whose Mac this is"),
                told.is_some(),
                "{} {road}",
                person.who
            );
            assert!(
                told.is_none_or(|t| text.contains(t)),
                "{} {road}",
                person.who
            );
        }
        if told.is_some() {
            assert!(
                !typed.contains("### Plan Mode"),
                "{}: a manual for tools it does not hold",
                person.who
            );
        }
    }
}
