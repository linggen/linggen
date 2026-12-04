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
    answers: Vec<(String, CallEnd, String)>,
}

impl Script {
    fn of(calls: &[(&str, Value)]) -> Self {
        let calls = calls.iter().enumerate().map(|(i, (tool, args))| LiveCall {
            id: format!("c{i}"),
            tool: tool.to_string(),
            args: args.clone(),
            person_spoke: false,
        });
        Self { calls: calls.collect(), ..Default::default() }
    }

    fn ends(&self) -> Vec<CallEnd> {
        self.answers.iter().map(|(_, end, _)| *end).collect()
    }
}

impl LiveTalk for Script {
    fn opened(&mut self, opening: LiveOpening) {
        self.opening = Some(opening);
    }
    async fn next_call(&mut self) -> Option<LiveCall> {
        self.calls.pop_front()
    }
    fn answered(&mut self, id: &str, end: CallEnd, text: String) {
        self.answers.push((id.to_string(), end, text));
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

#[tokio::test]
async fn a_talk_is_opened_once_and_its_calls_run_one_by_one() {
    let root = tempfile::tempdir_in(dirs::home_dir().unwrap()).unwrap();
    std::fs::write(root.path().join("a.txt"), "the word is fig").unwrap();
    let mut engine = engine_at(root.path());
    let read = json!({"path": "a.txt"});
    // The same read twice, and once as the JSON text a service sends.
    let mut talk = Script::of(&[("Read", read.clone()), ("Read", read.clone()), ("Read", json!(read.to_string()))]);
    engine.run_live_loop(None, &mut talk).await.unwrap();

    let opening = talk.opening.as_ref().expect("opened");
    assert!(opening.instruction.contains("How you speak here"), "{}", opening.instruction);
    assert!(opening.tools.iter().all(|t| t["name"].is_string() && t.get("function").is_none()), "{:?}", opening.tools);
    assert_eq!(talk.ends(), [CallEnd::Done; 3], "{:?}", talk.answers);
    for (id, _, text) in &talk.answers {
        assert!(text.contains("the word is fig"), "{id}: {text}");
    }
}

#[tokio::test]
async fn a_call_tells_a_refusal_and_a_failure_from_what_was_done() {
    let root = tempfile::tempdir_in(dirs::home_dir().unwrap()).unwrap();
    let mut engine = engine_at(root.path());
    let mut talk = Script::of(&[
        ("Read", json!({})),
        // No one is there to answer the gate's question.
        ("Write", json!({"path": "b.txt", "content": "x"})),
        ("Glob", json!({"pattern": "*"})),
    ]);
    engine.run_live_loop(None, &mut talk).await.unwrap();
    assert_eq!(talk.ends(), [CallEnd::Failed, CallEnd::Refused, CallEnd::Done], "{:?}", talk.answers);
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
        ("Glob", json!({"pattern": "*"})),
    ]);
    engine.run_live_loop(None, &mut talk).await.unwrap();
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
    let call = |person_spoke| LiveCall { id: "c".into(), tool: "Glob".into(), args: json!({"pattern": "*"}), person_spoke };
    engine.run_live_call(call(false), &mut state, None).await.unwrap();
    assert_eq!(format!("{:?}", engine.declined_scopes), format!("{before:?}"));
    engine.run_live_call(call(true), &mut state, None).await.unwrap();
    assert_ne!(format!("{:?}", engine.declined_scopes), format!("{before:?}"));
}
