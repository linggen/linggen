use super::*;
use crate::engine::agent::{AgentEvent, AgentManager};
use serde_json::json;

fn written() -> Value {
    json!({
        "title": "Dec 2026, up to Dec 11", "view": "2026-12", "app": "not-mine",
        "groups": [{
            "figures": [{"label": "Spent", "amount": "$982"}, {"label": "Left so far", "amount": "-$12", "short": true}],
            "bars": [{"label": "dining", "amount": "$500", "share": 0.51}],
            "note": "$40 more than usual by day 11",
        }],
    })
}

fn tool(kind: Option<&str>) -> SkillToolDef {
    let mut def = json!({ "name": "Month", "description": "d", "cmd": "echo", "tier": "read" });
    if let Some(kind) = kind {
        def["card"] = kind.into();
    }
    let mut def: SkillToolDef = serde_json::from_value(def).unwrap();
    def.skill_name = Some("ledger".into());
    def
}

fn printed(answer: Value) -> ToolResult {
    ToolResult::CommandOutput {
        exit_code: Some(0),
        stdout: format!("{answer}\n"),
        stderr: String::new(),
    }
}

fn stdout(result: &ToolResult) -> Value {
    let ToolResult::CommandOutput { stdout, .. } = result else {
        panic!("{result:?}")
    };
    serde_json::from_str(stdout).unwrap()
}

fn read(change: impl Fn(&mut Value)) -> Option<ToolCard> {
    let mut card = written();
    change(&mut card);
    ToolCard::read(CardKind::Figures, "ledger", card)
}

#[test]
fn the_card_leaves_the_answer_and_opens_only_its_own_app() {
    let mut result = printed(json!({ "spend": 982.25, "card": written(), "left": -12 }));
    let card = tool(Some("figures"))
        .take_card("ledger", &mut result)
        .expect("a card");
    assert_eq!(
        (card.app.as_str(), card.view.as_deref()),
        ("ledger", Some("2026-12"))
    );
    assert_eq!(stdout(&result), json!({ "spend": 982.25, "left": -12 }));
}

#[test]
fn a_tool_that_declares_none_or_an_unknown_kind_brings_none() {
    let answer = json!({ "card": written() });
    let mut result = printed(answer.clone());
    assert_eq!(tool(None).take_card("ledger", &mut result), None);
    assert_eq!(stdout(&result), answer, "its answer is its own");
    assert_eq!(
        tool(Some("hologram")).take_card("ledger", &mut result),
        None,
        "it loads, and brings no card"
    );
    assert_eq!(stdout(&result), json!({}));
}

#[test]
fn a_wrong_shape_or_size_is_no_card_and_still_not_sent_on() {
    for wrong in [
        json!("<b>hi</b>"),
        json!(null),
        json!({ "title": "x" }),
        json!({ "title": "x", "groups": [] }),
    ] {
        let mut result = printed(json!({ "spend": 1, "card": wrong }));
        assert_eq!(
            tool(Some("figures")).take_card("ledger", &mut result),
            None,
            "{wrong}"
        );
        assert_eq!(stdout(&result), json!({ "spend": 1 }));
    }
    let group = |c: &Value| c["groups"][0].clone();
    assert!(read(|c| c["groups"] = json!(vec![group(c); MAX_GROUPS])).is_some());
    assert!(read(|c| c["groups"] = json!(vec![group(c); MAX_GROUPS + 1])).is_none());
    assert!(read(|c| c["groups"][0]["figures"] = json!([])).is_none());
    assert!(read(
        |c| c["groups"][0]["bars"] = json!(vec![group(c)["bars"][0].clone(); MAX_BARS + 1])
    )
    .is_none());
    assert!(
        read(|c| c["groups"][0]["figures"][0]["amount"] = "9".repeat(MAX_AMOUNT + 1).into())
            .is_none(),
        "an amount is never cut"
    );
    assert!(read(|c| c["groups"][0]["note"] = "9".repeat(MAX_NOTE + 1).into()).is_none());
    assert!(read(|c| c["title"] = " ".into()).is_none());
}

#[test]
fn a_long_name_is_cut_and_a_share_stays_within_the_whole() {
    let card = read(|c| {
        c["groups"][0]["bars"][0] =
            json!({ "label": "买".repeat(200), "amount": "$1", "share": 7 });
        c["view"] = "9".repeat(MAX_VIEW + 1).into();
    })
    .unwrap();
    let CardBody::Figures { groups } = &card.body;
    assert_eq!(
        (
            groups[0].bars[0].label.chars().count(),
            groups[0].bars[0].share
        ),
        (MAX_NAME, 1.0)
    );
    assert_eq!(card.view, None);
}

/// An engine whose session holds the declared tool.
fn engine() -> (
    AgentEngine,
    std::sync::Arc<AgentManager>,
    tokio::sync::mpsc::UnboundedReceiver<(AgentEvent, Option<String>)>,
) {
    let config = crate::config::Config::default();
    let cfg = crate::engine::EngineConfig::from_app_config(
        &config,
        std::env::temp_dir(),
        crate::engine::InterfaceMode::Web,
    );
    let models = std::sync::Arc::new(crate::provider::models::ModelManager::new_with_credentials(
        vec![],
        &Default::default(),
    ));
    let mut engine =
        AgentEngine::new(cfg, models, "m".into(), crate::engine::AgentRole::Lead).unwrap();
    engine.agent_id = Some("ling".into());
    engine
        .tools
        .skill_tools
        .insert("Month".into(), tool(Some("figures")));
    let empty = || std::sync::Arc::new(crate::engine::test_registries::Empty);
    let (manager, events) = AgentManager::new(
        config,
        None,
        empty(),
        empty(),
        empty(),
        crate::engine::InterfaceMode::Web,
    );
    engine.set_manager_context(manager.clone());
    (engine, manager, events)
}

#[tokio::test]
async fn it_stands_only_for_a_persons_own_question() {
    let (mut engine, _manager, _events) = engine();
    for (person, delegated, depth, stands) in [
        (true, false, 0, true),
        (false, false, 0, false),
        (true, true, 0, false),
        (true, false, 1, false),
    ] {
        engine.cards_shown.clear();
        let tools = &mut engine.tools.builtins;
        (tools.person_spoke, tools.delegated_session) = (person, delegated);
        tools.set_delegation_depth(depth);
        let mut result = printed(json!({ "spend": 1, "card": written() }));
        let card = engine.card_beside("Month", &json!({}), &mut result).await;
        assert_eq!(card.is_some(), stands, "{person} {delegated} {depth}");
        let answer = stdout(&result);
        assert!(answer.get(FIELD).is_none(), "the model is never sent it");
        assert_eq!(
            answer.get(TOLD_FIELD).is_some(),
            stands,
            "she is told only of one that stands"
        );
    }
}

#[tokio::test]
async fn the_same_card_stands_once_in_a_turn_and_a_turn_brings_few() {
    let (mut engine, _manager, _events) = engine();
    engine.tools.builtins.person_spoke = true;
    let mut stood = Vec::new();
    for title in ["Dec", "Dec", "Nov", "Oct"] {
        let mut card = written();
        card["title"] = title.into();
        let mut result = printed(json!({ "card": card }));
        let card = engine.card_beside("Month", &json!({}), &mut result).await;
        stood.push((card.is_some(), stdout(&result).get(TOLD_FIELD).is_some()));
    }
    assert_eq!(
        stood,
        [(true, true), (false, true), (true, true), (false, false)]
    );
    engine.begin_turn(Default::default());
    assert!(engine.cards_shown.is_empty(), "the next turn starts anew");
}

/// The live block, the saved row and the model's own copy of one call.
#[tokio::test]
async fn it_goes_to_the_page_and_the_row_and_never_to_the_model() {
    let (mut engine, manager, mut events) = engine();
    engine.tools.builtins.person_spoke = true;
    let sid = format!("sess-1-card-{}", uuid::Uuid::new_v4().simple());
    let exec = crate::engine::types::ReadyExec {
        canonical_tool: "Month".into(),
        sig: "Month{}".into(),
        original_args: json!({}),
        approved_reads: Vec::new(),
        tool_done_status: "Done".into(),
        tool_failed_status: "Failed".into(),
        block_id: "b1".into(),
        tool_call_id: Some("c1".into()),
    };
    let result = Ok(printed(json!({ "spend": 982, "card": written() })));
    let (mut messages, mut cache, mut read, mut streak) = Default::default();
    engine
        .post_execute_tool(
            exec,
            result,
            &mut messages,
            &mut cache,
            &mut read,
            &mut streak,
            Some(&sid),
        )
        .await;

    let live = std::iter::from_fn(|| events.try_recv().ok())
        .find_map(|(event, _)| match event {
            AgentEvent::ContentBlockUpdate { extra, .. } => extra,
            _ => None,
        })
        .expect("on the live block");
    let rows = manager.global_sessions.get_chat_history(&sid).unwrap();
    let row = rows
        .iter()
        .find(|r| r.content.starts_with("Tool Month:"))
        .expect("saved");
    let kept = row.card.as_ref().expect("on the saved row");
    assert_eq!(live["card"], json!(kept));
    assert_eq!(live["card"]["body"]["kind"], "figures");
    for (whose, text) in [
        ("the model's", &messages.last().unwrap().content),
        ("the saved row's", &row.content),
    ] {
        assert!(
            text.contains("982") && text.contains(TOLD_FIELD),
            "{whose}: {text}"
        );
        assert!(!text.contains("groups"), "{whose}: {text}");
    }
}

/// The lock: one gate takes a card out of an answer, one place says it
/// stands. A new caller fails here until it is looked at and listed.
#[test]
fn one_place_decides_that_a_tool_brings_a_card() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = Vec::new();
    let mut folders = vec![root.join("src"), root.join("crates/linggen-engine/src")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "rs")
                && !path.ends_with("tool_card_tests.rs")
            {
                let text = std::fs::read_to_string(&path).unwrap();
                let file = path.file_name().unwrap().to_string_lossy().to_string();
                for call in [".take_card(", ".card_beside(", ".cards_shown.push("] {
                    found.extend(text.matches(call).map(|_| format!("{file} {call}")));
                }
            }
        }
    }
    found.sort();
    assert_eq!(
        found,
        [
            "app_tool.rs .take_card(",
            "outside.rs .take_card(",
            "tool_card.rs .cards_shown.push(",
            "tool_card.rs .take_card(",
            "tool_exec.rs .card_beside(",
        ]
    );
    // It knows a card by its kind, never by whose it is.
    let decider = include_str!("tool_card.rs");
    for app in [
        "cfo",
        "lingjing",
        "lingyu",
        "dj",
        "shifu",
        "pulse",
        "ThisMonth",
    ] {
        let named = decider
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w.eq_ignore_ascii_case(app));
        assert!(!named, "{app} is named");
    }
}
