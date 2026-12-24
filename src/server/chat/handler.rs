use crate::engine::agent::AgentManager;
use crate::engine::session_spec::{preset_of, Driver, Preset};
use crate::engine::skill::QueueMode;
use crate::engine::turn_place::entrance::{
    LiveState, ModelStep, Seat, SessionOnTools, SessionTurn,
};
use crate::engine::turn_place::running::Meets;
use crate::server::chat::helpers::{
    emit_queue_updated, persist_and_emit_with_images, queue_key, queue_preview, take_turn_place,
    take_turn_place_beside_the_talk,
};
use crate::server::resident::GivesWay;
use crate::server::{AgentStatusKind, QueuedChatItem, ServerEvent, ServerState};
use crate::util::is_cjk;
use axum::{extract::State, http::StatusCode, response::IntoResponse, Json};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use super::skill_dispatch::{run_skill_dispatch, run_trigger_dispatch};
use super::structured::run_structured_loop;
use super::types::ChatRequest;
use super::ChatRunCtx;

/// What may close an `@name` besides whitespace.
const MENTION_ENDS: &[char] = &[',', ':', '\u{ff0c}', '\u{ff1a}', '\u{3001}'];

/// The agent a message opens by addressing: `@name body` (or `@@name
/// body`), where the name is the LONGEST id or alias of `names` — pairs of
/// (agent id, name) — the text starts with, case-insensitively. The name is
/// whole when what follows is the end, whitespace or a closing mark, or
/// when either side of the seam is CJK (`@银月你好`): `@lingo` is never
/// `@ling`. The chat input reads the same rule (`ui/src/lib/chatMentions.mts`).
pub(super) fn leading_mention<'a>(
    message: &'a str,
    names: &[(String, String)],
) -> Option<(String, &'a str)> {
    let rest = message.trim().strip_prefix('@')?;
    let rest = rest.strip_prefix('@').unwrap_or(rest);
    let (agent, len) = names
        .iter()
        .filter(|(_, n)| opens_with_name(rest, n.trim()))
        .map(|(agent, n)| (agent, n.trim().len()))
        .max_by_key(|(_, len)| *len)?;
    let body =
        rest[len..].trim_start_matches(|c: char| c.is_whitespace() || MENTION_ENDS.contains(&c));
    (!body.is_empty()).then(|| (agent.clone(), body))
}

/// Whether `rest` opens with `name` as a whole name (see [`leading_mention`]).
fn opens_with_name(rest: &str, name: &str) -> bool {
    let Some(head) = rest.get(..name.len()) else {
        return false;
    };
    if name.is_empty() || head.to_lowercase() != name.to_lowercase() {
        return false;
    }
    let Some(next) = rest[name.len()..].chars().next() else {
        return true;
    };
    next.is_whitespace()
        || MENTION_ENDS.contains(&next)
        || is_cjk(next)
        || name.chars().last().is_some_and(is_cjk)
}

/// Lead-in filler the auto-titler strips before picking words. Matched
/// case-insensitively at a word boundary so "hide" is never read as
/// "hi" + "de". Longest match wins so "i want to" beats bare "i".
const TITLE_FILLER: &[&str] = &[
    // greetings / interjections
    "hi",
    "hello",
    "hey",
    "yo",
    "hiya",
    "sup",
    "greetings",
    // politeness / acks
    "ok",
    "okay",
    "please",
    "pls",
    "plz",
    "thanks",
    "thx",
    "btw",
    "anyway",
    "so",
    "well",
    "just",
    // soft asks (longer phrases first so they take precedence over shorter prefixes)
    "i would like to",
    "i'd like to",
    "i want to",
    "i need to",
    "could you please",
    "would you please",
    "can you please",
    "do you know",
    "do you",
    "did you",
    "can you",
    "could you",
    "would you",
    "will you",
    "should you",
    "are you",
    "is it",
    "is there",
    "is the",
    "let's",
    "lets",
    "let me",
];

/// Skip leading filler tokens + punctuation so the title reflects the
/// substantive part of the message instead of "hi, do you …".
fn strip_leading_filler(message: &str) -> String {
    let mut s = message.trim().to_string();
    loop {
        let trimmed = s
            .trim_start_matches(|c: char| {
                c.is_whitespace() || matches!(c, ',' | '.' | '!' | '?' | ';' | ':' | '—' | '-')
            })
            .to_string();
        s = trimmed;
        let lower = s.to_lowercase();
        let mut matched_len = 0usize;
        for phrase in TITLE_FILLER {
            if !lower.starts_with(phrase) {
                continue;
            }
            // Require a word boundary after the match so "hide" doesn't
            // get stripped to "de".
            let after = lower[phrase.len()..].chars().next();
            let boundary = after.is_none_or(|c| !c.is_alphanumeric() && c != '\'');
            if boundary && phrase.len() > matched_len {
                matched_len = phrase.len();
            }
        }
        if matched_len == 0 {
            break;
        }
        s = s[matched_len..].to_string();
    }
    s
}

/// Generate a session title from the first ~3 substantive words of the
/// user's message, after stripping greetings / soft-ask leads (`hi,`,
/// `can you`, `i want to`, …) and leading punctuation. Falls back to
/// the raw message when stripping leaves nothing.
fn auto_session_title(message: &str) -> String {
    const MAX_WORDS: usize = 3;
    const MAX_CHARS: usize = 30;

    let stripped = strip_leading_filler(message);
    let source = if stripped.split_whitespace().next().is_some() {
        stripped
    } else {
        message.trim().to_string()
    };

    let words: Vec<&str> = source.split_whitespace().collect();
    if words.is_empty() {
        return "New Chat".to_string();
    }
    let first: String = words
        .iter()
        .take(MAX_WORDS)
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    if first.chars().count() > MAX_CHARS {
        let s: String = first.chars().take(MAX_CHARS - 3).collect();
        format!("{}...", s.trim_end())
    } else if words.len() > MAX_WORDS {
        format!("{first}...")
    } else {
        first
    }
}

/// Expand the request's `project_root` (handles `~`, `~/...`, empty) into an
/// absolute filesystem path.
///
/// Every handler that keys server state by project root must go through this —
/// the pending-plan map is keyed by the resolved root, so a handler comparing
/// the raw request string (e.g. the `~/OneDrive - Marine Thinking` symlink the
/// UI stores) would never find the entry `/api/chat` wrote under the
/// canonicalized path.
pub(super) fn resolve_request_root(req_root: &str) -> PathBuf {
    // Empty and bare `~` default to cwd without a home; `~/…` keeps its tail.
    let path = if req_root.is_empty() { "~" } else { req_root };
    let home = dirs::home_dir().unwrap_or_else(|| {
        if path == "~" {
            std::env::current_dir().unwrap_or_default()
        } else {
            PathBuf::new()
        }
    });
    let expanded = crate::util::expand_tilde(path.as_ref(), Some(&home));
    crate::util::resolve_path(&expanded)
}

/// The folder a turn works in: the session's own, else the request's, else
/// where a new session like it starts (a skill's folder, or the default
/// workspace). The session's folder is set when it is made and moved only by
/// a `cd`; a surface's idea of it (a project picked for another session, or
/// none while a page still connects) never overrides it — else the first Bash
/// would report that folder as a `cd` and bind the session to it.
fn turn_root(
    meta: Option<&crate::state_fs::sessions::SessionMeta>,
    req: &ChatRequest,
    skill: Option<&crate::engine::skill::Skill>,
) -> PathBuf {
    if let Some(meta) = meta {
        return resolve_request_root(&meta.cwd);
    }
    if !req.project_root.trim().is_empty() {
        return resolve_request_root(&req.project_root);
    }
    match skill {
        Some(s) => s.working_dir(),
        None => crate::util::resolve_path(&crate::paths::ensure_default_workspace()),
    }
}

/// A fresh session id, for a request that sent none.
fn new_session_id() -> String {
    let now = crate::util::now_ts_secs();
    format!("sess-{}-{}", now, &uuid::Uuid::new_v4().to_string()[..8])
}

/// Ensure a session exists for this request. Creates `new_id` (from
/// [`new_session_id`]) when none was sent; otherwise inserts the requested id
/// into the session store if it isn't there yet so the Web UI can list it.
/// Returns the resolved session id. `words` is the message without the
/// `@name` that addressed it — what a title is made from.
async fn ensure_session(
    state: &Arc<ServerState>,
    req: &ChatRequest,
    project_root_str: &str,
    (session_creator, members): (&str, &[crate::state_fs::sessions::SessionMember]),
    words: &str,
    new_id: String,
) -> Option<String> {
    let global_sessions = &state.manager.global_sessions;
    let now = crate::util::now_ts_secs();
    let title = auto_session_title(words);

    let (project, project_name) = crate::state_fs::sessions::project_of(project_root_str);
    let make_meta = |id: String| crate::state_fs::sessions::SessionMeta {
        runtime: Default::default(),
        parent_session_id: None,
        id,
        title: title.clone(),
        created_at: now,
        updated_at: 0,
        skill: req.skill_name.clone(),
        creator: session_creator.into(),
        cwd: project_root_str.to_string(),
        project: project.clone(),
        project_name: project_name.clone(),
        mission_id: req.mission_id.clone(),
        agents: members.to_vec(),
        legacy: Default::default(),
        user_id: req.user_id.clone(),
        // Stamped by the store as the session is made.
        mac_account: None,
        compact_threshold: None,
        compact_focus: None,
        // The title here is already derived from the user message via
        // `auto_session_title`, so it's a real title — lock it.
        title_locked: true,
        withheld_tools: Vec::new(),
        model_fallback: None,
        effort: None,
        talk_mode: None,
        params: Default::default(),
    };

    if let Some(sid) = req.session_id.clone() {
        let exists = matches!(global_sessions.get_session_meta(&sid), Ok(Some(_)));
        if !exists {
            let _ = global_sessions.add_session(&make_meta(sid.clone()));
        } else {
            maybe_auto_rename(state, &sid, words).await;
        }
        return Some(sid);
    }

    let _ = global_sessions.add_session(&make_meta(new_id.clone()));
    let _ = state.events_tx.send(ServerEvent::SessionCreated {
        session_id: new_id.clone(),
        title,
        creator: session_creator.into(),
        project: project.clone(),
        project_name: project_name.clone(),
        skill: req.skill_name.clone(),
        mission_id: req.mission_id.clone(),
    });
    Some(new_id)
}

/// If the session was created with a placeholder title (UI's time-based
/// "Chat May 22, 3:20 PM" or "New Chat"), replace it with a title derived
/// from the user's first substantive message and lock it. `words` comes
/// without the `@name` that addressed it ([`leading_mention`]).
///
/// Best-effort: any read/write failure is swallowed — chat must not block
/// on a cosmetic rename.
async fn maybe_auto_rename(state: &Arc<ServerState>, session_id: &str, words: &str) {
    let store = &state.manager.global_sessions;
    let Ok(Some(meta)) = store.get_session_meta(session_id) else {
        return;
    };
    if meta.title_locked || words.trim().is_empty() {
        return;
    }
    let new_title = auto_session_title(words);
    if new_title == meta.title {
        return;
    }
    if store.rename_session(session_id, &new_title).is_ok() {
        let _ = state.events_tx.send(ServerEvent::StateUpdated);
    }
}

/// A surface's id for its message bubble, as kept on the saved row: a short
/// token (letters, digits, `-`, `_`), or nothing.
pub(crate) fn client_id_of(raw: &str) -> Option<String> {
    let id = raw.trim();
    let ok = !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    ok.then(|| id.to_string())
}

/// Who a message goes to, and its words: a leading `@name` naming an agent
/// by id or declared alias (`@银月`, [`leading_mention`]); else the agent
/// the request names; else the session's default responder. The bool says
/// the message addressed its agent — one not seated yet joins for good. An
/// internal agent (the memory keeper) is no one a person talks with: a page
/// that names one names nobody.
async fn route_target(
    state: &Arc<ServerState>,
    req: &ChatRequest,
    root: &Path,
    members: &[crate::state_fs::sessions::SessionMember],
) -> (String, String, bool) {
    let names = state.manager.mention_names(root).await;
    if let Some((agent_id, body)) = leading_mention(&req.message, &names) {
        return (agent_id, body.to_string(), true);
    }
    let named = req.agent_id.trim().to_lowercase();
    let internal = match state.manager.agents.find(root, &named).await {
        Ok(Some(agent)) => agent.spec.internal && req.sender.is_none(),
        _ => false,
    };
    if !named.is_empty() && !internal {
        return (named, req.message.clone(), true);
    }
    (
        super::members::default_responder(members),
        req.message.clone(),
        false,
    )
}

/// Whether the turn running in `session` holds its reply for the finalizer.
fn held_turn_running(session: &str) -> bool {
    crate::server::resident::running_origin(session).is_some_and(|o| o.held())
}

/// A person outranks anything the engine started: their message ends a held
/// turn running in `session` — what it says is dropped, and it is cancelled,
/// again and again until it has unwound (its run record may not exist yet).
/// What the turn carried is kept as on any unpublished return: a condition
/// stays untold, a rode fault is held, a routine herald is dropped. The
/// message waits only for that unwinding, then runs as its own person turn.
/// A live talk is never ended so: the message is answered beside it.
fn end_held_turn(state: &Arc<ServerState>, session: &str) {
    if !crate::server::resident::end_held_turns(session) {
        return;
    }
    let (state, session) = (state.clone(), session.to_string());
    tokio::spawn(async move {
        for _ in 0..100 {
            let runs = state
                .manager
                .list_agent_runs(&std::path::PathBuf::new(), Some(&session))
                .await
                .unwrap_or_default();
            // The held turn's record is dropped before the turn lock is, and
            // the next turn begins only under the lock: a held turn still
            // recorded after the listing means every run listed is its own.
            if !held_turn_running(&session) {
                return;
            }
            for run in runs.iter().filter(|r| {
                r.parent_run_id.is_none()
                    && r.status == crate::engine::agent::AgentRunStatus::Running
            }) {
                let _ = state.manager.cancel_run_tree(&run.run_id).await;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        tracing::warn!(
            "[yinyue] session {session}: the held turn did not unwind after 100 cancels; the person's message will run when it ends"
        );
    });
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

/// When the agent is busy, enqueue this turn and broadcast the queue update.
/// Returns the queued item (if any), and whether the running turn may take
/// it in at its next step (see [`busy_message`]); otherwise the spawned task
/// dequeues it once the turn lock is its. `sent`: the message as sent, its
/// pictures, and the place it was sent from as a page is told it
/// (`turn_place::told_place`; `None` outside a day).
pub(crate) async fn enqueue_if_busy(
    state: &Arc<ServerState>,
    was_busy: bool,
    effective_session_id: &str,
    target_id: &str,
    clean_msg: &str,
    sent: (&str, &[String], Option<String>),
    heard: bool,
    queue: Meets,
) -> Option<(QueuedChatItem, bool)> {
    if !was_busy {
        return None;
    }
    let busy = busy_message(queue);
    let joins = busy == BusyMessage::JoinTurn;
    let item = QueuedChatItem {
        id: format!(
            "{}-{}",
            crate::util::now_ts_ms(),
            state.queue_seq.fetch_add(1, Ordering::Relaxed)
        ),
        agent_id: target_id.to_string(),
        session_id: effective_session_id.to_string(),
        preview: queue_preview(clean_msg),
        timestamp: crate::util::now_ts_secs(),
        // Steer means now (`fold.rs`); the chat hides it while a question
        // is open, and the engine refuses it then.
        steerable: busy != BusyMessage::WaitForEnd,
        place: sent.2,
        text: sent.0.to_string(),
        images: sent.1.to_vec(),
        heard,
    };

    let key = queue_key(effective_session_id, target_id);
    {
        let mut guard = state.queued_chats.lock().await;
        guard.entry(key.clone()).or_default().push(item.clone());
    }
    emit_queue_updated(state, effective_session_id, target_id).await;
    Some((item, joins))
}

/// The session queued message `queued_id` waits in, while it waits.
pub(crate) async fn queued_session(state: &Arc<ServerState>, queued_id: &str) -> Option<String> {
    let guard = state.queued_chats.lock().await;
    let item = guard.values().flatten().find(|item| item.id == queued_id)?;
    Some(item.session_id.clone())
}

/// Whether the session a queued message waits in has a question open
/// (AskUser or a permission prompt, its subagents' too): Steer then waits.
pub(crate) async fn question_open_for_queued(state: &Arc<ServerState>, queued_id: &str) -> bool {
    let session = {
        let guard = state.queued_chats.lock().await;
        let item = guard.values().flatten().find(|item| item.id == queued_id);
        let Some(item) = item else {
            return false;
        };
        item.session_id.clone()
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
pub(crate) async fn mark_steered(state: &Arc<ServerState>, queued_id: &str) {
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
/// neither. `client_id` is the row's mark, if any.
///
/// The queue map is the authority on whether the message should still run:
/// a remove (`/api/queue/remove`) or a run-cancel drains it while this
/// message's task is parked on the engine lock. Returns false when the item
/// is gone by the time the lock is held — the caller must drop the turn,
/// not run a message the user watched disappear.
pub(crate) async fn dequeue_and_emit(
    state: &Arc<ServerState>,
    events_tx: &crate::engine::event_bus::EventBus,
    queued_id: &str,
    session_id: &str,
    target_id: &str,
    (from_id, client_id): (&str, Option<&str>),
    clean_msg: &str,
    response_session_id: Option<&str>,
    via: Option<&str>,
    via_note: Option<&str>,
    images: &[String],
) -> bool {
    let key = queue_key(session_id, target_id);
    let shown = persist_then_dequeue(&state.queued_chats, &key, queued_id, |heard| {
        persist_and_emit_with_images(
            &state.manager.global_sessions,
            events_tx,
            target_id,
            (from_id, target_id, clean_msg),
            response_session_id,
            false,
            client_id,
            (via, via_note),
            images,
            heard,
        )
    })
    .await;
    if shown {
        emit_queue_updated(state, session_id, target_id).await;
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

/// Where the model a turn asks for comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TurnModel {
    /// The surface's picker — kept as the member's model once it runs.
    Request(String),
    /// The model the session keeps for the member.
    Member(String),
    /// The companion's own setting (`pet.model`).
    Pet(String),
    /// Nothing asked: the agent's own default.
    Default,
}

impl TurnModel {
    fn id(&self) -> Option<&str> {
        match self {
            TurnModel::Request(m) | TurnModel::Member(m) | TurnModel::Pet(m) => Some(m),
            TurnModel::Default => None,
        }
    }
}

/// The model `target`'s turn asks for. The request's model is the picker's,
/// which shows the member the surface answers with by default — a message
/// addressed to another member runs on that member's own model.
pub(super) fn turn_model(
    req_model: Option<&str>,
    target: &str,
    members: &[crate::state_fs::sessions::SessionMember],
    pet_model: Option<String>,
) -> TurnModel {
    let req_model = req_model.map(str::trim).filter(|m| !m.is_empty());
    if let Some(m) = req_model {
        if target == super::members::default_responder(members) {
            return TurnModel::Request(m.to_string());
        }
    }
    if let Some(m) = members
        .iter()
        .find(|m| m.id == target)
        .and_then(|m| m.model.clone())
    {
        return TurnModel::Member(m);
    }
    if super::members::is_companion(target) {
        if let Some(m) = pet_model {
            return TurnModel::Pet(m);
        }
    }
    TurnModel::Default
}

/// Set the engine's model for this turn by the one rule
/// (`model_choice::resolve`), against the agent's own default. `asker` is
/// the turn's policy's (`SessionPolicy::asker`): a room's guest runs only
/// the room's `shared_models`, a household person only the models they were
/// given. The picker's model is
/// kept as the member's once it runs — in the day's session it is for the
/// turn alone ([`turn_only`]); a kept or picked model that is replaced is
/// cleared, so the member stops asking for it.
///
/// The app's standing model occupies the frontmatter slot in `AgentManager`;
/// explicit request and session picks still win. A blocked app supplies none.
pub(super) async fn resolve_effective_model(
    engine: &mut crate::engine::AgentEngine,
    asker: crate::engine::model_choice::Asker<'_>,
    asked: &TurnModel,
    (session_id, member): (Option<&str>, &str),
    manager: &Arc<AgentManager>,
    app: Option<&str>,
) {
    use crate::engine::model_choice::{self, Rule};
    let may_switch = engine.switching(session_id).session_allows();
    let standing = super::members::app_standing_model(manager, app, member, may_switch).await;
    let choice = model_choice::resolve(
        &engine.model_manager,
        asked.id(),
        standing.as_deref().unwrap_or(&engine.default_model_id),
        Rule { asker, may_switch },
    );
    let place = format!("session '{}', {member}", session_id.unwrap_or("?"));
    engine.run_on(&choice, &place).await;
    let Some(sid) = session_id else {
        return;
    };
    if matches!(asked, TurnModel::Request(_)) && turn_only(manager, sid) {
        return;
    }
    match asked {
        TurnModel::Request(_) if choice.is_asked() => {
            let live = Some(choice.model().to_string());
            super::members::set_model(manager, sid, member, live).await;
        }
        TurnModel::Request(_) | TurnModel::Member(_) if choice.clears_pin() => {
            super::members::set_model(manager, sid, member, None).await;
        }
        _ => {}
    }
}

/// The member's own model for a turn nobody asked a model for — the kept
/// one (the picker's), else the companion's Pet one, else the agent's
/// default — by [`resolve_effective_model`], with the asker the engine's
/// policy names. What a chat turn without a picked model does; a light reply
/// and an approved plan's run do the same.
pub(super) async fn choose_members_model(
    engine: &mut crate::engine::AgentEngine,
    ctx: &ChatRunCtx,
) {
    let sid = ctx.session_id.as_deref().unwrap_or("default");
    let members = super::members::of_session(&ctx.manager, sid).await;
    let pet = ctx.manager.get_config_snapshot().await.pet;
    let asked = turn_model(
        None,
        &ctx.agent_id,
        &members,
        crate::server::resident::resolve_pet_model(&pet.model),
    );
    // A guest's session keeps to the models the room shares here too.
    let by = engine.asked_by();
    let app = ctx
        .place
        .skill
        .as_deref()
        .filter(|name| ctx.policy.is_skill_allowed(name));
    resolve_effective_model(
        engine,
        by.asker(),
        &asked,
        (Some(sid), &ctx.agent_id),
        &ctx.manager,
        app,
    )
    .await;
}

/// In the day's session (setting on) a model sent with a message is for
/// that turn alone: the member keeps one model for the day, set only by the
/// picker (`PATCH /api/sessions`), so a page opened earlier, or one that
/// pins its app's model, never moves the other pages onto its own.
fn turn_only(manager: &AgentManager, session_id: &str) -> bool {
    manager.daily_session() && crate::server::day_session::is_day(session_id)
}

/// The spec of a turn a person typed into `session_id` (its meta read after
/// it changed hands, `hands::take_over`): the session's preset, typed by `policy`, its memory that
/// of who the turn belongs to (`turn_place::turn_creator`), at no more than
/// the level its request was judged at (`ChatRequest::level`).
pub(crate) fn typed_spec(
    state: &Arc<ServerState>,
    session_id: &str,
    engine: &crate::engine::AgentEngine,
    policy: &crate::engine::session_policy::SessionPolicy,
    (turn_owner, level): (&str, Option<crate::engine::permission::PermissionMode>),
) -> crate::engine::session_spec::SessionSpec {
    use crate::engine::session_spec::{Memory, SessionSpec};
    let meta = state
        .manager
        .global_sessions
        .get_session_meta(session_id)
        .ok()
        .flatten();
    let base = match meta {
        Some(meta) => SessionSpec::of(&meta),
        None => SessionSpec::unclaimed(engine.session_spec().creator.clone()),
    };
    base.typed(policy.clone(), Memory::of_turn(turn_owner), level)
}

/// Route the turn to one of three flows in order: slash-command skill
/// dispatch, user-defined trigger prefix match, or the structured agent
/// loop. The first match wins.
async fn dispatch_turn(
    ctx: &ChatRunCtx,
    engine: &mut crate::engine::AgentEngine,
    manager: &Arc<AgentManager>,
    clean_msg: &str,
) {
    // Her voice is hers to switch: before she is met there is none to switch.
    let voice = crate::server::api::yinyue::voice_command(clean_msg)
        .filter(|_| manager.agent_present(crate::engine::agent::COMPANION_AGENT_ID));
    if let Some(muted) = voice {
        let line = crate::server::api::yinyue::run_voice_command(&ctx.state, muted).await;
        let _ = ctx.events_tx.send(ServerEvent::Message {
            from: "system".to_string(),
            to: "user".to_string(),
            content: line.to_string(),
            session_id: ctx.session_id.clone(),
            run_id: None,
            parent_agent_id: None,
            client_id: None,
            via: None,
            via_note: None,
            images: Vec::new(),
            offers: Vec::new(),
        });
        return;
    }
    if clean_msg.trim_start().starts_with('/') {
        run_skill_dispatch(ctx, engine).await;
        return;
    }
    if let Some((skill_name, remaining)) = manager.skills.match_trigger(clean_msg).await {
        run_trigger_dispatch(ctx, engine, &skill_name, &remaining).await;
        return;
    }
    run_structured_loop(ctx, engine).await;
}

/// The shared turn-core: rehydrate history after a restart, activate any
/// session-bound skill, then dispatch. Both the Web-UI `chat_handler` and
/// Yinyue's reaction/avatar path call this, so they get identical persistence,
/// auto-recall, capture, and compaction. Everything that differs between Ling
/// and Yinyue lives in the `ChatRunCtx` (agent, session id, policy) and in how
/// the caller sources the message and consumes the reply.
///
/// `max_live_msgs` caps how many recent messages stay in the live prompt before
/// the turn runs (`None` = no cap, the normal case for user sessions). Yinyue
/// passes a small cap: her one rolling session would otherwise carry a whole
/// day of accumulated turns + stale recall blocks into every quick reply, making
/// each turn re-process a huge, ever-growing context. Her older context lives on
/// disk and in recalled memory, so trimming the prompt costs nothing she can't
/// recall — and keeps every turn fast. The cap is kept in chunks (up to half
/// again over it between cuts, [`trim_live_history`]) so the prompt cache holds.
/// Re-bind the session's mission context (session meta `mission_id`) so a
/// turn nobody typed, told in a mission's own session, sees what the mission
/// run saw: the mission body via `active_mission`, its allowed-tools, and the
/// mission prompt profile. The scheduler sets all of this on the engine it
/// dispatches, but that engine is in-memory, gone after a restart. A line a
/// person types there is not the mission's: the session is theirs by then
/// (`session_spec::hands`), and no mission is in charge of it.
async fn apply_session_bound_mission(engine: &mut crate::engine::AgentEngine, ctx: &ChatRunCtx) {
    if engine.runs_mission() {
        return;
    }
    let Some(sid) = ctx.session_id.as_deref() else {
        return;
    };
    let mission_id = match ctx.manager.global_sessions.get_session_meta(sid) {
        Ok(meta) => meta
            .filter(|m| preset_of(m) == Preset::Mission)
            .and_then(|m| m.mission_id),
        Err(e) => {
            tracing::warn!("Failed to read session meta for {}: {}", sid, e);
            return;
        }
    };
    let Some(mission_id) = mission_id else {
        return;
    };
    let mission = ctx
        .manager
        .missions
        .reload_one(&mission_id)
        .or_else(|| ctx.manager.missions.get_mission(&mission_id).ok().flatten());
    let Some(mission) = mission else {
        tracing::warn!("Session {} bound to unknown mission '{}'", sid, mission_id);
        return;
    };
    tracing::info!("Session-bound mission activated: {}", mission_id);
    crate::extensions::missions::enter::enter_mission(
        engine,
        &mission,
        &ctx.manager.missions,
        &ctx.manager.skills,
    )
    .await;
}

/// Who chooses a session turn's model (`run_session_turn`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModelBy {
    /// The door chose it before the turn, by its own rule: a person's chat
    /// (the picker's model, its kept-model rules) and her turn (her
    /// preparation, `prepare_her_engine`).
    TheDoorBeforeTheTurn,
    /// The turn core chooses the member's own model right after the
    /// entrance, as a chat turn with no picked model does
    /// (`choose_members_model`): a task's end and a delivered message.
    TheMembersKeptModel,
}

pub(crate) async fn run_session_turn(
    ctx: &ChatRunCtx,
    engine: &mut crate::engine::AgentEngine,
    manager: &Arc<AgentManager>,
    max_live_msgs: Option<usize>,
    (live_state, model_by): (LiveState, ModelBy),
) {
    ctx.start.stand_for_reads(engine);
    // Its place is the running one while it runs, unless whoever took the
    // turn lock for it kept it already.
    let _mark = match ctx.session_id.as_deref() {
        Some(sid) => super::turn_place::mark_turn(manager, sid, ctx.start.side(), &ctx.place),
        None => None,
    };
    // A person's turn of the text side is recorded here, for a restart's
    // plan; one the engine started was recorded when it took the turn lock,
    // and a live talk as it took the floor (`SideFacts`).
    let on_record_now = ctx.start.side().facts().on_record_as_it_runs;
    let _origin = ctx
        .session_id
        .as_deref()
        .filter(|_| on_record_now)
        .and_then(|sid| crate::server::resident::RunningOrigin::in_turn(sid, ctx.start.origin()));
    // The turn's own settings, its session on the tools, its seat and the
    // session's withheld tools, by the one entrance; what closes the turn
    // names this turn's run, never the last one's.
    engine
        .open_session_turn(SessionTurn {
            manager,
            session: ctx.session_id.as_deref(),
            settings: ctx.start.settings(ctx.turn.clone()),
            session_on_tools: SessionOnTools::Bound,
            // A person's chat and her turn read the live state at their own
            // doors, where they choose the model (`ReadAtTheDoor`); a task's
            // end and a delivered message read it here, and choose none.
            live_state,
            model: ModelStep::ChosenByTheDoor,
            seat: turn_seat(ctx).await,
        })
        .await;
    if model_by == ModelBy::TheMembersKeptModel {
        choose_members_model(engine, ctx).await;
    }
    match ctx.start.driver() {
        Driver::Typed => run_typed(ctx, engine, manager, max_live_msgs).await,
        // Its service keeps the talk, on the voice's own engine: no thread
        // to bring up to date or make room in before the first word. What
        // was said is on file as the voice's rows, which the text side's next
        // sync appends (`thread::sync`), and its next typed turn compacts if due.
        Driver::LiveVoice => {
            super::turn_place::bind_turn_place(engine, ctx).await;
            crate::server::live_talk::serve(ctx, engine).await;
        }
    }
    engine.end_turn();
    ctx.start.stand_down(engine);
}

/// A typed turn inside its opened session turn: the thread, the place, and
/// the model's own loop.
async fn run_typed(
    ctx: &ChatRunCtx,
    engine: &mut crate::engine::AgentEngine,
    manager: &Arc<AgentManager>,
    max_live_msgs: Option<usize>,
) {
    super::thread::sync(engine, ctx).await;
    // After the sync (and before this turn's user message + fresh recall
    // are pushed), the buffer holds only completed prior turns — safe to
    // trim.
    trim_capped(engine, max_live_msgs);
    super::turn_place::bind_turn_place(engine, ctx).await;
    apply_session_bound_mission(engine, ctx).await;
    // The thread outgrew the smallest member's window: one summary for
    // every member, then this member's thread from it on.
    if super::compact_rows::compact_if_due(engine, ctx).await {
        trim_capped(engine, max_live_msgs);
    }
    dispatch_turn(ctx, engine, manager, &ctx.clean_msg).await;
}

/// Her words at a table that isn't her own thread go to her stage too —
/// heard only when the page of the turn's place is not the one in front.
fn hear_her_at_table(
    state: &Arc<ServerState>,
    engine: &crate::engine::AgentEngine,
    ctx: &ChatRunCtx,
    session_id: &str,
) {
    if super::members::is_companion(&ctx.agent_id)
        && !crate::server::resident::is_own_session(session_id)
    {
        let reply = engine
            .last_assistant_text
            .clone()
            .map(|t| crate::server::resident::Turned::of(t, ctx.start.origin()));
        if let Some(answer) = reply.and_then(|r| r.answer()) {
            let at = crate::server::api::yinyue::SaidAt {
                session: Some(session_id),
                app: ctx.place.skill.as_deref(),
                ..Default::default()
            };
            crate::server::resident::speak_reply(state, answer, at);
        }
    }
}

/// Keep a capped session's live thread near its cap (`trim_live_history`),
/// never opening on a tool result whose call was cut away. Kept world
/// blocks are not messages and do not count toward the cap.
fn trim_capped(engine: &mut crate::engine::AgentEngine, cap: Option<usize>) {
    if let Some(cap) = cap {
        super::thread::trim(engine, cap);
    }
}

/// Where this member sits this turn (`members::seat_of`): at the session's
/// lead's table when that is someone else, or as the lead itself.
pub(super) async fn seat_member(engine: &mut crate::engine::AgentEngine, ctx: &ChatRunCtx) {
    if let Seat::At(lead) = turn_seat(ctx).await {
        engine.seat_at(lead);
    }
}

/// [`seat_member`]'s seat, for the turn entrance: a turn with no session
/// sets none.
pub(super) async fn turn_seat(ctx: &ChatRunCtx) -> Seat {
    let Some(sid) = ctx.session_id.as_deref() else {
        return Seat::NoSession;
    };
    let members = super::members::of_session(&ctx.manager, sid).await;
    Seat::At(
        super::members::seat_of(
            &ctx.manager,
            &ctx.root,
            &members,
            &ctx.agent_id,
            sid,
            &ctx.place,
        )
        .await,
    )
}

/// Keep a capped session's live history near `cap` messages — in chunks.
/// Trimming a message or two from the front every turn would give each
/// request a new beginning and the provider's prompt cache nothing to match;
/// letting it grow half a cap past before cutting back to `cap` keeps the
/// prefix the same for several turns between cuts.
#[cfg(test)]
fn trim_live_history<T>(history: &mut Vec<T>, cap: usize) {
    trim_live_history_by(history, cap, |_| true);
}

/// [`trim_live_history`], counting only the entries `counts` names: the cut
/// leaves `cap` of them, and whatever lies among them.
pub(super) fn trim_live_history_by<T>(
    history: &mut Vec<T>,
    cap: usize,
    counts: impl Fn(&T) -> bool,
) {
    let counted: Vec<usize> = (0..history.len())
        .filter(|&i| counts(&history[i]))
        .collect();
    if counted.len() > cap + cap / 2 {
        let keep_from = counted[counted.len() - cap];
        history.drain(0..keep_from);
    }
}

/// Where a chat turn comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TurnOrigin {
    /// Someone sent it — the user at a surface, or an agent relayed in.
    Person,
    /// A message kept in a restart's plan, sent again by an engine that
    /// outlived the restart (`admission::thaw`). It stamps no presence and
    /// waits behind the turn running, never interrupting it.
    Resumed,
    /// An interactive request admitted at this machine.
    LocalPerson,
    /// Ling speaks first: her greeting or a starter tip
    /// (`server::ling_events::speak` alone). No one typed it, so it stamps no
    /// presence and waits behind the turn running.
    LingsEvent,
}

/// Where a chat message came from, for the usage count: this Mac's own page,
/// a paired phone (its token, or the tunnel naming it), or any other door.
fn turn_surface(
    peer: std::net::SocketAddr,
    headers: &axum::http::HeaderMap,
    origin: TurnOrigin,
) -> crate::telemetry::Surface {
    use crate::telemetry::Surface;
    if matches!(
        crate::memory_host::caller::resolve(peer.ip(), headers),
        crate::memory_host::caller::Caller::Phone(_)
    ) {
        return Surface::Phone;
    }
    match origin {
        TurnOrigin::LocalPerson => Surface::MacUi,
        TurnOrigin::Person | TurnOrigin::Resumed | TurnOrigin::LingsEvent => Surface::Other,
    }
}

pub(crate) async fn chat_handler(
    State(state): State<Arc<ServerState>>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: axum::http::HeaderMap,
    Json(mut req): Json<ChatRequest>,
) -> axum::response::Response {
    req.level = Some(crate::server::api::pair::caller_level(&headers));
    req.approval_device = crate::server::api::pair::caller_device(&headers);
    // What was not heard is told only of a line said aloud.
    if req.unheard.is_some() && !req.heard {
        let body = serde_json::json!({"error": "unheard_without_heard"});
        return (StatusCode::BAD_REQUEST, Json(body)).into_response();
    }
    let origin = if crate::server::api::ling_mem_connect::is_at_this_mac(peer, &headers)
        && crate::memory_host::caller::token_from_headers(&headers).is_none()
    {
        TurnOrigin::LocalPerson
    } else {
        TurnOrigin::Person
    };
    // A person's chat message, counted by where it came from (the digest's
    // `use.chat.turn.<surface>`). Only this door: the avatar's door, missions
    // and the engine's own starts are not a person at a surface.
    crate::telemetry::global().used("chat", "turn", turn_surface(peer, &headers, origin));
    start_turn(state, req, origin).await
}

/// The person's words to `agent_id` in an existing session, said somewhere
/// else (to her avatar while an app chat holds her): a message there like
/// one typed into that chat. False when the session is unknown.
pub(crate) async fn say_in_session(
    state: Arc<ServerState>,
    session_id: &str,
    agent_id: &str,
    text: &str,
) -> bool {
    turn_in_session(state, session_id, agent_id, text.to_string()).await
}

/// A turn for `agent_id` in an existing session, through the chat pipeline.
async fn turn_in_session(
    state: Arc<ServerState>,
    session_id: &str,
    agent_id: &str,
    message: String,
) -> bool {
    let Ok(Some(meta)) = state.manager.global_sessions.get_session_meta(session_id) else {
        return false;
    };
    let req = ChatRequest {
        project_root: meta.cwd,
        agent_id: agent_id.to_string(),
        session_id: Some(session_id.to_string()),
        ..ChatRequest::saying(&message)
    };
    start_turn(state, req, TurnOrigin::Person).await;
    true
}

/// The reply to a message no turn was run for: the addressed agent is kept
/// away by the session's skill (`absent`, `place.<agent>.absent_until`), or
/// can't answer in this session at all (`unavailable`). Nothing was kept.
fn refused_reply(
    status: &str,
    session_id: Option<&str>,
    agent_id: &str,
) -> axum::response::Response {
    Json(serde_json::json!({
        "status": status,
        "session_id": session_id,
        "agent_id": agent_id,
    }))
    .into_response()
}

/// Why no turn runs for a message to `target` in `session_id`: the
/// companion can't come (a proxy-room consumer's session — her turn would
/// answer with the owner's memory — or the pet is off), or the session's
/// skill keeps the agent away for now (`absent`). `None`: the turn runs.
/// `place`: the turn's, whose skill's gate decides who is there — `None`
/// for a session this request is about to make, where only the machine's
/// presence counts.
async fn refusal(
    state: &Arc<ServerState>,
    target: &str,
    (session_id, place): (&str, Option<&crate::engine::turn_place::TurnPlace>),
    (user_type, user_id): (&str, Option<&str>),
) -> Option<&'static str> {
    if super::members::is_companion(target) && !crate::server::resident::is_own_session(session_id)
    {
        let owner = user_type == super::types::default_user_type();
        let pet_on = state.manager.get_config_snapshot().await.pet.enabled;
        if !(owner && pet_on) {
            return Some("unavailable");
        }
    }
    // The skill's gate is read as the asker reaches the app.
    let asker = crate::server::people::household_person(user_type, user_id)
        .unwrap_or_else(crate::server::person::owner);
    super::presence::absent_at(&state.manager, place, target, &asker)
        .await
        .then_some("absent")
}

/// A message kept in a restart's plan, sent again as it came to `session`
/// and `agent` if this engine outlives the restart.
pub(crate) fn resend_chat(
    state: Arc<ServerState>,
    req: &ChatRequest,
    session: &str,
    agent: &str,
) -> crate::server::admission::Resend {
    let mut req = req.clone();
    req.session_id = Some(session.to_string());
    req.agent_id = agent.to_string();
    Box::new(move || {
        Box::pin(async move {
            start_turn(state, req, TurnOrigin::Resumed).await;
        })
    })
}

/// Choose the receiving session before keeping any words. An app's new chat
/// may join the person's day (`day_session`).
async fn route_chat_session(
    state: &Arc<ServerState>,
    mut req: ChatRequest,
) -> Result<ChatRequest, crate::server::person::Refused> {
    use crate::server::day_session as day;
    use crate::server::person::{Person, Refused};

    let person = Person::from_wire(req.user_id.as_deref());
    let meta = req.session_id.as_deref().and_then(|sid| {
        state
            .manager
            .global_sessions
            .get_session_meta(sid)
            .ok()
            .flatten()
    });
    if meta.as_ref().is_some_and(|m| m.is_old_claude()) {
        return Ok(req);
    }
    let app = req
        .skill_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    // A day is its own person's: a request naming another's lands in its own.
    let someone_elses = req
        .session_id
        .as_deref()
        .is_some_and(|sid| !day::may_enter(sid, &person));
    if someone_elses {
        req.session_id = day::day_for(&state.manager, &person, app).await;
        return Ok(req);
    }
    let joins = day::takes_new_chat(app, false, false, req.user_type != "consumer");
    if req.session_id.is_none() && req.mission_id.is_none() && joins {
        req.session_id = day::day_for(&state.manager, &person, app).await;
    }
    Ok(req)
}

/// The person did something here: a message, or a word in a live talk.
pub(crate) fn person_is_here(state: &ServerState) {
    // Any user chat turn stamps the quiet clock — background mission work
    // (catch-up, deferrable cron fires) waits for a quiet window instead of
    // competing with the user for the model. See quiet_for_background.
    state.last_user_turn_at.store(
        crate::util::now_ts_secs(),
        std::sync::atomic::Ordering::Relaxed,
    );
    // And it stamps presence. The beat that feeds presence comes from browser
    // surfaces only, so a turn typed anywhere else — a skill page, the phone —
    // read as "away" and Yinyue heralded "their reply is ready" at somebody
    // watching it arrive.
    state.manager.mark_user_turn_presence();
}

/// Where a person's turn stands, once everything asked at its door has said
/// yes. Nothing of it is kept yet.
pub(crate) struct Stood {
    /// The request as routed: its session may be another than the page named.
    pub(crate) req: ChatRequest,
    pub(crate) meta: Option<crate::state_fs::sessions::SessionMeta>,
    /// The page's app, else the session's own.
    pub(crate) place: crate::engine::turn_place::TurnPlace,
    /// Whose the turn is (`turn_place::turn_creator`).
    pub(crate) creator: &'static str,
    pub(crate) members: Vec<crate::state_fs::sessions::SessionMember>,
    pub(crate) root: PathBuf,
    pub(crate) agent_id: String,
    /// The message without the `@name` it opens with.
    pub(crate) words: String,
    pub(crate) addressed: bool,
    pub(crate) sid: String,
    /// The line takes a run's session over as its turn starts (`hands`).
    pub(crate) takes_over: bool,
}

/// Why a person's turn does not start.
pub(crate) enum TurnedAway {
    NotTheirs(crate::server::person::Refused),
    /// An old Claude session takes no turn (`server::old_claude`).
    OldClaude,
    /// A fact the page says in its own words.
    With {
        status: &'static str,
        session_id: Option<String>,
        agent_id: String,
    },
    NoAgent,
}

impl IntoResponse for TurnedAway {
    fn into_response(self) -> axum::response::Response {
        match self {
            Self::NotTheirs(why) => (StatusCode::FORBIDDEN, Json(why.body())).into_response(),
            Self::OldClaude => {
                (StatusCode::GONE, crate::server::old_claude::READ_ONLY).into_response()
            }
            Self::With {
                status,
                session_id,
                agent_id,
            } => refused_reply(status, session_id.as_deref(), &agent_id),
            Self::NoAgent => StatusCode::NOT_FOUND.into_response(),
        }
    }
}

/// The door of a person's turn, typed or spoken: the session it belongs in,
/// where it stands, who answers, and every reason it may not start.
pub(crate) async fn stand(
    state: &Arc<ServerState>,
    req: ChatRequest,
    origin: TurnOrigin,
) -> Result<Stood, TurnedAway> {
    // A message sent again from a restart's plan was routed when it came: it
    // goes to that session, whoever this Mac stands as now.
    let routed = match origin {
        TurnOrigin::Resumed => Ok(req),
        _ => route_chat_session(state, req).await,
    };
    let req = routed.map_err(TurnedAway::NotTheirs)?;

    let meta = req.session_id.as_deref().and_then(|sid| {
        state
            .manager
            .global_sessions
            .get_session_meta(sid)
            .ok()
            .flatten()
    });
    // An old Claude session takes no turn (`server::old_claude`).
    if meta.as_ref().is_some_and(|m| m.is_old_claude()) {
        return Err(TurnedAway::OldClaude);
    }
    // A person's own line in a run's session is Ling's: from here on the
    // session is read as theirs (`hands`, which alone decides it).
    let theirs = req.sender.is_none() && origin != TurnOrigin::LingsEvent;
    let (meta, takes_over) = match meta {
        Some(meta) if theirs => {
            let (meta, takes) = super::hands::as_typed(&state.manager, meta);
            (Some(meta), takes)
        }
        other => (other, false),
    };
    // Where this turn stands: the page's app, else the session's own.
    let turn_place =
        crate::engine::turn_place::TurnPlace::of_request(req.skill_name.as_deref(), meta.as_ref());
    let session_creator = super::turn_place::turn_creator(&turn_place);
    let skill = match turn_place.skill.as_deref() {
        Some(name) => state.manager.skills.get_skill(name).await,
        None => None,
    };
    let members = match &meta {
        Some(m) => super::members::effective(m, skill.as_ref()),
        None => super::members::default_members(skill.as_ref()),
    };
    let root = turn_root(meta.as_ref(), &req, skill.as_ref());

    let (target_id, clean_msg, addressed) = route_target(state, &req, &root, &members).await;
    let sid = req.session_id.clone().unwrap_or_else(new_session_id);
    let turned_away = |status| TurnedAway::With {
        status,
        session_id: req.session_id.clone(),
        agent_id: target_id.clone(),
    };
    // Not there yet in this skill's world, or not one who can come here: no
    // turn and nothing kept — no session made or retitled. The page says its
    // own line. The place is the request's (`turn_place`) for a first message
    // too: one check, whether or not the session is kept yet.
    // A person of the household whose turn is not for them to start: nothing
    // of the Mac's models shared with them, or their day's tokens used.
    if let Some(person) =
        crate::server::people::household_person(&req.user_type, req.user_id.as_deref())
    {
        if let Some(why) = crate::server::people::turn_refusal(state, &person).await {
            return Err(turned_away(why.status()));
        }
    }
    if let Some(status) = refusal(
        state,
        &target_id,
        (&sid, Some(&turn_place)),
        (&req.user_type, req.user_id.as_deref()),
    )
    .await
    {
        return Err(turned_away(status));
    }
    // A turn standing in an app's place — a page's, or a session bound to
    // the app continued — reaches its data only when the asker's account
    // does (`Person::reach_app`); nothing is kept otherwise.
    if let Some(app) = turn_place.skill.as_deref() {
        let asker = crate::server::people::household_person(&req.user_type, req.user_id.as_deref())
            .unwrap_or_else(crate::server::person::owner);
        if asker.reach_app(app).is_none() {
            return Err(turned_away("not_your_app"));
        }
    }
    if !state.manager.agent_exists(&root, &target_id).await {
        return Err(TurnedAway::NoAgent);
    }
    Ok(Stood {
        req,
        meta,
        place: turn_place,
        creator: session_creator,
        members,
        root,
        agent_id: target_id,
        words: clean_msg,
        addressed,
        sid,
        takes_over,
    })
}

pub(crate) async fn start_turn(
    state: Arc<ServerState>,
    req: ChatRequest,
    origin: TurnOrigin,
) -> axum::response::Response {
    match origin {
        TurnOrigin::Person | TurnOrigin::LocalPerson => person_is_here(&state),
        TurnOrigin::Resumed | TurnOrigin::LingsEvent => {}
    }
    let stood = match stand(&state, req, origin).await {
        Ok(stood) => stood,
        Err(away) => return away.into_response(),
    };
    let Stood {
        req,
        place: turn_place,
        creator: session_creator,
        members,
        root,
        agent_id: target_id,
        words: clean_msg,
        addressed,
        sid,
        takes_over,
        ..
    } = stood;
    let project_root_str = root.to_string_lossy().to_string();
    let members = super::members::seated(&members, &target_id).unwrap_or(members);
    let session_id = ensure_session(
        &state,
        &req,
        &project_root_str,
        (session_creator, &members),
        &clean_msg,
        sid,
    )
    .await;
    let effective_session_id = session_id.clone().unwrap_or_else(|| "default".to_string());
    let events_tx = state.events_tx.clone();
    // Addressed and not seated yet: a member for good from now on.
    if addressed && super::members::seat(&state.manager, &effective_session_id, &target_id).await {
        let _ = events_tx.send(ServerEvent::StateUpdated);
    }

    // A relayed message names its speaker (an agent id like "yinyue"); the
    // user's own messages carry no sender. Persisted as from_id so every chat
    // surface labels the bubble from the same fact.
    let via = req
        .via
        .as_deref()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty() && s.len() <= 32);
    // The hand-off's one line in the agent's own voice; only meaningful with `via`.
    let via_note = req
        .via_note
        .as_deref()
        .map(str::trim)
        .filter(|s| via.is_some() && !s.is_empty())
        .map(|s| s.chars().take(200).collect::<String>());
    // A hand-off is the user's request, not another speaker's.
    let sender = req
        .sender
        .as_deref()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| {
            via.is_none()
                && !s.is_empty()
                && !crate::state_fs::RowAuthor::of(s).is_person()
                && *s != target_id
        });
    let from_id = sender.clone().unwrap_or_else(|| "user".to_string());
    let client_id = req.client_id.as_deref().and_then(client_id_of);

    let agent = match state
        .manager
        .get_or_create_session_agent(&effective_session_id, &root, &target_id)
        .await
    {
        Ok(a) => a,
        Err(_) => return StatusCode::NOT_FOUND.into_response(),
    };

    // One turn of the text side runs at a time in a session: a turn already
    // running there — anyone's — holds the session's turn lock (a live talk
    // holds its floor instead, `turn_line`).
    // Past a restart's snapshot the message waits in its plan instead, with
    // the place it was sent from (in a day).
    let day_on = state.manager.daily_session();
    let told = crate::engine::turn_place::told_place(&turn_place, &effective_session_id, day_on);
    let incoming = crate::server::admission::Incoming {
        session: &effective_session_id,
        agent: &target_id,
        text: &req.message,
        images: &req.images,
        sender: None,
        place: told.as_deref(),
    };
    let again = || resend_chat(state.clone(), &req, &effective_session_id, &target_id);
    let gate = match crate::server::admission::admit(&state.admission, incoming, again).await {
        Ok(Some(gate)) => gate,
        Ok(None) => {
            return Json(serde_json::json!({
                "status": "queued",
                "session_id": session_id,
                "agent_id": target_id,
            }))
            .into_response()
        }
        Err(error) => return (StatusCode::SERVICE_UNAVAILABLE, error).into_response(),
    };
    // A person's own typed words: what a live talk goes on beside, and what
    // ends a held turn of hers.
    let typed = sender.is_none()
        && origin != TurnOrigin::Resumed
        && !crate::server::resident::is_engine_prompt(&from_id, &clean_msg);
    // They take the turn lock alone, talk or no talk (`turn_line`): a talk
    // goes on beside them and may open beside them while they run. Anything
    // else sent to the session waits for a talk's end. A held turn of hers
    // that came first stood in the turn lock's line first, so it still takes
    // the lock first and is ended there (`RunningOrigin::at_lock`).
    let turn = state.manager.session_turn(&effective_session_id);
    let (was_busy, place) = match typed {
        true => take_turn_place_beside_the_talk(turn),
        false => take_turn_place(turn),
    };
    let rule = match turn_place.skill.as_deref() {
        _ if origin != TurnOrigin::Person => QueueMode::AfterTurn,
        Some(name) if was_busy => state
            .manager
            .skills
            .get_skill(name)
            .await
            .map(|s| s.queue)
            .unwrap_or_default(),
        _ => QueueMode::Steer,
    };
    let running_places = &state.manager.global_sessions.running_places;
    // The running turn's place meets this one: another app's never folds
    // in or steers a message from this page.
    let running = was_busy
        .then(|| running_places.of(&effective_session_id, crate::engine::side::Side::Text))
        .flatten();
    let queue =
        crate::engine::turn_place::running::meets_running(running.as_ref(), &turn_place, rule);
    // A turn of hers the engine started holds its reply for the finalizer: a
    // person's message never joins it (it would be answered on the event path
    // and the answer dropped). The person outranks it: it is ended, and the
    // message runs as its own turn, answered and shown as any person's, as
    // soon as it has unwound.
    // While it waits for the session, any held turn that takes the lock ahead
    // of it is ended on arrival (`RunningOrigin::at_lock`).
    // A live talk goes on and takes nothing in (`gives_way`).
    // A person's own line in a chat of theirs moves Ling's welcome (`server::welcome`).
    crate::server::welcome::heard(&state, &effective_session_id, &req, typed).await;
    // And it opens what they had asked to have left alone, before any turn reads it.
    let their_own = typed && via.is_none() && origin != TurnOrigin::LingsEvent && req.user_type != "consumer";
    if their_own {
        let who = crate::server::person::Person::from_wire(req.user_id.as_deref()).data_account();
        crate::server::left_alone::heard(&state, who, turn_place.skill.as_deref(), &clean_msg).await;
    }
    let gives_way = match was_busy {
        true => crate::server::resident::gives_way(&effective_session_id, typed),
        false => GivesWay::No,
    };
    // The run that goes on is not the person's turn: their line waits for its
    // end and is never taken into it, with its agent's few tools.
    let queue = if takes_over { Meets::AfterRun } else { queue };
    let mut waiting = None;
    let queue = match gives_way {
        GivesWay::Ends => {
            waiting = Some(crate::server::resident::PersonWaiting::new(
                &effective_session_id,
            ));
            end_held_turn(&state, &effective_session_id);
            Meets::AfterRun
        }
        GivesWay::Waits => Meets::AfterRun,
        GivesWay::No => queue,
    };
    // Not queued: this turn holds the lock now, and its place is kept
    // before its message is.
    let mark = match was_busy {
        false => super::turn_place::mark_turn(
            &state.manager,
            &effective_session_id,
            crate::engine::side::Side::Text,
            &turn_place,
        ),
        true => None,
    };
    let queued_item = enqueue_if_busy(
        &state,
        was_busy,
        &effective_session_id,
        &target_id,
        &clean_msg,
        (&req.message, &req.images, told),
        req.heard,
        queue,
    )
    .await;

    if !was_busy {
        // Persist + emit. The pictures ride the turn inline (base64) and a
        // copy is kept beside the transcript for the chat to draw again.
        let kept = persist_and_emit_with_images(
            &state.manager.global_sessions,
            &events_tx,
            &target_id,
            (&from_id, &target_id, &clean_msg),
            session_id.as_deref(),
            false,
            client_id.as_deref(),
            (via.as_deref(), via_note.as_deref()),
            &req.images,
            req.heard,
        )
        .await;
        // Not saved: refused to its sender, and no turn runs on it.
        if !kept {
            let error = "the message could not be saved to the session's history";
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": error })),
            )
                .into_response();
        }
    }
    // Queued messages are persisted when dequeued so they don't appear in
    // chat before the agent picks them up.
    drop(gate);
    // A talk open beside typed words is told, so its voice can say the
    // answer comes in the chat.
    if let Some(talk) = typed
        .then(|| crate::server::resident::running_talk(&effective_session_id))
        .flatten()
    {
        talk.typed(&clean_msg);
    }

    let session_id_response = session_id.clone();
    let target_id_response = target_id.clone();
    let events_tx_clone = events_tx.clone();
    let target_id_clone = target_id.clone();
    let clean_msg_clone = clean_msg.clone();
    let root_clone = root.clone();
    let manager = state.manager.clone();
    let state_clone = state.clone();
    let queued_item_id = queued_item.as_ref().map(|(q, _)| q.id.clone());
    // A queued message waits for its own turn, or for a step of the running
    // one to take it in (`fold.rs`) — never one it may not steer.
    let fold_call = queued_item
        .as_ref()
        .filter(|(q, _)| q.steerable)
        .map(|(q, joins)| {
            state.fold.wait(
                &super::helpers::fold_key(session_id.as_deref(), &target_id),
                &q.id,
                *joins,
            )
        });
    let session_id_for_queue = effective_session_id.clone();
    let req_user_type = req.user_type;
    let req_user_id = req.user_id.clone();
    let req_level = req.level;
    let requested_approval = req.approval_mode;
    let approval_device = req.approval_device.clone();
    let req_model_id = req.model_id.clone();
    let req_images = req.images.clone();
    let req_followups = req.followups;
    let (req_heard, req_unheard) = (req.heard, req.unheard.clone());

    tokio::spawn(async move {
        let mut place = place;
        // Shown in the chat already: a step took it off the queue.
        let mut shown = false;
        let _turn = match fold_call {
            None => place.await,
            Some(call) => tokio::select! {
                guard = &mut place => guard,
                asked = call => match asked {
                    // The running turn takes it in: show it, hand it the words.
                    Ok(reply) => {
                        shown = dequeue_and_emit(
                            &state_clone,
                            &events_tx_clone,
                            queued_item_id.as_deref().unwrap_or_default(),
                            &session_id_for_queue,
                            &target_id_clone,
                            (&from_id, client_id.as_deref()),
                            &clean_msg_clone,
                            session_id.as_deref(),
                            via.as_deref(),
                            via_note.as_deref(),
                            &req_images,
                        )
                        .await;
                        if !shown {
                            let _ = reply.send(None);
                            return;
                        }
                        let (taken, accepted) = tokio::sync::oneshot::channel();
                        // Said aloud while a talk reads replies aloud: the run
                        // is listened to from the step that takes it in.
                        let start = super::TurnStart::of_chat(origin, sender.is_some(), false);
                        let floor = crate::server::live_talk::mode::on_the_floor(&session_id_for_queue);
                        let aloud = crate::server::live_talk::mode::answers_aloud(start, req_heard, floor);
                        let words = crate::engine::InboxMessage {
                            text: clean_msg_clone.clone(),
                            images: req_images.clone(),
                            aloud,
                            unheard: req_unheard.clone().filter(|_| aloud),
                            taken,
                        };
                        if reply.send(Some(words)).is_ok() && accepted.await.is_ok() {
                            return;
                        }
                        // The step did not take it (it gave up waiting, or
                        // the turn was stopped): it runs as its own turn.
                        place.await
                    }
                    Err(_) => place.await,
                },
            },
        };
        // It has the session: no held turn is ahead of it any more.
        drop(waiting);
        if let Some(queued_id) = queued_item_id.as_deref() {
            state_clone.fold.forget(queued_id);
        }
        // Its own turn now: its place is the running one until it ends.
        let _mark = match mark {
            Some(mark) => Some(mark),
            None => super::turn_place::mark_turn(
                &state_clone.manager,
                &session_id_for_queue,
                crate::engine::side::Side::Text,
                &turn_place,
            ),
        };
        let queued_item_id = queued_item_id.filter(|_| !shown);
        let agent = match takes_over {
            false => agent,
            true => match super::hands::engine_of_theirs(&manager, (&session_id_for_queue, &root_clone), &target_id_clone, agent).await {
                Ok(agent) => agent,
                Err(why) => {
                    tracing::warn!("{session_id_for_queue} could not be taken over: {why:#}");
                    super::policy::keep_access_refusal(&state_clone, &session_id_for_queue, &target_id_clone, &why.to_string()).await;
                    super::runtime::close_turn(&state_clone, target_id_clone, session_id, None).await;
                    return;
                }
            },
        };
        let mut engine = agent.lock().await;

        // Refresh the engine's model_manager from live state so it sees
        // models registered after engine creation — most notably proxy
        // models added when the user joins a room mid-session.
        engine.read_live_state(&state.manager).await;

        if let Some(queued_id) = queued_item_id.as_deref() {
            let still_wanted = dequeue_and_emit(
                &state_clone,
                &events_tx_clone,
                queued_id,
                &session_id_for_queue,
                &target_id_clone,
                (&from_id, client_id.as_deref()),
                &clean_msg_clone,
                session_id.as_deref(),
                via.as_deref(),
                via_note.as_deref(),
                &req_images,
            )
            .await;
            if !still_wanted {
                return;
            }
        }

        use super::policy::{person_turn, turn_policy, TurnBy};
        let is_consumer = req_user_type == "consumer";
        // Judge again at the turn lock: the paired device, person's role/level,
        // app/model grants, or budget may have changed in line.
        let household =
            crate::server::people::household_person(&req_user_type, req_user_id.as_deref());
        let expected_person = household
            .clone()
            .unwrap_or_else(crate::server::person::owner);
        // The owner's starting mode when the page or device names none
        // (`policy::owner_default_approval`, the one place that reads it).
        let owner_default = super::policy::owner_default_approval(
            &state_clone.manager.get_config_snapshot().await.agent,
        );
        let (effective_device_level, paired_approval) = if !is_consumer {
            if let Some(device) = approval_device.as_deref() {
                match super::policy::revalidate_paired_device(
                    device,
                    &expected_person,
                    req_level,
                    requested_approval,
                    owner_default,
                ) {
                    Ok((dev_level, choice)) => (Some(dev_level), Some(choice)),
                    Err(why) => {
                        tracing::warn!("Paired device authority refused after queue: {why}");
                        super::policy::keep_access_refusal(
                            &state_clone,
                            &session_id_for_queue,
                            &target_id_clone,
                            &why,
                        )
                        .await;
                        super::runtime::close_turn(
                            &state_clone,
                            target_id_clone,
                            session_id,
                            None,
                        )
                        .await;
                        return;
                    }
                }
            } else {
                (req_level, None)
            }
        } else {
            (req_level, None)
        };
        let judged = if let Some(person) = household {
            match person_turn(&state_clone, person, effective_device_level).await {
                Ok(judged) => Some(judged),
                Err(why) => {
                    super::policy::keep_refusal(
                        &state_clone,
                        &session_id_for_queue,
                        &target_id_clone,
                        why,
                    )
                    .await;
                    super::runtime::close_turn(&state_clone, target_id_clone, session_id, None)
                        .await;
                    return;
                }
            }
        } else {
            None
        };
        let (policy, level) = match &judged {
            Some(judged) => (judged.policy.clone(), Some(judged.level)),
            None if is_consumer => (turn_policy(TurnBy::Consumer), effective_device_level),
            None => (turn_policy(TurnBy::Owner), effective_device_level),
        };
        if let Some(skill) = turn_place.skill.as_deref() {
            if !policy.is_skill_allowed(skill) {
                let why = format!("App '{skill}' is no longer allowed");
                tracing::warn!("Turn app grant revoked while queued: {why}");
                super::policy::keep_access_refusal(
                    &state_clone,
                    &session_id_for_queue,
                    &target_id_clone,
                    &why,
                )
                .await;
                super::runtime::close_turn(&state_clone, target_id_clone, session_id, None).await;
                return;
            }
        }
        if let Some(asked_id) = req_model_id.as_deref().filter(|s| !s.trim().is_empty()) {
            if let Some(allowed) = policy.allowed_models.as_ref() {
                if !allowed.iter().any(|m| m == asked_id) {
                    tracing::warn!(
                        "Requested model '{asked_id}' is no longer allowed after queue"
                    );
                    super::policy::keep_refusal(
                        &state_clone,
                        &session_id_for_queue,
                        &target_id_clone,
                        crate::server::people::Refusal::NoModel,
                    )
                    .await;
                    super::runtime::close_turn(&state_clone, target_id_clone, session_id, None)
                        .await;
                    return;
                }
            }
        }
        let pet = state.manager.get_config_snapshot().await.pet;
        let members = super::members::of_session(&state.manager, &session_id_for_queue).await;
        let asked = turn_model(
            req_model_id.as_deref(),
            &target_id_clone,
            &members,
            crate::server::resident::resolve_pet_model(&pet.model),
        );
        resolve_effective_model(
            &mut engine,
            policy.asker(),
            &asked,
            (session_id.as_deref(), &target_id_clone),
            &state.manager,
            turn_place
                .skill
                .as_deref()
                .filter(|name| policy.is_skill_allowed(name)),
        )
        .await;
        if let Some(allowed) = policy.allowed_models.as_ref() {
            if !allowed.iter().any(|m| m == &engine.model_id) {
                tracing::warn!(
                    "Resolved model '{}' is no longer allowed after queue",
                    engine.model_id
                );
                super::policy::keep_refusal(
                    &state_clone,
                    &session_id_for_queue,
                    &target_id_clone,
                    crate::server::people::Refusal::NoModel,
                )
                .await;
                super::runtime::close_turn(&state_clone, target_id_clone, session_id, None).await;
                return;
            }
        }
        if super::members::is_companion(&target_id_clone) {
            crate::server::resident::tune_companion(&mut engine, &pet);
        }
        engine.tools.builtins.set_session_id(session_id.clone());

        // A person's turn: the session's spec typed by this policy — the
        // lead's tools, verbatim, its memory the turn's (an app's or a
        // mission's keeps less of the biography).
        let mut spec = typed_spec(
            &state_clone,
            &session_id_for_queue,
            &engine,
            &policy,
            (session_creator, level),
        );
        let owners_own_chat = !is_consumer
            && turn_place.skill.is_none()
            && spec.preset.takes_approval(session_creator);
        let start = super::TurnStart::of_chat(origin, sender.is_some(), owners_own_chat);
        if start.accepts_approval() && spec.ceiling.is_none() && policy.is_unlimited() {
            spec.approval = Some(requested_approval.unwrap_or(owner_default));
        } else if !is_consumer && sender.is_none() && turn_place.skill.is_none() && session_creator == "user"
            && matches!(origin, TurnOrigin::Person) {
            if let Some(choice) = paired_approval {
                spec.approval = Some(choice);
            }
        }
        // Auto turns are reviewed by a model chosen in server config, never
        // by anything the turn's sender typed: the set reviewer goes first
        // in `ModelManager::reviewer_chain`, which says the rest.
        if spec.approval == Some(crate::engine::session_spec::Approval::Auto) {
            spec.reviewer_model = state_clone
                .manager
                .get_config_snapshot()
                .await
                .agent
                .reviewer_model
                .clone();
        }
        spec.apply(&mut engine);
        let live_authority = if !is_consumer && (approval_device.is_some() || judged.is_some()) {
            Some(super::policy::live_authority_check(
                state_clone.clone(),
                approval_device.clone(),
                expected_person,
                level,
                requested_approval,
                turn_place.skill.clone(),
            ))
        } else {
            None
        };
        engine.set_live_authority(live_authority);
        // A chat turn withholds nothing and names no language of its own
        // (its message may: `(lang en)`); its surface may show the hint.
        // Said aloud while a talk reads replies aloud: answered for the ear.
        let floor = crate::server::live_talk::mode::on_the_floor(&session_id_for_queue);
        let aloud = crate::server::live_talk::mode::answers_aloud(start, req_heard, floor);
        let turn = crate::engine::turn_place::TurnSettings {
            followups: req_followups
                && !is_consumer
                && state
                    .manager
                    .get_config_snapshot()
                    .await
                    .agent
                    .suggest_followups,
            aloud,
            unheard: req_unheard.filter(|_| aloud),
            ..Default::default()
        };

        let model_label = engine.model_id.clone();
        state_clone
            .send_agent_status(
                target_id_clone.clone(),
                AgentStatusKind::ModelLoading,
                Some(format!("Loading model: {model_label}")),
                None,
                session_id.clone(),
            )
            .await;
        let ctx = ChatRunCtx {
            state: state_clone.clone(),
            manager: manager.clone(),
            events_tx: events_tx_clone.clone(),
            root: root_clone,
            agent_id: target_id_clone.clone(),
            session_id: session_id.clone(),
            clean_msg: clean_msg_clone.clone(),
            images: req_images,
            policy,
            sender,
            via: via.clone(),
            start,
            place: turn_place,
            turn,
        };

        run_session_turn(
            &ctx,
            &mut engine,
            &manager,
            None,
            (LiveState::ReadAtTheDoor, ModelBy::TheDoorBeforeTheTurn),
        )
        .await;
        engine.set_live_authority(None);
        if let Some(judged) = judged {
            judged.count(&state_clone, &mut engine).await;
        }
        hear_her_at_table(&state_clone, &engine, &ctx, &session_id_for_queue);

        // TurnComplete gives the Web UI a single finalizer.
        let run_id = engine.last_run_id.clone();
        super::runtime::close_turn(&state_clone, target_id_clone, session_id.clone(), run_id).await;
    });

    let status = if was_busy { "queued" } else { "started" };
    // `agent_id`: who the turn went to — a leading `@name` may have
    // addressed someone other than the agent the surface sent it to.
    Json(serde_json::json!({
        "status": status,
        "session_id": session_id_response,
        "agent_id": target_id_response,
    }))
    .into_response()
}

#[cfg(test)]
mod tests {
    /// The usage count names a chat message's surface: this Mac's own page,
    /// else (an unknown token or device, a non-phone door) `other`. A paired
    /// phone is `Caller::Phone` (`memory_host::caller` tests hold that).
    #[test]
    fn a_chat_messages_surface_is_this_macs_page_or_other() {
        use super::{turn_surface, TurnOrigin};
        use crate::telemetry::Surface;
        let at = |ip: &str| std::net::SocketAddr::new(ip.parse().unwrap(), 9527);
        let none = axum::http::HeaderMap::new();
        assert_eq!(
            turn_surface(at("127.0.0.1"), &none, TurnOrigin::LocalPerson),
            Surface::MacUi
        );
        assert_eq!(
            turn_surface(at("127.0.0.1"), &none, TurnOrigin::Person),
            Surface::Other
        );
        assert_eq!(
            turn_surface(at("192.168.1.9"), &none, TurnOrigin::Person),
            Surface::Other
        );
        let mut ghost = axum::http::HeaderMap::new();
        ghost.insert("x-linggen-device", "no-such-token".parse().unwrap());
        assert_eq!(
            turn_surface(at("192.168.1.9"), &ghost, TurnOrigin::Person),
            Surface::Other
        );
    }

    /// A door asks `model_choice::Switching::session_allows`: an asked model
    /// this machine lacks gives way to the standing one, and the pick is
    /// cleared, unless the SESSION's switch is off — then it is kept and the
    /// turn fails on it. The routing config's switch is the mid-call
    /// fallback's, and changes nothing here.
    #[tokio::test]
    async fn a_door_gives_way_to_the_standing_model_unless_the_sessions_switch_is_off() {
        use super::{resolve_effective_model, TurnModel};
        use crate::engine::agent::AgentManager;
        use crate::engine::model_choice::Asker;
        use crate::engine::{AgentEngine, AgentRole, EngineConfig, InterfaceMode};
        use std::sync::Arc;
        let root = tempfile::tempdir().unwrap();
        let (spec, body) = crate::extensions::agents::parse_agent_markdown(include_str!(
            "../../../agents/ling.md"
        ))
        .unwrap();
        for (config_on, session_switch, kept) in [
            (true, None, false),
            (true, Some(true), false),
            (false, None, false),
            (false, Some(true), false),
            (true, Some(false), true),
            (false, Some(false), true),
        ] {
            let session = format!("s-door-{config_on}-{session_switch:?}");
            // The routing config's switch reaches the engine as it does in
            // a turn: its settings are read as the turn starts.
            let mut config = crate::config::Config::default();
            config.routing.model_fallback = config_on;
            let (mut manager, _events) = AgentManager::new(
                config.clone(),
                None,
                Arc::new(crate::engine::test_registries::Empty),
                Arc::new(crate::engine::test_registries::Empty),
                Arc::new(crate::engine::test_registries::Empty),
                InterfaceMode::Web,
            );
            Arc::get_mut(&mut manager)
                .expect("a fresh manager")
                .global_sessions = crate::state_fs::SessionStore::leaked(
                root.path().join(format!("sessions-{session}")),
            );
            manager
                .global_sessions
                .add_session(&crate::state_fs::sessions::SessionMeta {
                    id: session.clone(),
                    model_fallback: session_switch,
                    effort: None,
                    agents: vec![crate::state_fs::sessions::SessionMember {
                        id: "ling".into(),
                        model: Some("ghost-model".into()),
                    }],
                    ..Default::default()
                })
                .unwrap();
            let cfg =
                EngineConfig::from_app_config(&config, root.path().into(), InterfaceMode::Web);
            let models = Arc::new(crate::provider::models::ModelManager::new_with_credentials(
                vec![],
                &crate::credentials::Credentials::default(),
            ));
            let cfg =
                EngineConfig::from_app_config(&config, root.path().into(), InterfaceMode::Web);
            let mut engine =
                AgentEngine::new(cfg, models, "gpt-6-luna".into(), AgentRole::Lead).unwrap();
            engine.set_spec("ling".into(), spec.clone(), body.clone());
            engine.set_manager_context(manager.clone());
            engine.read_changes_if_any(&manager).await;
            let standing = engine.default_model_id.clone();
            resolve_effective_model(
                &mut engine,
                Asker::Owner,
                &TurnModel::Member("ghost-model".into()),
                (Some(&session), "ling"),
                &manager,
                None,
            )
            .await;
            let want = if kept {
                "ghost-model"
            } else {
                standing.as_str()
            };
            assert_eq!(
                engine.model_id, want,
                "config {config_on}, session {session_switch:?}"
            );
            let meta = manager
                .global_sessions
                .get_session_meta(&session)
                .unwrap()
                .unwrap();
            let pick = meta.member("ling").and_then(|m| m.model.as_deref());
            let want_pick = kept.then_some("ghost-model");
            assert_eq!(
                pick, want_pick,
                "the pick: config {config_on}, session {session_switch:?}"
            );
        }
    }

    /// The picker's "Default" names the model the session's turn runs on
    /// with nothing picked — the one rule, not the routing list's first
    /// entry. Here the first routing default has no key (so the turn passes
    /// over it), and an app's SKILL.md declares a model of its own: the
    /// label and the turn must agree in a plain chat and at the app.
    #[tokio::test]
    async fn the_default_label_names_the_model_the_turn_runs_on() {
        use super::{resolve_effective_model, TurnModel};
        use crate::engine::agent::AgentManager;
        use crate::engine::model_choice::Asker;
        use crate::engine::{AgentEngine, AgentRole, EngineConfig, InterfaceMode};
        use std::sync::Arc;
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("agents")).unwrap();
        let ling = "---\nname: ling\ndescription: d\ntools: []\n---\nYou are ling.\n";
        std::fs::write(root.path().join("agents/ling.md"), ling).unwrap();
        let (spec, body) = crate::extensions::agents::parse_agent_markdown(ling).unwrap();
        let model = |id: &str, key: Option<&str>| -> crate::config::ModelConfig {
            serde_json::from_value(serde_json::json!({
                "id": id, "provider": "openai", "url": "https://api.example.com/v1",
                "model": id, "api_key": key,
                // A ChatGPT sign-in this scratch home does not have: the
                // first routing default cannot run now.
                "auth_mode": if key.is_some() { "api_key" } else { "chatgpt_oauth" },
            }))
            .unwrap()
        };
        let mut config = crate::config::Config::default();
        config.models = vec![
            model("m-route", None),
            model("m-other", Some("sk-x")),
            model("m-app", Some("sk-x")),
        ];
        config.routing.default_models = vec!["m-route".into(), "m-other".into()];
        config.routing.model_fallback = true;
        let app = crate::extensions::skills::parse_skill_text(
            "---\nname: cfo\ndescription: d\nmodel: m-app\n---\nBody.",
            crate::engine::skill::SkillSource::Global,
        )
        .unwrap();
        let (mut manager, _events) = AgentManager::new(
            config.clone(),
            None,
            Arc::new(crate::engine::test_registries::Installed(vec![app])),
            Arc::new(crate::extensions::agents::AgentLoader::new()),
            Arc::new(crate::engine::test_registries::Empty),
            InterfaceMode::Web,
        );
        Arc::get_mut(&mut manager)
            .expect("a fresh manager")
            .global_sessions = crate::state_fs::SessionStore::leaked(root.path().join("sessions"));
        let models = Arc::new(crate::provider::models::ModelManager::new_with_credentials(
            vec![],
            &crate::credentials::Credentials::default(),
        ));
        for (session, skill, want) in [
            ("s-plain", None, "m-other"),
            ("s-app", Some("cfo"), "m-app"),
        ] {
            manager
                .global_sessions
                .add_session(&crate::state_fs::sessions::SessionMeta {
                    id: session.into(),
                    skill: skill.map(Into::into),
                    cwd: root.path().to_string_lossy().into_owned(),
                    ..Default::default()
                })
                .unwrap();
            let named =
                crate::server::chat::members::default_model_of(&manager, session, Asker::Owner)
                    .await
                    .map(|c| c.model().to_string());
            let cfg =
                EngineConfig::from_app_config(&config, root.path().into(), InterfaceMode::Web);
            let mut engine =
                AgentEngine::new(cfg, models.clone(), "m-route".into(), AgentRole::Lead).unwrap();
            engine.set_spec("ling".into(), spec.clone(), body.clone());
            engine.set_manager_context(manager.clone());
            engine.read_changes_if_any(&manager).await;
            resolve_effective_model(
                &mut engine,
                Asker::Owner,
                &TurnModel::Default,
                (Some(session), "ling"),
                &manager,
                skill,
            )
            .await;
            assert_eq!(engine.model_id, want, "the turn of {session}");
            assert_eq!(named.as_deref(), Some(want), "the label of {session}");
        }
    }

    /// A queued message is kept before it leaves the queue, the queue locked
    /// throughout: a restart's snapshot (which takes the same lock) never
    /// finds it neither queued nor kept. A message removed meanwhile is not
    /// kept at all.
    #[tokio::test]
    async fn a_queued_message_is_kept_before_it_leaves_the_queue() {
        use super::{persist_then_dequeue, QueuedChatItem};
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
        use super::{persist_then_dequeue, QueuedChatItem};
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
    fn a_client_id_is_kept_only_as_a_short_token() {
        use super::client_id_of;
        assert_eq!(
            client_id_of("c-1791213322-ab12"),
            Some("c-1791213322-ab12".into())
        );
        assert_eq!(client_id_of("  c_1  "), Some("c_1".into()));
        assert_eq!(client_id_of(""), None);
        assert_eq!(client_id_of("has space"), None);
        assert_eq!(client_id_of("<script>"), None);
        assert_eq!(client_id_of(&"x".repeat(65)), None);
    }

    use super::{
        auto_session_title, leading_mention, trim_live_history, trim_live_history_by, turn_model,
        TurnModel,
    };
    use super::{busy_message, BusyMessage};
    use crate::engine::skill::QueueMode;
    use crate::engine::turn_place::running::Meets;
    use crate::state_fs::sessions::SessionMember;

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
        use super::question_open;
        assert!(question_open([None, Some("s")].into_iter(), "s"));
        assert!(!question_open([Some("t"), None].into_iter(), "s"));
        assert!(!question_open(std::iter::empty(), "s"));
    }

    #[test]
    fn a_capped_history_is_trimmed_in_chunks_so_its_prefix_holds() {
        let mut h: Vec<u32> = (0..12).collect();
        trim_live_history(&mut h, 10);
        assert_eq!(h.len(), 12, "within the slack: untouched, the prefix holds");
        h.extend(12..16);
        trim_live_history(&mut h, 10);
        assert_eq!(
            h,
            (6..16).collect::<Vec<_>>(),
            "past it: cut back to the cap, newest kept"
        );
    }

    /// Kept world blocks are not messages: a capped thread (Yinyue's) keeps
    /// its count of messages whatever blocks lie among them.
    #[test]
    fn kept_world_blocks_do_not_count_toward_the_cap() {
        let mut h: Vec<(bool, u32)> = (0..16).flat_map(|i| [(false, i), (true, i)]).collect();
        trim_live_history_by(&mut h, 10, |(world, _)| !world);
        let messages: Vec<u32> = h.iter().filter(|(w, _)| !w).map(|(_, i)| *i).collect();
        assert_eq!(messages, (6..16).collect::<Vec<_>>(), "ten messages kept");
        assert_eq!(h.len(), 20, "with the blocks among them");
    }

    fn names() -> Vec<(String, String)> {
        [
            ("ling", "ling"),
            ("ling", "Ling"),
            ("yinyue", "yinyue"),
            ("yinyue", "Yinyue"),
            ("yinyue", "银月"),
            ("yinyue", "银月儿"),
        ]
        .into_iter()
        .map(|(a, n)| (a.to_string(), n.to_string()))
        .collect()
    }

    /// `@银月你好` reaches her: the name ends at the longest alias the text
    /// opens with, and a CJK seam needs no space. A Latin name still needs
    /// its end — `@lingo` is nobody — and a path is never a name.
    #[test]
    fn a_mention_ends_at_the_longest_name_and_a_cjk_seam_needs_no_space() {
        let n = names();
        let got = |m: &str| leading_mention(m, &n).map(|(a, b)| (a, b.to_string()));
        let pair = |a: &str, b: &str| Some((a.to_string(), b.to_string()));
        assert_eq!(got("@银月你好"), pair("yinyue", "你好"));
        assert_eq!(got("@银月 你看这一局"), pair("yinyue", "你看这一局"));
        assert_eq!(got("@银月，你看"), pair("yinyue", "你看"));
        assert_eq!(
            got("@银月儿在吗"),
            pair("yinyue", "在吗"),
            "the longest alias"
        );
        assert_eq!(got("@@Yinyue: hi"), pair("yinyue", "hi"));
        assert_eq!(got("@ling hi"), pair("ling", "hi"));
        assert_eq!(got("@LING, hi"), pair("ling", "hi"));
        assert_eq!(got("@lingo hi"), None);
        assert_eq!(got("@notes.md explain"), None);
        assert_eq!(got("@src/main.rs explain"), None);
        assert_eq!(got("@银月"), None, "no words, no message");
        assert_eq!(got("hi @yinyue there"), None);
    }

    /// A title is made from the words, never the name that addressed them
    /// — and the turn is routed before its session is named.
    #[test]
    fn a_title_leaves_the_mention_out() {
        let n = names();
        let (_, words) = leading_mention("@银月你好 帮我看看这一局", &n).unwrap();
        assert_eq!(auto_session_title(words), "你好 帮我看看这一局");
        let src = include_str!("handler.rs");
        let body = &src[src
            .find(concat!("pub(crate) async fn ", "start_turn("))
            .unwrap()..];
        // `stand` routes it, and names no session.
        assert!(
            body.find(concat!("stand", "(&state")).unwrap()
                < body.find(concat!("ensure_session", "(")).unwrap()
        );
    }

    /// The picker's model is the default responder's: a message to Ling
    /// in a session where he answers runs on it; one addressed to her runs
    /// on her session model, else her pet setting, never the picker's.
    #[test]
    fn each_member_runs_on_its_own_model() {
        let members = vec![
            SessionMember::new("ling"),
            SessionMember {
                id: "yinyue".into(),
                model: Some("luna".into()),
            },
        ];
        let pet = || Some("pet-model".to_string());
        assert_eq!(
            turn_model(Some("sol"), "ling", &members, pet()),
            TurnModel::Request("sol".into())
        );
        assert_eq!(
            turn_model(Some("sol"), "yinyue", &members, pet()),
            TurnModel::Member("luna".into())
        );
        let plain = vec![SessionMember::new("ling"), SessionMember::new("yinyue")];
        assert_eq!(
            turn_model(Some("sol"), "yinyue", &plain, pet()),
            TurnModel::Pet("pet-model".into())
        );
        assert_eq!(turn_model(None, "ling", &plain, pet()), TurnModel::Default);
        assert_eq!(
            turn_model(Some("  "), "yinyue", &plain, None),
            TurnModel::Default
        );
    }

    /// The turn holds the session's turn lock before its engine's, and a
    /// message is busy whenever anyone's turn runs in the session.
    #[test]
    fn a_turn_takes_the_sessions_turn_lock_before_its_engine() {
        let src = include_str!("handler.rs");
        let body = &src[src
            .find(concat!("pub(crate) async fn ", "start_turn("))
            .unwrap()..];
        assert!(body.contains(concat!("let (was_busy, place) = match ", "typed {")));
        assert!(body.contains(concat!(
            "true => take_turn_place_beside_the_talk",
            "(turn),"
        )));
        assert!(body.contains(concat!("false => take_turn_place", "(turn),")));
        // The turn place is awaited (or a running turn took the message in)
        // before the engine is locked.
        let lock = body.find(concat!("None => place", ".await,")).unwrap();
        let engine = body.find(concat!("agent.lock", "().await")).unwrap();
        assert!(lock < engine);
    }

    /// A refused message touches no engine and makes no session: who
    /// answers is decided, then refused or not, before either.
    #[test]
    fn the_refusal_is_decided_before_any_session_or_engine() {
        let src = include_str!("handler.rs");
        // The door of every person's turn, typed or spoken: it refuses, and
        // makes nothing.
        let door = &src[src.find(concat!("pub(crate) async fn ", "stand(")).unwrap()..];
        let (door, body) = door
            .split_once(concat!("pub(crate) async fn ", "start_turn("))
            .unwrap();
        for asks in [
            concat!("route_target", "(state"),
            concat!("refusal", "(state"),
        ] {
            assert!(door.contains(asks), "{asks}");
        }
        for makes in [
            concat!(".get_or_create_", "session_agent("),
            concat!("ensure_session", "("),
        ] {
            assert!(!door.contains(makes), "{makes}");
        }
        let refusal = body.find(concat!("stand", "(&state")).unwrap();
        let engine = body
            .find(concat!(".get_or_create_", "session_agent("))
            .unwrap();
        let session = body.find(concat!("ensure_session", "(")).unwrap();
        assert!(refusal < engine && refusal < session);
    }

    #[test]
    fn auto_title_three_word_short_kept_whole() {
        assert_eq!(auto_session_title("fix login bug"), "fix login bug");
    }

    #[test]
    fn auto_title_truncates_long_run_to_three_words() {
        let t = auto_session_title("one two three four five six");
        assert_eq!(t, "one two three...");
    }

    #[test]
    fn auto_title_strips_leading_greeting() {
        // "hi, do you know my cat" → drop "hi,", drop "do you know" → "my cat"
        assert_eq!(auto_session_title("hi, do you know my cat"), "my cat");
    }

    #[test]
    fn auto_title_strips_polite_lead() {
        assert_eq!(
            auto_session_title("please add a button to the toolbar"),
            "add a button..."
        );
    }

    #[test]
    fn auto_title_strips_soft_ask() {
        assert_eq!(
            auto_session_title("i want to debug a stack overflow"),
            "debug a stack..."
        );
    }

    #[test]
    fn auto_title_word_boundary_keeps_real_words() {
        // "hide" must not get its "hi" prefix stripped.
        assert_eq!(
            auto_session_title("hide the sidebar on mobile"),
            "hide the sidebar..."
        );
    }

    #[test]
    fn auto_title_falls_back_when_strip_empties() {
        // Pure filler — fall back to the raw message instead of "New Chat".
        assert_eq!(auto_session_title("hi"), "hi");
    }

    #[test]
    fn auto_title_empty_returns_placeholder() {
        assert_eq!(auto_session_title("   "), "New Chat");
    }
}
