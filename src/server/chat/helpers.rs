//! Chat-side helpers: message persistence + queue management + outcome
//! emission. Used by every `chat::*` flow plus a handful of API handlers
//! that need to persist or signal chat events.

use crate::engine::agent::turn_line::{HeldTurn, TurnLine};
use crate::engine::agent::AgentManager;
use crate::engine::AgentOutcome;
use crate::server::{ServerEvent, ServerState};
use std::path::Path;
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Turn-error formatting
// ---------------------------------------------------------------------------

/// Format a failed turn's error for the chat surface.
///
/// Always an `Error: …` string so the UI's `isError` path (which keys on the
/// `Error:` prefix) renders it reliably — that delivery path is proven, whereas
/// a structured-JSON message gets mangled by the chat ingest (strip/dedup/
/// block-parsing) and silently vanishes. `AUTH_REQUIRED:` errors keep their
/// marker in the text so the UI upgrades the banner into an inline "Sign in
/// with ChatGPT" CTA. Shared by every interactive turn path (main loop,
/// runtime wrapper, plan execution).
/// What the chat shows when a turn fails: one plain line for the person,
/// never the provider's text as if the agent had said it. The raw message
/// is in the log. AUTH_REQUIRED keeps its shape — the UI turns it into the
/// inline sign-in.
pub(crate) fn format_turn_error(msg: &str) -> String {
    if crate::provider::error::asks_to_sign_in(msg) {
        return format!("Error: {}", msg);
    }
    // A spent Linggen Cloud allowance: the UI turns this into the subscribe
    // card, which only happens if the marker leads the line.
    if let Some(at) = msg.find("BILLING_REQUIRED:") {
        return format!("Error: {}", &msg[at..]);
    }
    // A call that failed with the session's model switching off: the model,
    // the provider's reason and the switch are already in the words — the
    // generic line below would hide the one thing the person needs to see.
    if let Some(at) = msg.find(crate::provider::error::NO_FALLBACK_MARK) {
        let said = msg[at + crate::provider::error::NO_FALLBACK_MARK.len()..].trim();
        let said = said
            .strip_prefix("model")
            .map_or(said.to_string(), |r| format!("Model{r}"));
        return format!("Error: {said}");
    }
    // "Error:" is the prefix every surface reads as the error banner.
    let line = match model_error_code(msg) {
        "quota" => "The model has hit its limit for now — try again in a minute, or switch models.",
        "network" => "Couldn't reach the model — check the connection and try again.",
        "model_not_found" => "That model isn't available here — pick another in Settings → Models.",
        "output_cut" => "The model's output limit keeps cutting its answer — ask for less at once, or switch models.",
        _ => "The model didn't answer this turn — try again.",
    };
    format!("Error: {line}")
}

/// A plain status row in `session`, on file and on the page: the engine's own
/// words, shown to the person and read by no model.
pub(crate) async fn keep_status_row(state: &crate::server::ServerState, session: &str, agent: &str, line: &str) {
    persist_and_emit_with_images(
        &state.manager.global_sessions,
        &state.events_tx,
        agent,
        ("system", "user", line),
        Some(session),
        false,
        None,
        (None, None),
        &[],
        false,
    )
    .await;
}

/// The row a failed turn leaves in the chat: none for a stopped run — its
/// work shows as an interrupted run (`run_calls`) — else its error line.
pub(crate) fn turn_error_row(err: &anyhow::Error) -> Option<String> {
    (!crate::engine::is_stopped(err)).then(|| format_turn_error(&err.to_string()))
}

/// How a chat turn whose run failed ends. A stopped run ends as a run with
/// nothing to say (its outcome, `None`): no error line, and the outcome
/// closes its bubble and has the page load the history again, where the
/// run's calls show as an interrupted run (`run_calls`). A turn of hers
/// nobody asked for ends the same way, whatever it failed on
/// (`TurnStart::tells_its_failure`). Any other failure leaves its error line.
pub(super) async fn end_failed_turn(
    ctx: &super::ChatRunCtx,
    run_id: Option<&str>,
    err: &anyhow::Error,
) {
    let row = turn_error_row(err).filter(|_| ctx.start.tells_its_failure());
    let Some(line) = row else {
        emit_outcome_event(ctx, &AgentOutcome::None, run_id).await;
        return;
    };
    persist_and_emit_message(
        &ctx.manager,
        &ctx.events_tx,
        &ctx.root,
        &ctx.agent_id,
        &ctx.agent_id,
        "user",
        &line,
        ctx.session_id.as_deref(),
        false,
        run_id,
    )
    .await;
}

/// A turn refused on a spent Linggen Cloud allowance tells its session as a
/// fact (`AllowanceSpent`), so a page whose turn ran unseen — a hidden
/// kickoff, a light turn — can show the way on instead of waiting. Anything
/// else sends nothing.
pub(crate) fn announce_allowance_spent(
    events_tx: &crate::engine::event_bus::EventBus,
    agent_id: &str,
    session_id: Option<&str>,
    msg: &str,
) {
    let Some(reason) = crate::provider::error::billing_reason(msg) else {
        return;
    };
    let _ = events_tx.send(crate::server::ServerEvent::AllowanceSpent {
        agent_id: agent_id.to_string(),
        session_id: session_id.map(str::to_string),
        reason: reason.to_string(),
    });
}

/// Coarse telemetry bucket for a failed model turn. Buckets only — the
/// message text itself never leaves the machine (see telemetry/mod.rs).
pub(crate) fn model_error_code(msg: &str) -> &'static str {
    use crate::provider::error::{kind_of_message, ProviderErrorKind::*};
    let lower = msg.to_lowercase();
    if crate::provider::error::asks_to_sign_in(msg) {
        return "auth_required";
    }
    if lower.contains("model") && lower.contains("not found") {
        return "model_not_found";
    }
    match kind_of_message(msg) {
        RateLimit | QuotaExhausted => "quota",
        Network | Server5xx | Stalled => "network",
        OutputCut => "output_cut",
        Auth | BadRequest | ContextTooLong => "provider_http",
        EmptyResponse | Other if lower.contains("http") => "provider_http",
        EmptyResponse | Other => "other",
    }
}

// ---------------------------------------------------------------------------
// Message persistence
// ---------------------------------------------------------------------------

/// Emit a `ServerEvent::Message` **and** persist to session files. A run's
/// line (`run_id`: its error, its plan text) rides the agent-event queue,
/// behind the run's own events: sent straight, it overtook the run's queued
/// status, which then reopened the bubble the line had closed.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn persist_and_emit_message(
    manager: &Arc<AgentManager>,
    events_tx: &crate::engine::event_bus::EventBus,
    root: &Path,
    agent_id: &str,
    from: &str,
    to: &str,
    content: &str,
    session_id: Option<&str>,
    is_observation: bool,
    run_id: Option<&str>,
) {
    if run_id.is_some() {
        let line = crate::engine::agent::AgentEvent::Message {
            from: from.to_string(),
            to: to.to_string(),
            content: content.to_string(),
            run_id: run_id.map(str::to_string),
            parent_id: None,
        };
        manager
            .send_event(line, session_id.map(str::to_string))
            .await;
    } else {
        let _ = events_tx.send(ServerEvent::Message {
            from: from.to_string(),
            to: to.to_string(),
            content: content.to_string(),
            session_id: session_id.map(|s| s.to_string()),
            run_id: None,
            parent_agent_id: None,
            client_id: None,
            via: None,
            via_note: None,
            images: Vec::new(),
            offers: Vec::new(),
        });
    }
    persist_message_only(
        manager,
        root,
        agent_id,
        from,
        to,
        content,
        session_id,
        is_observation,
        run_id,
    )
    .await;
}

/// Emit a `ServerEvent::Message` and persist directly to a `SessionStore`.
/// Used for mission sessions that live outside any project. `client_id`:
/// a person's message — the sending surface's id for it, kept and echoed.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn persist_and_emit_to_store(
    store: &crate::state_fs::SessionStore,
    events_tx: &crate::engine::event_bus::EventBus,
    agent_id: &str,
    from: &str,
    to: &str,
    content: &str,
    session_id: Option<&str>,
    is_observation: bool,
    client_id: Option<&str>,
    via: Option<&str>,
    via_note: Option<&str>,
) {
    persist_and_emit_with_images(
        store,
        events_tx,
        agent_id,
        (from, to, content),
        session_id,
        is_observation,
        client_id,
        (via, via_note),
        &[],
        false,
    )
    .await;
}

/// The mark "this was spoken" a stored row carries (`ChatMsg::heard`): said
/// aloud and heard, a fact for a page that shows it. It is a mark and nothing
/// more — it changes who may send, what a turn may do and every permission
/// by nothing — and it is a person's alone: a line sent as an agent, or
/// handed off from another device, is never marked. The one place that
/// decides it, for both writers of the mark (a chat line and the companion's
/// own door, [`persist_user_line`]); `structure_lock_tests` holds that no
/// other row is built with a mark.
fn heard_mark(said_aloud: bool, from: &str, via: Option<&str>) -> bool {
    said_aloud && via.is_none() && crate::state_fs::RowAuthor::of(from).is_person()
}

/// [`persist_and_emit_to_store`] for a person's message that carried
/// pictures (`sent`, base64 as the chat sent them): each is kept beside the
/// transcript and the row names them (`ChatMsg::images`), so every chat
/// surface draws them again after a reload. `heard`: the person spoke it
/// aloud at a page that holds the microphone ([`heard_mark`] says whether
/// the row takes the mark).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn persist_and_emit_with_images(
    store: &crate::state_fs::SessionStore,
    events_tx: &crate::engine::event_bus::EventBus,
    agent_id: &str,
    (from, to, content): (&str, &str, &str),
    session_id: Option<&str>,
    is_observation: bool,
    client_id: Option<&str>,
    (via, via_note): (Option<&str>, Option<&str>),
    sent: &[String],
    heard: bool,
) -> bool {
    let client_id = client_id.map(str::to_string);
    let sid = session_id.unwrap_or("default");
    // Kept first, so the live event names the same copies a reload shows.
    let kept = store.keep_images(sid, sent);
    let images = kept
        .iter()
        .map(|n| crate::state_fs::session_images::url(sid, n))
        .collect();
    let msg = crate::state_fs::sessions::ChatMsg {
        run_id: None,
        agent_id: agent_id.to_string(),
        from_id: from.to_string(),
        to_id: to.to_string(),
        content: content.to_string(),
        timestamp: crate::util::now_ts_secs(),
        is_observation,
        client_id,
        failed: false,
        via: via.map(str::to_string),
        via_note: via_note.map(str::to_string),
        images: kept,
        place: None,
        heard: heard_mark(heard, from, via),
        side: None,
        offers: Vec::new(),
        card: None,
    };
    keep_and_show((store, events_tx), session_id, msg, images)
}

/// A line said in a live talk, kept under the id of its line as a row of the
/// voice side (`Side::Voice`), so the text side reads it as the other side's
/// (`thread::sync`). `from`: the person, whose line is marked heard; or the
/// agent, whose words carry the talk's `run_id`, so the calls made before
/// them are drawn with them as in a typed turn (`run_calls`).
pub(crate) fn persist_spoken_line(
    (store, events_tx): (
        &crate::state_fs::SessionStore,
        &crate::engine::event_bus::EventBus,
    ),
    (agent_id, from, content): (&str, &str, &str),
    session_id: &str,
    client_id: &str,
    run_id: Option<&str>,
) -> bool {
    let person = crate::state_fs::RowAuthor::of(from).is_person();
    let (to, run_id) = match person {
        true => (agent_id, None),
        false => ("user", run_id),
    };
    let row = crate::state_fs::sessions::ChatMsg {
        client_id: Some(client_id.to_string()),
        heard: heard_mark(true, from, None),
        side: crate::engine::side::Side::Voice.on_row(),
        ..chat_row((agent_id, from, to), content, false, run_id)
    };
    keep_and_show((store, events_tx), Some(session_id), row, Vec::new())
}

/// A call of the voice that its talk answered at its own door
/// (`live_talk::text_side`), never in an engine's loop: kept as the engine
/// keeps a call it ran (`announce_tool_start` and `persist_observation`,
/// the same two rows, which `restored_tools::tool_row` reads), the voice
/// side's, under the talk's run. The call and its result go together, so no
/// reader meets a call with no result. False when either was not kept.
pub(crate) fn persist_voice_call(
    store: &crate::state_fs::SessionStore,
    (agent_id, session_id, run_id): (&str, &str, Option<&str>),
    (tool, args): (&str, &serde_json::Value),
    (result, failed): (&str, bool),
) -> bool {
    let voices = |ids, content: &str, failed| crate::state_fs::sessions::ChatMsg {
        side: crate::engine::side::Side::Voice.on_row(),
        failed,
        ..chat_row(ids, content, true, run_id)
    };
    let call = serde_json::json!({"type": "tool", "tool": tool, "args": args}).to_string();
    let call = voices((agent_id, agent_id, "user"), &call, false);
    let result = voices(
        (agent_id, "system", agent_id),
        &format!("Tool {tool}: {result}"),
        failed,
    );
    [call, result]
        .iter()
        .all(|row| match store.add_chat_message(session_id, row) {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("A voice's call could not be kept: {e}");
                false
            }
        })
}

/// Saved before it is shown: a page never shows what a reload would not.
fn keep_and_show(
    (store, events_tx): (
        &crate::state_fs::SessionStore,
        &crate::engine::event_bus::EventBus,
    ),
    session_id: Option<&str>,
    msg: crate::state_fs::sessions::ChatMsg,
    images: Vec<String>,
) -> bool {
    if let Err(e) = store.add_chat_message(session_id.unwrap_or("default"), &msg) {
        tracing::warn!("Failed to persist chat message to mission store: {}", e);
        return false;
    }
    let _ = events_tx.send(ServerEvent::Message {
        from: msg.from_id,
        to: msg.to_id,
        content: msg.content,
        session_id: session_id.map(|s| s.to_string()),
        run_id: msg.run_id,
        parent_agent_id: None,
        client_id: msg.client_id,
        via: msg.via,
        via_note: msg.via_note,
        images,
        offers: Vec::new(),
    });
    true
}

/// Persist to the global flat-file session store without emitting an SSE event.
pub(crate) async fn persist_message_only(
    manager: &Arc<AgentManager>,
    _root: &Path,
    agent_id: &str,
    from: &str,
    to: &str,
    content: &str,
    session_id: Option<&str>,
    is_observation: bool,
    run_id: Option<&str>,
) {
    let row = chat_row((agent_id, from, to), content, is_observation, run_id);
    file_row(manager, session_id, &row);
}

/// A person's words to `agent_id`, kept as the user's row of `session_id`.
/// `heard`: they spoke them aloud (`/api/stt`) — the row says so, for a page
/// that shows what was heard.
pub(crate) fn persist_user_line(
    manager: &Arc<AgentManager>,
    agent_id: &str,
    content: &str,
    session_id: Option<&str>,
    heard: bool,
) {
    let row = crate::state_fs::sessions::ChatMsg {
        heard: heard_mark(heard, "user", None),
        ..chat_row((agent_id, "user", agent_id), content, false, None)
    };
    file_row(manager, session_id, &row);
}

/// A row as a turn writes it: `ids` are (agent, from, to).
fn chat_row(
    (agent_id, from, to): (&str, &str, &str),
    content: &str,
    is_observation: bool,
    run_id: Option<&str>,
) -> crate::state_fs::sessions::ChatMsg {
    crate::state_fs::sessions::ChatMsg {
        run_id: run_id.map(str::to_string),
        via: None,
        via_note: None,
        agent_id: agent_id.to_string(),
        from_id: from.to_string(),
        to_id: to.to_string(),
        content: content.to_string(),
        timestamp: crate::util::now_ts_secs(),
        is_observation,
        client_id: None,
        failed: false,
        images: Vec::new(),
        place: None,
        heard: false,
        side: None,
        offers: Vec::new(),
        card: None,
    }
}

fn file_row(
    manager: &Arc<AgentManager>,
    session_id: Option<&str>,
    row: &crate::state_fs::sessions::ChatMsg,
) {
    let sid = session_id.unwrap_or("default");
    if let Err(e) = manager.global_sessions.add_chat_message(sid, row) {
        tracing::warn!("Failed to persist chat message: {}", e);
    }
}

// ---------------------------------------------------------------------------
// Queue management
// ---------------------------------------------------------------------------

/// A queue (and its interrupt channel) belongs to one agent in one session.
/// Session ids are unique, so the working folder is no part of it: a `cd`
/// mid-turn must not move the queue out from under a remove or a dequeue.
pub(crate) fn queue_key(session_id: &str, agent_id: &str) -> String {
    format!("{session_id}|{agent_id}")
}

/// The running turn a queued message waits to join (`fold.rs`): the same
/// key on both sides, a sessionless chat's included.
pub(crate) fn fold_key(session_id: Option<&str>, agent_id: &str) -> String {
    queue_key(session_id.unwrap_or("default"), agent_id)
}

/// A turn's place in its session's line, waited on by the turn's task.
pub(crate) type TurnSlot = std::pin::Pin<Box<dyn std::future::Future<Output = HeldTurn> + Send>>;

/// Take a place in the session's turn line now, at submit, not when the
/// turn's task first runs: the line serves waiters in the order they asked,
/// so turns run in the order they were sent however their tasks are
/// scheduled. True when the place is not free now (the turn is queued). Any
/// turn but a person's typed words waits for a live talk too (`turn_line`).
pub(crate) fn take_turn_place(line: TurnLine) -> (bool, TurnSlot) {
    first_poll(Box::pin(line.lock_owned()))
}

/// [`take_turn_place`] for a person's typed words, a look, and a task's end
/// while a talk of its agent is open (`live_talk::watch`): beside a live talk.
pub(crate) fn take_turn_place_beside_the_talk(line: TurnLine) -> (bool, TurnSlot) {
    first_poll(Box::pin(line.beside_the_talk()))
}

/// Poll `place` once, so it stands in line from now.
fn first_poll(mut place: TurnSlot) -> (bool, TurnSlot) {
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    match place.as_mut().poll(&mut cx) {
        std::task::Poll::Ready(held) => (false, Box::pin(std::future::ready(held))),
        std::task::Poll::Pending => (true, place),
    }
}

pub(crate) fn queue_preview(message: &str) -> String {
    const LIMIT: usize = 100;
    let trimmed = message.trim();
    if trimmed.len() <= LIMIT {
        trimmed.to_string()
    } else {
        // Find a char boundary at or before LIMIT to avoid panic on multi-byte UTF-8.
        let end = trimmed
            .char_indices()
            .map(|(i, _)| i)
            .take_while(|&i| i <= LIMIT)
            .last()
            .unwrap_or(0);
        format!("{}...", &trimmed[..end])
    }
}

pub(crate) async fn emit_queue_updated(state: &Arc<ServerState>, session_id: &str, agent_id: &str) {
    let key = queue_key(session_id, agent_id);
    let items = {
        let guard = state.queued_chats.lock().await;
        guard.get(&key).cloned().unwrap_or_default()
    };
    let _ = state.events_tx.send(ServerEvent::QueueUpdated {
        session_id: session_id.to_string(),
        agent_id: agent_id.to_string(),
        items,
    });
}

// ---------------------------------------------------------------------------
// Outcome events
// ---------------------------------------------------------------------------

/// A run's outcome: its plan, when it made one, then `Outcome` — which ends
/// the run's bubble (a turn may hold two runs: a plan and its execution).
/// `Outcome` rides the agent-event queue, behind the run's own blocks and
/// message, like the turn's end (`runtime::close_turn`).
pub(crate) async fn emit_outcome_event(
    ctx: &super::ChatRunCtx,
    outcome: &AgentOutcome,
    run_id: Option<&str>,
) {
    let events_tx = &ctx.events_tx;
    let from_id = ctx.agent_id.as_str();
    let sid = ctx.session_id.clone();
    let run = run_id.map(str::to_string);
    match outcome {
        AgentOutcome::Plan(plan) => {
            let _ = events_tx.send(ServerEvent::Message {
                from: from_id.to_string(),
                to: "user".to_string(),
                content: serde_json::json!({
                    "type": "plan",
                    "plan": plan
                })
                .to_string(),
                session_id: sid.clone(),
                run_id: run.clone(),
                parent_agent_id: None,
                client_id: None,
                via: None,
                via_note: None,
                images: Vec::new(),
                offers: Vec::new(),
            });
        }
        AgentOutcome::PlanApproved(plan) => {
            let _ = events_tx.send(ServerEvent::Message {
                from: from_id.to_string(),
                to: "user".to_string(),
                content: serde_json::json!({
                    "type": "plan",
                    "plan": plan
                })
                .to_string(),
                session_id: sid.clone(),
                run_id: run.clone(),
                parent_agent_id: None,
                client_id: None,
                via: None,
                via_note: None,
                images: Vec::new(),
                offers: Vec::new(),
            });
            let _ = events_tx.send(ServerEvent::PlanUpdate {
                agent_id: from_id.to_string(),
                plan: plan.clone(),
                session_id: sid.clone(),
            });
        }
        _ => {}
    }
    // Always emit an Outcome event so the UI transitions the run from
    // RUNNING to completed and resets status to idle.
    ctx.manager
        .send_event(
            crate::engine::agent::AgentEvent::Outcome {
                agent_id: from_id.to_string(),
                outcome: outcome.clone(),
                run_id: run,
            },
            sid,
        )
        .await;
}

#[cfg(test)]
mod turn_error_tests {
    use super::format_turn_error;

    /// A stopped run leaves no error line: the chat shows its work as an
    /// interrupted run. Any other failure leaves its line.
    #[test]
    fn a_stopped_run_leaves_no_error_line() {
        assert_eq!(
            super::turn_error_row(&anyhow::anyhow!("run cancelled")),
            None
        );
        let failed = super::turn_error_row(&anyhow::anyhow!("connection timed out"));
        assert!(failed.is_some_and(|line| line.starts_with("Error: ")));
    }

    #[test]
    fn a_failed_turn_is_one_plain_line_never_the_providers_text() {
        let raw = "Gemini API error (429): RESOURCE_EXHAUSTED quota exceeded for metric …";
        let shown = format_turn_error(raw);
        assert!(
            shown.starts_with("Error: "),
            "the prefix every surface reads as the banner"
        );
        assert!(
            !shown.contains("RESOURCE_EXHAUSTED"),
            "the raw text stays in the log"
        );
        assert!(shown.contains("limit"));
        assert!(format_turn_error("connection timed out").contains("reach the model"));
        let cut =
            "model 'm': its output limit keeps cutting its answer (3 replies in a row were cut)";
        assert!(format_turn_error(cut).contains("output limit keeps cutting"));
    }

    #[test]
    fn a_call_that_failed_with_switching_off_names_its_model_and_reason() {
        let err = crate::provider::error::no_fallback_error(
            "gpt-6.1-sol",
            &anyhow::anyhow!("openai error (429 Too Many Requests): slow down"),
        );
        let shown = format_turn_error(&format!("agent run failed: {err}"));
        assert!(
            shown.starts_with("Error: Model 'gpt-6.1-sol' failed (rate limit)"),
            "{shown}"
        );
        assert!(shown.contains("slow down") && shown.contains("no other model was tried"));
        assert!(!shown.contains("MODEL_FAILED"));
    }

    #[test]
    fn an_auth_failure_keeps_its_shape_for_the_inline_sign_in() {
        assert_eq!(
            format_turn_error("AUTH_REQUIRED: chatgpt"),
            "Error: AUTH_REQUIRED: chatgpt"
        );
    }

    #[test]
    fn a_spent_allowance_keeps_its_marker_for_the_subscribe_card() {
        for line in [
            "BILLING_REQUIRED: Your free trial is used up for now.",
            "BILLING_REQUIRED: Your free tokens are used up",
        ] {
            assert_eq!(format_turn_error(line), format!("Error: {line}"));
        }
    }
}

#[cfg(test)]
mod unsaved_tests {
    /// A message that could not be saved is not shown: no live event, and
    /// the caller hears why.
    #[tokio::test]
    async fn a_message_not_saved_is_not_shown() {
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("sessions");
        std::fs::write(&blocked, "a file where the sessions folder goes").unwrap();
        let store = crate::state_fs::SessionStore::with_sessions_dir(blocked);
        let tx = crate::engine::event_bus::EventBus::new(8);
        let mut rx = tx.listen();
        let kept = super::persist_and_emit_with_images(
            &store,
            &tx,
            "ling",
            ("user", "ling", "hello"),
            Some("s1"),
            false,
            None,
            (None, None),
            &[],
            false,
        )
        .await;
        assert!(!kept, "a failed save reads as kept");
        assert!(
            rx.try_recv().is_err(),
            "a message that was not saved was shown"
        );
    }
}

#[cfg(test)]
mod heard_tests {
    use super::{heard_mark, persist_and_emit_with_images};

    /// The mark is a person's alone, said aloud: nothing else takes it.
    #[test]
    fn only_a_persons_spoken_line_takes_the_mark() {
        assert!(heard_mark(true, "user", None));
        assert!(!heard_mark(false, "user", None), "not spoken");
        assert!(!heard_mark(true, "yinyue", None), "an agent's line");
        assert!(!heard_mark(true, "ling", None), "an agent's line");
        assert!(!heard_mark(true, "system", None), "the engine's own row");
        assert!(
            !heard_mark(true, "user", Some("iphone")),
            "a hand-off is no spoken line"
        );
    }

    async fn kept_mark(from: &str, via: Option<&str>, heard: bool) -> bool {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::state_fs::SessionStore::with_sessions_dir(dir.path().to_path_buf());
        let tx = crate::engine::event_bus::EventBus::new(8);
        let kept = persist_and_emit_with_images(
            &store,
            &tx,
            "ling",
            (from, "ling", "bonjour"),
            Some("s1"),
            false,
            None,
            (via, None),
            &[],
            heard,
        )
        .await;
        assert!(kept);
        store.get_chat_history("s1").unwrap()[0].heard
    }

    /// The one writer of a chat line's row sets the mark from what it is
    /// handed, by the rule above — every caller (a line at once, a queued
    /// one) passes through it.
    #[tokio::test]
    async fn the_row_of_a_spoken_line_carries_the_mark_and_others_do_not() {
        assert!(kept_mark("user", None, true).await);
        assert!(
            !kept_mark("user", None, false).await,
            "a typed line, as before"
        );
        assert!(
            !kept_mark("yinyue", None, true).await,
            "the flag is ignored for a sender"
        );
        assert!(!kept_mark("user", Some("iphone"), true).await);
    }
}

#[cfg(test)]
mod via_tests {
    use super::{persist_and_emit_to_store, persist_and_emit_with_images};
    use crate::server::ServerEvent;

    /// A dequeued hand-off persists and emits through this call with the
    /// `via` it was queued with; the live event carries it too.
    #[tokio::test]
    async fn a_hand_off_keeps_via_on_the_row_and_the_live_event() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::state_fs::SessionStore::with_sessions_dir(dir.path().to_path_buf());
        let tx = crate::engine::event_bus::EventBus::new(8);
        let mut rx = tx.listen();
        persist_and_emit_to_store(
            &store,
            &tx,
            "ling",
            "user",
            "ling",
            "how many songs?",
            Some("s1"),
            false,
            None,
            Some("iphone"),
            Some("Let me check how many songs we have here."),
        )
        .await;
        match rx.recv().await.unwrap() {
            ServerEvent::Message { via, .. } => assert_eq!(via.as_deref(), Some("iphone")),
            _ => panic!("expected a message event"),
        }
        let rows = store.get_chat_history("s1").unwrap();
        assert_eq!(rows[0].via.as_deref(), Some("iphone"));
        assert_eq!(
            rows[0].via_note.as_deref(),
            Some("Let me check how many songs we have here.")
        );
    }

    /// A pictured turn's live event names the kept copies by the same URLs
    /// a reload hands out, so a second screen draws them as it lands.
    #[tokio::test]
    async fn a_pictured_turn_carries_its_kept_pictures_live() {
        use base64::Engine as _;
        let dir = tempfile::tempdir().unwrap();
        let store = crate::state_fs::SessionStore::with_sessions_dir(dir.path().to_path_buf());
        let tx = crate::engine::event_bus::EventBus::new(8);
        let mut rx = tx.listen();
        // The smallest PNG header the keeper accepts as a picture.
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&[0u8; 32]);
        let sent = vec![base64::engine::general_purpose::STANDARD.encode(&png)];
        persist_and_emit_with_images(
            &store,
            &tx,
            "ling",
            ("user", "ling", "what is this"),
            Some("s1"),
            false,
            Some("c-1"),
            (None, None),
            &sent,
            false,
        )
        .await;
        let rows = store.get_chat_history("s1").unwrap();
        assert_eq!(rows[0].images.len(), 1, "the row keeps the picture");
        let want = crate::state_fs::session_images::url("s1", &rows[0].images[0]);
        match rx.recv().await.unwrap() {
            ServerEvent::Message {
                images, client_id, ..
            } => {
                assert_eq!(images, vec![want]);
                assert_eq!(client_id.as_deref(), Some("c-1"));
            }
            _ => panic!("expected a message event"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Turns run in the order their places were taken, not the order their
    /// tasks first run: here the last one sent is the first one polled.
    #[tokio::test]
    async fn turns_run_in_the_order_they_took_their_places() {
        let (manager, _events) = AgentManager::new(
            crate::config::Config::default(),
            None,
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            Arc::new(crate::engine::test_registries::Empty),
            crate::engine::InterfaceMode::Web,
        );
        let turn = manager.session_turn("s");
        let (busy, running) = take_turn_place(turn.clone());
        assert!(!busy, "an idle session's turn holds the lock at once");
        let running = running.await;
        let ran = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut places: Vec<_> = (0..3)
            .map(|n| {
                let (busy, place) = take_turn_place(turn.clone());
                assert!(busy);
                (n, place)
            })
            .collect();
        let mut tasks = Vec::new();
        while let Some((n, place)) = places.pop() {
            let ran = ran.clone();
            tasks.push(tokio::spawn(async move {
                let _turn = place.await;
                ran.lock().unwrap().push(n);
            }));
            tokio::task::yield_now().await;
        }
        drop(running);
        for task in tasks {
            task.await.unwrap();
        }
        assert_eq!(*ran.lock().unwrap(), [0, 1, 2]);
    }
}
