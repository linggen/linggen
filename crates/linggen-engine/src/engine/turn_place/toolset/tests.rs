//! Whose tools a turn holds at an app's place: the table of who is asked,
//! and what a call is judged under there. Through the real doors:
//! `tests/system/place_tools.rs`.

use super::PlaceTools::{AppOnly, WithHers};
use crate::engine::permission::{effective_mode_for_path, PermissionMode, SessionPermissions};
use crate::engine::session_policy::{ConsumerCeiling, SessionPolicy};
use crate::engine::session_spec::{beside_the_apps_grants, Memory, SessionSpec};
use crate::engine::skill::{Skill, SkillSource};
use crate::engine::{AgentEngine, AgentRole, EngineConfig, InterfaceMode};
use crate::state_fs::sessions::SessionMeta;
use std::path::{Path, PathBuf};

fn app(more: &str) -> Skill {
    let text = format!(
        "---\nname: zz-app\ndescription: An app.\nallowed-tools: [AskUser]\n{more}---\nRULES."
    );
    crate::extensions::skills::parse_skill_text(&text, SkillSource::Global).unwrap()
}

/// `agent` in the session `meta`, typed under `policy` and `ceiling`.
fn turn_of(
    agent: &str,
    meta: &SessionMeta,
    policy: SessionPolicy,
    ceiling: Option<PermissionMode>,
) -> AgentEngine {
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
    engine.agent_id = Some(agent.to_string());
    SessionSpec::of(meta)
        .typed(policy, Memory::Full, ceiling)
        .apply(&mut engine);
    engine
}

fn meta(id: &str) -> SessionMeta {
    SessionMeta {
        id: id.into(),
        creator: "user".into(),
        ..SessionMeta::default()
    }
}

fn app_chat() -> SessionMeta {
    SessionMeta {
        skill: Some("zz-app".into()),
        creator: "skill".into(),
        ..meta("sess-1-app")
    }
}

#[test]
fn only_ling_in_the_owners_own_talk_at_an_ordinary_app_has_hers_too() {
    let owner = SessionPolicy::owner;
    let one_off = SessionMeta {
        withheld_tools: vec!["Roll".into()],
        ..app_chat()
    };
    let mission = SessionMeta {
        mission_id: Some("zz-mission".into()),
        ..meta("sess-1-mission")
    };
    let delegate = SessionMeta {
        creator: "external".into(),
        ..meta("sess-1-delegate")
    };
    let guest = SessionPolicy::consumer(ConsumerCeiling {
        tools: vec![],
        skills: vec![],
        models: vec![],
    });
    let friend = SessionPolicy::person(vec!["zz-app".into()], vec!["m".into()], None);
    let rows = [
        (
            "a day's page",
            "ling",
            meta("sess-day-2026-11-16"),
            owner(),
            None,
            WithHers,
        ),
        (
            "the app's own chat",
            "ling",
            app_chat(),
            owner(),
            None,
            WithHers,
        ),
        (
            "a chat at the app's page",
            "ling",
            meta("sess-1-chat"),
            owner(),
            None,
            WithHers,
        ),
        (
            "the companion",
            "yinyue",
            app_chat(),
            owner(),
            None,
            AppOnly,
        ),
        ("another agent", "coder", app_chat(), owner(), None, AppOnly),
        ("a one-off", "ling", one_off, owner(), None, AppOnly),
        ("a mission", "ling", mission, owner(), None, AppOnly),
        ("a delegate", "ling", delegate, owner(), None, AppOnly),
        ("a room's guest", "ling", app_chat(), guest, None, AppOnly),
        ("another person", "ling", app_chat(), friend, None, AppOnly),
        (
            "a device below the owner",
            "ling",
            app_chat(),
            owner(),
            Some(PermissionMode::Edit),
            AppOnly,
        ),
    ];
    for (who, agent, meta, policy, ceiling, want) in rows {
        let engine = turn_of(agent, &meta, policy, ceiling);
        assert_eq!(engine.tools_at(&app("")), want, "{who}");
    }

    // Seated beside another agent, or working for one, she does not lead.
    let mut beside = turn_of("ling", &app_chat(), owner(), None);
    beside.parent_agent_id = Some("ling".into());
    assert_eq!(beside.tools_at(&app("")), AppOnly, "a subagent");
}

/// The companion has the whole set as Ling has it on a turn the person
/// asked her, at the owner's own table; every other turn of hers keeps her
/// own narrow set (agent-spec § Two agents).
#[test]
fn the_companion_has_the_whole_set_when_the_person_asked_her() {
    use super::CompanionTurn::{Asked, Own};
    let owner = SessionPolicy::owner;
    let friend = SessionPolicy::person(vec!["zz-app".into()], vec!["m".into()], None);
    let mission = SessionMeta {
        mission_id: Some("zz-mission".into()),
        ..meta("sess-1-mission")
    };
    let asked = |meta: &SessionMeta, policy: SessionPolicy, ceiling| {
        let mut her = turn_of("yinyue", meta, policy, ceiling);
        her.tools.builtins.person_spoke = true;
        her
    };
    let rows = [
        ("a day's page", asked(&meta("sess-day-2026-11-16"), owner(), None), Asked, WithHers),
        ("the app's own chat", asked(&app_chat(), owner(), None), Asked, WithHers),
        ("her own turn", turn_of("yinyue", &app_chat(), owner(), None), Own, AppOnly),
        ("another person's talk", asked(&app_chat(), friend, None), Own, AppOnly),
        ("a device below the owner", asked(&app_chat(), owner(), Some(PermissionMode::Edit)), Own, AppOnly),
        ("a mission", asked(&mission, owner(), None), Own, AppOnly),
    ];
    for (who, her, turn, place) in rows {
        assert_eq!(her.companion_turn(), Some(turn), "{who}");
        assert_eq!(her.tools_at(&app("")), place, "{who}");
        assert_eq!(her.may_hold_whole_set(), turn == Asked, "{who}");
    }
    let mut child = asked(&app_chat(), owner(), None);
    child.parent_agent_id = Some("ling".into());
    assert_eq!(child.companion_turn(), Some(Own), "working for another agent");
    assert_eq!(turn_of("ling", &app_chat(), owner(), None).companion_turn(), None);
}

/// What is never hers, whoever asked: the question cards and `Task`. On a
/// turn the person asked her she has the rest of Ling's set, her short hand
/// in full and the rest through the directory.
#[test]
fn asked_she_has_lings_set_less_what_is_never_hers_and_a_short_hand() {
    let mut her = turn_of("yinyue", &meta("sess-day-2026-11-16"), SessionPolicy::owner(), None);
    her.tools.builtins.person_spoke = true;
    for never in ["AskUser", "EnterPlanMode", "ExitPlanMode", "Task"] {
        assert!(her.is_withheld(never), "{never}");
    }
    for hers in ["Bash", "Write", "WebSearch", "agent_chat", "AppTool"] {
        assert!(!her.is_withheld(hers), "{hers}");
    }
    for in_hand in ["WebSearch", "Express", "agent_chat", "mcp__memory__memory_search"] {
        assert!(her.in_hand(in_hand), "{in_hand}");
    }
    for in_directory in ["Bash", "Write", "Read", "Glob", "mcp__memory__memory_upkeep", "mcp__memory__memory_delete"] {
        assert!(!her.in_hand(in_directory), "{in_directory}");
    }
    her.tools.builtins.person_spoke = false;
    assert!(her.is_withheld("AskUser"), "never hers on her own turn either");
}

const APP: &str = "/zz/skills/app";

/// The app's block on its folder, on another, and on everything; and what
/// the person answered for a third.
fn judged(reach: PermissionMode) -> impl Fn(&str) -> Option<PermissionMode> {
    let mut perms = SessionPermissions::default();
    perms.declare_path_mode("/zz", PermissionMode::Read);
    perms.declare_path_mode(APP, PermissionMode::Admin);
    perms.declare_path_mode("/zz/photos", PermissionMode::Edit);
    perms.set_path_mode("/zz/desk", PermissionMode::Edit);
    let hers = beside_the_apps_grants(&perms, &[PathBuf::from(APP)], reach);
    move |path: &str| effective_mode_for_path(&hers.path_modes, Path::new(path))
}

#[test]
fn of_the_apps_block_a_tool_of_hers_has_the_apps_folder_alone() {
    let hers = judged(PermissionMode::Edit);
    assert_eq!(
        hers("/zz/skills/app/data"),
        Some(PermissionMode::Edit),
        "never more than edit"
    );
    assert_eq!(
        hers("/zz/photos"),
        None,
        "the block's reach elsewhere is the app's"
    );
    assert_eq!(hers("/zz/else"), None);
    assert_eq!(
        hers("/zz/desk/a"),
        Some(PermissionMode::Edit),
        "the person's answer is hers"
    );
    assert_eq!(
        judged(PermissionMode::Read)(APP),
        Some(PermissionMode::Read),
        "a tool that acts elsewhere"
    );
}

/// An app whose block grants only a folder above its own still has its own.
#[test]
fn a_block_above_the_apps_folder_counts_inside_it_only() {
    let mut perms = SessionPermissions::default();
    perms.declare_path_mode("/zz", PermissionMode::Edit);
    let hers = beside_the_apps_grants(&perms, &[PathBuf::from(APP)], PermissionMode::Edit);
    let at = |path: &str| effective_mode_for_path(&hers.path_modes, Path::new(path));
    assert_eq!(
        (at(APP), at("/zz/photos")),
        (Some(PermissionMode::Edit), None)
    );
}

/// Answering a question about a directory the block names makes it the
/// person's; the block taken up again does not take it back.
#[test]
fn the_persons_answer_is_not_the_blocks() {
    let mut perms = SessionPermissions::default();
    perms.declare_path_mode("/zz/photos", PermissionMode::Edit);
    perms.set_path_mode("/zz/photos", PermissionMode::Edit);
    assert!(
        perms.path_modes.iter().all(|grant| !grant.declared),
        "{perms:?}"
    );
}

/// And the other way: the block written over the person's grant on the same
/// path, whatever stands beside it, is the block's, and only that entry is.
#[test]
fn only_the_grant_the_block_wrote_is_marked() {
    for path in ["/zz/photos", "*"] {
        let mut perms = SessionPermissions::default();
        perms.set_path_mode(path, PermissionMode::Read);
        if path != "*" {
            perms.set_path_mode("/zz/desk", PermissionMode::Edit);
        }
        perms.declare_path_mode(path, PermissionMode::Edit);
        for grant in &perms.path_modes {
            assert_eq!(grant.declared, grant.path == path, "{perms:?}");
        }
        assert!(
            perms.path_modes.iter().any(|grant| grant.declared),
            "{perms:?}"
        );
    }
}

/// The voice's hand (design-one-agent-many-models § 5.1): every name in it
/// but the one search is instant, and none waits for a yes — `text_side` is
/// of the lowest tier (and is answered at the talk's door, before any gate),
/// and the search is the memory server's, which ships ungated. An app's
/// tools are instant only as its `live.instant` names them.
#[test]
fn the_voices_hand_is_instant_but_one_search() {
    use super::{VOICE_HAND, VOICE_SEARCH};
    let mut engine = turn_of("ling", &meta("sess-1-voice"), SessionPolicy::default(), None);
    for name in VOICE_HAND.into_iter().filter(|name| *name != VOICE_SEARCH) {
        assert!(engine.is_instant(name), "{name}");
        let tier = crate::engine::tools::builtin_tier(name);
        assert_eq!(tier, Some(PermissionMode::Chat), "{name} could wait for a yes");
    }
    assert!(VOICE_HAND.contains(&VOICE_SEARCH) && !engine.is_instant(VOICE_SEARCH));
    let memory = crate::mcp_client::BUILTIN_MEMORY;
    assert!(VOICE_SEARCH.starts_with(&format!("mcp__{memory}__")));
    let servers = crate::mcp_client::with_builtin(&Default::default(), "http://127.0.0.1:1/mem");
    assert!(!servers[memory].gated, "the search could wait for a yes");

    let lesson = app("live:\n  instant: [write_board, Look]\n");
    assert_eq!(lesson.live.instant, ["write_board", "Look"]);
    engine.active_skill.set(Some(lesson));
    assert!(engine.is_instant("Look") && engine.is_instant("write_board") && !engine.is_instant("Burn"));
    engine.active_skill.set(Some(app("")));
    assert!(!engine.is_instant("Look"), "an app names its instant tools, or has none");
}

/// What another app's instant tool is called: its own name at home; under its
/// app's where the page she stands at answers that name itself, declaring it
/// `live.instant` alone (a lesson's blackboard), or the engine has it.
#[test]
fn an_instant_tool_from_elsewhere_never_takes_a_name_in_use() {
    use crate::engine::session_spec::Driver;
    let player = "---\nname: player\ndescription: d\nlive:\n  instant: [Look, Read]\ntools:\n  - name: Look\n    description: d\n    cmd: echo\n    tier: read\n  - name: Read\n    description: d\n    cmd: echo\n    tier: read\n---\nRULES.";
    let mut engine = turn_of("ling", &meta("sess-1-voice"), SessionPolicy::owner(), None);
    engine.respec(|spec| *spec = spec.clone().driven_by(Driver::LiveVoice));
    engine.installed_skills = vec![crate::extensions::skills::parse_skill_text(player, SkillSource::Global).unwrap()];
    let names = |e: &AgentEngine| e.instant_elsewhere().into_iter().map(|held| held.name).collect::<Vec<_>>();
    assert_eq!(names(&engine), ["Look", "player__Read"]);
    engine.active_skill.set(Some(app("live:\n  instant: [Look]\n")));
    assert_eq!(names(&engine), ["player__Look", "player__Read"]);
}

/// Another account's turn holds none of this Mac's host's tools, at any
/// level: its files, shell, background tasks, MCP servers (the owner's
/// memory among them) and a name nothing knows are withheld — offered never,
/// refused if named — while its apps' own tools, its cloud search and its
/// question to the person stay. The owner's turn holds them all.
#[test]
fn another_accounts_turn_holds_none_of_the_hosts_tools() {
    let app_tool = |skill: Option<&str>| -> crate::engine::skill_tool::SkillToolDef {
        let def = serde_json::json!({ "name": "Look", "description": "d", "cmd": "sh look.sh", "tier": "read" });
        let mut def: crate::engine::skill_tool::SkillToolDef = serde_json::from_value(def).unwrap();
        def.skill_name = skill.map(str::to_string);
        def
    };
    let host = [
        "Bash",
        "Read",
        "Write",
        "Edit",
        "Glob",
        "Grep",
        "Task",
        "WebFetch",
        "agent_chat",
        "TaskOutput",
        "mcp__memory__memory_search",
        "NoSuchTool",
        "Loose",
    ];
    let kept = ["AppTool", "Skill", "WebSearch", "AskUser", "sense", "Look", "use_tool"];
    // At chat what is left is what the level itself lets through.
    let kept_at_chat = ["Skill", "AskUser"];
    crate::account::data::declare_for_test("zz-app");
    let account = crate::account::data::DataAccount::Account("u-friend".into());
    let friend = SessionPolicy::person(vec!["zz-app".into()], vec!["m".into()], Some(account));
    for level in [PermissionMode::Chat, PermissionMode::Read, PermissionMode::Edit] {
        let mut engine = turn_of("ling", &meta("sess-day-2026-11-16-p-75"), friend.clone(), Some(level));
        engine.tools.skill_tools.insert("Look".into(), app_tool(Some("zz-app")));
        engine.tools.skill_tools.insert("Loose".into(), app_tool(None));
        engine.installed_skills = vec![app("data: per-account\n")];
        for tool in host {
            assert!(engine.is_withheld(tool), "{level:?}: {tool} offered to another account");
        }
        for tool in kept {
            let offered = level > PermissionMode::Chat || kept_at_chat.contains(&tool);
            assert_eq!(!engine.is_withheld(tool), offered, "{level:?}: {tool} and another account");
            assert!(!engine.is_kept(tool), "{level:?}: {tool} is refused for its level alone");
        }
        assert_eq!(engine.why_withheld("Bash"), "this Mac's own tools are its account's, not this turn's");
    }
    let mut owner = turn_of("ling", &meta("sess-day-2026-11-16"), SessionPolicy::owner(), None);
    owner.tools.skill_tools.insert("Look".into(), app_tool(Some("zz-app")));
    for tool in ["Bash", "Read", "Write", "Task", "WebFetch", "mcp__memory__memory_search", "Look"] {
        assert!(!owner.is_withheld(tool), "{tool} withheld from the owner");
    }
}
