//! Messages sent while the agent is busy: queued, shown to the pages, steered
//! into the running turn, or kept and run once the turn lock is theirs.

use super::helpers::{persist_sent, Sent};
use crate::engine::skill::QueueMode;
use crate::engine::turn_place::running::Meets;
use crate::server::{QueuedChatItem, ServerEvent, ServerState};
use std::sync::atomic::Ordering;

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

/// How a message sent while the agent is busy meets the running turn.
#[derive(Debug, PartialEq, Eq)]
enum BusyMessage {
    /// The running turn takes it in at its next step (`fold.rs`).
    JoinTurn,
    /// Leave the turn alone; the message runs once the run is over, unless
    /// the person steers it in.
    WaitForRun,
    /// Leave the turn alone; the message runs once the run is over, and no
    /// Steer takes it in.
    WaitForEnd,
}

/// A message never cancels an open question: the turn stands still on it,
/// so the message joins at the step after it is answered, as in Claude Code.
/// A skill declaring `queue: after-turn` has every message wait for the
/// whole turn.
/// A message from another app's page than the running turn's waits for the
/// run, and cannot be steered into it.
fn busy_message(meets: Meets) -> BusyMessage {
    match meets {
        Meets::Rule(QueueMode::Steer) => BusyMessage::JoinTurn,
        Meets::Rule(QueueMode::AfterTurn) => BusyMessage::WaitForRun,
        Meets::AfterRun => BusyMessage::WaitForEnd,
    }
}

/// A message put in the queue.
pub(super) struct Queued {
    pub(super) item: QueuedChatItem,
    /// The running turn may take it in at its next step (see
    /// [`busy_message`]); otherwise its task dequeues it once the turn lock
    /// is its.
    pub(super) joins: bool,
}

/// Put `sent` in its agent's queue and tell the pages. `text`, `place`,
/// `heard`: the message as sent, the place it was sent from as a page is
/// told it (`turn_place::told_place`; `None` outside a day), and whether it
/// was said aloud.
pub(super) async fn enqueue(
    state: &ServerState,
    session_id: &str,
    sent: &Sent,
    (text, place, heard): (&str, Option<String>, bool),
    meets: Meets,
) -> Queued {
    let busy = busy_message(meets);
    let item = QueuedChatItem {
        id: format!(
            "{}-{}",
            crate::util::now_ts_ms(),
            state.queue_seq.fetch_add(1, Ordering::Relaxed)
        ),
        agent_id: sent.agent_id.clone(),
        session_id: session_id.to_string(),
        preview: queue_preview(&sent.words),
        timestamp: crate::util::now_ts_secs(),
        // Steer means now (`fold.rs`); the chat hides it while a question
        // is open, and the engine refuses it then.
        steerable: busy != BusyMessage::WaitForEnd,
        place,
        text: text.to_string(),
        images: sent.images.clone(),
        heard,
    };
    let key = queue_key(session_id, &sent.agent_id);
    state
        .queued_chats
        .lock()
        .await
        .entry(key)
        .or_default()
        .push(item.clone());
    emit_queue_updated(state, session_id, &sent.agent_id).await;
    Queued {
        item,
        joins: busy == BusyMessage::JoinTurn,
    }
}

/// The session queued message `queued_id` waits in, while it waits.
pub(crate) async fn queued_session(state: &ServerState, queued_id: &str) -> Option<String> {
    let guard = state.queued_chats.lock().await;
    let item = guard.values().flatten().find(|item| item.id == queued_id)?;
    Some(item.session_id.clone())
}

/// Whether the session a queued message waits in has a question open
/// (AskUser or a permission prompt, its subagents' too): Steer then waits.
pub(crate) async fn question_open_for_queued(state: &ServerState, queued_id: &str) -> bool {
    let Some(session) = queued_session(state, queued_id).await else {
        return false;
    };
    let pending = state.pending_ask_user.lock().await;
    question_open(
        pending.values().map(|entry| entry.session_id.as_deref()),
        &session,
    )
}

fn question_open<'a>(mut asks: impl Iterator<Item = Option<&'a str>>, session: &str) -> bool {
    asks.any(|asked| asked == Some(session))
}

/// A steered native message goes in now: Steer no longer changes anything
/// for it.
pub(crate) async fn mark_steered(state: &ServerState, queued_id: &str) {
    let found = {
        let mut guard = state.queued_chats.lock().await;
        guard
            .values_mut()
            .flatten()
            .find(|item| item.id == queued_id)
            .map(|item| {
                item.steerable = false;
                (item.session_id.clone(), item.agent_id.clone())
            })
    };
    if let Some((session_id, agent_id)) = found {
        emit_queue_updated(state, &session_id, &agent_id).await;
    }
}

/// Show the queued item in the chat (now that the engine lock is held) and
/// take it off the chat queue, in that order, under the queue's lock: a
/// restart's snapshot of the queue finds the message queued or kept, never
/// neither.
///
/// The queue map is the authority on whether the message should still run:
/// a remove (`/api/queue/remove`) or a run-cancel drains it while this
/// message's task is parked on the engine lock. Returns false when the item
/// is gone by the time the lock is held — the caller must drop the turn,
/// not run a message the user watched disappear.
pub(super) async fn dequeue(
    state: &ServerState,
    queued_id: &str,
    session_id: &str,
    sent: &Sent,
) -> bool {
    let key = queue_key(session_id, &sent.agent_id);
    let store = &state.manager.global_sessions;
    let shown = persist_then_dequeue(&state.queued_chats, &key, queued_id, |heard| async move {
        persist_sent(store, &state.events_tx, Some(session_id), sent, heard)
    })
    .await;
    if shown {
        emit_queue_updated(state, session_id, &sent.agent_id).await;
    }
    shown
}

/// Keep `queued_id` (`persist`, told whether the line was spoken aloud: the
/// item carries it), then take it off the queue `key`, the queue locked
/// throughout. False, and nothing kept, when it is gone; false, and still
/// queued, when it could not be kept.
async fn persist_then_dequeue<F: std::future::Future<Output = bool>>(
    queue: &tokio::sync::Mutex<std::collections::HashMap<String, Vec<QueuedChatItem>>>,
    key: &str,
    queued_id: &str,
    persist: impl FnOnce(bool) -> F,
) -> bool {
    let mut guard = queue.lock().await;
    let queued = guard
        .get(key)
        .and_then(|items| items.iter().find(|item| item.id == queued_id));
    let Some(queued) = queued else {
        return false;
    };
    if !persist(queued.heard).await {
        return false; // not kept: it stays queued, and nothing runs on it
    }
    if let Some(items) = guard.get_mut(key) {
        items.retain(|item| item.id != queued_id);
        if items.is_empty() {
            guard.remove(key);
        }
    }
    true
}

fn queue_preview(message: &str) -> String {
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

pub(crate) async fn emit_queue_updated(state: &ServerState, session_id: &str, agent_id: &str) {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A queued message is kept before it leaves the queue, the queue locked
    /// throughout: a restart's snapshot (which takes the same lock) never
    /// finds it neither queued nor kept. A message removed meanwhile is not
    /// kept at all.
    #[tokio::test]
    async fn a_queued_message_is_kept_before_it_leaves_the_queue() {
        use std::collections::HashMap;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let item = QueuedChatItem {
            id: "1-1".into(),
            agent_id: "ling".into(),
            session_id: "s".into(),
            preview: "hi".into(),
            timestamp: 0,
            steerable: true,
            place: None,
            text: "hi".into(),
            images: Vec::new(),
            heard: false,
        };
        let queue = Arc::new(tokio::sync::Mutex::new(HashMap::from([(
            "s|ling".to_string(),
            vec![item],
        )])));
        let kept = Arc::new(AtomicBool::new(false));
        let snapshot = {
            let (queue, kept) = (queue.clone(), kept.clone());
            move || {
                let (queue, kept) = (queue.clone(), kept.clone());
                tokio::spawn(async move {
                    let queued = queue.lock().await.contains_key("s|ling");
                    queued || kept.load(Ordering::SeqCst)
                })
            }
        };
        let during = std::sync::Mutex::new(None);
        let shown = persist_then_dequeue(&queue, "s|ling", "1-1", |_| async {
            // A snapshot asked for while the message is being kept.
            *during.lock().unwrap() = Some(snapshot());
            tokio::task::yield_now().await;
            kept.store(true, Ordering::SeqCst);
            true
        })
        .await;
        assert!(shown);
        let during = during.lock().unwrap().take().unwrap();
        assert!(
            during.await.unwrap(),
            "the snapshot found the message nowhere"
        );
        assert!(queue.lock().await.is_empty());
        let again = persist_then_dequeue(&queue, "s|ling", "1-1", |_| async {
            panic!("a message gone from the queue is not kept again")
        })
        .await;
        assert!(!again);
    }

    /// A queued message that could not be kept stays in the queue and does
    /// not run: nothing is removed on a failed save.
    #[tokio::test]
    async fn a_queued_message_not_kept_stays_queued_and_does_not_run() {
        use std::collections::HashMap;
        let item = QueuedChatItem {
            id: "1-1".into(),
            agent_id: "ling".into(),
            session_id: "s".into(),
            preview: "hi".into(),
            timestamp: 0,
            steerable: true,
            place: None,
            text: "hi".into(),
            images: Vec::new(),
            heard: false,
        };
        let queue = tokio::sync::Mutex::new(HashMap::from([("s|ling".to_string(), vec![item])]));
        let runs = persist_then_dequeue(&queue, "s|ling", "1-1", |_| async { false }).await;
        assert!(!runs, "a message that was not kept ran");
        assert_eq!(
            queue.lock().await["s|ling"].len(),
            1,
            "a message that was not kept left the queue"
        );
    }

    #[test]
    fn a_busy_message_steers_unless_a_question_is_open_or_the_skill_waits() {
        assert_eq!(
            busy_message(Meets::Rule(QueueMode::Steer)),
            BusyMessage::JoinTurn
        );
        assert_eq!(
            busy_message(Meets::Rule(QueueMode::AfterTurn)),
            BusyMessage::WaitForRun
        );
        assert_eq!(busy_message(Meets::AfterRun), BusyMessage::WaitForEnd);
    }

    /// Steer waits while a question is open anywhere in the message's
    /// session — a subagent's permission prompt too — and only there.
    #[test]
    fn steer_waits_while_the_sessions_question_is_open() {
        assert!(question_open([None, Some("s")].into_iter(), "s"));
        assert!(!question_open([Some("t"), None].into_iter(), "s"));
        assert!(!question_open(std::iter::empty(), "s"));
    }
}
