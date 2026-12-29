//! A held turn (one the engine started for her) on a model without native
//! tool calls: its plain-text reply — however short, an envelope is one line —
//! is the turn's answer for its caller, and nothing of it is shown live.
//! A held turn whose model answers nothing at all ends clean, with no reply:
//! a look beside a live talk reads that as SILENT, not a failure
//! (`server/live_talk/watch.rs`, `watch_cases.json`).
use crate::engine::{AgentEngine, AgentRole, EngineConfig, InterfaceMode};
use crate::provider::models::ModelManager;
use axum::{extract::State, routing::post, Json, Router};
use std::sync::Arc;
use std::time::Duration;

/// What the test model streams: these words, then its stop.
async fn chat(State(words): State<&'static str>, Json(_body): Json<serde_json::Value>) -> String {
    let chunks = [
        serde_json::json!({"choices":[{"index":0,"delta":{"content":words}}]}),
        serde_json::json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}),
    ];
    let mut body: String = chunks.iter().map(|c| format!("data: {c}\n\n")).collect();
    body.push_str("data: [DONE]\n\n");
    body
}

async fn engine_without_native_tools(words: &'static str) -> (AgentEngine, tempfile::TempDir) {
    let app = Router::new().route("/chat/completions", post(chat)).with_state(words);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let root = tempfile::tempdir().unwrap();
    let cfg = EngineConfig::from_app_config(
        &crate::config::Config::default(),
        root.path().into(),
        InterfaceMode::Web,
    );
    let id = format!("held-test-{}", url.rsplit(':').next().unwrap());
    let model = crate::config::ModelConfig {
        id: id.clone(),
        provider: "openai".into(),
        url,
        model: "writer".into(),
        api_key: Some("k".into()),
        keep_alive: None,
        context_window: Some(32_000),
        max_output_tokens: None,
        tags: vec![],
        supports_tools: Some(false),
        auth_mode: None,
        reasoning_effort: None,
        provided_by: None,
        is_builtin: false,
    };
    let models = Arc::new(ModelManager::new_with_credentials(
        vec![model],
        &crate::credentials::Credentials::default(),
    ));
    let mut engine = AgentEngine::new(cfg, models, id, AgentRole::Lead).unwrap();
    engine.allow_model_fallback = false;
    engine.set_task("tell her the build is done".to_string());
    engine.reply_held = true;
    (engine, root)
}

/// The held turn, run to its end (the one call of the loop here).
async fn run_held(engine: &mut AgentEngine) -> anyhow::Result<()> {
    tokio::time::timeout(Duration::from_secs(20), engine.run_agent_loop(None))
        .await
        .expect("the turn ended")
        .map(|_| ())
}

#[tokio::test]
async fn a_short_envelope_from_a_model_without_native_tools_is_the_held_turns_reply() {
    let (mut engine, _root) = engine_without_native_tools("<say>The build is done.</say>").await;
    run_held(&mut engine).await.unwrap();
    assert_eq!(
        engine.last_assistant_text.as_deref(),
        Some("<say>The build is done.</say>"),
        "the caller reads the envelope, not a nudge loop"
    );
}

/// A model that answers nothing, again and again: the held turn ends
/// without an error (its run completes) and leaves no reply, so a look
/// reads it as SILENT (`live_talk/watch.rs`, `watch_cases.json`).
#[tokio::test]
async fn a_held_turn_answered_by_nothing_ends_clean_with_no_reply() {
    let (mut engine, _root) = engine_without_native_tools("").await;
    run_held(&mut engine)
        .await
        .expect("an empty answer is no failure of the turn");
    assert_eq!(engine.last_assistant_text, None, "nothing was said");
}

/// The second ask is put once: whatever comes back ends the run, and the
/// words of it are the reply its caller reads.
#[tokio::test]
async fn a_second_ask_is_put_once_and_its_words_are_the_reply() {
    let (mut engine, _root) = engine_without_native_tools("The build is done.").await;
    static ASKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let run = crate::engine::turn_place::RunSetup::task("tell her the build is done");
    engine.begin_run(run.reply_held(true).second_ask(Some(|_| {
        ASKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some("Was that your line?")
    })));
    run_held(&mut engine).await.unwrap();
    assert_eq!(ASKED.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert_eq!(engine.last_assistant_text.as_deref(), Some("The build is done."));
    let replies = engine.chat_history.iter().filter(|m| m.role == "assistant").count();
    assert_eq!(replies, 1, "the second reply is taken as words, by no other path");
}
