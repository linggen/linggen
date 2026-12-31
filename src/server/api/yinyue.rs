//! Yinyue-specific HTTP endpoints.
//!
//! `emit_speak` pushes a "speak" cue onto the event bus; it fans out
//! to every connected surface (pet / menubar / web overlay) over the WebRTC
//! data channel. Surfaces render the bubble + expression and fetch the audio
//! from `/api/tts` — the cue is small, the blob is pulled. See `doc/agent-spec.md` § Surfaces.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;

use crate::server::resident::Line;
use crate::server::{ServerEvent, ServerState};

/// Where a line of hers is said: its session (`None`: her own thread) — with
/// the daily session on, the line reaches only the stage that session's
/// person holds — and the place in it whose page shows the line: an app's
/// skill, `None` Linggen's main page.
#[derive(Clone, Copy, Debug, Default)]
pub struct SaidAt<'a> {
    pub session: Option<&'a str>,
    pub app: Option<&'a str>,
    /// The line answers words the person spoke aloud (`TurnStart::asked_aloud`,
    /// carried by the reply): it is said even where the page shows it.
    pub asked_aloud: bool,
}

/// Push a speak cue to the user's surfaces. The single producer — the
/// event-reactive watch loop calls this when Yinyue reacts.
pub(crate) fn emit_speak(state: &Arc<ServerState>, line: Line, emotion: Option<String>, at: SaidAt<'_>) {
    emit_speak_offering(state, line, emotion, at, None, Vec::new());
}

/// A line with its offers under her labels — the buttons the bubble shows —
/// and, when it raised a condition, its key (`problem`): what a "not now" or a
/// tapped offer's outcome is kept on. Offers without a problem (an app
/// moment's) only open what they name.
pub(crate) fn emit_speak_offering(
    state: &Arc<ServerState>,
    line: Line,
    emotion: Option<String>,
    at: SaidAt<'_>,
    problem: Option<String>,
    offers: Vec<crate::perception::offer::Shown>,
) {
    emit(state, line, emotion, at, (problem, offers), None);
}

/// A notice of Ling's work, said on her own stage (`resident::herald`): its
/// cue names the question a wait is about, so her bubble carries that
/// question's own card. True when it was heard: said aloud, to a surface
/// that holds her (the one her cue reaches, `yinyue_line_holder`) — a
/// notice nobody heard leaves no mark.
pub(crate) fn emit_notice(state: &Arc<ServerState>, line: Line, emotion: &str, question_id: Option<String>) -> bool {
    let held = state.yinyue_line_holder(None).is_some();
    emit(state, line, Some(emotion.to_string()), SaidAt::default(), (None, Vec::new()), question_id) && held
}

/// The one cue of her line; true when it was said aloud.
fn emit(
    state: &Arc<ServerState>,
    line: Line,
    emotion: Option<String>,
    at: SaidAt<'_>,
    (problem, offers): (Option<String>, Vec<crate::perception::offer::Shown>),
    question_id: Option<String>,
) -> bool {
    // Not met yet: there is no one to speak.
    if !state
        .manager
        .agent_present(crate::engine::agent::COMPANION_AGENT_ID)
    {
        return false;
    }
    let voice = speaks_aloud(state, &at);
    let session = at.session;
    // Every line she says, from any path, restarts the quiet an app moment
    // waits for — a line an app had her say directly counts too.
    crate::server::yinyue_moments::note_spoke();
    // Err only means no surface is currently connected — nothing to hear her.
    let _ = state.events_tx.send(ServerEvent::PetSpeak {
        text: line.text().to_string(),
        emotion,
        voice,
        session_id: session.map(str::to_string),
        problem,
        offers,
        question_id,
    });
    voice
}

/// The one place a line of hers is decided spoken: her words are said aloud
/// only when the person cannot see them — or when they asked aloud
/// (`at.asked_aloud`), who is not reading. At the page the line shows on
/// (`at.app`, `None` the main page), or with her voice muted, it goes out as
/// words only — the stage shows the bubble and does not talk. Muted is
/// absolute: a spoken question gets words too.
fn speaks_aloud(state: &ServerState, at: &SaidAt<'_>) -> bool {
    use crate::server::resident::{user_sees, Sight};
    if state.manager.pet_muted() {
        return false;
    }
    at.asked_aloud || !user_sees(state, Sight::Line(at.app))
}

/// `/mute` → turn her voice off, `/unmute` → back on; any other message is
/// not a voice command. Caught before any model runs, in every chat on this
/// machine.
pub(crate) fn voice_command(message: &str) -> Option<bool> {
    match message.trim().to_ascii_lowercase().as_str() {
        "/mute" => Some(true),
        "/unmute" => Some(false),
        _ => None,
    }
}

/// Carry out a voice command; returns the system's line for the chat.
pub(crate) async fn run_voice_command(state: &Arc<ServerState>, muted: bool) -> &'static str {
    match state.manager.set_pet_muted(muted).await {
        Ok(()) if muted => {
            "Yinyue's voice is off on this Mac. She still writes — /unmute brings it back."
        }
        Ok(()) => "Yinyue's voice is back on on this Mac.",
        Err(e) => {
            tracing::warn!("[yinyue] voice command failed: {e}");
            "Couldn't change Yinyue's voice — try again."
        }
    }
}

/// The person answered a problem her line raised on this Mac: "not now", or
/// what a tapped offer came to. Kept on the problem's one record.
#[derive(Deserialize)]
pub(crate) struct AnswerRequest {
    pub problem: String,
    /// `not_now`, `done`, `failed`, `declined`.
    pub answer: String,
    /// What the tapped offer returned — she says the outcome from it.
    #[serde(default)]
    pub result: Option<serde_json::Value>,
    /// Her label on the offer that was tapped.
    #[serde(default)]
    pub label: Option<String>,
}

/// `POST /api/yinyue/answer` — `{problem, answer, result?, label?}`. This
/// Mac's own problems only: the other device's are answered where they live.
/// A tap's outcome (`result`) is said by her, as an answer to the person.
pub(crate) async fn answer_handler(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<AnswerRequest>,
) -> impl IntoResponse {
    let Some(answer) = crate::perception::told::Answer::parse(&req.answer) else {
        return (StatusCode::BAD_REQUEST, "answer is not_now, done, failed or declined").into_response();
    };
    let problem = req.problem.trim();
    if problem.is_empty() || problem.len() > 32 || problem.contains('/') {
        return (StatusCode::BAD_REQUEST, "not a problem of this Mac's").into_response();
    }
    answer_problem(problem, answer, crate::util::now_ts_secs() as i64);
    if let (Some(result), Some(label)) = (req.result, req.label) {
        let result = match result {
            serde_json::Value::String(s) => s,
            v => v.to_string(),
        };
        crate::server::resident::offer_outcome::say(&state, label, req.answer, result);
    }
    StatusCode::NO_CONTENT.into_response()
}

/// Keep the answer on the problem's record.
fn answer_problem(problem: &str, answer: crate::perception::told::Answer, now: i64) {
    crate::perception::told::update(|ledger| ledger.answered(problem, answer, 1, now));
}

#[derive(Deserialize)]
pub(crate) struct EventRequest {
    pub app: String,
    pub text: String,
    #[serde(default)]
    pub big: bool,
    /// The user asked her for this (a reading): answered at once.
    #[serde(default)]
    pub asked: bool,
    /// A big moment on the screen right now: she is woken at once.
    #[serde(default)]
    pub now: bool,
    #[serde(default)]
    pub mood: Option<String>,
    /// The app's chat session: her line lands there too, as her message.
    #[serde(default)]
    pub session: Option<String>,
    /// With `session`: after her line, the session's agent answers her once.
    #[serde(default)]
    pub converse: bool,
    /// The app's own language (a BCP-47 tag: `en`, `zh-Hans`…), when it plays
    /// in another than Linggen's: her line for this moment is in it.
    #[serde(default)]
    pub lang: Option<String>,
    /// How long, in seconds, the fact stays worth a word while she waits for
    /// the person (default 15 minutes, at most 12 hours): a fact still true
    /// later — a crop that stays ripe — keeps until they are back.
    #[serde(default)]
    pub keep: Option<u64>,
    /// Something the person has not seen yet: she is asked to tell it.
    #[serde(default)]
    pub news: bool,
    /// The sender's person (the channel and the LAN gate set it): with the daily session on, only the builder's moments wake her.
    #[serde(default)]
    pub user_id: Option<String>,
    /// A key of the app's own `offers:` declarations (its SKILL.md): her line
    /// may carry those places as buttons. A key, never an offer — what it
    /// opens is what the skill declared (`perception::offer::declared_by`).
    #[serde(default)]
    pub offers: Option<String>,
    /// The app's own keys for what this news is about, one per thing: the
    /// engine keeps which were really said and answers so (`event_handler`).
    #[serde(default)]
    pub about: Vec<String>,
}

const EVENT_TEXT_MAX: usize = 300;
/// The most keys one moment names, and the longest a key is.
const ABOUT_MAX: usize = 64;
const ABOUT_KEY_MAX: usize = 80;

/// Whether the keys can be kept as they are. Refused, never trimmed: a key
/// dropped quietly would never be answered as said.
fn about_fits(about: &[String]) -> bool {
    about.len() <= ABOUT_MAX && about.iter().all(|k| !k.trim().is_empty() && k.len() <= ABOUT_KEY_MAX)
}

/// What a moment of `app` may offer: the app's own declared places to open
/// under the key it named, else — when `opens`, news told outside the app that
/// has a page — that page (Hanli 2026-12-24: 「其他消息如果有app的, 也给一个链接」).
/// A key not fit to be one (empty, over 32, with a `/`, which names another
/// device's) is as none.
fn moment_offers(app: &str, key: Option<&str>, opens: bool) -> Vec<crate::perception::offer::Offer> {
    use crate::perception::offer::{declared_by, Offer};
    let key = key.map(str::trim).filter(|k| !k.is_empty() && k.len() <= 32 && !k.contains('/'));
    let named = key.map(|k| declared_by(app, k)).unwrap_or_default();
    if named.is_empty() && opens {
        return vec![Offer::Open { skill: app.to_string(), view: None }];
    }
    named
}

/// An app's language tag, cut to what Linggen writes by (`language::normalize`);
/// anything that is not a short tag is dropped, not refused.
fn event_language(tag: Option<&str>) -> Option<String> {
    let tag = tag?.trim();
    let shaped = !tag.is_empty()
        && tag.len() <= 16
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    shaped.then(|| crate::language::normalize(tag))
}

/// POST /api/yinyue/event — `{ app, text, big?, asked?, mood?, session?,
/// converse?, lang?, keep?, news?, offers?, about? }`. An app tells Yinyue what just happened, as a plain fact.
/// Nothing is said now: the moment waits until the user has gone quiet (or,
/// `big`, until the screen settles), and then she judges whether a word fits
/// (server/yinyue_moments.rs). A `session` has her line land in that chat.
/// Answers `ok` — or, to a moment that names keys (`about`), `{ queued, said }`:
/// `said` are its keys she already told, and with any it is not queued.
pub(crate) async fn event_handler(
    State(state): State<Arc<ServerState>>,
    headers: axum::http::HeaderMap,
    Json(req): Json<EventRequest>,
) -> impl IntoResponse {
    let app = req.app.trim();
    let text = req.text.trim();
    if app.is_empty() || app.len() > 40 || text.is_empty() {
        return (StatusCode::BAD_REQUEST, "app and text are required").into_response();
    }
    if !about_fits(&req.about) {
        return (StatusCode::BAD_REQUEST, "about: at most 64 keys of 1 to 80 bytes").into_response();
    }
    let text: String = text.chars().take(EVENT_TEXT_MAX).collect();
    // A mood is a word for her face; anything else is dropped, not refused.
    let mood = req
        .mood
        .filter(|m| !m.is_empty() && m.len() <= 16 && m.chars().all(|c| c.is_ascii_lowercase()));
    tracing::info!(
        "[yinyue] app moment from {app} ({} chars, big={})",
        text.len(),
        req.big
    );
    let session = req
        .session
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(sid) = session.as_deref() {
        if !matches!(
            state.manager.global_sessions.get_session_meta(sid),
            Ok(Some(_))
        ) {
            return (StatusCode::BAD_REQUEST, "unknown session").into_response();
        }
    }
    // A moment is its sender's: another person's is not taken up, as one
    // from a world she is not in.
    let theirs = !crate::server::day_session::shares_builders(&state.manager, &crate::server::person::Person::from_wire(req.user_id.as_deref())).await;
    // An app whose world she hasn't entered yet tells her nothing there.
    if theirs || absent_for_moment(&state, app, session.as_deref(), req.news).await {
        return (StatusCode::CONFLICT, "absent").into_response();
    }
    // Her turns run as the owner's: a moment below admin wakes none.
    if let Some(refused) = crate::server::person::owners_only(crate::server::api::pair::caller_level(&headers)) {
        return refused;
    }
    // Asked while the pet is off: nobody will answer — say so now, rather
    // than let the page wait on a silence.
    if req.asked && !state.manager.get_config_snapshot().await.pet.enabled {
        return (StatusCode::SERVICE_UNAVAILABLE, "unanswered: pet off").into_response();
    }
    // An ask is answered each time it is asked: it names nothing to say once.
    let about = if req.asked { Vec::new() } else { req.about };
    let named = !about.is_empty();
    // At the app's own chat they are in it: nothing to open.
    let opens = !req.asked && session.is_none() && state.manager.skills.get_skill(app).await.is_some_and(|s| s.app.is_some());
    let pushed = crate::server::yinyue_moments::push(crate::server::yinyue_moments::Moment {
        app: app.to_string(),
        text,
        big: req.big,
        asked: req.asked,
        now: req.now && req.big,
        mood,
        at: crate::util::now_ts_secs(),
        converse: req.converse && session.is_some(),
        session,
        lang: event_language(req.lang.as_deref()),
        keep: crate::server::yinyue_moments::shelf_life(req.keep),
        news: req.news,
        offers: moment_offers(app, req.offers.as_deref(), opens),
        about,
    });
    match named {
        true => Json(pushed).into_response(),
        false => (StatusCode::OK, "ok").into_response(),
    }
}

/// Whether the app a moment comes from keeps her away right now — by the
/// skill of the chat it names, else the skill named as the app. News with no
/// chat is told at home, not in the app: there she is when she is there at
/// all, wherever the app's own world has her just now.
async fn absent_for_moment(state: &Arc<ServerState>, app: &str, session: Option<&str>, news: bool) -> bool {
    use crate::server::chat::presence;
    let companion = crate::engine::agent::COMPANION_AGENT_ID;
    match session {
        Some(sid) => presence::absent_in_session(&state.manager, sid, companion).await,
        None if news => !state.manager.agent_present_now(companion).await,
        None => presence::absent_in_skill(&state.manager, app, companion).await,
    }
}

#[derive(Deserialize)]
pub(crate) struct ChatRequest {
    pub text: String,
    /// The words were spoken aloud (heard through `/api/stt`): the line is kept
    /// as heard and her answer is spoken, the page in view or not. Read once,
    /// into the turn's start (`TurnStart::at_her_avatar`).
    #[serde(default)]
    pub asked_aloud: bool,
    /// The caller's person (the channel and the LAN gate set it): her own
    /// thread is the builder's day, so with the daily session on another
    /// person is refused it.
    #[serde(default)]
    pub user_id: Option<String>,
}

/// POST /api/yinyue/chat — `{ text, asked_aloud? }`. The user talks to Yinyue directly (e.g.
/// clicking the desktop avatar). A spoken line (`asked_aloud`) that would go
/// to another chat (her stage on an app's chat) is
/// refused with 422 `not_by_voice` and a reason ([`door_for`]). Her turn runs in the background and her reply
/// is spoken over the event spine; returns immediately so the UI isn't blocked.
pub(crate) async fn chat_handler(
    State(state): State<Arc<ServerState>>,
    headers: axum::http::HeaderMap,
    Json(req): Json<ChatRequest>,
) -> impl IntoResponse {
    let text = req.text.trim().to_string();
    if text.is_empty() {
        return (StatusCode::BAD_REQUEST, "empty text").into_response();
    }
    if !crate::server::day_session::shares_builders(&state.manager, &crate::server::person::Person::from_wire(req.user_id.as_deref())).await {
        return (StatusCode::FORBIDDEN, "her own thread is another person's").into_response();
    }
    // Her own thread runs with the owner's tools: below admin it is not
    // talked into (a device talks in its own chat and day).
    if let Some(refused) = crate::server::person::owners_only(crate::server::api::pair::caller_level(&headers)) {
        return refused;
    }
    // Not met yet: she is not here to be talked to.
    if !state
        .manager
        .agent_present_now(crate::engine::agent::COMPANION_AGENT_ID)
        .await
    {
        return (StatusCode::CONFLICT, "absent").into_response();
    }
    if let Some(muted) = voice_command(&text) {
        // The avatar has no chat to write a line into: the surface shows
        // the change from the voice event.
        run_voice_command(&state, muted).await;
        return (StatusCode::OK, "ok").into_response();
    }
    match door_for(presenting_in_chat(&state, req.user_id.as_deref()).await.map(Elsewhere::Table), req.asked_aloud) {
        Door::NotByVoice => return not_by_voice(),
        Door::Carry(Elsewhere::Table(session_id)) => {
            say_at_table(&state, session_id, &text).await;
            return (StatusCode::OK, "ok").into_response();
        }
        Door::Her => {}
    }
    tracing::info!("[yinyue] chat from user ({} chars)", text.len());
    // If a worker agent is currently blocked on a prompt, frame this turn so she
    // can relay the answer with `answer_prompt` rather than just chatting — the
    // user's reply and the open prompt land in the same turn (no cross-turn recall).
    let task = frame_with_pending_prompt(&state, &text, req.asked_aloud).await;
    let start = crate::server::chat::TurnStart::at_her_avatar(req.asked_aloud);
    // The words as heard go with the turn: a spoken answer is weighed by them
    // in `answer_prompt` and by nothing she made of them.
    let heard = req.asked_aloud.then_some(text);
    tokio::spawn(async move {
        if let Some(reply) = crate::server::resident::run_avatar_turn(&state, task, start, heard).await {
            if let Some(answer) = reply.whole_answer() {
                crate::server::resident::speak_reply(&state, answer, Default::default());
            }
        }
    });
    (StatusCode::OK, "ok").into_response()
}

/// Another chat a line said at her door goes to instead of her own thread,
/// as if typed there.
#[derive(Debug, PartialEq)]
enum Elsewhere {
    /// The app chat her stage stands in.
    Table(String),
}

/// What her door does with a line.
#[derive(Debug, PartialEq)]
enum Door {
    /// Her own thread: her turn, her answer.
    Her,
    /// Another chat takes it.
    Carry(Elsewhere),
    /// It was spoken and that chat is another's: her door says so and keeps
    /// nothing. Those chats take typed lines only — they have no way to hear a
    /// line back.
    NotByVoice,
}

/// The one place a line's way is decided: where it goes, and whether a spoken
/// line may go there.
fn door_for(elsewhere: Option<Elsewhere>, asked_aloud: bool) -> Door {
    match (elsewhere, asked_aloud) {
        (None, _) => Door::Her,
        (Some(_), true) => Door::NotByVoice,
        (Some(elsewhere), false) => Door::Carry(elsewhere),
    }
}

fn not_by_voice() -> axum::response::Response {
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(serde_json::json!({
            "error": "not_by_voice",
            "reason": "A spoken line can't go to an app's chat. Type it there.",
        })),
    )
        .into_response()
}

/// The app chat she is presenting in for the caller `user_id` names — a
/// stage of theirs on an app page with a chat holds her — when that chat is
/// there and she is on. One conversation per app: what the user says to her
/// then is said in that chat.
async fn presenting_in_chat(state: &Arc<ServerState>, user_id: Option<&str>) -> Option<String> {
    let sid = state.yinyue_stage_session(crate::server::person::Person::from_wire(user_id))?;
    if crate::server::resident::is_own_session(&sid)
        || !state.manager.get_config_snapshot().await.pet.enabled
    {
        return None;
    }
    let meta = state
        .manager
        .global_sessions
        .get_session_meta(&sid)
        .ok()??;
    // Not there yet in that app's world: she answers on her own thread.
    let companion = crate::engine::agent::COMPANION_AGENT_ID;
    if crate::server::chat::presence::absent_in_session(&state.manager, &meta.id, companion).await {
        return None;
    }
    Some(meta.id)
}

/// Say `text` to her in the app chat, exactly as if typed there to her: the
/// user's line in the chat, her turn there as one of its members, spoken.
async fn say_at_table(state: &Arc<ServerState>, session_id: String, text: &str) {
    tracing::info!(
        "[yinyue] chat from user ({} chars) → the app chat {session_id}",
        text.len()
    );
    let companion = crate::engine::agent::COMPANION_AGENT_ID;
    crate::server::chat::say_in_session(state.clone(), &session_id, companion, text).await;
}

/// If another agent is parked on a prompt, wrap the user's message with that
/// context (question, options, `question_id`) so Yinyue can relay it with
/// `answer_prompt`. Plain message through when nothing is waiting.
/// `aloud`: the words were spoken and heard, not typed (see [`frame_open`]).
async fn frame_with_pending_prompt(state: &Arc<ServerState>, text: &str, aloud: bool) -> String {
    let first = {
        let pending = state.pending_ask_user.lock().await;
        pending
            .iter()
            .find(|(_, p)| p.agent_id != crate::engine::agent::COMPANION_AGENT_ID)
            .map(|(qid, p)| (qid.clone(), p.agent_id.clone(), p.session_id.clone(), p.questions.first().cloned()))
    };
    let Some((qid, agent, _session, question)) = first else {
        return text.to_string();
    };
    frame_open(&agent, &qid, question.as_ref(), text, aloud)
}

/// The user's message with a question it may answer: what it asks, its
/// options and id. Spoken words (`aloud`) are only told as heard, and the
/// one place that lets them answer is `answer_prompt`'s `relay_selection`
/// (exactly one option, whole): here she is told how to meet its refusal.
fn frame_open(agent: &str, qid: &str, q0: Option<&crate::engine::tools::AskUserQuestion>, text: &str, aloud: bool) -> String {
    let question = q0.map(|q| q.question.as_str()).unwrap_or("their input");
    let options = q0
        .map(|q| {
            q.options
                .iter()
                .map(|o| o.label.clone())
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .unwrap_or_default();
    let heard = match aloud {
        true => " These words were HEARD through the microphone, not typed: they answer only if \
                  they are exactly one option; if `answer_prompt` refuses them, tell the user \
                  what you heard and that this answer must be typed or tapped on screen.",
        false => "",
    };
    format!(
        "[The agent \"{agent}\" is blocked, waiting on an answer to: \"{question}\" \
         (options: {options}; question_id \"{qid}\"). If the user's message below is their \
         answer, relay it with `answer_prompt` — only their actual words, never your own \
         decision.{heard} Otherwise just talk with them normally.]\n\nUser says: {text}"
    )
}

#[derive(Deserialize)]
pub(crate) struct PresenceBeat {
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub typing: bool,
    /// Milliseconds since the user's last input (key/pointer), measured client-side.
    #[serde(default)]
    pub idle_ms: u64,
    /// The app (skill) this surface shows, if it is one — lets an app's
    /// moments wait until that app is the one in front.
    #[serde(default)]
    pub app: Option<String>,
    /// This surface's own id, minted once per page load — the engine keeps
    /// one reading per surface. Old clients send none.
    #[serde(default)]
    pub surface: Option<String>,
    /// The caller's person (the channel and the LAN gate set it).
    #[serde(default)]
    pub user_id: Option<String>,
}

/// POST /api/presence — a throttled liveness beat from a client surface. Carries
/// only recency + focus + a typing flag (never keystroke content); feeds the
/// `sense` tool so Yinyue can tell whether the user is here, reading, or away.
/// Generic (not Yinyue-specific) but lives here as the companion is its only
/// consumer today. With the daily session on, it is the builder's presence:
/// another person's beat is taken and dropped.
pub(crate) async fn presence_handler(
    State(state): State<Arc<ServerState>>,
    Json(beat): Json<PresenceBeat>,
) -> impl IntoResponse {
    // Presence is the owner's: another person's surface, or a peer that
    // named no device, says nothing of whether the owner is here.
    let asker = crate::server::person::Person::from_wire(beat.user_id.as_deref());
    let theirs = !crate::server::day_session::shares_builders(&state.manager, &asker).await;
    if theirs || !crate::server::day_session::is_builder(&asker) {
        return (StatusCode::OK, "ok").into_response();
    }
    let short = |v: &String| !v.is_empty() && v.len() <= 64;
    state.manager.update_presence(crate::engine::agent::Beat {
        surface: beat.surface.filter(short),
        focused: beat.focused,
        typing: beat.typing,
        idle_ms: beat.idle_ms,
        app: beat.app.filter(|a| !a.is_empty() && a.len() <= 40),
    });
    (StatusCode::OK, "ok").into_response()
}

/// One place decides whether a line of hers is heard: her cue is sent from
/// this file alone, its voice set by [`speaks_aloud`], and nothing else asks
/// whether a line is seen. A second sender or a second judgement fails here
/// until it is looked at and listed.
#[cfg(test)]
mod one_voice_rule {
    /// Each file's count of `needle` in production code, against the files
    /// it must be in.
    fn check(needle: &str, listed: &[(&str, usize)]) {
        for (rel, code) in crate::server::lock_scan::production_code(&["src", "crates/linggen-engine/src"]) {
            let found = code.matches(needle).count();
            let want = listed.iter().find(|(f, _)| *f == rel).map_or(0, |e| e.1);
            assert_eq!(found, want, "{rel}: `{needle}` — her voice has one rule; look at it, then list it");
        }
    }

    #[test]
    fn her_cue_is_sent_and_its_voice_decided_in_one_place() {
        // Built from parts, so this test's own text is no match.
        let send = format!("{}{}", "events_tx.send(ServerEvent::", "PetSpeak");
        check(&send, &[("src/server/api/yinyue.rs", 1)]);
        let voice = format!("{}{}", "speaks_", "aloud(");
        check(&voice, &[("src/server/api/yinyue.rs", 2)]);
        // Whether the person asked aloud is read from the turn's start at her
        // door once, carried on the reply, and weighed in that one place.
        let at_door = format!("{}{}", "at_her_", "avatar(");
        check(&at_door, &[("src/server/api/yinyue.rs", 1), ("src/server/chat/turn_start.rs", 1)]);
        let asked = format!("{}{}", "at.asked_", "aloud ||");
        check(&asked, &[("src/server/api/yinyue.rs", 1)]);
        let seen = format!("{}{}", "Sight::", "Line");
        check(&seen, &[("src/server/api/yinyue.rs", 1), ("src/server/resident/triggers.rs", 1)]);
        // The helper that answers "is a page in front" decides when a condition
        // is published; its callers are part of the rule.
        let front = format!("{}{}", "a_page_is_in_", "front(");
        check(
            &front,
            &[("src/server/resident/triggers.rs", 2), ("src/server/resident/ambient.rs", 3)],
        );
        // …and it answers through the one predicate the voice rule uses.
        // Presence is asked of the board in one place, and that place is the
        // one predicate: a new helper asking it directly fails here.
        let ask = format!("{}{}", "presence_at_", "page(");
        check(&ask, &[("src/server/resident/triggers.rs", 1), ("crates/linggen-engine/src/engine/agent/mod.rs", 1)]);
        let drawn = format!("{}{}", "line_is_", "drawn(");
        check(&drawn, &[("src/server/resident/triggers.rs", 3)]);
    }
}

#[cfg(test)]
mod voice_tests {
    use super::{door_for, voice_command, Door, Elsewhere};

    /// A spoken line is never carried to another chat; a typed one is.
    #[test]
    fn a_spoken_line_is_not_carried_to_another_chat_and_a_typed_one_is() {
        let table = || Elsewhere::Table("sess-1".into());
        assert_eq!(door_for(Some(table()), true), Door::NotByVoice);
        assert_eq!(door_for(Some(table()), false), Door::Carry(table()));
        // Lock: her door sends a line to another chat in one place, after
        // `door_for` has said whether it may go.
        let code = include_str!("yinyue.rs");
        let production = &code[..code.find("#[cfg(test)]").unwrap()];
        let decided = production.find("match door_for(").unwrap();
        for sends in ["say_at_table("] {
            let calls: Vec<_> = production.match_indices(sends).map(|(at, _)| at).collect();
            // One call site, plus (for the table) the function's own line.
            assert!(calls.iter().filter(|&&at| at > decided).count() >= 1, "{sends} is called before door_for");
            assert!(calls.iter().all(|&at| at > decided || production[at.saturating_sub(12)..at].contains("fn ")), "{sends}");
        }
        assert_eq!(door_for(None, true), Door::Her, "a spoken line to her own thread is hers");
        assert_eq!(door_for(None, false), Door::Her);
    }

    /// A question that waits, framed for a turn the person SPOKE, is told as
    /// heard words — and a typed one is framed as it ever was.
    #[test]
    fn a_waiting_question_framed_for_spoken_words_says_they_were_heard() {
        use super::frame_open;
        let typed = frame_open("ling", "q1", None, "Deny", false);
        let spoken = frame_open("ling", "q1", None, "Deny", true);
        assert!(spoken.contains("HEARD through the microphone") && spoken.contains("typed or tapped"), "{spoken}");
        assert!(!typed.contains("HEARD"), "a typed line is framed as it was");
        assert!(typed.ends_with("User says: Deny") && spoken.ends_with("User says: Deny"));
        assert!(spoken.contains("question_id \"q1\""));
    }

    #[test]
    fn mute_and_unmute_are_commands_and_nothing_else_is() {
        assert_eq!(voice_command("/mute"), Some(true));
        assert_eq!(voice_command("  /UNMUTE \n"), Some(false));
        for other in [
            "mute",
            "/mute please",
            "/muted",
            "/unmute me",
            "please /mute",
            "",
        ] {
            assert_eq!(voice_command(other), None, "{other:?}");
        }
    }
}

#[cfg(test)]
mod event_language_tests {
    use super::event_language;

    #[test]
    fn an_event_names_its_language_as_a_short_tag_or_not_at_all() {
        assert_eq!(event_language(Some("en")).as_deref(), Some("en"));
        assert_eq!(event_language(Some("zh")).as_deref(), Some("zh-Hans"));
        assert_eq!(event_language(Some(" en-CA ")).as_deref(), Some("en"));
        assert_eq!(event_language(None), None);
        assert_eq!(event_language(Some("")), None);
        assert_eq!(event_language(Some("Reply in French please")), None);
        assert_eq!(event_language(Some("x".repeat(40).as_str())), None);
    }

    /// News of an app always has a way there: the app's page when it named no
    /// usable key. An asked moment, one at the app's own chat, or an app with
    /// no page (`opens` false) has none.
    #[test]
    fn news_that_names_no_place_offers_the_apps_own_page() {
        let page = vec![crate::perception::offer::Offer::Open { skill: "no-such-app".into(), view: None }];
        for key in [None, Some(""), Some("not-declared"), Some("other/device")] {
            assert_eq!(super::moment_offers("no-such-app", key, true), page, "{key:?}");
            assert!(super::moment_offers("no-such-app", key, false).is_empty(), "{key:?}");
        }
    }
}
