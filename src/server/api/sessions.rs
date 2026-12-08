//! Session CRUD: list/create/resolve/remove/rename, plus skill-session
//! variants and the unified session list/delete endpoints.

use crate::engine::agent::{AgentRunRecord, AgentRunStatus};
use crate::engine::events::BackgroundTask;
use crate::engine::session_spec::ask_work;
use crate::server::chat::run_calls;
use crate::server::ServerState;
use axum::{
    extract::{Json, Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use super::canonical_project_root;

#[derive(Deserialize)]
pub(crate) struct CreateSessionRequest {
    /// The folder the person chose for this session (a picked project);
    /// absent for a plain New chat, which starts in the default workspace.
    #[serde(default)]
    project_root: Option<String>,
    title: String,
    #[serde(default)]
    work: Option<String>,
    // No `runtime`: every new session is a Linggen session. A 2.5.1 client
    // asking for `claude_agent_sdk` gets one too (the key is ignored), so a
    // Claude model chosen for it runs natively.
    #[serde(default)]
    user_type: String,
    #[serde(default)]
    skill: Option<String>,
    /// User ID of the session creator (injected by peer.rs).
    #[serde(default)]
    user_id: Option<String>,
    /// Tools no member may use here (`SessionMeta::withheld_tools`).
    #[serde(default)]
    withheld_tools: Vec<String>,
    /// The values the session is bound to, by the skill's declared session
    /// params (`SessionMeta::params`). Only with `skill`; checked here.
    #[serde(default)]
    params: crate::engine::skill::params::SessionParams,
}

/// A work word the session could not take: 400 with the reason.
fn work_error(reason: &str) -> axum::response::Response {
    let body = Json(serde_json::json!({"reason": reason}));
    (StatusCode::BAD_REQUEST, body).into_response()
}

/// Whether the request asks for a kind of work (`"none"` asks for none).
fn asks_for_work(work: Option<&str>) -> bool {
    work.is_some_and(|word| word != "none")
}

/// Why a session can't be bound to `params`: no skill to declare them, or
/// one that doesn't declare (or accept) them.
fn refuse_params(
    params: &crate::engine::skill::params::SessionParams,
    skill: Option<&crate::engine::skill::Skill>,
) -> Option<String> {
    if params.is_empty() {
        return None;
    }
    let Some(skill) = skill else {
        return Some("session params need a skill that declares them".into());
    };
    crate::engine::skill::params::check(&skill.session_params, params).err()
}

/// Where a new session works, fixed when it is made: the bound skill's
/// declared `cwd:`, else the folder the request chose for it, else where a
/// session like it starts — a skill's own folder, or the default workspace
/// (`paths::default_workspace`). Nothing a surface sends later moves it; only
/// a `cd` does.
fn session_cwd(skill: Option<&crate::engine::skill::Skill>, project_root: Option<&str>) -> String {
    let given = |p: &&str| !p.trim().is_empty();
    let declared = skill.and_then(|s| s.cwd.as_deref()).filter(given);
    let dir = match declared.or(project_root.filter(given)) {
        Some(p) => canonical_project_root(p),
        None => match skill {
            Some(s) => s.working_dir(),
            None => crate::util::resolve_path(&crate::paths::ensure_default_workspace()),
        },
    };
    dir.to_string_lossy().to_string()
}

/// An app's new chat, with the daily session on: the day's session, as a
/// new session's answer (`server::day_session::takes_new_chat`).
async fn day_for_new_chat(
    state: &Arc<ServerState>,
    req: &CreateSessionRequest,
) -> Option<Json<serde_json::Value>> {
    let owner = req.user_type != "consumer";
    let joins = crate::server::day_session::takes_new_chat(
        req.skill.as_deref(),
        !req.params.is_empty(),
        !req.withheld_tools.is_empty(),
        owner,
    );
    if !joins {
        return None;
    }
    let id = crate::server::day_session::day_for(
        &state.manager,
        &crate::server::person::Person::from_wire(req.user_id.as_deref()),
        req.skill.as_deref(),
    )
    .await?;
    let meta = state.manager.global_sessions.get_session_meta(&id).ok()??;
    Some(Json(serde_json::json!({ "id": id, "cwd": meta.cwd })))
}

pub(crate) async fn create_session(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<CreateSessionRequest>,
) -> impl IntoResponse {
    // A session made for a kind of work is the person's own: it never joins
    // Linggen's daily session.
    if !asks_for_work(req.work.as_deref()) {
        if let Some(day) = day_for_new_chat(&state, &req).await {
            return day.into_response();
        }
    }
    let id = format!(
        "sess-{}-{}",
        crate::util::now_ts_secs(),
        &uuid::Uuid::new_v4().to_string()[..8]
    );
    let skill = match req.skill.as_deref() {
        Some(name) => state.manager.skills.get_skill(name).await,
        None => None,
    };
    if let Some(why) = refuse_params(&req.params, skill.as_ref()) {
        return (StatusCode::BAD_REQUEST, why).into_response();
    }
    let cwd = session_cwd(skill.as_ref(), req.project_root.as_deref());
    let is_skill = req.skill.is_some();
    let mut meta = crate::state_fs::sessions::SessionMeta {
        work: None,
        runtime: Default::default(),
        parent_session_id: None,
        id: id.clone(),
        title: req.title,
        created_at: crate::util::now_ts_secs(),
        updated_at: 0,
        skill: req.skill.clone(),
        creator: if is_skill {
            "skill".into()
        } else {
            "user".into()
        },
        cwd: String::new(),
        project: None,
        project_name: None,
        mission_id: None,
        agents: crate::server::chat::members::default_members(skill.as_ref()),
        legacy: Default::default(),
        user_id: req.user_id,
        // Stamped by the store as the session is made.
        mac_account: None,
        compact_threshold: None,
        compact_focus: None,
        // Skill sessions carry the skill name as canonical title; lock it.
        // User-created chats arrive with a time-based placeholder ("Chat May
        // 22, 3:20 PM") that should be overwritten by the auto-rename hook
        // once the user's first message lands.
        title_locked: is_skill,
        withheld_tools: req.withheld_tools,
        model_fallback: None,
        effort: None,
        talk_mode: None,
        params: req.params,
    };
    if let Some(word) = req.work.as_deref() {
        if let Err(reason) = ask_work(&mut meta, word) {
            return work_error(reason);
        }
    }
    meta.set_cwd(&cwd);

    match state.manager.global_sessions.add_session(&meta) {
        Ok(_) => Json(serde_json::json!({ "id": id, "cwd": cwd })).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct SessionImageQuery {
    session_id: String,
    name: String,
}

/// GET /api/sessions/images?session_id=&name= — a picture a person's
/// message carried, as kept beside the transcript (`ChatMsg::images`).
pub(crate) async fn get_session_image(
    State(state): State<Arc<ServerState>>,
    Query(query): Query<SessionImageQuery>,
) -> impl IntoResponse {
    use crate::state_fs::session_images::media_type;
    let store = &state.manager.global_sessions;
    let Some(path) = store.image_path(&query.session_id, &query.name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match tokio::fs::read(&path).await {
        Ok(bytes) => (
            [
                (axum::http::header::CONTENT_TYPE, media_type(&query.name)),
                (
                    axum::http::header::CACHE_CONTROL,
                    "private, max-age=31536000, immutable",
                ),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

// ---------------------------------------------------------------------------
// Skill session endpoints (sessions stored under ~/.linggen/skills/{name}/sessions/)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(crate) struct SkillSessionQuery {
    skill: String,
    /// The person asking (set by the page's channel): their own day.
    #[serde(default)]
    user_id: Option<String>,
}

pub(crate) async fn list_skill_sessions(
    State(state): State<Arc<ServerState>>,
    Query(query): Query<SkillSessionQuery>,
) -> impl IntoResponse {
    let asker = crate::server::person::Person::from_wire(query.user_id.as_deref());
    let day = crate::server::day_session::day_for(&state.manager, &asker, Some(&query.skill)).await;
    match state.manager.global_sessions.list_sessions() {
        Ok(sessions) => {
            // A person is shown the sessions they may enter, no other.
            let listed = |s: &crate::state_fs::sessions::SessionMeta| {
                s.skill.as_deref() == Some(&query.skill) || day.as_deref() == Some(s.id.as_str())
            };
            let sessions = sessions
                .into_iter()
                .filter(|s| listed(s) && crate::server::day_session::may_enter(&s.id, &asker))
                .collect::<Vec<_>>();
            let api_sessions = match day {
                Some(day) => with_the_day(sessions, &query.skill, &day),
                None => sessions
                    .into_iter()
                    .filter(|s| s.skill.as_deref() == Some(&query.skill))
                    .map(skill_session_row)
                    .collect(),
            };
            Json(serde_json::json!({ "sessions": api_sessions })).into_response()
        }
        Err(_) => Json(serde_json::json!({ "sessions": [] })).into_response(),
    }
}

/// An app's sessions with the daily session on, for an app that joins the
/// day: the day's first — the one its page picks up, and where a new message
/// lands — then every other session of the app, in the order the list has
/// with the setting off: its chats from before the day, and the ones it
/// keeps apart (a test save, an NPC's talk). So the page's picker still
/// shows an earlier chat, and one opened from it is found with its own
/// members and model. An app that keeps a session of its own (a private
/// one) is given no day, and lists its sessions as with the setting off.
fn with_the_day(
    sessions: Vec<crate::state_fs::sessions::SessionMeta>,
    skill: &str,
    day: &str,
) -> Vec<serde_json::Value> {
    let (days, rest): (Vec<_>, Vec<_>) = sessions.into_iter().partition(|s| s.id == day);
    let own = rest
        .into_iter()
        .filter(|s| s.skill.as_deref() == Some(skill));
    let day_rows = days
        .into_iter()
        .map(skill_session_row)
        .map(marked_as_the_day);
    day_rows.chain(own.map(skill_session_row)).collect()
}

/// The day's row says so (`day: true`): a page picks it up whether or not it
/// has been spoken in yet, over an earlier chat that was (`pickResumable`).
fn marked_as_the_day(mut row: serde_json::Value) -> serde_json::Value {
    row["day"] = serde_json::Value::Bool(true);
    row
}

fn skill_session_row(s: crate::state_fs::sessions::SessionMeta) -> serde_json::Value {
    serde_json::json!({
        "id": s.id,
        "title": s.title,
        "created_at": s.created_at,
        "updated_at": s.updated_at,
        "skill": s.skill,
        "creator": s.creator,
        // A skill embed has no other way to learn its session's
        // members and their models: page_state omits
        // all_sessions for embed views, and no GET returns a
        // single session's meta. The embed reads this to echo
        // the model on every send — without it the engine
        // falls to the global default.
        "agents": s.agents,
        // The values the session is bound to (`params`): a
        // page resumes only a session bound as it is.
        "params": s.params,
    })
}

#[derive(Deserialize)]
pub(crate) struct SkillSessionStateQuery {
    #[serde(default)]
    skill: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    /// The person asking (set by the page's channel).
    #[serde(default)]
    user_id: Option<String>,
}

/// GET /api/skill-sessions/state — return messages for a skill session.
pub(crate) async fn get_skill_session_state(
    State(state): State<Arc<ServerState>>,
    Query(query): Query<SkillSessionStateQuery>,
) -> impl IntoResponse {
    let Some(_skill) = query.skill.filter(|s| !s.is_empty()) else {
        return Json(serde_json::json!({ "messages": [] })).into_response();
    };
    let Some(session_id) = query.session_id.filter(|s| !s.is_empty()) else {
        return Json(serde_json::json!({ "messages": [] })).into_response();
    };
    if state
        .manager
        .global_sessions
        .get_session_meta(&session_id)
        .ok()
        .flatten()
        .is_some_and(|meta| meta.is_old_claude())
    {
        return (StatusCode::GONE, crate::server::old_claude::READ_ONLY).into_response();
    }

    // A day is shown to its own person, with each row's place.
    let (messages, day) = crate::server::day_session::rows_for_page(
        &state.manager,
        &session_id,
        &crate::server::person::Person::from_wire(query.user_id.as_deref()),
    );

    let running = run_calls::session_running(&state.manager, &session_id).await;
    let mut mapped = run_calls::with_run_calls(
        messages,
        running,
        |m, calls| {
            if m.is_observation
                || crate::engine::prompt::world::is_world_row(&m)
                || crate::server::resident::is_engine_prompt(&m.from_id, &m.content)
            {
                return None;
            }
            let silent = crate::server::resident::is_silent_reply(&m.from_id, &m.content);
            if silent && calls.is_empty() && m.from_id != "yinyue" {
                return None;
            }
            let cleaned = match silent {
                true => String::new(),
                false => {
                    crate::engine::tool_render::sanitize_message_for_ui(&m.from_id, &m.content)?
                }
            };
            let meta = serde_json::json!({
                "id": format!("msg-{}", m.timestamp),
                "from": m.from_id,
                "to": m.to_id,
                "ts": m.timestamp,
                "task_id": null,
                "client_id": m.client_id,
                "via": m.via,
                "via_note": m.via_note
            });
            let mut meta = crate::server::day_session::with_place(meta, &m, day.as_ref());
            if silent {
                meta["silent"] = true.into();
            }
            // Said aloud and heard: the page draws its small mark (left out when
            // not; the same in `workspace::get_workspace_state`).
            if m.heard {
                meta["heard"] = true.into();
            }
            let meta = crate::state_fs::session_images::with_urls(meta, &session_id, &m.images);
            Some(serde_json::json!([
                run_calls::with_tools(meta, m.run_id.as_deref(), calls),
                cleaned
            ]))
        },
        |run| serde_json::json!([run.meta(), ""]),
    );
    // A notice said aloud while the person was away marks its run's reply.
    crate::server::resident::mark_rows(
        &session_id,
        mapped.iter_mut().filter_map(|row| row.get_mut(0)),
    );

    let refs = crate::engine::answer_refs::view::refs_for(
        &state.manager.global_sessions,
        &session_id,
        mapped.iter().filter_map(|row| row[1].as_str()),
    );
    Json(serde_json::json!({
        "active_task": null,
        "user_stories": null,
        "tasks": [],
        "messages": mapped,
        "refs": refs
    }))
    .into_response()
}

#[derive(Deserialize)]
pub(crate) struct RemoveSkillSessionRequest {
    session_id: String,
    /// The app whose page asks; only a session of that app is removed.
    #[serde(default)]
    skill: Option<String>,
}

pub(crate) async fn remove_skill_session_api(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<RemoveSkillSessionRequest>,
) -> impl IntoResponse {
    // An app's page removes its own sessions; the day's session is every
    // app's, and the person removes it from the list.
    if crate::server::day_session::is_day(&req.session_id) {
        return StatusCode::FORBIDDEN;
    }
    if !is_the_apps_own(&state, &req) {
        return StatusCode::FORBIDDEN;
    }
    state.manager.remove_session_engine(&req.session_id).await;
    match state
        .manager
        .global_sessions
        .remove_session(&req.session_id)
    {
        Ok(_) => {
            let _ = state
                .events_tx
                .send(crate::server::ServerEvent::StateUpdated);
            StatusCode::OK
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

/// Whether the session `req` names is a session of the app the page names:
/// its own skill, and a page that names none removes nothing.
fn is_the_apps_own(state: &ServerState, req: &RemoveSkillSessionRequest) -> bool {
    let Some(app) = req
        .skill
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    let meta = state
        .manager
        .global_sessions
        .get_session_meta(&req.session_id);
    meta.ok()
        .flatten()
        .is_some_and(|m| m.skill.as_deref() == Some(app))
}

#[derive(Deserialize)]
pub(crate) struct RenameSessionRequest {
    session_id: String,
    #[serde(default)]
    work: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    model_id: Option<String>,
    /// The member whose model `model_id` sets; absent: the member the Mac
    /// answers with by default (the one the model picker shows).
    #[serde(default)]
    agent_id: Option<String>,
    /// The session's model-fallback switch (`SessionMeta::model_fallback`):
    /// false stops a failed model call from being answered by another model.
    #[serde(default)]
    model_fallback: Option<bool>,
    /// The conversation's effort (`SessionMeta::effort`): a value the model
    /// answering it offers, or "" to inherit the chat default again. Absent:
    /// unchanged, and a model change leaves it as it is.
    #[serde(default)]
    effort: Option<String>,
}

/// The model a session's effort is checked against: the one in this request,
/// else the member the picker shows, else the standing default.
async fn model_asked_about_effort(
    state: &ServerState,
    req: &RenameSessionRequest,
) -> Option<String> {
    if let Some(model) = req.model_id.as_deref().filter(|m| !m.is_empty()) {
        return Some(model.to_string());
    }
    let members = crate::server::chat::members::of_session(&state.manager, &req.session_id).await;
    let member = req
        .agent_id
        .clone()
        .filter(|a| !a.trim().is_empty())
        .unwrap_or_else(|| crate::server::chat::members::default_responder(&members));
    let own = members
        .iter()
        .find(|m| m.id == member)
        .and_then(|m| m.model.clone());
    match own {
        Some(model) => Some(model),
        None => state
            .manager
            .get_config_snapshot()
            .await
            .routing
            .default_models
            .first()
            .cloned(),
    }
}

/// Refuse an effort the session's model does not offer, before anything is
/// written. "" (inherit) fits every model; a stored "auto" reads as the model's default.
async fn effort_refusal(
    state: &ServerState,
    req: &RenameSessionRequest,
) -> Option<axum::response::Response> {
    let effort = req
        .effort
        .as_deref()
        .filter(|e| !e.is_empty() && *e != "auto")?;
    let model = model_asked_about_effort(state, req).await;
    check_effort(state, model.as_deref(), effort)
        .await
        .err()
        .map(|_| {
            (
                StatusCode::BAD_REQUEST,
                "that model does not offer this effort",
            )
                .into_response()
        })
}

/// Check a level against the model's offered choices, for PATCH and agent_run.
pub(in crate::server) async fn check_effort(
    state: &ServerState,
    model: Option<&str>,
    effort: &str,
) -> Result<(), String> {
    let model = model.ok_or("No model selected; no effort levels available")?;
    let offered = state.manager.models.read().await.effort_choices(model);
    if offered.contains(&effort) {
        return Ok(());
    }
    let levels = if offered.is_empty() {
        "none".into()
    } else {
        offered.join(", ")
    };
    Err(format!(
        "Model '{model}' does not offer effort '{effort}'. Available: {levels}"
    ))
}

pub(crate) async fn rename_session_api(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<RenameSessionRequest>,
) -> impl IntoResponse {
    if let Some(refused) = effort_refusal(&state, &req).await {
        return refused;
    }
    if let Some(word) = req.work.as_deref() {
        let sessions = &state.manager.global_sessions;
        match sessions.edit(&req.session_id, |meta| ask_work(meta, word)) {
            Ok(Ok(())) => {}
            Ok(Err(reason)) => return work_error(reason),
            Err(_) => return StatusCode::NOT_FOUND.into_response(),
        }
    }
    if let Ok(Some(meta)) = state
        .manager
        .global_sessions
        .get_session_meta(&req.session_id)
    {
        // An old Claude session is read-only: its title changes, its model
        // does not.
        if meta.is_old_claude() && req.model_id.is_some() {
            return (StatusCode::GONE, crate::server::old_claude::READ_ONLY).into_response();
        }
    }
    if let Some(allowed) = req.model_fallback {
        if let Err(e) = state
            .manager
            .global_sessions
            .set_model_fallback(&req.session_id, allowed)
        {
            tracing::warn!("model_fallback not set on '{}': {e}", req.session_id);
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    }
    if let Some(ref title) = req.title {
        if state
            .manager
            .global_sessions
            .rename_session(&req.session_id, title)
            .is_err()
        {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    }
    if let Some(ref model_id) = req.model_id {
        if let Ok(Some(meta)) = state
            .manager
            .global_sessions
            .get_session_meta(&req.session_id)
        {
            let new_val = if model_id.is_empty() {
                None
            } else {
                Some(model_id.clone())
            };
            let members =
                crate::server::chat::members::of_session(&state.manager, &req.session_id).await;
            let member = req
                .agent_id
                .clone()
                .filter(|a| !a.trim().is_empty())
                .unwrap_or_else(|| crate::server::chat::members::default_responder(&members));
            crate::server::chat::members::set_model(
                &state.manager,
                &req.session_id,
                &member,
                new_val.clone(),
            )
            .await;
            // On a mission session the model picker is the only model control
            // the user is shown, so it has to be the mission's model — not a
            // per-session override the next scheduled run overwrites (the
            // scheduler stamps `mission.model` onto every session it opens).
            // Anything else is a knob that moves and changes nothing.
            if let Some(mission_id) = meta.mission_id.clone() {
                let draft = crate::extensions::missions::MissionDraft {
                    model: Some(new_val),
                    ..Default::default()
                };
                if let Err(e) = state.missions.update_mission(&mission_id, draft) {
                    tracing::warn!("mission '{mission_id}' model not updated: {e}");
                }
            }
        }
    }
    if let Some(ref effort) = req.effort {
        let value = (!effort.is_empty()).then(|| effort.clone());
        if let Err(e) = state
            .manager
            .global_sessions
            .set_effort(&req.session_id, value)
        {
            tracing::warn!("effort not set on '{}': {e}", req.session_id);
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    }
    let _ = state
        .events_tx
        .send(crate::server::ServerEvent::StateUpdated);
    StatusCode::OK.into_response()
}

// ---------------------------------------------------------------------------
// Unified session delete + list — across all sources
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(crate) struct DeleteUnifiedSessionRequest {
    session_id: String,
}

/// DELETE /api/sessions/all — delete a session from the global store.
pub(crate) async fn delete_unified_session(
    State(state): State<Arc<ServerState>>,
    Json(req): Json<DeleteUnifiedSessionRequest>,
) -> impl IntoResponse {
    end_native_work(&state, &req.session_id).await;
    state.tasks.forget(&req.session_id);
    state.manager.remove_session_engine(&req.session_id).await;
    match state
        .manager
        .global_sessions
        .remove_session(&req.session_id)
    {
        Ok(_) => {
            let _ = state
                .events_tx
                .send(crate::server::ServerEvent::StateUpdated);
            StatusCode::OK.into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// A native session is being deleted: its turns are cancelled and its
/// background shells and subagents stopped before it goes.
async fn end_native_work(state: &ServerState, session: &str) {
    let runs = state
        .manager
        .list_agent_runs(&std::path::PathBuf::new(), Some(session))
        .await
        .unwrap_or_default();
    for run in runs
        .iter()
        .filter(|r| r.parent_run_id.is_none() && r.status == AgentRunStatus::Running)
    {
        let _ = state.manager.cancel_run_tree(&run.run_id).await;
    }
    crate::engine::background::end_session(&state.manager, session).await;
    state.manager.forget_session_plans(session).await;
}

#[derive(Deserialize)]
pub(crate) struct RunningWorkQuery {
    session_id: String,
}

/// What a session still runs, for the confirm before it is deleted.
#[derive(Debug, Default, PartialEq, Serialize)]
pub(crate) struct RunningWork {
    /// A reply is being written.
    pub turn: bool,
    /// Background shells, watches and other tasks.
    pub tasks: usize,
    /// Subagents, in the turn or in the background.
    pub subagents: usize,
}

/// The work in `runs` and `tasks`, one session's. A background subagent
/// that is also a running run counts once.
pub(crate) fn running_work(runs: &[AgentRunRecord], tasks: &[BackgroundTask]) -> RunningWork {
    let live: Vec<&AgentRunRecord> = runs
        .iter()
        .filter(|r| r.status == AgentRunStatus::Running)
        .collect();
    let child_runs: Vec<&str> = live
        .iter()
        .filter(|r| r.parent_run_id.is_some())
        .map(|r| r.run_id.as_str())
        .collect();
    let running: Vec<&BackgroundTask> = tasks.iter().filter(|t| t.is_running()).collect();
    let task_subagents = running
        .iter()
        .filter(|t| t.kind == "subagent")
        .filter(|t| {
            !t.subagent_id
                .as_deref()
                .is_some_and(|id| child_runs.contains(&id))
        })
        .count();
    RunningWork {
        turn: live.iter().any(|r| r.parent_run_id.is_none()),
        tasks: running.iter().filter(|t| t.kind != "subagent").count(),
        subagents: child_runs.len() + task_subagents,
    }
}

#[derive(Deserialize)]
pub(crate) struct DefaultModelQuery {
    session_id: String,
}

/// GET /api/sessions/default-model?session_id= — the model a turn of this
/// session runs on when no model is picked: what the picker's "Default"
/// names. Decided by the turn's own rule (`members::default_model_of`); the
/// page never works it out. `model` is null when there is none.
pub(crate) async fn default_model_api(
    State(state): State<Arc<ServerState>>,
    Query(query): Query<DefaultModelQuery>,
) -> impl IntoResponse {
    let given = crate::server::people::household_person_of_session(&state, &query.session_id).map(
        |person| {
            crate::server::people::current()
                .ceiling_of(&person, &[])
                .models
        },
    );
    let by = crate::engine::model_choice::AskedBy::of(given);
    let choice = crate::server::chat::members::default_model_of(
        &state.manager,
        &query.session_id,
        by.asker(),
    )
    .await;
    Json(serde_json::json!({ "model": choice.map(|c| c.model().to_string()) }))
}

/// GET /api/sessions/running — what deleting this session would stop.
pub(crate) async fn running_work_api(
    State(state): State<Arc<ServerState>>,
    Query(query): Query<RunningWorkQuery>,
) -> impl IntoResponse {
    Json(session_running_work(&state, &query.session_id).await)
}

pub(crate) async fn session_running_work(state: &ServerState, session: &str) -> RunningWork {
    let runs = state
        .manager
        .list_agent_runs(&std::path::PathBuf::new(), Some(session))
        .await
        .unwrap_or_default();
    let tasks = heard_with_engine(
        state.tasks.list(session),
        state.manager.background.list_session(session),
    );
    running_work(&runs, &tasks)
}

/// The session's tasks as the server list has them, with any the engine's
/// own list knows and the server list lacks added, and a running one read from
/// the engine: the server list hears of a task
/// through the event bus, which may not have caught up when the turn that
/// started it has ended (`tasks::stop`) — and a run is finished for its
/// caller only when its tasks have, so it must not miss one.
fn heard_with_engine(
    mut listed: Vec<BackgroundTask>,
    engine: Vec<BackgroundTask>,
) -> Vec<BackgroundTask> {
    for task in engine {
        match listed.iter_mut().find(|t| t.id == task.id) {
            Some(heard) if heard.is_running() => *heard = task,
            // Ended there (an interrupted subagent included): it stays ended.
            Some(_) => {}
            None => listed.push(task),
        }
    }
    listed
}

#[cfg(test)]
mod tests {
    use super::{heard_with_engine, running_work, RunningWork};
    use crate::engine::agent::{AgentRunRecord, AgentRunStatus};
    use crate::engine::events::BackgroundTask;

    fn run(id: &str, parent: Option<&str>, status: AgentRunStatus) -> AgentRunRecord {
        AgentRunRecord {
            run_id: id.into(),
            repo_path: String::new(),
            session_id: "s".into(),
            agent_id: "ling".into(),
            agent_kind: None,
            parent_run_id: parent.map(Into::into),
            status,
            detail: None,
            started_at: 0,
            ended_at: None,
            model: None,
            aloud: false,
        }
    }

    /// A delete names the reply, the background tasks and the subagents it
    /// would stop; a background subagent that also runs as a run counts once.
    #[test]
    fn running_work_counts_what_a_delete_would_stop() {
        assert_eq!(running_work(&[], &[]), RunningWork::default());
        let runs = [
            run("r1", None, AgentRunStatus::Running),
            run("r2", Some("r1"), AgentRunStatus::Running),
            run("r3", Some("r1"), AgentRunStatus::Completed),
        ];
        let mut bg_agent = BackgroundTask::running("ag-1", "subagent", "review");
        bg_agent.subagent_id = Some("r2".into());
        let mut ended = BackgroundTask::running("sh-2", "shell", "make");
        ended.end("completed");
        let tasks = [
            BackgroundTask::running("sh-1", "shell", "sleep 60"),
            BackgroundTask::running("w-1", "watch", "tail log"),
            bg_agent,
            BackgroundTask::running("t2", "subagent", "sdk review"),
            ended,
        ];
        let work = running_work(&runs, &tasks);
        assert_eq!(
            work,
            RunningWork {
                turn: true,
                tasks: 2,
                subagents: 2
            }
        );
    }

    /// A task the event bus has not told the server list of yet counts as
    /// running work, and one the list still has as running that the engine
    /// has ended does not.
    #[test]
    fn a_task_the_bus_has_not_told_of_still_counts() {
        let mut ended = BackgroundTask::running("sh-1", "shell", "make");
        ended.end("completed");
        let heard = vec![BackgroundTask::running("sh-1", "shell", "make")];
        let engine = vec![ended, BackgroundTask::running("sh-2", "shell", "sleep 60")];
        let tasks = heard_with_engine(heard, engine);
        assert_eq!(tasks.len(), 2);
        assert_eq!(
            running_work(&[], &tasks),
            RunningWork {
                turn: false,
                tasks: 1,
                subagents: 0
            }
        );
    }

    use super::refuse_params;
    use crate::engine::skill::params::SessionParams;

    fn skill(extra: &str) -> crate::engine::skill::Skill {
        let text = format!("---\nname: game\ndescription: d\n{extra}---\nBody.");
        crate::extensions::skills::parse_skill_text(
            &text,
            crate::engine::skill::SkillSource::Global,
        )
        .unwrap()
    }

    /// A session is bound only to what its skill declares and accepts;
    /// binding nothing is always fine.
    #[test]
    fn a_session_binds_only_declared_accepted_values() {
        let game = skill("session-params:\n  save:\n    pattern: \"[a-z0-9-]{1,32}\"\n");
        let save = |v: &str| SessionParams::from([("save".to_string(), v.to_string())]);
        assert!(refuse_params(&SessionParams::new(), None).is_none());
        assert!(refuse_params(&save("lx-gu3"), Some(&game)).is_none());
        assert!(refuse_params(&save("lx gu3"), Some(&game)).is_some());
        assert!(
            refuse_params(&save("lx"), None).is_some(),
            "no skill, no params"
        );
        assert!(
            refuse_params(&save("lx"), Some(&skill(""))).is_some(),
            "undeclared"
        );
    }
}
