//! Chat-side helpers: message persistence, the line of turns, outcome
//! emission. Used by every `chat::*` flow plus a handful of API handlers
//! that need to persist or signal chat events.

use crate::engine::agent::turn_line::{HeldTurn, TurnLine};
use crate::engine::agent::AgentManager;
use crate::engine::AgentOutcome;
use crate::server::ServerEvent;
use crate::state_fs::sessions::ChatMsg;
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Turn-error formatting
// ---------------------------------------------------------------------------

/// What the chat shows when a turn fails: one plain line for the person,
/// never the provider's text as if the agent had said it. The raw message
/// is in the log. AUTH_REQUIRED keeps its shape — the UI turns it into the
/// inline sign-in. Always an `Error: …` line: the prefix is what every
/// surface reads as the error banner.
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
    let row = ChatMsg::new(agent, "system", "user", line);
    keep_and_show(
        (&state.manager.global_sessions, &state.events_tx),
        Some(session),
        row,
        Vec::new(),
    );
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
    say(ctx, &line, run_id).await;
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

/// The agent's own line to the person in its turn, shown and kept.
/// `run_id`: the run it belongs to, when it is one's.
pub(in crate::server) async fn say(ctx: &super::ChatRunCtx, line: &str, run_id: Option<&str>) {
    let agent = ctx.agent_id.as_str();
    let row = ChatMsg {
        run_id: run_id.map(str::to_string),
        ..ChatMsg::new(agent, agent, "user", line)
    };
    show_and_keep(&ctx.manager, &ctx.events_tx, ctx.session_id.as_deref(), row).await;
}

/// Show `row` and keep it in `session_id`. A run's line (`run_id`: its
/// error, its plan text) rides the agent-event queue, behind the run's own
/// events: sent straight, it overtook the run's queued status, which then
/// reopened the bubble the line had closed.
pub(crate) async fn show_and_keep(
    manager: &AgentManager,
    events_tx: &crate::engine::event_bus::EventBus,
    session_id: Option<&str>,
    row: ChatMsg,
) {
    if row.run_id.is_some() {
        let line = crate::engine::agent::AgentEvent::Message {
            from: row.from_id.clone(),
            to: row.to_id.clone(),
            content: row.content.clone(),
            run_id: row.run_id.clone(),
            parent_id: None,
        };
        manager
            .send_event(line, session_id.map(str::to_string))
            .await;
    } else {
        let _ = events_tx.send(shown_live(row.clone(), session_id, Vec::new()));
    }
    store_row(manager, session_id, &row);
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

/// A person's message as it came — or an agent's line relayed as one: what
/// its row and its live event carry.
pub(crate) struct Sent {
    pub(crate) agent_id: String,
    pub(crate) from: String,
    pub(crate) words: String,
    /// The sending surface's id for it, kept and echoed.
    pub(crate) client_id: Option<String>,
    pub(crate) via: Option<String>,
    pub(crate) via_note: Option<String>,
    /// Its pictures, base64 as the chat sent them.
    pub(crate) images: Vec<String>,
}

/// Keep a sent message, then show it. Each picture is kept beside the
/// transcript and the row names it (`ChatMsg::images`), so every chat
/// surface draws it again after a reload. `heard`: the person spoke it
/// aloud at a page that holds the microphone ([`heard_mark`] says whether
/// the row takes the mark).
pub(crate) fn persist_sent(
    store: &crate::state_fs::SessionStore,
    events_tx: &crate::engine::event_bus::EventBus,
    session_id: Option<&str>,
    sent: &Sent,
    heard: bool,
) -> bool {
    let sid = session_id.unwrap_or("default");
    // Kept first, so the live event names the same copies a reload shows.
    let kept = store.keep_images(sid, &sent.images);
    let images = kept
        .iter()
        .map(|n| crate::state_fs::session_images::url(sid, n))
        .collect();
    let msg = ChatMsg {
        client_id: sent.client_id.clone(),
        via: sent.via.clone(),
        via_note: sent.via_note.clone(),
        images: kept,
        heard: heard_mark(heard, &sent.from, sent.via.as_deref()),
        ..ChatMsg::new(&*sent.agent_id, &*sent.from, &*sent.agent_id, &*sent.words)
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
    let row = ChatMsg {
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
    let voices = |ids, content: &str, failed| ChatMsg {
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
pub(crate) fn keep_and_show(
    (store, events_tx): (
        &crate::state_fs::SessionStore,
        &crate::engine::event_bus::EventBus,
    ),
    session_id: Option<&str>,
    msg: ChatMsg,
    images: Vec<String>,
) -> bool {
    if let Err(e) = store.add_chat_message(session_id.unwrap_or("default"), &msg) {
        tracing::warn!("Failed to persist chat message to mission store: {}", e);
        return false;
    }
    let _ = events_tx.send(shown_live(msg, session_id, images));
    true
}

/// `row` as a page is told it while it is open. `images`: the pictures by
/// their URLs. Her own rows, with their offers, are sent by their one writer
/// (`resident::spoken::keep_row`).
pub(super) fn shown_live(row: ChatMsg, session_id: Option<&str>, images: Vec<String>) -> ServerEvent {
    ServerEvent::Message {
        from: row.from_id,
        to: row.to_id,
        content: row.content,
        session_id: session_id.map(str::to_string),
        run_id: row.run_id,
        parent_agent_id: None,
        client_id: row.client_id,
        via: row.via,
        via_note: row.via_note,
        images,
        offers: Vec::new(),
    }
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
    let row = ChatMsg {
        heard: heard_mark(heard, "user", None),
        ..chat_row((agent_id, "user", agent_id), content, false, None)
    };
    store_row(manager, session_id, &row);
}

/// A row as a turn writes it: `ids` are (agent, from, to).
fn chat_row(
    (agent_id, from, to): (&str, &str, &str),
    content: &str,
    is_observation: bool,
    run_id: Option<&str>,
) -> ChatMsg {
    ChatMsg {
        run_id: run_id.map(str::to_string),
        is_observation,
        ..ChatMsg::new(agent_id, from, to, content)
    }
}

/// Keep a row, and show nothing.
pub(crate) fn store_row(
    manager: &AgentManager,
    session_id: Option<&str>,
    row: &ChatMsg,
) {
    let sid = session_id.unwrap_or("default");
    if let Err(e) = manager.global_sessions.add_chat_message(sid, row) {
        tracing::warn!("Failed to persist chat message: {}", e);
    }
}

// ---------------------------------------------------------------------------
// The line of turns
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// Outcome events
// ---------------------------------------------------------------------------

/// A plan as a row of the chat holds it.
pub(super) fn plan_row_text(plan: &crate::engine::Plan) -> String {
    serde_json::json!({ "type": "plan", "plan": plan }).to_string()
}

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
    if let AgentOutcome::Plan(plan) | AgentOutcome::PlanApproved(plan) = outcome {
        let row = ChatMsg {
            run_id: run.clone(),
            ..ChatMsg::new(from_id, from_id, "user", plan_row_text(plan))
        };
        let _ = events_tx.send(shown_live(row, sid.as_deref(), Vec::new()));
    }
    if let AgentOutcome::PlanApproved(plan) = outcome {
        let _ = events_tx.send(ServerEvent::PlanUpdate {
            agent_id: from_id.to_string(),
            plan: plan.clone(),
            session_id: sid.clone(),
        });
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

/// `words` from `from` to Ling, with nothing else sent.
#[cfg(test)]
fn sent_for_tests(from: &str, words: &str) -> Sent {
    Sent {
        agent_id: "ling".into(),
        from: from.into(),
        words: words.into(),
        client_id: None,
        via: None,
        via_note: None,
        images: Vec::new(),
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
        let sent = super::sent_for_tests("user", "hello");
        let kept = super::persist_sent(&store, &tx, Some("s1"), &sent, false);
        assert!(!kept, "a failed save reads as kept");
        assert!(
            rx.try_recv().is_err(),
            "a message that was not saved was shown"
        );
    }
}

#[cfg(test)]
mod heard_tests {
    use super::{heard_mark, persist_sent, sent_for_tests, Sent};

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
        let sent = Sent {
            via: via.map(str::to_string),
            ..sent_for_tests(from, "bonjour")
        };
        let kept = persist_sent(&store, &tx, Some("s1"), &sent, heard);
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
    use super::{persist_sent, sent_for_tests, Sent};
    use crate::server::ServerEvent;

    /// A dequeued hand-off persists and emits through this call with the
    /// `via` it was queued with; the live event carries it too.
    #[tokio::test]
    async fn a_hand_off_keeps_via_on_the_row_and_the_live_event() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::state_fs::SessionStore::with_sessions_dir(dir.path().to_path_buf());
        let tx = crate::engine::event_bus::EventBus::new(8);
        let mut rx = tx.listen();
        let sent = Sent {
            via: Some("iphone".into()),
            via_note: Some("Let me check how many songs we have here.".into()),
            ..sent_for_tests("user", "how many songs?")
        };
        persist_sent(&store, &tx, Some("s1"), &sent, false);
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
        let sent = Sent {
            client_id: Some("c-1".into()),
            images: vec![base64::engine::general_purpose::STANDARD.encode(&png)],
            ..sent_for_tests("user", "what is this")
        };
        persist_sent(&store, &tx, Some("s1"), &sent, false);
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
