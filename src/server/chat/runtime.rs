use crate::engine::agent::AgentEvent;
use crate::engine::own_talk::TasksSaid;
use crate::server::chat::helpers::persist_and_emit_message;
use crate::server::{AgentStatusKind, ServerEvent, ServerState};
use std::path::PathBuf;
use std::sync::Arc;

use super::ChatRunCtx;

pub(super) async fn run_loop_with_tracking(
    manager: &Arc<crate::engine::agent::AgentManager>,
    root: &PathBuf,
    engine: &mut crate::engine::AgentEngine,
    agent_id: &str,
    session_id: Option<&str>,
    detail: &str,
    events_tx: &crate::engine::event_bus::EventBus,
) -> Result<crate::engine::AgentOutcome, anyhow::Error> {
    let run_id = manager
        .begin_agent_run(root, session_id, agent_id, None, Some(detail.to_string()))
        .await
        .ok();
    let _life = run_id.as_deref().map(|run| manager.run_life(run));
    // A turn the person listens to: its run is marked before its first
    // word, so the page that reads it aloud knows it (`mode::answers_aloud`).
    if let Some(run) = run_id.as_deref().filter(|_| engine.is_listened_to()) {
        manager.mark_run_aloud(run);
    }
    // A held run (a turn the engine started) is known by its id before any
    // of its events goes out: no page draws it (`resident::shows_on_page`).
    if let Some(run) = run_id.as_deref().filter(|_| engine.reply_is_held()) {
        crate::server::resident::hold_run(run);
        // A look beside a live talk keeps its own run from here on.
        crate::server::live_talk::watch::a_held_run_began(manager, session_id, agent_id, run);
    }

    engine.run_as(run_id.clone());
    let result = super::cloud_gate::run_gated(engine, session_id, events_tx).await;
    engine.set_run_id(None);
    // Taken on every path: only a finished, uncancelled turn forks it.
    let last_call = engine.take_last_call();

    if let Some(run_id) = run_id {
        match &result {
            Ok(_) => {
                // A cancel can surface as a normal outcome (checkpoint exits).
                // finish_agent_run coerces the stored status; mirror it here so
                // a stopped run isn't heralded as a completion.
                let was_cancelled = manager.is_run_cancelled(&run_id).await;
                if let Some(day) = engine.take_near_said().filter(|_| !was_cancelled) {
                    keep_near_told(day).await;
                }
                let _ = manager
                    .finish_agent_run(
                        &run_id,
                        crate::engine::agent::AgentRunStatus::Completed,
                        None,
                    )
                    .await;
                if !was_cancelled {
                    crate::telemetry::global().bump("chat.turn_ok");
                    // The input's grey hint, forked off this turn's last call.
                    engine.spawn_next_suggestion(last_call, &run_id);
                    // Let Yinyue's watch decide whether to herald it (she
                    // presence-gates: fires on every reply, only worth a word
                    // when away).
                    let _ = events_tx.send(ServerEvent::Notification(
                        crate::engine::events::NotificationPayload::RunCompleted {
                            agent_id: agent_id.to_string(),
                            session_id: session_id.map(|s| s.to_string()),
                            run_id: Some(run_id.clone()),
                        },
                    ));
                }
            }
            Err(err) => {
                let msg = err.to_string();
                let status = if msg.to_lowercase().contains("cancel") {
                    crate::engine::agent::AgentRunStatus::Cancelled
                } else {
                    tracing::error!("Agent loop failed: {}", msg);
                    crate::engine::agent::AgentRunStatus::Failed
                };
                let _ = manager
                    .finish_agent_run(&run_id, status, Some(msg.clone()))
                    .await;
                // The chat's line for the failure (`format_turn_error`, the
                // inline sign-in for AUTH_REQUIRED) is the caller's: it saves
                // it and sends it once. Sending it here too drew it twice
                // live — this copy was never saved, so a reload showed one.
                // Reset agent status so the UI's "Model Loading…" spinner stops.
                let _ = events_tx.send(ServerEvent::AgentStatus {
                    agent_id: agent_id.to_string(),
                    status: "idle".to_string(),
                    detail: None,
                    status_id: None,
                    lifecycle: Some("done".to_string()),
                    parent_agent_id: None,
                    session_id: session_id.map(|s| s.to_string()),
                    run_id: Some(run_id.clone()),
                    parent_run_id: None,
                });
                // Let Yinyue surface it in her own voice (her watch loop reacts).
                // Only genuine failures — a user cancel isn't something to apologize for.
                if matches!(status, crate::engine::agent::AgentRunStatus::Failed) {
                    crate::server::chat::helpers::announce_allowance_spent(
                        events_tx, agent_id, session_id, &msg,
                    );
                    crate::telemetry::global().error(
                        "model",
                        crate::server::chat::helpers::model_error_code(&msg),
                    );
                    let _ = events_tx.send(ServerEvent::Notification(
                        crate::engine::events::NotificationPayload::RunFailed {
                            agent_id: agent_id.to_string(),
                            session_id: session_id.map(|s| s.to_string()),
                            run_id: Some(run_id.clone()),
                            auth_required: crate::provider::error::asks_to_sign_in(&msg),
                        },
                    ));
                }
            }
        }
    }

    result
}

/// Give the engine this turn's inbox: each step takes in what the person
/// sent meanwhile (`fold.rs`).
pub(super) fn wire_inbox(ctx: &ChatRunCtx, engine: &mut crate::engine::AgentEngine) {
    // A turn whose reply is held (one of hers the engine started, a look
    // beside a talk) takes in nothing, steered or not: a person's message
    // waits and runs as its own turn, answered and shown as ever
    // (`TurnStart::holds_its_reply`).
    if ctx.start.holds_its_reply() {
        return;
    }
    let key = crate::server::chat::helpers::fold_key(ctx.session_id.as_deref(), &ctx.agent_id);
    let fold = ctx.state.fold.clone();
    engine.tools.builtins.set_steer(Some(fold.open_turn(&key)));
    engine.take_messages_from(Some(std::sync::Arc::new(move || {
        let (fold, key) = (fold.clone(), key.clone());
        Box::pin(async move { fold.take(&key).await })
    })));
}

/// The turn is over: nothing more joins or steers it.
pub(super) fn unwire_inbox(ctx: &ChatRunCtx, engine: &mut crate::engine::AgentEngine) {
    let key = crate::server::chat::helpers::fold_key(ctx.session_id.as_deref(), &ctx.agent_id);
    ctx.state.fold.close_turn(&key);
    engine.tools.builtins.set_steer(None);
    engine.take_messages_from(None);
}

/// Wire server-backed bridges into the engine: the AskUser bridge (emit
/// events, block on user response) and the browser bridge (the browser tools
/// broker control ops to the linggen-browser extension).
pub(in crate::server) fn wire_engine_bridges(
    state: &Arc<ServerState>,
    engine: &mut crate::engine::AgentEngine,
    session_id: Option<String>,
) {
    let bridge = Arc::new(crate::engine::tools::AskUserBridge {
        events_tx: state.events_tx.clone(),
        pending: state.pending_ask_user.clone(),
        session_id,
    });
    engine.tools.set_ask_user_bridge(bridge);
    engine.tools.set_browser_bridge(state.bridge.clone());
}

/// Persist and emit the assistant's streamed text content so the UI can
/// finalize liveText → a permanent message bubble. Used for plan outcomes
/// where the engine doesn't persist the text itself.
pub(super) async fn persist_and_emit_last_assistant_text(
    ctx: &ChatRunCtx,
    engine: &crate::engine::AgentEngine,
) {
    if let Some(text) = &engine.last_assistant_text {
        if !text.is_empty() {
            persist_and_emit_message(
                &ctx.manager,
                &ctx.events_tx,
                &ctx.root,
                &ctx.agent_id,
                &ctx.agent_id,
                "user",
                text,
                ctx.session_id.as_deref(),
                false,
                engine.last_run_id.as_deref(),
            )
            .await;
        }
    }
}

/// A turn's recall as memory renders it (`ling_mem::reminders`, the
/// `memory_upkeep op=recall` call): the block the model is shown — the rows'
/// lines, the reconcile note, the task lines — and how many rows
/// it holds (the chat's recall chip is written only for rows).
#[derive(Debug)]
struct Recalled {
    block: String,
    rows: usize,
    /// The block tells of a task whose day is near.
    near: bool,
}

/// Say once, at WARN, that recall is running without memory — then drop to
/// DEBUG for the rest of the process.
///
/// Silence would be wrong: the turn still succeeds, so nothing else tells the
/// user their agent has stopped remembering. Repeating it every turn would be
/// worse, because a memory server that is down stays down and the line would
/// bury the log.
fn warn_recall_unreachable(why: &str) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static SAID: AtomicBool = AtomicBool::new(false);
    if SAID.swap(true, Ordering::Relaxed) {
        tracing::debug!("auto-recall: still unreachable — {why}");
    } else {
        tracing::warn!(
            "auto-recall: memory server unreachable, injecting nothing — {why}. \
             Turns continue without recall until it is back."
        );
    }
}

/// The one place a turn's recall scope is chosen. An app's session: its own
/// dir. The day's session (Ling and Yinyue, the person's own talk): `$HOME`,
/// so every scope is recalled and ranked by relevance — not the project
/// rule, which would show it the person's rows and little else. Any other
/// session: its project root, else its cwd.
fn recall_scope_root(
    app_dir: Option<&std::path::Path>,
    session_id: Option<&str>,
    cwd: Option<&str>,
) -> Option<String> {
    if let Some(dir) = app_dir {
        return Some(dir.to_string_lossy().to_string());
    }
    if session_id.is_some_and(crate::state_fs::day_session::is_day_session) {
        return dirs::home_dir().map(|h| h.to_string_lossy().to_string());
    }
    let cwd = cwd?;
    let p = std::path::PathBuf::from(cwd);
    Some(
        crate::engine::tools::memory_root(&p)
            .map(|r| r.to_string_lossy().to_string())
            .unwrap_or_else(|| cwd.to_string()),
    )
}

/// A turn's recall: memory searches and renders (`memory_upkeep op=recall`,
/// the same call the plugin's recall.sh makes), so every host shows the
/// model the same words. `tasks`: which of the person's tasks it may name.
///
/// Bails silently on any path that could block the user: no memory
/// reachable within the budget, dispatch errors, malformed responses.
async fn auto_recall_memory(
    state: &Arc<ServerState>,
    prompt: &str,
    session_id: Option<&str>,
    min_score: Option<f32>,
    top_k: usize,
    app_dir: Option<std::path::PathBuf>,
    tasks: TasksSaid,
) -> Option<Recalled> {
    use std::time::Duration;
    const RECALL_BUDGET: Duration = Duration::from_secs(3);

    let app = app_dir.is_some();
    if app && top_k == 0 {
        return None;
    }
    // Recall Count 0 searches nothing; the task lines are still said. Memory
    // cuts a prompt too short to search ("ok") the same way.
    let query = if top_k == 0 { NO_SEARCH } else { prompt.trim() };

    // Memory is a configured MCP server now; no `active_provider("memory")`
    // gate. If it isn't reachable, the call errors and recall bails below —
    // fail-soft is a hard requirement here, since the engine runs with
    // `--idle-shutdown-secs`, so an absent daemon is an ordinary condition
    // and not an exception.

    // The session's recall scope, sent to the daemon as `scope_root` so it
    // shapes the RANKING (rows from elsewhere can't crowd the wanted ones out
    // of the top N; a filter applied to the returned list can only shrink an
    // already-wrong N). The daemon reads the path (`scope-index-spec.md`
    // § Recall weights): a skill's dir sees only its own rows; any other root
    // — a project, `$HOME`, `~/.linggen`, a temp dir — sees every non-app row,
    // each row's score (cosine + keyword boost) multiplied by how far its
    // scope sits from the root: same dir 1.1, one level below 1.0, parent
    // 0.9, two steps (sibling, grandparent, grandchild) 0.85, further 0.8,
    // no scope (about the person) 1.0. `min_score` gates the weighted score.
    // App rows (`~/.linggen/skills/…`) never reach non-app recall. Same
    // contract as the plugin's recall.sh on Claude Code.
    let cwd = session_id.and_then(|sid| {
        state
            .manager
            .global_sessions
            .get_session_meta(sid)
            .ok()
            .flatten()
            .map(|m| m.cwd)
    });
    let scope_root = recall_scope_root(app_dir.as_deref(), session_id, cwd.as_deref());

    // `min_score` is the per-row relevance floor (Settings → General → Memory
    // Inject Score), applied by the daemon to the HYBRID score — cosine plus
    // keyword boost. `None` means nobody chose one — we omit the field and
    // memory applies its own bars (`ling_mem::memory::bars`: lower for a fact
    // about the person), so all hosts share them. `Some(s)` overrides. Either
    // way the daemon drops weak rows before they cross the wire; there's no
    // separate aggregate gate.
    // `skip_if_warming`: a recall never holds the turn — while memory warms
    // its embedder the search is refused at once and this turn goes without.
    // `limit`: what is asked for is what the model is shown (Settings →
    // General → Recall Count): memory counts each row it answers with as
    // recalled. The floor and the scope are applied there, before the cut.
    let mut args = serde_json::json!({
        "op": "recall",
        "query": query,
        "limit": top_k.max(1),
        "skip_if_warming": true,
        "tasks": tasks == TasksSaid::NextTodo,
    });
    if let TasksSaid::Near(Some(day)) = tasks {
        args["near_day"] = serde_json::json!(day);
    }
    if let Some(s) = min_score {
        // Not in the advertised schema, on purpose — a model guessing a
        // relevance threshold narrows recall to nothing. This caller is a
        // program, not a model.
        args["min_score"] = serde_json::json!(s);
    }
    if let Some(scope) = &scope_root {
        args["scope_root"] = serde_json::json!(scope);
    }
    if app {
        args["types"] = serde_json::json!(APP_RECALL_TYPES);
    }
    tracing::debug!(
        "auto-recall: min_score={:?} top_k={} app_dir={:?} scope_root={:?}",
        min_score,
        top_k,
        app_dir,
        scope_root
    );
    let answer = recall_call(args, RECALL_BUDGET).await?;
    let block = answer.get("block")?.as_str()?.trim().to_string();
    if block.is_empty() {
        return None;
    }
    let rows = answer
        .get("rows")
        .and_then(|v| v.as_array())
        .map_or(0, Vec::len);
    let near = answer["near"].as_bool() == Some(true);
    Some(Recalled { block, rows, near })
}

/// What an app's own recall may bring back: what is true of the person and
/// what they like. Built, fixed, tried, learned and decision rows are notes
/// about the work, even when a coding session tagged them with the app's name
/// — the same line the phone draws (`MacMemory.pulledTypes`).
const APP_RECALL_TYPES: [&str; 2] = ["fact", "preference"];

/// A recall that searches nothing. The door drops an empty string as a field
/// not given and then refuses the call for its missing `query`.
const NO_SEARCH: &str = " ";

/// The recall call over the engine's own MCP client, the same way an
/// agent's tool call reaches memory. A model is needed to CHOOSE a tool, not
/// to CALL one — so running before the model is no obstacle, and local and
/// remote memory are the same code with a different URL. `None` when memory
/// can't answer within the budget.
async fn recall_call(
    args: serde_json::Value,
    budget: std::time::Duration,
) -> Option<serde_json::Value> {
    let qualified = crate::mcp_client::qualify(crate::mcp_client::BUILTIN_MEMORY, "memory_upkeep");
    let dispatch = crate::mcp_client::registry().call(&qualified, args);
    let raw = match tokio::time::timeout(budget, dispatch).await {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => {
            warn_recall_unreachable(&e.to_string());
            return None;
        }
        Err(_) => {
            warn_recall_unreachable(&format!("no answer in {}s", budget.as_secs()));
            return None;
        }
    };
    let Ok(answer) = serde_json::from_str::<serde_json::Value>(&raw) else {
        tracing::debug!("auto-recall: the recall call returned non-JSON");
        return None;
    };
    Some(answer)
}

/// Her reply is out, so memory keeps the day's near tasks as told
/// (`ling_mem` `ops/tasks.rs`). Not kept, the next turn is told them again.
async fn keep_near_told(day: chrono::NaiveDate) {
    let args = serde_json::json!({ "op": "recall", "query": NO_SEARCH, "tasks": false, "near_day": day, "near_told": true });
    let _ = recall_call(args, std::time::Duration::from_secs(3)).await;
}

/// Push the user message onto the engine's chat history with auto-recall
/// applied. Shared by chat and delegated turn starts.
pub(crate) async fn recall_into_thread(
    state: &Arc<ServerState>,
    agent_id: &str,
    prompt: &str,
    session_id: Option<&str>,
    engine: &mut crate::engine::AgentEngine,
) {
    // Same gate as the core block + memory protocol injection: skill /
    // mission sessions don't query the user's biographical memory.
    // Without this, a Pulse turn fires a recall, surfaces hits, and
    // the "🧠 N memories recalled" widget appears in a skill session that
    // shouldn't touch memory at all.
    let tasks = engine.tasks_said();
    let recalled = if engine.prompt_profile.include_memory {
        // Full recall — the user's biography, project-scoped (core/user sessions).
        auto_recall_memory(
            state,
            prompt,
            session_id,
            engine.cfg.memory_inject_min_score,
            engine.cfg.memory_recall_count,
            None,
            tasks,
        )
        .await
    } else if let Some(app_dir) = engine.prompt_profile.memory_app_dir.clone() {
        // Scoped per-app recall — ONLY the rows under this app's dir and only
        // the person's facts and preferences, at the app's own threshold/count.
        // Nothing of another app or project.
        auto_recall_memory(
            state,
            prompt,
            session_id,
            engine
                .prompt_profile
                .memory_recall_min_score
                .or(engine.cfg.memory_inject_min_score),
            engine.prompt_profile.memory_recall_count.unwrap_or(3),
            Some(app_dir),
            TasksSaid::No,
        )
        .await
    } else {
        None
    };
    if let Some(recalled) = recalled {
        if let (true, TasksSaid::Near(Some(day))) = (recalled.near, tasks) {
            engine.told_near(day);
        }
        // What the model sees is memory's words, as every host shows them.
        // The chat's recall chip is written only when rows were recalled: a
        // task line alone is no memory shown.
        super::thread::add(
            engine,
            crate::message::ChatMessage::new("system", recalled.block.clone()),
        );
        if recalled.rows > 0 {
            save_recall(
                &state.manager.global_sessions,
                &state.events_tx,
                agent_id,
                &recalled.block,
                session_id,
            )
            .await;
        }
    }

    // Always-on per-turn capture nudge — model-only, fires every owner turn
    // (including zero-recall turns, which often produce the new memory).
    // For every turn that keeps memory as the owner's chat does, so a mission
    // and a turn held to its app stay out. Not persisted to the recall
    // widget: it's an instruction to the agent, not a recalled row. Memory's
    // words (`ling_mem::reminders`), which recall.sh prints too.
    if engine.carries_owner_memory() {
        super::thread::add(
            engine,
            crate::message::ChatMessage::new(
                "system",
                ling_mem::reminders::CAPTURE_REMINDER.to_string(),
            ),
        );
    }
}

pub(super) async fn push_user_turn_with_recall(
    ctx: &ChatRunCtx,
    engine: &mut crate::engine::AgentEngine,
) {
    // A look beside a talk keeps nothing of its kickoff: it rides as the
    // run's last message (`prepare_loop_messages`, a turn nobody appended),
    // and no recall, world or memory-start row is written for it.
    if !ctx.start.keeps_its_kickoff() {
        return;
    }
    recall_into_thread(
        &ctx.state,
        &ctx.agent_id,
        &ctx.clean_msg,
        ctx.session_id.as_deref(),
        engine,
    )
    .await;
    super::thread::add(
        engine,
        crate::message::ChatMessage::new("user", ctx.labeled_msg()),
    );
    keep_world(ctx, engine);
    show_memory_start(ctx, engine).await;
}

/// What memory the session started with, shown to the person once: a row of
/// its own sender, written when the session has none yet or the block changed
/// (a new cwd's index). The model already has it in its system prompt, so
/// `chat::thread` never reads it back.
async fn show_memory_start(ctx: &ChatRunCtx, engine: &mut crate::engine::AgentEngine) {
    if !engine.prompt_profile.include_memory {
        return;
    }
    let Some(note) = engine.memory_start_note() else {
        return;
    };
    let sid = ctx.session_id.as_deref().unwrap_or("default");
    record_memory_start_if_new(
        &ctx.manager.global_sessions,
        &ctx.state.events_tx,
        &ctx.agent_id,
        sid,
        &note,
    )
    .await;
}

/// Persist and emit a `memory-start` chip row if `note` differs from the
/// session's most recent `memory-start` row (or if none exists yet).
async fn record_memory_start_if_new(
    store: &crate::state_fs::sessions::SessionStore,
    events_tx: &crate::engine::event_bus::EventBus,
    agent_id: &str,
    sid: &str,
    note: &str,
) {
    let last = store.get_chat_history(sid).ok().and_then(|rows| {
        rows.into_iter()
            .rev()
            .find(|r| r.author() == crate::state_fs::RowAuthor::MemoryStart)
    });
    if last.is_some_and(|r| r.content == note) {
        return;
    }
    crate::server::chat::helpers::persist_and_emit_to_store(
        store,
        events_tx,
        agent_id,
        crate::state_fs::row_author::MEMORY_START_SENDER,
        agent_id,
        note,
        Some(sid),
        false,
        None,
        None,
        None,
    )
    .await;
}

/// The world as of this turn's start, kept in the thread after its words and
/// saved as the session's row of its own sender — a note every member reads
/// back, never a listed message. Nothing when the session is not given it,
/// or the last kept block still says the same.
fn keep_world(ctx: &ChatRunCtx, engine: &mut crate::engine::AgentEngine) {
    let Some(block) = engine.keep_world() else {
        return;
    };
    let row = crate::state_fs::sessions::ChatMsg {
        run_id: None,
        via: None,
        via_note: None,
        agent_id: ctx.agent_id.clone(),
        from_id: crate::engine::prompt::world::WORLD_SENDER.to_string(),
        to_id: ctx.agent_id.clone(),
        content: block,
        timestamp: crate::util::now_ts_secs(),
        is_observation: false,
        client_id: None,
        failed: false,
        images: Vec::new(),
        place: None,
        heard: false,
        side: None,
        offers: Vec::new(),
        card: None,
    };
    let sid = ctx.session_id.as_deref().unwrap_or("default");
    if let Err(e) = ctx.manager.global_sessions.add_chat_message(sid, &row) {
        tracing::warn!("Failed to keep the world block: {e}");
    }
}

/// What the user sees: persisted as a chat message with
/// from_id="memory-recall" so the UI can render a collapsible widget and
/// the chat export naturally includes the recall. A distinct pseudo-sender,
/// NOT "memory": that's the memory agent's id, and the dream mission's
/// replies were being swallowed into recall chips by the collision. Content
/// is the same text the model received — no separate channel — so what the
/// user sees is exactly what the model saw — and, a row of the session,
/// what every member reads as a note (`chat::thread`).
async fn save_recall(
    store: &crate::state_fs::SessionStore,
    events_tx: &crate::engine::event_bus::EventBus,
    agent_id: &str,
    model_text: &str,
    session_id: Option<&str>,
) {
    crate::server::chat::helpers::persist_and_emit_to_store(
        store,
        events_tx,
        agent_id,
        "memory-recall",
        agent_id,
        model_text,
        session_id,
        false,
        None,
        None,
        None,
    )
    .await;
}

/// Forward an engine's thinking-channel events to the SSE event bus.
/// Spawned per-turn for plan dispatch, plan execution, and the structured loop.
pub(super) fn spawn_thinking_forwarder(
    mut thinking_rx: tokio::sync::mpsc::UnboundedReceiver<crate::engine::StreamedToken>,
    events_tx: crate::engine::event_bus::EventBus,
    agent_id: String,
    session_id: Option<String>,
) {
    tokio::spawn(async move {
        while let Some(token) = thinking_rx.recv().await {
            let _ = events_tx.send(token.into_event(&agent_id, session_id.clone()));
        }
    });
}

/// Send "Thinking" agent-status with the supplied detail.
pub(super) async fn send_thinking_status(ctx: &ChatRunCtx, detail: impl Into<String>) {
    ctx.state
        .send_agent_status(
            ctx.agent_id.clone(),
            AgentStatusKind::Thinking,
            Some(detail.into()),
            None,
            ctx.session_id.clone(),
        )
        .await;
}

/// Ends a turn for the UI: TurnComplete, then Idle. Both ride the agent-event
/// queue, behind the run's own events (its last text block, its message) —
/// sent straight to the UI they could overtake them, and the UI finalized the
/// reply before its last block came: the block opened a second bubble and
/// the message filled it (tests/e2e, 2026-10-05). Both carry the turn's last
/// run (`run_id`), so the UI ends that run's bubble and no other.
pub(crate) async fn close_turn(
    state: &ServerState,
    agent_id: String,
    session_id: Option<String>,
    run_id: Option<String>,
) {
    let manager = &state.manager;
    manager
        .send_event(
            AgentEvent::TurnComplete {
                agent_id: agent_id.clone(),
                duration_ms: None,
                context_tokens: None,
                parent_id: None,
                run_id: run_id.clone(),
                parent_run_id: None,
            },
            session_id.clone(),
        )
        .await;
    manager
        .send_event(
            AgentEvent::AgentStatus {
                agent_id,
                status: "idle".to_string(),
                detail: Some("Idle".to_string()),
                parent_id: None,
                run_id,
                parent_run_id: None,
            },
            session_id,
        )
        .await;
}

/// Ends a live talk's turn, the voice side's, for the UI. While the text
/// side's turn still runs in the session the page goes on showing it at work:
/// nothing is sent, since a page ends every run of the agent on a
/// TurnComplete and shows it idle; that turn's own end ([`close_turn`]) closes
/// both. Otherwise as any turn's. (A run's own end holds back its idle the
/// same way, by the runs still running: `AgentManager::finish_agent_run`.)
pub(crate) async fn close_voice_turn(
    state: &ServerState,
    agent_id: String,
    session_id: String,
    run_id: Option<String>,
) {
    if state.manager.has_pending_turn(&session_id) {
        return;
    }
    close_turn(state, agent_id, Some(session_id), run_id).await;
}

#[cfg(test)]
mod tests {
    /// The day's session recalls from `$HOME` (every scope, by relevance),
    /// wherever its cwd is; a project session keeps its own root; an app its dir.
    #[test]
    fn the_days_session_recalls_from_home_never_scoped() {
        use super::recall_scope_root;
        let home = dirs::home_dir().unwrap().to_string_lossy().to_string();
        let day = "sess-day-2026-11-26";
        assert!(crate::state_fs::day_session::is_day_session(day));
        for cwd in [
            Some("/Users/x/.linggen/workspace"),
            Some("/Users/x/work/proj"),
            None,
        ] {
            assert_eq!(
                recall_scope_root(None, Some(day), cwd),
                Some(home.clone()),
                "{cwd:?}"
            );
        }
        assert_eq!(
            recall_scope_root(None, Some("sess-abc"), Some("/Users/x/work/proj")),
            Some("/Users/x/work/proj".to_string())
        );
        let app = std::path::Path::new("/a/skill");
        assert_eq!(
            recall_scope_root(Some(app), Some(day), None),
            Some("/a/skill".to_string())
        );
    }

    async fn add_memory_row(content: &str, tier: &str, scope: Option<&str>) {
        let mut args = serde_json::json!({
            "content": content,
            "tier": tier,
            "from": "user",
            "user_directed": true,
        });
        if let Some(s) = scope {
            args["scope"] = serde_json::json!(s);
            args["summary"] = serde_json::json!(content);
        }
        let (status, body) = crate::memory_host::post_verb(
            ling_mem::Who::Owner,
            "add",
            args,
            std::time::Duration::from_secs(5),
        )
        .await
        .expect("post_verb add");
        assert!(
            (200..300).contains(&status),
            "add failed ({status}): {body}"
        );
    }

    fn test_engine(cwd: &std::path::Path) -> crate::engine::AgentEngine {
        let cfg = crate::engine::EngineConfig::from_app_config(
            &crate::config::Config::default(),
            cwd.to_path_buf(),
            crate::engine::InterfaceMode::Web,
        );
        let models =
            std::sync::Arc::new(crate::provider::models::ModelManager::new_with_credentials(
                vec![],
                &crate::credentials::Credentials::default(),
            ));
        let mut engine = crate::engine::AgentEngine::new(
            cfg,
            models,
            "test-model".into(),
            crate::engine::AgentRole::Lead,
        )
        .unwrap();
        let meta = crate::state_fs::sessions::SessionMeta {
            id: "sess-1".into(),
            creator: "user".into(),
            ..Default::default()
        };
        crate::engine::session_spec::SessionSpec::of(&meta).apply(&mut engine);
        engine
    }

    fn memory_start_rows(
        sessions: &crate::state_fs::sessions::SessionStore,
        sid: &str,
    ) -> Vec<String> {
        sessions
            .get_chat_history(sid)
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.author() == crate::state_fs::RowAuthor::MemoryStart)
            .map(|r| r.content)
            .collect()
    }

    /// (1) Fresh session → one memory-start chip.
    /// (2) Store changes between turns, same folder → no second chip AND the
    ///     stable prompt's memory text is unchanged.
    /// (3) Mid-session skill change reaches the next turn's prompt while
    ///     keeping the memoized owner memory.
    /// (4) Folder change → new memory fetched, second chip, prompt updated.
    /// (5) A move inside the same project keeps its memory.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn memory_start_chip_tracks_prompt_rebuilds_only() {
        use crate::engine::prompt::PromptPurpose;
        use crate::memory_host::{TestHost, TEST_HOST};

        // Not under the OS temp dir: memory takes no folder there for a
        // project, and this test moves between two projects.
        let tmp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let proj_a = tmp.path().join("proj-a");
        let proj_b = tmp.path().join("proj-b");
        std::fs::create_dir_all(proj_a.join(".git")).unwrap();
        std::fs::create_dir_all(proj_b.join(".git")).unwrap();

        let mem_dir = tmp.path().join("mem");
        let mem_store = ling_mem::hosted::open_quiet_fake(&mem_dir, String::new())
            .await
            .unwrap();

        let sessions =
            crate::state_fs::sessions::SessionStore::with_sessions_dir(tmp.path().join("sessions"));
        let events_tx = crate::engine::event_bus::EventBus::new(16);

        TEST_HOST
            .scope(TestHost::Store(mem_store.clone()), async {
                add_memory_row("Hanli lives in Halifax.", "core", None).await;

                let mut engine = test_engine(&proj_a);
                engine.check_working_folder_change();

                // (1) Fresh session: turn 1 writes one chip and populates the prompt.
                let note1 = engine.memory_start_note().expect("turn 1 note");
                assert!(note1.starts_with("[memory-start core=1 "), "{note1}");
                super::record_memory_start_if_new(&sessions, &events_tx, "ling", "sess-1", &note1)
                    .await;
                assert_eq!(memory_start_rows(&sessions, "sess-1").len(), 1);
                let prompt1 = engine
                    .prepare_loop_messages("hi", true, PromptPurpose::Preview)
                    .0[0]
                    .content
                    .clone();
                assert!(prompt1.contains("Hanli lives in Halifax."));

                // (2) Store changes between turns, same folder:
                // turn 2 reuses the memoized memory — no second chip AND
                // the stable prompt's memory text is unchanged.
                add_memory_row("Prefers concise replies.", "core", None).await;
                let note2 = engine.memory_start_note().expect("turn 2 note");
                assert_eq!(note2, note1, "memoized owner memory keeps the same start note");
                super::record_memory_start_if_new(&sessions, &events_tx, "ling", "sess-1", &note2)
                    .await;
                assert_eq!(
                    memory_start_rows(&sessions, "sess-1").len(),
                    1,
                    "no second chip when standing folder did not change"
                );
                let prompt2 = engine
                    .prepare_loop_messages("hi", true, PromptPurpose::Preview)
                    .0[0]
                    .content
                    .clone();
                assert!(prompt2.contains("Hanli lives in Halifax."));
                assert!(
                    !prompt2.contains("Prefers concise replies."),
                    "owner memory block must stay fixed for the session"
                );

                // (3) Mid-session change to what `system_prompt_for` renders reaches
                // the next turn's prompt without clearing cached_system_prompt,
                // while owner memory stays fixed.
                engine.spec_system_prompt = Some("Mid-session prompt update.".into());
                let prompt3 = engine
                    .prepare_loop_messages("hi", true, PromptPurpose::Preview)
                    .0[0]
                    .content
                    .clone();
                assert!(
                    prompt3.contains("Mid-session prompt update."),
                    "mid-session prompt change must reach the next turn's prompt"
                );
                assert!(
                    !prompt3.contains("Prefers concise replies."),
                    "rebuilding stable prompt keeps memoized owner memory"
                );
                assert_eq!(engine.memory_start_note().as_deref(), Some(note1.as_str()));

                // (4) Folder change → new memory fetched, second chip, prompt updated.
                engine.tools.builtins.set_workspace_root(proj_b.clone());
                engine.check_working_folder_change();
                let note4 = engine.memory_start_note().expect("turn 4 note");
                assert!(note4.starts_with("[memory-start core=2 "), "{note4}");
                assert_ne!(note4, note1, "folder change reloads owner memory");
                super::record_memory_start_if_new(&sessions, &events_tx, "ling", "sess-1", &note4)
                    .await;
                assert_eq!(
                    memory_start_rows(&sessions, "sess-1").len(),
                    2,
                    "folder change writes a second chip"
                );
                let prompt4 = engine
                    .prepare_loop_messages("hi", true, PromptPurpose::Preview)
                    .0[0]
                    .content
                    .clone();
                assert!(
                    prompt4.contains("Prefers concise replies."),
                    "folder change reloads memory into the prompt"
                );

                // (5) A move inside the same project keeps its memory: no
                // refetch, no new chip (the memo is keyed by the project).
                add_memory_row("Third core row.", "core", None).await;
                let sub = proj_b.join("src");
                std::fs::create_dir_all(&sub).unwrap();
                engine.tools.builtins.set_workspace_root(sub);
                engine.check_working_folder_change();
                assert_eq!(engine.memory_start_note().as_deref(), Some(note4.as_str()));
            })
            .await;
    }

    /// (5) A timed-out fetch (CORE_NOT_LOADED) is NOT memoized, so the next
    /// turn retries and loads the real memory once the store answers.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn memory_start_retries_after_timeout() {
        use crate::engine::prompt::PromptPurpose;
        use crate::memory_host::{TestHost, TEST_HOST};

        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("proj");
        std::fs::create_dir_all(proj.join(".git")).unwrap();

        let mem_dir = tmp.path().join("mem");
        let mem_store = ling_mem::hosted::open_quiet_fake(&mem_dir, String::new())
            .await
            .unwrap();
        TEST_HOST
            .scope(TestHost::Store(mem_store.clone()), async {
                add_memory_row("Hanli lives in Halifax.", "core", None).await;
            })
            .await;

        let mut engine = test_engine(&proj);
        engine.check_working_folder_change();

        // Turn 1: store times out → CORE_NOT_LOADED, not memoized.
        TEST_HOST
            .scope(TestHost::Silent, async {
                let prompt = engine
                    .prepare_loop_messages("hi", true, PromptPurpose::Preview)
                    .0[0]
                    .content
                    .clone();
                assert!(
                    prompt.contains("The profile did not load in time"),
                    "timeout should render CORE_NOT_LOADED"
                );
            })
            .await;

        // Turn 2: store answers → retried and memoized.
        TEST_HOST
            .scope(TestHost::Store(mem_store.clone()), async {
                let note = engine
                    .memory_start_note()
                    .expect("next turn retries and gets start_note");
                assert!(note.starts_with("[memory-start core=1 "), "{note}");
                let prompt = engine
                    .prepare_loop_messages("hi", true, PromptPurpose::Preview)
                    .0[0]
                    .content
                    .clone();
                assert!(prompt.contains("Hanli lives in Halifax."));
                assert!(!prompt.contains("The profile did not load in time"));
            })
            .await;
    }
}
