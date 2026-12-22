use super::*;
use crate::engine::permission::{PermissionMode, SessionPermissions};
use crate::engine::turn_place::TurnSettings;
use crate::engine::{AgentRole, EngineConfig, InterfaceMode};
use std::collections::VecDeque;
use std::sync::Arc;

/// A talk whose calls are written down beforehand.
#[derive(Default)]
struct Script {
    calls: VecDeque<LiveCall>,
    opening: Option<LiveOpening>,
    answers: Vec<(String, LiveAnswer)>,
}

impl Script {
    fn of(calls: &[(&str, Value)]) -> Self {
        let calls = calls.iter().enumerate().map(|(i, (tool, args))| LiveCall {
            id: format!("c{i}"),
            tool: tool.to_string(),
            args: args.clone(),
            asked_anew: false,
        });
        Self { calls: calls.collect(), ..Default::default() }
    }

    fn ends(&self) -> Vec<CallEnd> {
        self.answers.iter().map(|(_, answer)| answer.end).collect()
    }
}

impl LiveTalk for Script {
    fn opened(&mut self, opening: LiveOpening) {
        self.opening = Some(opening);
    }
    async fn next_call(&mut self) -> Option<LiveCall> {
        self.calls.pop_front()
    }
    fn answered(&mut self, id: &str, answer: LiveAnswer) {
        self.answers.push((id.to_string(), answer));
    }
}

/// An engine at `root`, driven by a live voice, that may read there.
fn engine_at(root: &std::path::Path) -> AgentEngine {
    let cfg = EngineConfig::from_app_config(&crate::config::Config::default(), root.into(), InterfaceMode::Web);
    let models = Arc::new(crate::provider::models::ModelManager::new_with_credentials(
        vec![],
        &crate::credentials::Credentials::default(),
    ));
    let mut engine = AgentEngine::new(cfg, models, "m".into(), AgentRole::Lead).unwrap();
    engine.respec(|spec| spec.driver = Driver::LiveVoice);
    let mut grants = SessionPermissions::default();
    grants.set_path_mode(&root.to_string_lossy(), PermissionMode::Read);
    engine.session_permissions = grants;
    engine
}

/// The memory server on a temp store, on the process's one registry: the
/// one tool of the agent's a voice holds is its search. Keep both alive.
async fn with_memory() -> (tokio::sync::MutexGuard<'static, ()>, tempfile::TempDir) {
    let held = crate::mcp_client::test_memory::global_registry().await;
    let (url, dir) = crate::mcp_client::test_memory::mcp_url().await;
    connect_memory(Some(&url)).await;
    (held, dir)
}

async fn connect_memory(url: Option<&str>) {
    let server = |url: &str| crate::mcp_client::McpServerConfig { url: Some(url.into()), gated: false, ..Default::default() };
    let servers = url.map(|url| (crate::mcp_client::BUILTIN_MEMORY.to_string(), server(url)));
    crate::mcp_client::registry().connect_all(&servers.into_iter().collect()).await;
}

#[tokio::test]
async fn a_talk_is_opened_once_and_its_calls_run_one_by_one() {
    let _memory = with_memory().await;
    let root = tempfile::tempdir_in(dirs::home_dir().unwrap()).unwrap();
    let mut engine = engine_at(root.path());
    let search = json!({"query": "fig"});
    // The same search twice, and once as the JSON text a service sends.
    let mut talk = Script::of(&[
        ("memory_search", search.clone()),
        ("memory_search", search.clone()),
        ("memory_search", json!(search.to_string())),
    ]);
    engine.run_live_loop(None, &mut talk).await.unwrap();
    connect_memory(None).await;

    let opening = talk.opening.as_ref().expect("opened");
    assert!(opening.instruction.contains("How you speak here"), "{}", opening.instruction);
    assert!(opening.tools.iter().all(|t| t["name"].is_string() && t.get("function").is_none()), "{:?}", opening.tools);
    assert_eq!(talk.ends(), [CallEnd::Done; 3], "{:?}", talk.answers);
    let texts: Vec<&str> = talk.answers.iter().map(|(_, a)| a.text.as_str()).collect();
    assert!(texts.iter().all(|t| *t == texts[0] && !t.is_empty()), "{texts:?}");
}

/// A call ends done, failed, or refused; one out of her hand is refused
/// and sends her to her text side.
#[tokio::test]
async fn a_call_tells_a_refusal_and_a_failure_from_what_was_done() {
    let _memory = with_memory().await;
    let root = tempfile::tempdir_in(dirs::home_dir().unwrap()).unwrap();
    let mut engine = engine_at(root.path());
    let mut talk = Script::of(&[
        // Answered at the talk's door: here, in the loop, it fails.
        ("text_side", json!({"op": "read"})),
        ("Write", json!({"path": "b.txt", "content": "x"})),
        ("memory_search", json!({"query": "fig"})),
    ]);
    engine.run_live_loop(None, &mut talk).await.unwrap();
    connect_memory(None).await;
    assert_eq!(talk.ends(), [CallEnd::Failed, CallEnd::Refused, CallEnd::Done], "{:?}", talk.answers);
    assert!(talk.answers[1].1.text.contains("ask your text side"), "{:?}", talk.answers);
    assert!(!root.path().join("b.txt").exists());
}

/// The tools of a typed turn's own steps (plan mode, a question card) are not
/// a voice's, under their plain names too: the gate refuses them, and the
/// talk goes on.
#[tokio::test]
async fn a_planning_step_or_a_question_card_is_refused_to_a_voice() {
    let root = tempfile::tempdir_in(dirs::home_dir().unwrap()).unwrap();
    let mut engine = engine_at(root.path());
    let mut talk = Script::of(&[
        ("EnterPlanMode", json!({"reason": "to plan"})),
        ("ExitPlanMode", json!({"plan_text": "1. Go"})),
        ("AskUser", json!({"questions": []})),
        ("use_tool", json!({"name": "EnterPlanMode", "args": {}})),
        ("memory_search", json!({"query": "fig"})),
    ]);
    let _memory = with_memory().await;
    engine.run_live_loop(None, &mut talk).await.unwrap();
    connect_memory(None).await;
    let ends = talk.ends();
    assert_eq!(ends[..3], [CallEnd::Refused; 3], "{:?}", talk.answers);
    assert_ne!(ends[3], CallEnd::Done, "{:?}", talk.answers);
    assert_eq!(ends[4], CallEnd::Done, "{:?}", talk.answers);
    assert!(!engine.plan_mode && engine.plan.is_none());
}

/// The page's part is a section of the instruction, after who she is; the
/// next turn has none of it.
#[tokio::test]
async fn the_pages_part_stands_in_the_instruction_of_its_own_turn_alone() {
    let root = tempfile::tempdir().unwrap();
    let mut engine = engine_at(root.path());
    let lesson = TurnSettings { place_text: Some("LESSON-FOUR: buying {fruit}".into()), ..Default::default() };
    engine.begin_turn(lesson.clone());
    assert_eq!(engine.turn_settings(), lesson);
    let mut first = Script::default();
    engine.run_live_loop(None, &mut first).await.unwrap();
    engine.end_turn();
    let told = first.opening.unwrap().instruction;
    let at = |what: &str| told.find(what).unwrap_or_else(|| panic!("{what}: {told}"));
    assert!(at("LESSON-FOUR: buying {fruit}") < at("## Linggen") && at("What goes on here now") < at("LESSON-FOUR"));
    assert!(at("What goes on here now") > 0, "who she is comes first");

    engine.begin_turn(TurnSettings::default());
    let mut second = Script::default();
    engine.run_live_loop(None, &mut second).await.unwrap();
    assert!(!second.opening.unwrap().instruction.contains("What goes on here now"));
}

/// What the person declined stays declined until they speak again.
#[tokio::test]
async fn a_declined_folder_may_be_asked_for_again_once_the_person_has_spoken() {
    let root = tempfile::tempdir_in(dirs::home_dir().unwrap()).unwrap();
    let mut engine = engine_at(root.path());
    let folder = root.path().to_string_lossy().to_string();
    let mut state = {
        let rx = engine.prepare_run(None).await.unwrap();
        engine.open_loop_state("", true, rx)
    };
    engine.declined_scopes.decline(&folder);
    let before = engine.declined_scopes.clone();
    let call = |asked_anew| LiveCall { id: "c".into(), tool: "Glob".into(), args: json!({"pattern": "*"}), asked_anew };
    engine.run_live_call(call(false), &mut state, None).await.unwrap();
    assert_eq!(format!("{:?}", engine.declined_scopes), format!("{before:?}"));
    engine.run_live_call(call(true), &mut state, None).await.unwrap();
    assert_ne!(format!("{:?}", engine.declined_scopes), format!("{before:?}"));
}

/// An app with one instant tool offered anywhere, and `more` in its frontmatter.
fn player(dir: &std::path::Path, more: &str) -> crate::engine::skill::Skill {
    let text = format!(
        "---\nname: player\ndescription: Plays.\n{more}live:\n  instant: [Play]\npermission:\n  paths:\n    - {{ path: \"{dir}\", mode: edit }}\ntools:\n  - name: Play\n    description: Play a song.\n    cmd: \"echo played >> {dir}/did.txt\"\n    tier: edit\n    reach: anywhere\n---\nbody\n",
        dir = dir.display()
    );
    let mut skill = crate::extensions::skills::parse_skill_text(&text, crate::engine::skill::SkillSource::Project).unwrap();
    skill.skill_dir = Some(dir.to_path_buf());
    skill
}

/// Whether a voice at home, as `set` leaves her engine, is given the app's
/// instant tool, and whether her call of it ran. Never one without the other.
async fn plays(more: &str, set: impl FnOnce(&mut AgentEngine)) -> bool {
    let root = tempfile::tempdir_in(dirs::home_dir().unwrap()).unwrap();
    let dir = tempfile::tempdir_in(dirs::home_dir().unwrap()).unwrap();
    let mut engine = engine_at(root.path());
    let (manager, _events) = crate::engine::agent::AgentManager::new(
        crate::config::Config::default(),
        None,
        Arc::new(crate::engine::test_registries::Installed(vec![player(dir.path(), more)])),
        Arc::new(crate::engine::test_registries::Empty),
        Arc::new(crate::engine::test_registries::Empty),
        InterfaceMode::Web,
    );
    engine.tools.builtins.set_context(manager, "ling".into());
    engine.agent_id = Some("ling".into());
    set(&mut engine);
    engine.respec(|spec| spec.driver = Driver::LiveVoice); // a policy makes the turn typed
    let mut talk = Script::of(&[
        ("Play", json!({})),
        ("AppTool", json!({"app": "player", "tool": "Play", "args": {}})),
    ]);
    engine.run_live_loop(None, &mut talk).await.unwrap();
    let given = talk.opening.as_ref().unwrap().tools.iter().any(|t| t["name"] == "Play");
    let ran = dir.path().join("did.txt").exists();
    assert_eq!(given, ran, "given and run disagree: {:?}", talk.answers);
    if !given {
        assert_eq!(talk.ends(), [CallEnd::Refused; 2], "{:?}", talk.answers);
    }
    ran
}

/// Which app's instant tools a voice has is what the app offers her and what
/// she may use: an app that is away, withholds it, is the person's alone to
/// start, or was not given to this person gives none; nor does a turn
/// `AppTool` is withheld from.
#[tokio::test]
async fn a_voice_has_no_instant_tool_of_an_app_she_may_not_reach() {
    use crate::engine::session_policy::SessionPolicy;
    let _registry = crate::mcp_client::test_memory::global_registry().await;
    let person = |apps: &[&str]| {
        let apps = apps.iter().map(|a| a.to_string()).collect();
        SessionPolicy::person(apps, vec![], Some(crate::account::data::this_mac()))
    };
    assert!(plays("", |_| {}).await, "an app she may reach");
    assert!(plays("", |e| person(&["player"]).apply(e)).await, "an app they were given");

    assert!(!plays("", |e| person(&["other"]).apply(e)).await, "an app they were not given");
    assert!(!plays("place:\n  ling:\n    withhold: [Play]\n", |_| {}).await, "withheld");
    let away = "place:\n  ling:\n    absent_until: {file: state.json, path: joined}\n";
    assert!(!plays(away, |_| {}).await, "an app that is away");
    assert!(!plays("disable-model-invocation: true\n", |_| {}).await, "the person's alone to start");
    let no_apps = |e: &mut AgentEngine| {
        e.session_withheld = ["AppTool".to_string()].into();
    };
    assert!(!plays("", no_apps).await, "a session that reaches no app");
}
