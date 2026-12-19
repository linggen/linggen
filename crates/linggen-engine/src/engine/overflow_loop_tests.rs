//! A run's compaction beyond its trigger (`doc/session.md` § Compaction): a
//! request the provider refuses as too long is compacted and sent once
//! more; a turn whose context refills right after each compaction stops.
use crate::engine::compaction::{MAX_REFILLS_IN_A_ROW, REFILLING_WORDS};
use crate::engine::{AgentEngine, AgentRole, EngineConfig, InterfaceMode};
use crate::message::ChatMessage;
use crate::provider::error::{kind_of, ProviderErrorKind};
use crate::provider::models::ModelManager;
use axum::response::{IntoResponse, Response};
use axum::{extract::State, http::StatusCode, routing::post, Json, Router};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SUMMARY: &str = "SUMMARY: Alex asked about the early pages.";
const EARLY: &str = "the early page";

/// A fake model: summary requests answer [`SUMMARY`]; a turn's requests are
/// refused as too long `refusals` times, then answered.
#[derive(Clone, Default)]
struct Fake {
    turn: Arc<Mutex<Vec<serde_json::Value>>>,
    summaries: Arc<Mutex<usize>>,
    /// Each summary request's messages, as sent.
    summary_asks: Arc<Mutex<Vec<String>>>,
    refusals: usize,
}

fn sse(text: &str) -> String {
    let chunks = [
        serde_json::json!({"choices":[{"index":0,"delta":{"content":text}}]}),
        serde_json::json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}),
    ];
    let mut body: String = chunks.iter().map(|c| format!("data: {c}\n\n")).collect();
    body.push_str("data: [DONE]\n\n");
    body
}

async fn chat(State(fake): State<Fake>, Json(body): Json<serde_json::Value>) -> Response {
    if body.to_string().contains("context compaction assistant") {
        *fake.summaries.lock().unwrap() += 1;
        fake.summary_asks.lock().unwrap().push(sent_text(&body));
        return sse(SUMMARY).into_response();
    }
    let n = {
        let mut turn = fake.turn.lock().unwrap();
        turn.push(body);
        turn.len()
    };
    if n <= fake.refusals {
        let refusal = r#"{"error":{"message":"This model's maximum context length is 32000 tokens. However, your messages resulted in 41000 tokens.","type":"invalid_request_error","code":"context_length_exceeded"}}"#;
        return (StatusCode::BAD_REQUEST, refusal).into_response();
    }
    sse("Done.").into_response()
}

/// A thread whose estimate is under the trigger (about 6K of 25.6K tokens)
/// but which the provider counts as too long — as Chinese text is.
fn long_thread() -> Vec<ChatMessage> {
    let page = |i: usize| format!("{EARLY} {i} {}", "x".repeat(4000));
    (0..6)
        .map(|i| ChatMessage::new(if i % 2 == 0 { "user" } else { "assistant" }, page(i)))
        .collect()
}

fn sent_text(request: &serde_json::Value) -> String {
    request["messages"].to_string()
}

/// The provider refuses the request as too long although the estimate is
/// under the trigger: the run compacts — older messages become one summary —
/// and sends the smaller request once more, which is answered.
#[tokio::test]
async fn a_too_long_refusal_compacts_and_sends_once_more() {
    let fake = Fake {
        refusals: 1,
        ..Default::default()
    };
    let (mut engine, _root) = engine_on(fake.clone()).await;
    engine.chat_history = long_thread();

    run(&mut engine)
        .await
        .expect("the turn is answered after compacting");

    let turn = fake.turn.lock().unwrap().clone();
    assert_eq!(turn.len(), 2, "refused once, then sent again");
    assert_eq!(*fake.summaries.lock().unwrap(), 1, "one summary");
    let (first, again) = (sent_text(&turn[0]), sent_text(&turn[1]));
    assert!(
        first.contains(&format!("{EARLY} 0")),
        "the first request held the whole thread"
    );
    assert!(
        again.contains(SUMMARY),
        "the second carries the summary: {again}"
    );
    assert!(
        !again.contains(&format!("{EARLY} 0")),
        "and no longer the oldest message"
    );
    assert!(again.len() < first.len(), "the request got smaller");
    assert_eq!(engine.last_assistant_text.as_deref(), Some("Done."));
}

/// A run's summary is asked with the one prompt, the standing
/// `agent.compact_instructions` and the session's focus beside it, its own
/// replies under its member's name.
#[tokio::test]
async fn a_runs_summary_takes_the_one_prompt_and_the_standing_instruction() {
    let fake = Fake {
        refusals: 1,
        ..Default::default()
    };
    let (mut engine, _root) = engine_on(fake.clone()).await;
    engine.cfg.compact_instructions = Some("Keep every page number.".into());
    engine.set_compaction(None, Some("the early pages".into()));
    engine.chat_history = long_thread();

    run(&mut engine).await.expect("answered after compacting");

    let asks = fake.summary_asks.lock().unwrap().clone();
    assert_eq!(asks.len(), 1);
    for kept in [
        "Standing instructions for every summary: Keep every page number.",
        "focus especially on: the early pages",
        "ENTRIES TO SUMMARIZE",
        "keep exact file paths",
    ] {
        assert!(
            asks[0].contains(kept),
            "the run's summary lost {kept:?}: {}",
            asks[0]
        );
    }
    assert!(
        !asks[0].contains("[assistant]"),
        "a reply is under its member's name"
    );
}

/// Refused again after compacting: the turn ends on the refusal, typed, after
/// one try more — not at the step limit.
#[tokio::test]
async fn a_second_too_long_refusal_ends_the_turn() {
    let fake = Fake {
        refusals: usize::MAX,
        ..Default::default()
    };
    let (mut engine, _root) = engine_on(fake.clone()).await;
    engine.chat_history = long_thread();

    let err = run(&mut engine).await.expect_err("still too long");

    assert_eq!(
        fake.turn.lock().unwrap().len(),
        2,
        "one compaction, one try more"
    );
    assert_eq!(*fake.summaries.lock().unwrap(), 1);
    assert_eq!(kind_of(&err), ProviderErrorKind::ContextTooLong, "{err:#}");
}

/// Nothing to compact (a short thread): the refusal stands at once.
#[tokio::test]
async fn a_refusal_with_nothing_to_compact_stands() {
    let fake = Fake {
        refusals: usize::MAX,
        ..Default::default()
    };
    let (mut engine, _root) = engine_on(fake.clone()).await;

    let err = run(&mut engine).await.expect_err("too long");

    assert_eq!(
        fake.turn.lock().unwrap().len(),
        1,
        "not sent again unchanged"
    );
    assert_eq!(*fake.summaries.lock().unwrap(), 0);
    assert_eq!(kind_of(&err), ProviderErrorKind::ContextTooLong);
}

/// A context that is over the trigger again right after each compaction:
/// after three compactions in a row the next one is refused, and the turn
/// ends saying why; it does not pay for a summary every step.
#[tokio::test]
async fn a_context_that_refills_at_once_stops_after_three_compactions() {
    let fake = Fake::default();
    let (mut engine, _root) = engine_on(fake.clone()).await;
    engine.refresh_context_window().await;
    let mut messages = vec![ChatMessage::new("system", "You are Ling.")];
    for step in 0..MAX_REFILLS_IN_A_ROW {
        messages.extend(over_the_trigger());
        let made = engine
            .maybe_compact_model_messages(&mut messages, "loop_iter")
            .await
            .expect("compacts");
        assert_eq!(made, 1, "step {step} compacted");
        engine.refills.answered();
    }
    messages.extend(over_the_trigger());
    let err = engine
        .maybe_compact_model_messages(&mut messages, "loop_iter")
        .await
        .expect_err("a fourth compaction at once is refused");

    assert!(format!("{err:#}").contains(REFILLING_WORDS), "{err:#}");
    assert_eq!(kind_of(&err), ProviderErrorKind::ContextTooLong);
    assert_eq!(
        *fake.summaries.lock().unwrap(),
        MAX_REFILLS_IN_A_ROW,
        "no fourth summary"
    );
    assert!(
        engine.refills.may_compact(),
        "the watch starts again for the engine's next run"
    );
}

/// Enough exchanges to pass a 32K window's trigger (25.6K tokens).
fn over_the_trigger() -> Vec<ChatMessage> {
    (0..8)
        .map(|i| {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            ChatMessage::new(role, "y".repeat(16_000))
        })
        .collect()
}

/// The engine's turn, which must end within 20 s.
async fn run(engine: &mut AgentEngine) -> anyhow::Result<crate::engine::AgentOutcome> {
    tokio::time::timeout(Duration::from_secs(20), engine.run_agent_loop(None))
        .await
        .expect("the turn ended")
}

/// An engine on a 32K-window model served by `fake`.
async fn engine_on(fake: Fake) -> (AgentEngine, tempfile::TempDir) {
    let app = Router::new()
        .route("/chat/completions", post(chat))
        .with_state(fake);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let root = tempfile::tempdir().unwrap();
    let cfg = EngineConfig::from_app_config(
        &crate::config::Config::default(),
        root.path().into(),
        InterfaceMode::Web,
    );
    let id = format!("overflow-test-{}", url.rsplit(':').next().unwrap());
    let model = crate::config::ModelConfig {
        id: id.clone(),
        provider: "openai".into(),
        url,
        model: "reader".into(),
        api_key: Some("k".into()),
        keep_alive: None,
        context_window: Some(32_000),
        tags: vec![],
        supports_tools: Some(true),
        auth_mode: None,
        reasoning_effort: None,
        max_output_tokens: None,
        provided_by: None,
        is_builtin: false,
    };
    let models = Arc::new(ModelManager::new_with_credentials(
        vec![model],
        &crate::credentials::Credentials::default(),
    ));
    let mut engine = AgentEngine::new(cfg, models, id, AgentRole::Lead).unwrap();
    engine.allow_model_fallback = false;
    engine.set_task("go on reading".to_string());
    (engine, root)
}
